//! Asynchronous background collaboration client transport with E2EE, WAL, and auto-reconnect.
//!
//! Runs completely off the `wgpu` UI thread and signals state changes immediately via a wakeup
//! callback (wired to `EventLoopProxy<AppUserEvent>`), preserving 0% idle CPU usage.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use onetext_crdt::{CrdtOp, ReplicaId};

use crate::crypto::{RoomKey, SealedBlob};
use crate::protocol::{
    ClientMsg, KnockRequestInfo, PeerRole, PeerSummary, PresencePayload, ServerMsg, WireOpEnvelope,
};
use crate::transport::{CollabTransport, TransportReader, TransportWriter};
use crate::wal::CollabWal;
use crate::ws::WsFrame;

pub type WakeupCallback = Arc<dyn Fn() + Send + Sync>;

/// High-level connection lifecycle surfaced in OneText's top-bar pill and modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CollabConnectionStatus {
    Connecting,
    WaitingApproval,
    Connected,
    Offline { pending_ops: usize },
    Reconnecting { attempt: u32 },
    Rejected(String),
    Closed(String),
}

/// Parameters required to start a `CollabClientHandle`.
#[derive(Clone)]
pub struct CollabClientConfig {
    pub addr: String,
    pub display_name: String,
    pub replica_id: ReplicaId,
    pub color_hex: u32,
    pub e2ee_key: Option<RoomKey>,
    pub wal_dir: Option<PathBuf>,
    /// When `true` (fresh empty guest `CrdtDoc`), ignores saved WAL `last_server_seq` on initial
    /// `Hello` so the relay hydrates full room history `1..=N` (in-session reconnects still use
    /// the live `last_server_seq`).
    pub hydrate_from_zero: bool,
    pub transport: Arc<dyn CollabTransport>,
    pub mode: CollabStartMode,
    pub wakeup: Option<WakeupCallback>,
}

#[derive(Clone)]
pub enum CollabStartMode {
    HostNewRoom {
        title: String,
        require_approval: bool,
        passcode: Option<String>,
        e2ee_enabled: bool,
        initial_seed_op: Option<CrdtOp>,
    },
    JoinRoom {
        room_id: String,
        token: String,
        passcode: Option<String>,
    },
}

/// Events emitted by the background network worker to `DocCollabSession` on the UI thread.
#[derive(Clone, Debug)]
pub enum CollabClientEvent {
    StatusChanged(CollabConnectionStatus),
    RoomCreated {
        room_id: String,
        peer_id: u64,
        owner_token: String,
        edit_token: String,
        view_token: String,
    },
    Welcome {
        room_id: String,
        title: String,
        peer_id: u64,
        role: PeerRole,
        peers: Vec<PeerSummary>,
        e2ee_enabled: bool,
        received_e2ee_key: Option<RoomKey>,
    },
    RemoteOps(Vec<CrdtOp>),
    Presence {
        peer_id: u64,
        payload: PresencePayload,
    },
    PeerJoined(PeerSummary),
    PeerLeft(u64),
    RoleChanged {
        peer_id: u64,
        role: PeerRole,
    },
    KnockRequest(KnockRequestInfo),
    TokensRotated {
        edit_token: String,
        view_token: String,
    },
    Notice(String),
}

enum ClientCmd {
    PushOps(Vec<CrdtOp>),
    SendPresence(PresencePayload),
    DecideKnock {
        peer_id: u64,
        granted_role: Option<PeerRole>,
    },
    KickPeer(u64),
    SetPeerRole {
        peer_id: u64,
        role: PeerRole,
    },
    RotateTokens,
    UpdatePolicy {
        require_approval: bool,
        passcode: Option<String>,
    },
    CloseRoom,
    Leave,
}

/// Non-blocking handle to an active collaborative room transport.
pub struct CollabClientHandle {
    cmd_tx: Sender<ClientCmd>,
    event_rx: Receiver<CollabClientEvent>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl CollabClientHandle {
    pub fn spawn(cfg: CollabClientConfig) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<ClientCmd>();
        let (event_tx, event_rx) = mpsc::channel::<CollabClientEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let join = thread::Builder::new()
            .name("onetext-collab-client".into())
            .spawn(move || run_client_loop(cfg, cmd_rx, event_tx, stop_bg))
            .ok();

        Self {
            cmd_tx,
            event_rx,
            stop,
            join,
        }
    }

