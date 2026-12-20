//! Lightweight multi-room WebSocket relay server (`lib` for embedded local hosting & `bin` for standalone VPS).
//!
//! Enforces ALL capability-token RBAC, passcode checks, Knock-to-Join approval,
//! `Viewer` read-only write rejection, `KickPeer`, `SetPeerRole`, `RotateTokens`, and `CloseRoom`
//! strictly on the server side.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use crate::crypto::random_token;
use crate::protocol::{
    ClientMsg, KnockRequestInfo, PeerRole, PeerSummary, SequencedOp, ServerMsg,
};
use crate::ws::{WsFrame, WsWriter, accept_ws};

/// Default port for both embedded local hosting and standalone `onetext-relay`.
pub const DEFAULT_RELAY_PORT: u16 = 18765;

/// Configuration for starting an embedded or standalone relay server.
#[derive(Clone, Debug)]
pub struct RelayServerConfig {
    pub bind_addr: String,
    pub data_dir: Option<PathBuf>,
    pub max_rooms: usize,
}

impl Default for RelayServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: format!("0.0.0.0:{DEFAULT_RELAY_PORT}"),
            data_dir: None,
            max_rooms: 128,
        }
    }
}

enum OutgoingFrame {
    Msg(ServerMsg),
    Pong(Vec<u8>),
}

#[inline]
fn send_msg(tx: &Sender<OutgoingFrame>, msg: ServerMsg) {
    let _ = tx.send(OutgoingFrame::Msg(msg));
}

#[inline]
fn lock_rooms(shared: &ServerShared) -> MutexGuard<'_, HashMap<String, RoomState>> {
    shared.rooms.lock().unwrap_or_else(|e| e.into_inner())
}

struct ConnectedPeer {
    summary: PeerSummary,
    tx: Sender<OutgoingFrame>,
}

struct PendingKnock {
    peer_id: u64,
    display_name: String,
    replica_id: u64,
    color_hex: u32,
    tx: Sender<OutgoingFrame>,
}

struct RoomState {
    id: String,
    title: String,
    owner_token: String,
    edit_token: String,
    view_token: String,
    require_approval: bool,
    passcode: Option<String>,
    e2ee_enabled: bool,
    next_server_seq: u64,
    ops: Vec<SequencedOp>,
    peers: HashMap<u64, ConnectedPeer>,
    pending_knocks: HashMap<u64, PendingKnock>,
    log_file: Option<fs::File>,
}

impl RoomState {
    fn append_op_to_disk(&mut self, op: &SequencedOp) {
        if let Some(ref mut file) = self.log_file
            && let Ok(line) = serde_json::to_string(op)
        {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }

    fn broadcast(&self, msg: &ServerMsg, skip_peer: Option<u64>) {
        for (&pid, peer) in &self.peers {
            if Some(pid) == skip_peer {
                continue;
            }
            send_msg(&peer.tx, msg.clone());
        }
    }

    fn send_to_owners(&self, msg: &ServerMsg) {
        for peer in self.peers.values() {
            if peer.summary.role == PeerRole::Owner {
                send_msg(&peer.tx, msg.clone());
            }
        }
    }

    fn peer_summaries(&self) -> Vec<PeerSummary> {
        self.peers.values().map(|p| p.summary.clone()).collect()
    }
}

struct ServerShared {
    rooms: Mutex<HashMap<String, RoomState>>,
    next_peer_id: AtomicU64,
    config: RelayServerConfig,
}

impl ServerShared {
    fn alloc_peer_id(&self) -> u64 {
        self.next_peer_id.fetch_add(1, Ordering::Relaxed)
    }

