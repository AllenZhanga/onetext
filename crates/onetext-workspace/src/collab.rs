//! Workspace-level collaboration session management, config persistence, LAN discovery hub,
//! and resolved remote peer cursor/selection views for GPU rendering.

use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use onetext_crdt::{
    AnchorBias, CollabUndoManager, CrdtAnchor, CrdtDoc, TextPatch, UndoKind, random_replica_id,
};
use onetext_relay::{
    CollabClientConfig, CollabClientEvent, CollabClientHandle, CollabConnectionStatus,
    CollabStartMode, DEFAULT_RELAY_PORT, DiscoveredLanRoom, EmbeddedRelayHandle,
    KnockRequestInfo, LanAdvertiser, LanBeacon, LanScanner, PeerRole, PresencePayload,
    RelayServerConfig, RoomKey, RoomLink, WakeupCallback, default_transport, detect_local_lan_ip,
    normalize_relay_addr,
};
use serde::{Deserialize, Serialize};

/// High-contrast pastel cursor palette assigned deterministically per collaborator.
pub const PEER_COLOR_PALETTE: [u32; 8] = [
    0x38BDF8, // Sky
    0x34D399, // Emerald
    0xFBBF24, // Amber
    0xF472B6, // Pink
    0xA78BFA, // Violet
    0xFB923C, // Orange
    0x2DD4BF, // Teal
    0xF87171, // Coral
];