    pub fn push_ops(&self, ops: Vec<CrdtOp>) {
        if !ops.is_empty() {
            let _ = self.cmd_tx.send(ClientCmd::PushOps(ops));
        }
    }

    pub fn send_presence(&self, presence: PresencePayload) {
        let _ = self.cmd_tx.send(ClientCmd::SendPresence(presence));
    }

    pub fn decide_knock(&self, peer_id: u64, granted_role: Option<PeerRole>) {
        let _ = self.cmd_tx.send(ClientCmd::DecideKnock {
            peer_id,
            granted_role,
        });
    }

    pub fn kick_peer(&self, peer_id: u64) {
        let _ = self.cmd_tx.send(ClientCmd::KickPeer(peer_id));
    }

    pub fn set_peer_role(&self, peer_id: u64, role: PeerRole) {
        let _ = self.cmd_tx.send(ClientCmd::SetPeerRole { peer_id, role });
    }

    pub fn rotate_tokens(&self) {
        let _ = self.cmd_tx.send(ClientCmd::RotateTokens);
    }

    pub fn update_policy(&self, require_approval: bool, passcode: Option<String>) {
        let _ = self.cmd_tx.send(ClientCmd::UpdatePolicy {
            require_approval,
            passcode,
        });
    }

    pub fn close_room(&self) {
        let _ = self.cmd_tx.send(ClientCmd::CloseRoom);
    }

    pub fn leave(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(ClientCmd::Leave);
    }