    fn open_room_log(&self, room_id: &str) -> Option<fs::File> {
        let dir = self.config.data_dir.as_ref()?.join("rooms");
        fs::create_dir_all(&dir).ok()?;
        let safe: String = room_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let path = dir.join(format!("{safe}.jsonl"));
        OpenOptions::new().create(true).append(true).open(path).ok()
    }
}

/// Handle to a running relay server (embedded inside OneText or run by `onetext-relay` binary).
///
/// Automatically shuts down the listener thread cleanly when dropped.
pub struct EmbeddedRelayHandle {
    local_addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
    shared: Arc<ServerShared>,
}

impl EmbeddedRelayHandle {
    pub fn start(config: RelayServerConfig) -> std::io::Result<Self> {
        let listener = TcpListener::bind(&config.bind_addr)?;
        let local_addr = listener.local_addr()?;
        let _ = listener.set_nonblocking(true);

        let shared = Arc::new(ServerShared {
            rooms: Mutex::new(HashMap::new()),
            next_peer_id: AtomicU64::new(1),
            config,
        });

        let shutdown = Arc::new(AtomicBool::new(false));
        let stop_flag = shutdown.clone();
        let shared_bg = shared.clone();

        let join = thread::Builder::new()
            .name("onetext-relay-accept".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _peer_addr)) => {
                            let s = shared_bg.clone();
                            let _ = thread::Builder::new()
                                .name("onetext-relay-conn".into())
                                .spawn(move || handle_connection(stream, s));
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(12));
                        }
                        Err(_) => {
                            if stop_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            })?;

        Ok(Self {
            local_addr,
            shutdown,
            join: Some(join),
            shared,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn room_count(&self) -> usize {
        lock_rooms(&self.shared).len()
    }

    /// Test/diagnostic helper returning a snapshot of raw stored op JSON strings inside a room.
    /// Used to verify E2EE rooms contain zero plaintext on the relay server.
    pub fn debug_raw_room_log_json(&self, room_id: &str) -> Option<String> {
        let rooms = lock_rooms(&self.shared);
        let room = rooms.get(room_id)?;
        serde_json::to_string(&room.ops).ok()
    }

    /// Blocks until shutdown is requested (used by the standalone `onetext-relay` binary).
    pub fn wait_forever(mut self) {
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        // Nudge listener if it were ever blocking on some platform.
        let wake_addr = SocketAddr::from(([127, 0, 0, 1], self.local_addr.port()));
        let _ = TcpStream::connect_timeout(&wake_addr, Duration::from_millis(50));
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for EmbeddedRelayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn handle_connection(stream: TcpStream, shared: Arc<ServerShared>) {
    let Ok((mut ws_reader, ws_writer)) = accept_ws(stream) else {
        return;
    };

    let (tx, rx) = mpsc::channel::<OutgoingFrame>();
    let writer_alive = Arc::new(AtomicBool::new(true));
    let writer_alive_bg = writer_alive.clone();
    let writer_thread = thread::spawn(move || {
        let mut writer: WsWriter = ws_writer;
        while let Ok(item) = rx.recv() {
            match item {
                OutgoingFrame::Pong(payload) => {
                    if writer.send_pong(&payload).is_err() {
                        break;
                    }
                }
                OutgoingFrame::Msg(msg) => {
                    let is_terminal = matches!(msg, ServerMsg::Kicked { .. } | ServerMsg::RoomClosed);
                    if let Ok(json) = serde_json::to_string(&msg)
                        && writer.send_text(&json).is_err()
                    {
                        break;
                    }
                    if is_terminal {
                        let _ = writer.send_close();
                        break;
                    }
                }
            }
        }
        writer_alive_bg.store(false, Ordering::Relaxed);
    });

    let mut joined_room: Option<(String, u64)> = None;

    while writer_alive.load(Ordering::Relaxed) {
        let frame = match ws_reader.read_frame() {
            Ok(f) => f,
            Err(_) => break,
        };
        match frame {
            WsFrame::Close => break,
            WsFrame::Ping(payload) => {
                let _ = tx.send(OutgoingFrame::Pong(payload));
                continue;
            }
            WsFrame::Pong(_) => continue,
            WsFrame::Text(txt) => {
                let Ok(cmd) = serde_json::from_str::<ClientMsg>(&txt) else {
                    send_msg(
                        &tx,
                        ServerMsg::Error {
                            message: "invalid client message JSON".into(),
                        },
                    );
                    continue;
                };
                if !process_client_msg(cmd, &shared, &tx, &mut joined_room) {
                    break;
                }
            }
            WsFrame::Binary(bytes) => {
                let Ok(cmd) = serde_json::from_slice::<ClientMsg>(&bytes) else {
                    continue;
                };
                if !process_client_msg(cmd, &shared, &tx, &mut joined_room) {
                    break;
                }
            }
        }
    }

    // Cleanup peer from active room or pending knock queue on disconnect.
    if let Some((room_id, peer_id)) = joined_room.take() {
        let mut rooms = lock_rooms(&shared);
        if let Some(room) = rooms.get_mut(&room_id) {
            if room.peers.remove(&peer_id).is_some() {
                room.broadcast(&ServerMsg::PeerLeft { peer_id }, None);
            }
            room.pending_knocks.remove(&peer_id);
            // Clean up completely empty ephemeral rooms when no disk dir is configured.
            if room.peers.is_empty()
                && room.pending_knocks.is_empty()
                && shared.config.data_dir.is_none()
            {
                rooms.remove(&room_id);
            }
        }
    }

    drop(tx);
    let _ = writer_thread.join();
}

fn process_client_msg(
    msg: ClientMsg,
    shared: &Arc<ServerShared>,
    tx: &Sender<OutgoingFrame>,
    joined_room: &mut Option<(String, u64)>,
) -> bool {
    match msg {
        ClientMsg::CreateRoom {
            title,
            display_name,
            replica_id,
            color_hex,
            require_approval,
            passcode,
            e2ee_enabled,
        } => {
            let mut rooms = lock_rooms(shared);
            if rooms.len() >= shared.config.max_rooms {
                send_msg(
                    tx,
                    ServerMsg::Error {
                        message: "服务器房间数量已达上限".into(),
                    },
                );
                return true;
            }
            let room_id = random_token(8);
            let owner_token = random_token(18);
            let edit_token = random_token(14);
            let view_token = random_token(14);
            let peer_id = shared.alloc_peer_id();
            let log_file = shared.open_room_log(&room_id);

            let mut peers = HashMap::new();
            peers.insert(
                peer_id,
                ConnectedPeer {
                    summary: PeerSummary {
                        peer_id,
                        replica_id,
                        display_name,
                        role: PeerRole::Owner,
                        color_hex,
                    },
                    tx: tx.clone(),
                },
            );

            rooms.insert(
                room_id.clone(),
                RoomState {
                    id: room_id.clone(),
                    title,
                    owner_token: owner_token.clone(),
                    edit_token: edit_token.clone(),
                    view_token: view_token.clone(),
                    require_approval,
                    passcode: passcode.filter(|p| !p.trim().is_empty()),
                    e2ee_enabled,
                    next_server_seq: 1,
                    ops: Vec::new(),
                    peers,
                    pending_knocks: HashMap::new(),
                    log_file,
                },
            );
            *joined_room = Some((room_id.clone(), peer_id));
            send_msg(
                tx,
                ServerMsg::RoomCreated {
                    room_id,
                    peer_id,
                    owner_token,
                    edit_token,
                    view_token,
                },
            );
            true
        }

        ClientMsg::Hello {
            room_id,
            token,
            passcode,
            display_name,
            replica_id,
            color_hex,
            last_server_seq,
        } => {
            let mut rooms = lock_rooms(shared);
            let Some(room) = rooms.get_mut(&room_id) else {
                send_msg(
                    tx,
                    ServerMsg::Error {
                        message: "房间不存在或已关闭".into(),
                    },
                );
                return false;
            };

            let is_lan_knock = token.is_empty() || token == "lan-knock";
            let matched_role = if !token.is_empty() && token == room.owner_token {
                Some(PeerRole::Owner)
            } else if !token.is_empty() && token == room.edit_token {
                Some(PeerRole::Editor)
            } else if !token.is_empty() && token == room.view_token {
                Some(PeerRole::Viewer)
            } else {
                None
            };

            // Passcode check applies to non-Owner joins when room has a passcode.
            if matched_role != Some(PeerRole::Owner)
                && let Some(ref required) = room.passcode
                && passcode.as_deref().map(str::trim) != Some(required.as_str())
            {
                send_msg(
                    tx,
                    ServerMsg::Error {
                        message: "房间口令错误或缺失".into(),
                    },
                );
                return false;
            }

            if !is_lan_knock && matched_role.is_none() {
                send_msg(
                    tx,
                    ServerMsg::Error {
                        message: "访问令牌无效或已被房主重置".into(),
                    },
                );
                return false;
            }

            let peer_id = shared.alloc_peer_id();
            *joined_room = Some((room_id.clone(), peer_id));

            // If knock-to-join OR room requires owner approval (for non-owner), hold in pending queue with ZERO ops sent!
            let needs_approval = (is_lan_knock || room.require_approval)
                && matched_role != Some(PeerRole::Owner);
            if needs_approval {
                let requested_role = matched_role.unwrap_or(PeerRole::Editor);
                let req = KnockRequestInfo {
                    peer_id,
                    display_name: display_name.clone(),
                    requested_role,
                };
                room.pending_knocks.insert(
                    peer_id,
                    PendingKnock {
                        peer_id,
                        display_name,
                        replica_id,
                        color_hex,
                        tx: tx.clone(),
                    },
                );
                send_msg(
                    tx,
                    ServerMsg::WaitingApproval {
                        room_id: room.id.clone(),
                        title: room.title.clone(),
                    },
                );
                room.send_to_owners(&ServerMsg::KnockRequest { req });
                return true;
            }

            let role = matched_role.unwrap_or(PeerRole::Viewer);
            let summary = PeerSummary {
                peer_id,
                replica_id,
                display_name,
                role,
                color_hex,
            };

            let missed_ops: Vec<SequencedOp> = room
                .ops
                .iter()
                .filter(|op| op.server_seq > last_server_seq)
                .cloned()
                .collect();
            let latest_server_seq = room.next_server_seq.saturating_sub(1);
            let existing_peers = room.peer_summaries();

            room.peers.insert(
                peer_id,
                ConnectedPeer {
                    summary: summary.clone(),
                    tx: tx.clone(),
                },
            );

            send_msg(
                tx,
                ServerMsg::Welcome {
                    room_id: room.id.clone(),
                    title: room.title.clone(),
                    peer_id,
                    role,
                    peers: existing_peers,
                    missed_ops,
                    latest_server_seq,
                    e2ee_enabled: room.e2ee_enabled,
                    e2ee_key_b64: None,
                },
            );
            room.broadcast(&ServerMsg::PeerJoined { peer: summary }, Some(peer_id));
            true
        }

        ClientMsg::PushOps { envelopes } => {
            let Some((room_id, peer_id)) = joined_room.as_ref() else {
                return true;
            };
            let mut rooms = lock_rooms(shared);
            let Some(room) = rooms.get_mut(room_id) else {
                return false;
            };
            let Some(peer) = room.peers.get(peer_id) else {
                send_msg(
                    tx,
                    ServerMsg::Error {
                        message: "尚未获批加入房间，写入被拒绝".into(),
                    },
                );
                return true;
            };
            // STRICT SERVER-SIDE RBAC: reject Viewer writes unconditionally!
            if !peer.summary.role.can_write() {
                send_msg(
                    tx,
                    ServerMsg::Error {
                        message: "只读权限无法修改文档".into(),
                    },
                );
                return true;
            }
            if envelopes.is_empty() {
                return true;
            }

            let mut sequenced = Vec::with_capacity(envelopes.len());
            for env in envelopes {
                let seq = room.next_server_seq;
                room.next_server_seq += 1;
                let sop = SequencedOp {
                    server_seq: seq,
                    sender_peer_id: *peer_id,
                    envelope: env,
                };
                room.append_op_to_disk(&sop);
                room.ops.push(sop.clone());
                sequenced.push(sop);
            }
            // Broadcast to ALL peers (including sender, serving as server ACK with assigned server_seq!).
            room.broadcast(&ServerMsg::OpsBroadcast { ops: sequenced }, None);
            true
        }

        ClientMsg::PresenceUpdate { payload, encrypted } => {
            let Some((room_id, peer_id)) = joined_room.as_ref() else {
                return true;
            };
            let rooms = lock_rooms(shared);
            if let Some(room) = rooms.get(room_id)
                && room.peers.contains_key(peer_id)
            {
                room.broadcast(
                    &ServerMsg::PresenceBroadcast {
                        peer_id: *peer_id,
                        payload,
                        encrypted,
                    },
                    Some(*peer_id),
                );
            }
            true
        }

        ClientMsg::DecideKnock {
            peer_id: target_id,
            granted_role,
            e2ee_key_b64,
        } => {
            let Some((room_id, caller_id)) = joined_room.as_ref() else {
                return true;
            };
            let mut rooms = lock_rooms(shared);
            let Some(room) = rooms.get_mut(room_id) else {
                return false;
            };
            if !is_owner(room, *caller_id) {
                send_msg(
                    tx,
                    ServerMsg::Error {
                        message: "仅房主可以审批入房申请".into(),
                    },
                );
                return true;
            }
            let Some(knock) = room.pending_knocks.remove(&target_id) else {
                return true;
            };
            let Some(role) = granted_role else {
                send_msg(
                    &knock.tx,
                    ServerMsg::Kicked {
                        reason: "房主拒绝了加入申请".into(),
                    },
                );
                return true;
            };
            let final_role = if role == PeerRole::Owner {
                PeerRole::Editor
            } else {
                role
            };
            let summary = PeerSummary {
                peer_id: knock.peer_id,
                replica_id: knock.replica_id,
                display_name: knock.display_name,
                role: final_role,
                color_hex: knock.color_hex,
            };
            let existing = room.peer_summaries();
            let missed_ops = room.ops.clone();
            let latest_server_seq = room.next_server_seq.saturating_sub(1);
            let e2ee_enabled = room.e2ee_enabled;
            let r_id = room.id.clone();
            let r_title = room.title.clone();

            room.peers.insert(
                knock.peer_id,
                ConnectedPeer {
                    summary: summary.clone(),
                    tx: knock.tx.clone(),
                },
            );
            send_msg(
                &knock.tx,
                ServerMsg::Welcome {
                    room_id: r_id,
                    title: r_title,
                    peer_id: knock.peer_id,
                    role: final_role,
                    peers: existing,
                    missed_ops,
                    latest_server_seq,
                    e2ee_enabled,
                    e2ee_key_b64,
                },
            );
            room.broadcast(&ServerMsg::PeerJoined { peer: summary }, Some(knock.peer_id));
            true
        }

        ClientMsg::KickPeer { peer_id: target_id } => {
            let Some((room_id, caller_id)) = joined_room.as_ref() else {
                return true;
            };
            let mut rooms = lock_rooms(shared);
            let Some(room) = rooms.get_mut(room_id) else {
                return false;
            };
            if !is_owner(room, *caller_id) || target_id == *caller_id {
                return true;
            }
            if let Some(removed) = room.peers.remove(&target_id) {
                send_msg(
                    &removed.tx,
                    ServerMsg::Kicked {
                        reason: "已被房主移出房间".into(),
                    },
                );
                room.broadcast(&ServerMsg::PeerLeft { peer_id: target_id }, None);
            }
            true
        }

        ClientMsg::SetPeerRole {
            peer_id: target_id,
            role,
        } => {
            let Some((room_id, caller_id)) = joined_room.as_ref() else {
                return true;
            };
            let mut rooms = lock_rooms(shared);
            let Some(room) = rooms.get_mut(room_id) else {
                return false;
            };
            if !is_owner(room, *caller_id) || target_id == *caller_id {
                return true;
            }
            let safe_role = if role == PeerRole::Owner {
                PeerRole::Editor
            } else {
                role
            };
            if let Some(peer) = room.peers.get_mut(&target_id) {
                peer.summary.role = safe_role;
                room.broadcast(
                    &ServerMsg::RoleChanged {
                        peer_id: target_id,
                        role: safe_role,
                    },
                    None,
                );
            }
            true
        }

        ClientMsg::RotateTokens => {
            let Some((room_id, caller_id)) = joined_room.as_ref() else {
                return true;
            };
            let mut rooms = lock_rooms(shared);
            let Some(room) = rooms.get_mut(room_id) else {
                return false;
            };
            if !is_owner(room, *caller_id) {
                return true;
            }
            room.edit_token = random_token(14);
            room.view_token = random_token(14);
            send_msg(
                tx,
                ServerMsg::TokensRotated {
                    edit_token: room.edit_token.clone(),
                    view_token: room.view_token.clone(),
                },
            );
            true
        }

        ClientMsg::UpdatePolicy {
            require_approval,
            passcode,
        } => {
            let Some((room_id, caller_id)) = joined_room.as_ref() else {
                return true;
            };
            let mut rooms = lock_rooms(shared);
            if let Some(room) = rooms.get_mut(room_id)
                && is_owner(room, *caller_id)
            {
                room.require_approval = require_approval;
                room.passcode = passcode.filter(|p| !p.trim().is_empty());
            }
            true
        }

        ClientMsg::CloseRoom => {
            let Some((room_id, caller_id)) = joined_room.as_ref() else {
                return true;
            };
            let mut rooms = lock_rooms(shared);
            let can_close = rooms
                .get(room_id)
                .is_some_and(|r| is_owner(r, *caller_id));
            if can_close
                && let Some(room) = rooms.remove(room_id)
            {
                room.broadcast(&ServerMsg::RoomClosed, None);
                for knock in room.pending_knocks.into_values() {
                    send_msg(&knock.tx, ServerMsg::RoomClosed);
                }
                return false;
            }
            true
        }
    }
}

#[inline]
fn is_owner(room: &RoomState, peer_id: u64) -> bool {
    room.peers
        .get(&peer_id)
        .is_some_and(|p| p.summary.role == PeerRole::Owner)
}

/// Optional helper to inspect persisted JSONL room logs (used by standalone relay diagnostics).
#[allow(dead_code)]
pub fn load_room_log_line_count(path: &std::path::Path) -> usize {
    let Ok(f) = fs::File::open(path) else {
        return 0;
    };
    BufReader::new(f).lines().count()
}