pub fn peer_color_for(replica_id: u64) -> u32 {
    PEER_COLOR_PALETTE[(replica_id as usize) % PEER_COLOR_PALETTE.len()]
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Persistent user preferences for real-time collaboration (`<config_dir>/collab.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CollabConfig {
    pub display_name: String,
    pub default_relay_url: String,
    pub lan_discoverable: bool,
    pub require_approval: bool,
    pub e2ee_enabled: bool,
    pub passcode: String,
}

impl Default for CollabConfig {
    fn default() -> Self {
        let user_hint = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "OneText 用户".into());
        Self {
            display_name: user_hint,
            default_relay_url: String::new(),
            lan_discoverable: true,
            require_approval: false,
            e2ee_enabled: true,
            passcode: String::new(),
        }
    }
}

impl CollabConfig {
    pub fn load(config_dir: Option<&Path>) -> Self {
        let Some(dir) = config_dir else {
            return Self::default();
        };
        let path = dir.join("collab.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, config_dir: Option<&Path>) {
        let Some(dir) = config_dir else {
            return;
        };
        let _ = fs::create_dir_all(dir);
        let path = dir.join("collab.json");
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}

/// Focused text input field inside `WorkspaceModal::Collab`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollabModalField {
    DisplayName,
    JoinUrl,
    Passcode,
    RelayUrl,
}

/// Active tab inside `WorkspaceModal::Collab`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollabModalTab {
    #[default]
    Share,
    Join,
}

/// Live state for a remote collaborator connected to the same document.
#[derive(Clone, Debug)]
pub struct RemotePeerView {
    pub peer_id: u64,
    pub replica_id: u64,
    pub display_name: String,
    pub color_hex: u32,
    pub role: PeerRole,
    pub cursor_anchor: Option<CrdtAnchor>,
    pub selection_anchor: Option<CrdtAnchor>,
    pub scroll_row: u32,
    pub last_active: Instant,
}

/// Byte-resolved remote peer cursor/selection ready for direct GPU rendering in `scene.rs`.
#[derive(Clone, Debug)]
pub struct ResolvedRemotePeer {
    pub peer_id: u64,
    pub display_name: String,
    pub color_hex: u32,
    pub role: PeerRole,
    pub cursor_offset: usize,
    pub selection_range: Option<Range<usize>>,
    /// True when the peer moved or typed within the last 3 seconds (expands floating name pill).
    pub recently_active: bool,
}

/// Shareable room metadata surfaced in the Host UI.
#[derive(Clone, Debug)]
pub struct RoomShareInfo {
    pub host_port: String,
    pub room_id: String,
    pub edit_token: String,
    pub view_token: String,
    pub requires_passcode: bool,
    pub e2ee_key_b64: Option<String>,
    pub is_embedded_local: bool,
}

impl RoomShareInfo {
    pub fn edit_link(&self) -> String {
        RoomLink {
            host_port: self.host_port.clone(),
            room_id: self.room_id.clone(),
            token: self.edit_token.clone(),
            requires_passcode: self.requires_passcode,
            e2ee_key_b64: self.e2ee_key_b64.clone(),
        }
        .format()
    }

    pub fn view_link(&self) -> String {
        RoomLink {
            host_port: self.host_port.clone(),
            room_id: self.room_id.clone(),
            token: self.view_token.clone(),
            requires_passcode: self.requires_passcode,
            e2ee_key_b64: self.e2ee_key_b64.clone(),
        }
        .format()
    }
}

/// Result returned when polling a single document's collaboration session.
#[derive(Default)]
pub struct CollabPollResult {
    pub changed: bool,
    pub patches: Vec<TextPatch>,
    pub follow_target_row: Option<u32>,
    pub notice: Option<String>,
    pub should_detach: bool,
}

/// Per-document live collaboration session attached only to shared/joined `Document`s.
/// Non-collaborative local documents have `collab: None` (0 bytes CRDT overhead).
pub struct DocCollabSession {
    pub crdt: CrdtDoc,
    pub undo: CollabUndoManager,
    pub client: CollabClientHandle,
    embedded_relay: Option<EmbeddedRelayHandle>,
    lan_advertiser: Option<LanAdvertiser>,

    pub display_name: String,
    pub my_peer_id: Option<u64>,
    pub role: PeerRole,
    pub status: CollabConnectionStatus,
    pub room_id: Option<String>,
    pub room_title: String,
    pub share_info: Option<RoomShareInfo>,
    pub e2ee_enabled: bool,
    pub require_approval: bool,
    pub has_passcode: bool,
    pub lan_discoverable: bool,
    pub share_host_port: String,

    pub remote_peers: HashMap<u64, RemotePeerView>,
    pub pending_knocks: Vec<KnockRequestInfo>,
    pub follow_peer_id: Option<u64>,

    last_presence_sent: Instant,
    last_presence_sig: (usize, Option<usize>, u32),
}

impl DocCollabSession {
    /// Starts hosting a document on an embedded local WebSocket relay (with optional LAN broadcast).
    #[allow(clippy::too_many_arguments)]
    pub fn start_local_host(
        title: String,
        initial_text: &str,
        cfg: &CollabConfig,
        wal_dir: Option<PathBuf>,
        wakeup: Option<WakeupCallback>,
    ) -> std::io::Result<Self> {
        // Prefer standard port 18765, fall back to an ephemeral port if already in use.
        let relay = EmbeddedRelayHandle::start(RelayServerConfig {
            bind_addr: format!("0.0.0.0:{DEFAULT_RELAY_PORT}"),
            data_dir: None,
            max_rooms: 16,
        })
        .or_else(|_| {
            EmbeddedRelayHandle::start(RelayServerConfig {
                bind_addr: "0.0.0.0:0".into(),
                data_dir: None,
                max_rooms: 16,
            })
        })?;

        let port = relay.local_addr().port();
        let connect_addr = format!("127.0.0.1:{port}");
        let lan_ip = detect_local_lan_ip();
        let share_host_port = format!("{lan_ip}:{port}");

        let replica_id = random_replica_id();
        let color_hex = peer_color_for(replica_id);
        let (crdt, seed_op) = CrdtDoc::from_initial_text(replica_id, initial_text);
        let e2ee_key = cfg.e2ee_enabled.then(RoomKey::generate);
        let passcode = (!cfg.passcode.trim().is_empty()).then(|| cfg.passcode.trim().to_string());
        let has_passcode = passcode.is_some();

        let client = CollabClientHandle::spawn(CollabClientConfig {
            addr: connect_addr,
            display_name: cfg.display_name.clone(),
            replica_id,
            color_hex,
            e2ee_key: e2ee_key.clone(),
            wal_dir,
            hydrate_from_zero: false,
            transport: default_transport(),
            mode: CollabStartMode::HostNewRoom {
                title: title.clone(),
                require_approval: cfg.require_approval,
                passcode,
                e2ee_enabled: cfg.e2ee_enabled,
                initial_seed_op: seed_op,
            },
            wakeup,
        });

        Ok(Self {
            crdt,
            undo: CollabUndoManager::new(),
            client,
            embedded_relay: Some(relay),
            lan_advertiser: None,
            display_name: cfg.display_name.clone(),
            my_peer_id: None,
            role: PeerRole::Owner,
            status: CollabConnectionStatus::Connecting,
            room_id: None,
            room_title: title,
            share_info: e2ee_key.map(|k| RoomShareInfo {
                host_port: share_host_port.clone(),
                room_id: String::new(),
                edit_token: String::new(),
                view_token: String::new(),
                requires_passcode: has_passcode,
                e2ee_key_b64: Some(k.to_b64()),
                is_embedded_local: true,
            }),
            e2ee_enabled: cfg.e2ee_enabled,
            require_approval: cfg.require_approval,
            has_passcode,
            lan_discoverable: cfg.lan_discoverable,
            share_host_port,
            remote_peers: HashMap::new(),
            pending_knocks: Vec::new(),
            follow_peer_id: None,
            last_presence_sent: Instant::now() - Duration::from_secs(1),
            last_presence_sig: (usize::MAX, None, u32::MAX),
        })
    }

    /// Starts hosting a document via an external standalone `onetext-relay` server.
    pub fn start_relay_host(
        relay_addr: &str,
        title: String,
        initial_text: &str,
        cfg: &CollabConfig,
        wal_dir: Option<PathBuf>,
        wakeup: Option<WakeupCallback>,
    ) -> Result<Self, String> {
        let host_port = normalize_relay_addr(relay_addr)
            .ok_or_else(|| "请输入有效的 Relay 服务器地址（例如 127.0.0.1:18765）".to_string())?;
        let replica_id = random_replica_id();
        let color_hex = peer_color_for(replica_id);
        let (crdt, seed_op) = CrdtDoc::from_initial_text(replica_id, initial_text);
        let e2ee_key = cfg.e2ee_enabled.then(RoomKey::generate);
        let passcode = (!cfg.passcode.trim().is_empty()).then(|| cfg.passcode.trim().to_string());
        let has_passcode = passcode.is_some();

        let client = CollabClientHandle::spawn(CollabClientConfig {
            addr: host_port.clone(),
            display_name: cfg.display_name.clone(),
            replica_id,
            color_hex,
            e2ee_key: e2ee_key.clone(),
            wal_dir,
            hydrate_from_zero: false,
            transport: default_transport(),
            mode: CollabStartMode::HostNewRoom {
                title: title.clone(),
                require_approval: cfg.require_approval,
                passcode,
                e2ee_enabled: cfg.e2ee_enabled,
                initial_seed_op: seed_op,
            },
            wakeup,
        });

        Ok(Self {
            crdt,
            undo: CollabUndoManager::new(),
            client,
            embedded_relay: None,
            lan_advertiser: None,
            display_name: cfg.display_name.clone(),
            my_peer_id: None,
            role: PeerRole::Owner,
            status: CollabConnectionStatus::Connecting,
            room_id: None,
            room_title: title,
            share_info: e2ee_key.map(|k| RoomShareInfo {
                host_port: host_port.clone(),
                room_id: String::new(),
                edit_token: String::new(),
                view_token: String::new(),
                requires_passcode: has_passcode,
                e2ee_key_b64: Some(k.to_b64()),
                is_embedded_local: false,
            }),
            e2ee_enabled: cfg.e2ee_enabled,
            require_approval: cfg.require_approval,
            has_passcode,
            lan_discoverable: false,
            share_host_port: host_port,
            remote_peers: HashMap::new(),
            pending_knocks: Vec::new(),
            follow_peer_id: None,
            last_presence_sent: Instant::now() - Duration::from_secs(1),
            last_presence_sig: (usize::MAX, None, u32::MAX),
        })
    }

    /// Joins an existing room from a `onetext://...` URL (or LAN knock).
    pub fn join_room(
        link: RoomLink,
        passcode: Option<String>,
        fallback_title: String,
        cfg: &CollabConfig,
        wal_dir: Option<PathBuf>,
        wakeup: Option<WakeupCallback>,
    ) -> Self {
        let replica_id = random_replica_id();
        let color_hex = peer_color_for(replica_id);
        let e2ee_key = link.e2ee_key_b64.as_deref().and_then(RoomKey::from_b64);
        let has_key = e2ee_key.is_some();

        let token = if link.token.is_empty() {
            "lan-knock".to_string()
        } else {
            link.token.clone()
        };

        let client = CollabClientHandle::spawn(CollabClientConfig {
            addr: link.host_port.clone(),
            display_name: cfg.display_name.clone(),
            replica_id,
            color_hex,
            e2ee_key,
            wal_dir,
            hydrate_from_zero: true,
            transport: default_transport(),
            mode: CollabStartMode::JoinRoom {
                room_id: link.room_id.clone(),
                token,
                passcode: passcode.filter(|p| !p.trim().is_empty()),
            },
            wakeup,
        });

        Self {
            crdt: CrdtDoc::new(replica_id),
            undo: CollabUndoManager::new(),
            client,
            embedded_relay: None,
            lan_advertiser: None,
            display_name: cfg.display_name.clone(),
            my_peer_id: None,
            role: PeerRole::Viewer, // Upgraded upon server `Welcome`.
            status: CollabConnectionStatus::Connecting,
            room_id: Some(link.room_id),
            room_title: fallback_title,
            share_info: None,
            e2ee_enabled: has_key,
            require_approval: false,
            has_passcode: link.requires_passcode,
            lan_discoverable: false,
            share_host_port: link.host_port,
            remote_peers: HashMap::new(),
            pending_knocks: Vec::new(),
            follow_peer_id: None,
            last_presence_sent: Instant::now() - Duration::from_secs(1),
            last_presence_sig: (usize::MAX, None, u32::MAX),
        }
    }

    #[inline]
    pub fn can_write(&self) -> bool {
        self.role.can_write()
            && !matches!(
                self.status,
                CollabConnectionStatus::WaitingApproval
                    | CollabConnectionStatus::Rejected(_)
                    | CollabConnectionStatus::Closed(_)
            )
    }

    #[inline]
    pub fn is_owner(&self) -> bool {
        self.role == PeerRole::Owner
    }

    #[inline]
    pub fn online_count(&self) -> usize {
        self.remote_peers.len() + 1
    }

    pub fn apply_local_edit(&mut self, range: Range<usize>, new_text: &str, undo_kind: UndoKind) {
        let now_ms = now_epoch_ms();
        let mut all_ops = Vec::new();
        let mut all_atoms = Vec::new();

        if !range.is_empty() {
            let (ops, atoms) = self.crdt.local_delete(range.clone());
            all_ops.extend(ops);
            all_atoms.extend(atoms);
        }
        if !new_text.is_empty() {
            let (ops, atoms) = self.crdt.local_insert(range.start, new_text);
            all_ops.extend(ops);
            all_atoms.extend(atoms);
        }
        if !all_atoms.is_empty() {
            self.undo.record_local_tx(all_atoms, undo_kind, now_ms);
        }
        if !all_ops.is_empty() {
            self.client.push_ops(all_ops);
        }
    }

    /// Drains incoming network events and integrates remote CRDT ops.
    pub fn poll(&mut self) -> CollabPollResult {
        let mut res = CollabPollResult::default();
        for ev in self.client.poll_events() {
            match ev {
                CollabClientEvent::StatusChanged(status) => {
                    if let CollabConnectionStatus::Rejected(ref r) = status {
                        res.notice = Some(format!("协作连接被拒绝：{r}"));
                    } else if let CollabConnectionStatus::Closed(ref r) = status {
                        res.notice = Some(r.clone());
                    }
                    self.status = status;
                    res.changed = true;
                }
                CollabClientEvent::RoomCreated {
                    room_id,
                    peer_id,
                    edit_token,
                    view_token,
                    ..
                } => {
                    self.my_peer_id = Some(peer_id);
                    self.room_id = Some(room_id.clone());
                    self.role = PeerRole::Owner;
                    let key_b64 = self.share_info.as_ref().and_then(|s| s.e2ee_key_b64.clone());
                    let is_local = self.embedded_relay.is_some();
                    self.share_info = Some(RoomShareInfo {
                        host_port: self.share_host_port.clone(),
                        room_id: room_id.clone(),
                        edit_token,
                        view_token,
                        requires_passcode: self.has_passcode,
                        e2ee_key_b64: key_b64,
                        is_embedded_local: is_local,
                    });
                    if self.lan_discoverable
                        && let Some(ref relay) = self.embedded_relay
                    {
                        let beacon = LanBeacon::new(
                            room_id,
                            self.room_title.clone(),
                            self.display_name.clone(),
                            relay.local_addr().port(),
                            self.has_passcode,
                            self.require_approval,
                        );
                        self.lan_advertiser = LanAdvertiser::start(beacon).ok();
                    }
                    res.notice = Some("已开启协作房间，可复制链接邀请协作者".into());
                    res.changed = true;
                }
                CollabClientEvent::Welcome {
                    room_id,
                    title,
                    peer_id,
                    role,
                    peers,
                    e2ee_enabled,
                    ..
                } => {
                    self.my_peer_id = Some(peer_id);
                    self.room_id = Some(room_id);
                    if !title.is_empty() {
                        self.room_title = title;
                    }
                    self.role = role;
                    self.e2ee_enabled = e2ee_enabled;
                    self.remote_peers.clear();
                    for p in peers {
                        if p.peer_id != peer_id {
                            self.remote_peers.insert(
                                p.peer_id,
                                RemotePeerView {
                                    peer_id: p.peer_id,
                                    replica_id: p.replica_id,
                                    display_name: p.display_name,
                                    color_hex: p.color_hex,
                                    role: p.role,
                                    cursor_anchor: None,
                                    selection_anchor: None,
                                    scroll_row: 0,
                                    last_active: Instant::now() - Duration::from_secs(10),
                                },
                            );
                        }
                    }
                    res.changed = true;
                }
                CollabClientEvent::RemoteOps(ops) => {
                    let patches = self.crdt.apply_remote_batch(ops);
                    if !patches.is_empty() {
                        res.patches.extend(patches);
                        res.changed = true;
                    }
                }
                CollabClientEvent::Presence { peer_id, payload } => {
                    let entry = self
                        .remote_peers
                        .entry(peer_id)
                        .or_insert_with(|| RemotePeerView {
                            peer_id,
                            replica_id: payload.replica_id,
                            display_name: payload.display_name.clone(),
                            color_hex: payload.color_hex,
                            role: PeerRole::Editor,
                            cursor_anchor: None,
                            selection_anchor: None,
                            scroll_row: 0,
                            last_active: Instant::now(),
                        });
                    entry.display_name = payload.display_name;
                    entry.color_hex = payload.color_hex;
                    entry.cursor_anchor = Some(payload.cursor);
                    entry.selection_anchor = payload.selection;
                    entry.scroll_row = payload.scroll_row;
                    entry.last_active = Instant::now();
                    if self.follow_peer_id == Some(peer_id) {
                        res.follow_target_row = Some(payload.scroll_row);
                    }
                    res.changed = true;
                }
                CollabClientEvent::PeerJoined(peer) => {
                    if Some(peer.peer_id) != self.my_peer_id {
                        let name = peer.display_name.clone();
                        self.remote_peers.insert(
                            peer.peer_id,
                            RemotePeerView {
                                peer_id: peer.peer_id,
                                replica_id: peer.replica_id,
                                display_name: peer.display_name,
                                color_hex: peer.color_hex,
                                role: peer.role,
                                cursor_anchor: None,
                                selection_anchor: None,
                                scroll_row: 0,
                                last_active: Instant::now() - Duration::from_secs(10),
                            },
                        );
                        res.notice = Some(format!("{name} 加入了协作"));
                        res.changed = true;
                    }
                }
                CollabClientEvent::PeerLeft(peer_id) => {
                    if let Some(left) = self.remote_peers.remove(&peer_id) {
                        res.notice = Some(format!("{} 离开了协作", left.display_name));
                    }
                    self.pending_knocks.retain(|k| k.peer_id != peer_id);
                    if self.follow_peer_id == Some(peer_id) {
                        self.follow_peer_id = None;
                    }
                    res.changed = true;
                }
                CollabClientEvent::RoleChanged { peer_id, role } => {
                    if Some(peer_id) == self.my_peer_id {
                        self.role = role;
                        res.notice = Some(format!("你的权限已变更为：{}", role.display_label()));
                    } else if let Some(peer) = self.remote_peers.get_mut(&peer_id) {
                        peer.role = role;
                    }
                    res.changed = true;
                }
                CollabClientEvent::KnockRequest(req) => {
                    if !self.pending_knocks.iter().any(|k| k.peer_id == req.peer_id) {
                        res.notice = Some(format!("{} 请求加入协作（请在协作弹窗审批）", req.display_name));
                        self.pending_knocks.push(req);
                        res.changed = true;
                    }
                }
                CollabClientEvent::TokensRotated {
                    edit_token,
                    view_token,
                } => {
                    if let Some(ref mut info) = self.share_info {
                        info.edit_token = edit_token;
                        info.view_token = view_token;
                    }
                    res.notice = Some("已重置邀请链接，旧链接已失效".into());
                    res.changed = true;
                }
                CollabClientEvent::Notice(msg) => {
                    res.notice = Some(msg);
                    res.changed = true;
                }
            }
        }
        res
    }

    /// Broadcasts local cursor/selection/scroll presence (throttled to ~30Hz and skipped when unchanged).
    pub fn broadcast_presence(&mut self, cursor_off: usize, sel_anchor_off: Option<usize>, scroll_row: u32) {
        if self.my_peer_id.is_none() || self.status != CollabConnectionStatus::Connected {
            return;
        }
        let sig = (cursor_off, sel_anchor_off, scroll_row);
        if sig == self.last_presence_sig || self.last_presence_sent.elapsed() < Duration::from_millis(33)
        {
            return;
        }
        self.last_presence_sig = sig;
        self.last_presence_sent = Instant::now();

        let cursor = self.crdt.anchor_at(cursor_off, AnchorBias::Right);
        let selection = sel_anchor_off.map(|off| self.crdt.anchor_at(off, AnchorBias::Left));
        self.client.send_presence(PresencePayload {
            replica_id: self.crdt.local_replica(),
            display_name: self.display_name.clone(),
            color_hex: peer_color_for(self.crdt.local_replica()),
            cursor,
            selection,
            scroll_row,
            active_ts_ms: now_epoch_ms(),
        });
    }

    pub fn resolve_peers(&self) -> Vec<ResolvedRemotePeer> {
        let now = Instant::now();
        let mut out: Vec<ResolvedRemotePeer> = self
            .remote_peers
            .values()
            .filter_map(|p| {
                let cursor_anchor = p.cursor_anchor?;
                let cursor_offset = self.crdt.resolve_anchor(cursor_anchor);
                let selection_range = p.selection_anchor.and_then(|sel_a| {
                    let s = self.crdt.resolve_anchor(sel_a);
                    (s != cursor_offset).then_some(if s < cursor_offset {
                        s..cursor_offset
                    } else {
                        cursor_offset..s
                    })
                });
                Some(ResolvedRemotePeer {
                    peer_id: p.peer_id,
                    display_name: p.display_name.clone(),
                    color_hex: p.color_hex,
                    role: p.role,
                    cursor_offset,
                    selection_range,
                    recently_active: now.duration_since(p.last_active) <= Duration::from_secs(3),
                })
            })
            .collect();
        out.sort_by_key(|p| p.peer_id);
        out
    }

    pub fn decide_knock(&mut self, peer_id: u64, grant: Option<PeerRole>) {
        self.pending_knocks.retain(|k| k.peer_id != peer_id);
        self.client.decide_knock(peer_id, grant);
    }

    pub fn shutdown(&mut self) {
        if self.is_owner() {
            self.client.close_room();
        } else {
            self.client.leave();
        }
        if let Some(mut adv) = self.lan_advertiser.take() {
            adv.stop();
        }
        if let Some(mut relay) = self.embedded_relay.take() {
            relay.shutdown();
        }
    }
}

impl Drop for DocCollabSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Workspace-wide collaboration preferences, wakeup callback, and on-demand LAN scanner.
pub struct WorkspaceCollabHub {
    pub config: CollabConfig,
    pub discovered_rooms: Vec<DiscoveredLanRoom>,
    lan_scanner: Option<LanScanner>,
    wakeup: Option<WakeupCallback>,
    config_dir: Option<PathBuf>,
}

impl WorkspaceCollabHub {
    pub fn new(config_dir: Option<&Path>) -> Self {
        Self {
            config: CollabConfig::load(config_dir),
            discovered_rooms: Vec::new(),
            lan_scanner: None,
            wakeup: None,
            config_dir: config_dir.map(Path::to_path_buf),
        }
    }

    pub fn set_wakeup(&mut self, cb: WakeupCallback) {
        self.wakeup = Some(cb);
    }

    pub fn wakeup_cb(&self) -> Option<WakeupCallback> {
        self.wakeup.clone()
    }

    pub fn wal_dir(&self) -> Option<PathBuf> {
        self.config_dir.clone()
    }

    pub fn save_config(&self) {
        self.config.save(self.config_dir.as_deref());
    }

    /// Starts LAN beacon listening ONLY while the Collaboration Modal is visible (0% idle CPU!).
    pub fn start_lan_scan(&mut self) {
        if self.lan_scanner.is_some() {
            return;
        }
        self.lan_scanner = LanScanner::start(self.wakeup.clone()).ok();
        if let Some(ref scanner) = self.lan_scanner {
            self.discovered_rooms = scanner.snapshot();
        }
    }

    pub fn stop_lan_scan(&mut self) {
        if let Some(mut scanner) = self.lan_scanner.take() {
            scanner.stop();
        }
        self.discovered_rooms.clear();
    }

    pub fn poll_lan_rooms(&mut self) -> bool {
        let Some(ref scanner) = self.lan_scanner else {
            return false;
        };
        let next = scanner.snapshot();
        if next != self.discovered_rooms {
            self.discovered_rooms = next;
            true
        } else {
            false
        }
    }
}