    /// Drains all pending network events without blocking the UI thread.
    pub fn poll_events(&self) -> Vec<CollabClientEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

impl Drop for CollabClientHandle {
    fn drop(&mut self) {
        self.leave();
        if let Some(j) = self.join.take() {
            // Do not block UI shutdown indefinitely if a remote TCP read is in-flight.
            drop(j);
        }
    }
}

fn emit(tx: &Sender<CollabClientEvent>, wakeup: &Option<WakeupCallback>, ev: CollabClientEvent) {
    let _ = tx.send(ev);
    if let Some(cb) = wakeup {
        cb();
    }
}

fn seal_op(op: &CrdtOp, room_id: &str, key: Option<&RoomKey>) -> WireOpEnvelope {
    if let Some(k) = key {
        let bytes = serde_json::to_vec(op).unwrap_or_default();
        WireOpEnvelope::Sealed(k.seal(&bytes, room_id.as_bytes()))
    } else {
        WireOpEnvelope::Plain(op.clone())
    }
}

fn open_op(env: &WireOpEnvelope, room_id: &str, key: Option<&RoomKey>) -> Option<CrdtOp> {
    match env {
        WireOpEnvelope::Plain(op) => Some(op.clone()),
        WireOpEnvelope::Sealed(blob) => {
            let k = key?;
            let plain = k.open(blob, room_id.as_bytes())?;
            serde_json::from_slice(&plain).ok()
        }
    }
}

fn encode_presence(p: &PresencePayload, room_id: &str, key: Option<&RoomKey>) -> (Vec<u8>, bool) {
    let raw = serde_json::to_vec(p).unwrap_or_default();
    if let Some(k) = key {
        let sealed = k.seal(&raw, room_id.as_bytes());
        (serde_json::to_vec(&sealed).unwrap_or_default(), true)
    } else {
        (raw, false)
    }
}

fn decode_presence(
    bytes: &[u8],
    encrypted: bool,
    room_id: &str,
    key: Option<&RoomKey>,
) -> Option<PresencePayload> {
    if encrypted {
        let k = key?;
        let blob: SealedBlob = serde_json::from_slice(bytes).ok()?;
        let plain = k.open(&blob, room_id.as_bytes())?;
        serde_json::from_slice(&plain).ok()
    } else {
        serde_json::from_slice(bytes).ok()
    }
}

fn run_client_loop(
    cfg: CollabClientConfig,
    cmd_rx: Receiver<ClientCmd>,
    event_tx: Sender<CollabClientEvent>,
    stop: Arc<AtomicBool>,
) {
    let wakeup = cfg.wakeup.clone();
    let mut e2ee_key = cfg.e2ee_key.clone();

    let mut active_room_id: Option<String> = match &cfg.mode {
        CollabStartMode::JoinRoom { room_id, .. } => Some(room_id.clone()),
        CollabStartMode::HostNewRoom { .. } => None,
    };
    let mut active_token: Option<String> = match &cfg.mode {
        CollabStartMode::JoinRoom { token, .. } => Some(token.clone()),
        CollabStartMode::HostNewRoom { .. } => None,
    };
    let mut passcode: Option<String> = match &cfg.mode {
        CollabStartMode::HostNewRoom { passcode, .. } => passcode.clone(),
        CollabStartMode::JoinRoom { passcode, .. } => passcode.clone(),
    };
    let mut pending_seed_op: Option<CrdtOp> = match &cfg.mode {
        CollabStartMode::HostNewRoom {
            initial_seed_op, ..
        } => initial_seed_op.clone(),
        CollabStartMode::JoinRoom { .. } => None,
    };

    let mut wal: Option<CollabWal> = match (&cfg.wal_dir, &active_room_id) {
        (Some(dir), Some(rid)) => CollabWal::open(dir, rid).ok(),
        _ => None,
    };

    let mut last_server_seq: u64 = 0;
    let mut unsent_ops: VecDeque<CrdtOp> = VecDeque::new();
    let mut in_flight_ops: VecDeque<CrdtOp> = VecDeque::new();

    if let Some(ref w) = wal {
        let snap = w.load();
        if !cfg.hydrate_from_zero {
            last_server_seq = snap.last_server_seq;
        }
        for op in snap.pending_ops {
            unsent_ops.push_back(op);
        }
    }

    let mut my_peer_id: Option<u64> = None;
    let mut attempt: u32 = 0;
    let mut first_connect = true;

    while !stop.load(Ordering::Relaxed) {
        emit(
            &event_tx,
            &wakeup,
            CollabClientEvent::StatusChanged(if attempt == 0 {
                CollabConnectionStatus::Connecting
            } else {
                CollabConnectionStatus::Reconnecting { attempt }
            }),
        );

        let conn_res = cfg.transport.connect(&cfg.addr, "/ws", Duration::from_secs(5));
        let (reader, mut writer) = match conn_res {
            Ok(pair) => pair,
            Err(err) => {
                // Drain any local edits typed while offline into WAL immediately.
                drain_cmds_offline(&cmd_rx, &mut unsent_ops, wal.as_ref(), &stop);
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // Re-queue any unacknowledged in-flight ops (CRDT ops are idempotent!).
                while let Some(op) = in_flight_ops.pop_back() {
                    unsent_ops.push_front(op);
                }

                attempt = attempt.saturating_add(1);
                emit(
                    &event_tx,
                    &wakeup,
                    CollabClientEvent::StatusChanged(CollabConnectionStatus::Offline {
                        pending_ops: unsent_ops.len(),
                    }),
                );
                if first_connect && attempt == 1 {
                    emit(
                        &event_tx,
                        &wakeup,
                        CollabClientEvent::Notice(format!("连接协作服务失败：{err}，将自动重试")),
                    );
                }
                let backoff_secs = match attempt {
                    1 => 1,
                    2 => 2,
                    3 => 4,
                    4 => 8,
                    _ => 15,
                };
                sleep_interruptible(
                    Duration::from_secs(backoff_secs),
                    &cmd_rx,
                    &mut unsent_ops,
                    wal.as_ref(),
                    &stop,
                );
                continue;
            }
        };

        first_connect = false;
        attempt = 0;

        // Send initial handshake (`CreateRoom` on fresh host, `Hello` on join or host reconnect).
        let handshake = if let (Some(rid), Some(tok)) = (active_room_id.clone(), active_token.clone())
        {
            ClientMsg::Hello {
                room_id: rid,
                token: tok,
                passcode: passcode.clone(),
                display_name: cfg.display_name.clone(),
                replica_id: cfg.replica_id,
                color_hex: cfg.color_hex,
                last_server_seq,
            }
        } else if let CollabStartMode::HostNewRoom {
            ref title,
            require_approval,
            e2ee_enabled,
            ..
        } = cfg.mode
        {
            ClientMsg::CreateRoom {
                title: title.clone(),
                display_name: cfg.display_name.clone(),
                replica_id: cfg.replica_id,
                color_hex: cfg.color_hex,
                require_approval,
                passcode: passcode.clone(),
                e2ee_enabled,
            }
        } else {
            break;
        };

        if send_json(&mut writer, &handshake).is_err() {
            continue;
        }

        // Spawn reader thread so main worker loop can service outgoing commands immediately.
        let (srv_tx, srv_rx) = mpsc::channel::<Result<ServerMsg, String>>();
        let conn_alive = Arc::new(AtomicBool::new(true));
        let conn_alive_r = conn_alive.clone();
        let _ = reader.set_read_timeout(Some(Duration::from_millis(250)));

        let reader_join = thread::spawn(move || {
            let mut r: Box<dyn TransportReader> = reader;
            while conn_alive_r.load(Ordering::Relaxed) {
                match r.read_frame() {
                    Ok(WsFrame::Close) => {
                        let _ = srv_tx.send(Err("closed".into()));
                        break;
                    }
                    Ok(WsFrame::Text(txt)) => {
                        if let Ok(msg) = serde_json::from_str::<ServerMsg>(&txt) {
                            let _ = srv_tx.send(Ok(msg));
                        }
                    }
                    Ok(WsFrame::Binary(bytes)) => {
                        if let Ok(msg) = serde_json::from_slice::<ServerMsg>(&bytes) {
                            let _ = srv_tx.send(Ok(msg));
                        }
                    }
                    Ok(WsFrame::Ping(_)) | Ok(WsFrame::Pong(_)) => continue,
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        continue;
                    }
                    Err(e) => {
                        let _ = srv_tx.send(Err(e.to_string()));
                        break;
                    }
                }
            }
            conn_alive_r.store(false, Ordering::Relaxed);
        });

        let mut terminal_stop = false;
        let mut can_push = false;
        let mut last_ping = Instant::now();
        let writer_mutex = Mutex::new(writer);

        while !stop.load(Ordering::Relaxed) {
            let reader_still_alive = conn_alive.load(Ordering::Relaxed);
            // 1. Drain ALL incoming server messages (even after reader exits on Close/Kicked!).
            let mut disconnected = false;
            loop {
                match srv_rx.try_recv() {
                    Ok(Ok(msg)) => match msg {
                        ServerMsg::RoomCreated {
                            room_id,
                            peer_id,
                            owner_token,
                            edit_token,
                            view_token,
                        } => {
                            active_room_id = Some(room_id.clone());
                            active_token = Some(owner_token.clone());
                            my_peer_id = Some(peer_id);
                            can_push = true;
                            if wal.is_none()
                                && let Some(ref dir) = cfg.wal_dir
                            {
                                wal = CollabWal::open(dir, &room_id).ok();
                            }
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::RoomCreated {
                                    room_id: room_id.clone(),
                                    peer_id,
                                    owner_token,
                                    edit_token,
                                    view_token,
                                },
                            );
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::StatusChanged(CollabConnectionStatus::Connected),
                            );
                            // Flush canonical initial seed op immediately upon room creation.
                            if let Some(seed) = pending_seed_op.take() {
                                unsent_ops.push_front(seed);
                            }
                            flush_unsent(
                                &writer_mutex,
                                &mut unsent_ops,
                                &mut in_flight_ops,
                                &room_id,
                                e2ee_key.as_ref(),
                            );
                        }
                        ServerMsg::WaitingApproval { .. } => {
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::StatusChanged(
                                    CollabConnectionStatus::WaitingApproval,
                                ),
                            );
                        }
                        ServerMsg::Welcome {
                            room_id,
                            title,
                            peer_id,
                            role,
                            peers,
                            missed_ops,
                            latest_server_seq,
                            e2ee_enabled,
                            e2ee_key_b64,
                        } => {
                            my_peer_id = Some(peer_id);
                            can_push = role.can_write();
                            let mut received_key = None;
                            if let Some(kb64) = e2ee_key_b64
                                && let Some(parsed) = RoomKey::from_b64(&kb64)
                            {
                                e2ee_key = Some(parsed.clone());
                                received_key = Some(parsed);
                            }
                            if e2ee_enabled && e2ee_key.is_none() {
                                emit(
                                    &event_tx,
                                    &wakeup,
                                    CollabClientEvent::StatusChanged(
                                        CollabConnectionStatus::Rejected(
                                            "端到端解密失败：分享链接缺少 #k= 密钥".into(),
                                        ),
                                    ),
                                );
                                terminal_stop = true;
                                disconnected = true;
                                break;
                            }
                            last_server_seq = last_server_seq.max(latest_server_seq);
                            if let Some(ref w) = wal {
                                let _ = w.record_server_seq(last_server_seq);
                            }

                            let mut decoded_ops = Vec::new();
                            let mut decrypt_failures = 0usize;
                            for sop in missed_ops {
                                last_server_seq = last_server_seq.max(sop.server_seq);
                                if sop.sender_peer_id != peer_id {
                                    match open_op(&sop.envelope, &room_id, e2ee_key.as_ref()) {
                                        Some(op) => decoded_ops.push(op),
                                        None if matches!(sop.envelope, WireOpEnvelope::Sealed(_)) => {
                                            decrypt_failures += 1;
                                        }
                                        None => {}
                                    }
                                }
                            }
                            if decrypt_failures > 0 {
                                emit(
                                    &event_tx,
                                    &wakeup,
                                    CollabClientEvent::StatusChanged(
                                        CollabConnectionStatus::Rejected(
                                            "端到端解密失败：房间密钥 #k= 错误或数据已损坏".into(),
                                        ),
                                    ),
                                );
                                terminal_stop = true;
                                disconnected = true;
                                break;
                            }

                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::Welcome {
                                    room_id: room_id.clone(),
                                    title,
                                    peer_id,
                                    role,
                                    peers,
                                    e2ee_enabled,
                                    received_e2ee_key: received_key,
                                },
                            );
                            if !decoded_ops.is_empty() {
                                emit(&event_tx, &wakeup, CollabClientEvent::RemoteOps(decoded_ops));
                            }
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::StatusChanged(CollabConnectionStatus::Connected),
                            );
                            if can_push {
                                flush_unsent(
                                    &writer_mutex,
                                    &mut unsent_ops,
                                    &mut in_flight_ops,
                                    &room_id,
                                    e2ee_key.as_ref(),
                                );
                            }
                        }
                        ServerMsg::OpsBroadcast { ops } => {
                            let room_id = active_room_id.as_deref().unwrap_or("");
                            let mut remote_decoded = Vec::new();
                            let mut acked_mine = 0usize;
                            let mut decrypt_failed = false;
                            for sop in ops {
                                last_server_seq = last_server_seq.max(sop.server_seq);
                                if Some(sop.sender_peer_id) == my_peer_id {
                                    acked_mine += 1;
                                } else {
                                    match open_op(&sop.envelope, room_id, e2ee_key.as_ref()) {
                                        Some(op) => remote_decoded.push(op),
                                        None if matches!(sop.envelope, WireOpEnvelope::Sealed(_)) => {
                                            decrypt_failed = true;
                                        }
                                        None => {}
                                    }
                                }
                            }
                            if decrypt_failed {
                                emit(
                                    &event_tx,
                                    &wakeup,
                                    CollabClientEvent::Notice(
                                        "收到无法解密的远端操作（请确认 #k= 密钥一致）".into(),
                                    ),
                                );
                            }
                            if acked_mine > 0 {
                                for _ in 0..acked_mine {
                                    in_flight_ops.pop_front();
                                }
                                if in_flight_ops.is_empty() && unsent_ops.is_empty()
                                    && let Some(ref w) = wal
                                {
                                    let _ = w.compact_acked(last_server_seq);
                                }
                            }
                            if !remote_decoded.is_empty() {
                                emit(
                                    &event_tx,
                                    &wakeup,
                                    CollabClientEvent::RemoteOps(remote_decoded),
                                );
                            }
                        }
                        ServerMsg::PresenceBroadcast {
                            peer_id,
                            payload,
                            encrypted,
                        } => {
                            let room_id = active_room_id.as_deref().unwrap_or("");
                            if let Some(p) =
                                decode_presence(&payload, encrypted, room_id, e2ee_key.as_ref())
                            {
                                emit(
                                    &event_tx,
                                    &wakeup,
                                    CollabClientEvent::Presence {
                                        peer_id,
                                        payload: p,
                                    },
                                );
                            }
                        }
                        ServerMsg::PeerJoined { peer } => {
                            emit(&event_tx, &wakeup, CollabClientEvent::PeerJoined(peer));
                        }
                        ServerMsg::PeerLeft { peer_id } => {
                            emit(&event_tx, &wakeup, CollabClientEvent::PeerLeft(peer_id));
                        }
                        ServerMsg::RoleChanged { peer_id, role } => {
                            if Some(peer_id) == my_peer_id {
                                can_push = role.can_write();
                            }
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::RoleChanged { peer_id, role },
                            );
                        }
                        ServerMsg::KnockRequest { req } => {
                            emit(&event_tx, &wakeup, CollabClientEvent::KnockRequest(req));
                        }
                        ServerMsg::TokensRotated {
                            edit_token,
                            view_token,
                        } => {
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::TokensRotated {
                                    edit_token,
                                    view_token,
                                },
                            );
                        }
                        ServerMsg::Kicked { reason } => {
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::StatusChanged(CollabConnectionStatus::Rejected(
                                    reason,
                                )),
                            );
                            terminal_stop = true;
                            disconnected = true;
                            break;
                        }
                        ServerMsg::RoomClosed => {
                            emit(
                                &event_tx,
                                &wakeup,
                                CollabClientEvent::StatusChanged(CollabConnectionStatus::Closed(
                                    "房间已由房主关闭".into(),
                                )),
                            );
                            if let Some(ref w) = wal {
                                w.remove_file();
                            }
                            terminal_stop = true;
                            disconnected = true;
                            break;
                        }
                        ServerMsg::Error { message } => {
                            if my_peer_id.is_none() {
                                emit(
                                    &event_tx,
                                    &wakeup,
                                    CollabClientEvent::StatusChanged(
                                        CollabConnectionStatus::Rejected(message),
                                    ),
                                );
                                terminal_stop = true;
                                disconnected = true;
                                break;
                            }
                            emit(&event_tx, &wakeup, CollabClientEvent::Notice(message));
                        }
                    },
                    Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }

            if disconnected || !reader_still_alive {
                break;
            }

            // 2. Drain outgoing UI commands.
            let mut leave_now = false;
            loop {
                match cmd_rx.try_recv() {
                    Ok(ClientCmd::PushOps(ops)) => {
                        if let Some(ref w) = wal {
                            let _ = w.append_pending(&ops);
                        }
                        for op in ops {
                            unsent_ops.push_back(op);
                        }
                        if can_push
                            && let Some(ref rid) = active_room_id
                            && !flush_unsent(
                                &writer_mutex,
                                &mut unsent_ops,
                                &mut in_flight_ops,
                                rid,
                                e2ee_key.as_ref(),
                            )
                        {
                            disconnected = true;
                            break;
                        }
                    }
                    Ok(ClientCmd::SendPresence(p)) => {
                        if can_push || my_peer_id.is_some() {
                            let rid = active_room_id.as_deref().unwrap_or("");
                            let (payload, encrypted) = encode_presence(&p, rid, e2ee_key.as_ref());
                            if let Ok(mut w) = writer_mutex.lock() {
                                let _ = send_json(
                                    &mut w,
                                    &ClientMsg::PresenceUpdate { payload, encrypted },
                                );
                            }
                        }
                    }
                    Ok(ClientCmd::DecideKnock {
                        peer_id,
                        granted_role,
                    }) => {
                        let key_b64 = if granted_role.is_some() {
                            e2ee_key.as_ref().map(RoomKey::to_b64)
                        } else {
                            None
                        };
                        if let Ok(mut w) = writer_mutex.lock() {
                            let _ = send_json(
                                &mut w,
                                &ClientMsg::DecideKnock {
                                    peer_id,
                                    granted_role,
                                    e2ee_key_b64: key_b64,
                                },
                            );
                        }
                    }
                    Ok(ClientCmd::KickPeer(peer_id)) => {
                        if let Ok(mut w) = writer_mutex.lock() {
                            let _ = send_json(&mut w, &ClientMsg::KickPeer { peer_id });
                        }
                    }
                    Ok(ClientCmd::SetPeerRole { peer_id, role }) => {
                        if let Ok(mut w) = writer_mutex.lock() {
                            let _ = send_json(&mut w, &ClientMsg::SetPeerRole { peer_id, role });
                        }
                    }
                    Ok(ClientCmd::RotateTokens) => {
                        if let Ok(mut w) = writer_mutex.lock() {
                            let _ = send_json(&mut w, &ClientMsg::RotateTokens);
                        }
                    }
                    Ok(ClientCmd::UpdatePolicy {
                        require_approval,
                        passcode: new_pass,
                    }) => {
                        passcode = new_pass.clone();
                        if let Ok(mut w) = writer_mutex.lock() {
                            let _ = send_json(
                                &mut w,
                                &ClientMsg::UpdatePolicy {
                                    require_approval,
                                    passcode: new_pass,
                                },
                            );
                        }
                    }
                    Ok(ClientCmd::CloseRoom) => {
                        if let Ok(mut w) = writer_mutex.lock() {
                            let _ = send_json(&mut w, &ClientMsg::CloseRoom);
                        }
                        if let Some(ref w) = wal {
                            w.remove_file();
                        }
                        terminal_stop = true;
                        leave_now = true;
                        break;
                    }
                    Ok(ClientCmd::Leave) | Err(TryRecvError::Disconnected) => {
                        if let Ok(mut w) = writer_mutex.lock() {
                            let _ = w.send_close();
                        }
                        terminal_stop = true;
                        leave_now = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }

            if disconnected || leave_now {
                break;
            }

            // 3. Keepalive ping every 20s.
            if last_ping.elapsed() >= Duration::from_secs(20) {
                last_ping = Instant::now();
                if let Ok(mut w) = writer_mutex.lock()
                    && w.send_ping(b"ok").is_err()
                {
                    break;
                }
            }

            thread::sleep(Duration::from_millis(8));
        }

        conn_alive.store(false, Ordering::Relaxed);
        let _ = reader_join.join();

        if terminal_stop || stop.load(Ordering::Relaxed) {
            break;
        }

        // Re-queue any unacknowledged in-flight ops (CRDT ops are idempotent!).
        while let Some(op) = in_flight_ops.pop_back() {
            unsent_ops.push_front(op);
        }

        attempt = attempt.saturating_add(1);
        emit(
            &event_tx,
            &wakeup,
            CollabClientEvent::StatusChanged(CollabConnectionStatus::Offline {
                pending_ops: unsent_ops.len(),
            }),
        );
        let backoff_secs = match attempt {
            1 => 1,
            2 => 2,
            3 => 4,
            4 => 8,
            _ => 15,
        };
        sleep_interruptible(
            Duration::from_secs(backoff_secs),
            &cmd_rx,
            &mut unsent_ops,
            wal.as_ref(),
            &stop,
        );
    }
}

fn send_json(writer: &mut Box<dyn TransportWriter>, msg: &ClientMsg) -> std::io::Result<()> {
    let json = serde_json::to_string(msg).map_err(std::io::Error::other)?;
    writer.send_text(&json)
}

fn flush_unsent(
    writer_mutex: &Mutex<Box<dyn TransportWriter>>,
    unsent_ops: &mut VecDeque<CrdtOp>,
    in_flight_ops: &mut VecDeque<CrdtOp>,
    room_id: &str,
    key: Option<&RoomKey>,
) -> bool {
    if unsent_ops.is_empty() {
        return true;
    }
    let batch: Vec<CrdtOp> = unsent_ops.iter().cloned().collect();
    let envelopes: Vec<WireOpEnvelope> = batch.iter().map(|op| seal_op(op, room_id, key)).collect();
    let ok = writer_mutex
        .lock()
        .is_ok_and(|mut w| send_json(&mut w, &ClientMsg::PushOps { envelopes }).is_ok());
    if ok {
        while let Some(op) = unsent_ops.pop_front() {
            in_flight_ops.push_back(op);
        }
    }
    ok
}

fn drain_cmds_offline(
    cmd_rx: &Receiver<ClientCmd>,
    unsent_ops: &mut VecDeque<CrdtOp>,
    wal: Option<&CollabWal>,
    stop: &Arc<AtomicBool>,
) {
    while let Ok(cmd) = cmd_rx.try_recv() {
        match cmd {
            ClientCmd::PushOps(ops) => {
                if let Some(w) = wal {
                    let _ = w.append_pending(&ops);
                }
                for op in ops {
                    unsent_ops.push_back(op);
                }
            }
            ClientCmd::Leave | ClientCmd::CloseRoom => {
                stop.store(true, Ordering::Relaxed);
                break;
            }
            _ => {}
        }
    }
}

fn sleep_interruptible(
    dur: Duration,
    cmd_rx: &Receiver<ClientCmd>,
    unsent_ops: &mut VecDeque<CrdtOp>,
    wal: Option<&CollabWal>,
    stop: &Arc<AtomicBool>,
) {
    let deadline = Instant::now() + dur;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        drain_cmds_offline(cmd_rx, unsent_ops, wal, stop);
        thread::sleep(Duration::from_millis(50));
    }
}
