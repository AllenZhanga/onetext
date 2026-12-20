//! Wire protocol types, capability-token roles, and `onetext://` room link parser/formatter.

use onetext_crdt::{CrdtAnchor, CrdtOp, ReplicaId};
use serde::{Deserialize, Serialize};

use crate::crypto::SealedBlob;

/// Server-enforced collaboration capability role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PeerRole {
    Owner,
    Editor,
    Viewer,
}

impl PeerRole {
    #[inline]
    pub const fn can_write(self) -> bool {
        matches!(self, Self::Owner | Self::Editor)
    }

    #[inline]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Owner => "房主",
            Self::Editor => "可编辑",
            Self::Viewer => "只读",
        }
    }
}

/// Wire envelope for a single CRDT operation: either E2EE-encrypted (`Sealed`) or plaintext (`Plain`).
///
/// The `#k=` room key is kept strictly in client memory / URL fragment and is NEVER transmitted to the relay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireOpEnvelope {
    Sealed(SealedBlob),
    Plain(CrdtOp),
}

/// Operation tagged with a monotonic server-assigned sequence number for exact delta sync on reconnect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequencedOp {
    pub server_seq: u64,
    pub sender_peer_id: u64,
    pub envelope: WireOpEnvelope,
}

/// Public summary of a connected peer inside a room.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSummary {
    pub peer_id: u64,
    pub replica_id: ReplicaId,
    pub display_name: String,
    pub role: PeerRole,
    pub color_hex: u32,
}

/// Ephemeral cursor/selection/viewport state (encrypted inside E2EE envelope when enabled).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresencePayload {
    pub replica_id: ReplicaId,
    pub display_name: String,
    pub color_hex: u32,
    pub cursor: CrdtAnchor,
    pub selection: Option<CrdtAnchor>,
    pub scroll_row: u32,
    pub active_ts_ms: u64,
}

/// Pending "Knock-to-Join" approval request delivered exclusively to the room `Owner`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnockRequestInfo {
    pub peer_id: u64,
    pub display_name: String,
    pub requested_role: PeerRole,
}

/// Client -> Relay protocol message.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClientMsg {
    CreateRoom {
        title: String,
        display_name: String,
        replica_id: ReplicaId,
        color_hex: u32,
        require_approval: bool,
        passcode: Option<String>,
        e2ee_enabled: bool,
    },
    Hello {
        room_id: String,
        token: String,
        passcode: Option<String>,
        display_name: String,
        replica_id: ReplicaId,
        color_hex: u32,
        last_server_seq: u64,
    },
    PushOps {
        envelopes: Vec<WireOpEnvelope>,
    },
    PresenceUpdate {
        payload: Vec<u8>,
        encrypted: bool,
    },
    DecideKnock {
        peer_id: u64,
        granted_role: Option<PeerRole>,
        e2ee_key_b64: Option<String>,
    },
    KickPeer {
        peer_id: u64,
    },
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
}

/// Relay -> Client protocol message.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerMsg {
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
        missed_ops: Vec<SequencedOp>,
        latest_server_seq: u64,
        e2ee_enabled: bool,
        /// Supplied only when a LAN knock-to-join peer is explicitly approved by the Owner.
        e2ee_key_b64: Option<String>,
    },
    WaitingApproval {
        room_id: String,
        title: String,
    },
    KnockRequest {
        req: KnockRequestInfo,
    },
    OpsBroadcast {
        ops: Vec<SequencedOp>,
    },
    PresenceBroadcast {
        peer_id: u64,
        payload: Vec<u8>,
        encrypted: bool,
    },
    PeerJoined {
        peer: PeerSummary,
    },
    PeerLeft {
        peer_id: u64,
    },
    RoleChanged {
        peer_id: u64,
        role: PeerRole,
    },
    TokensRotated {
        edit_token: String,
        view_token: String,
    },
    Kicked {
        reason: String,
    },
    RoomClosed,
    Error {
        message: String,
    },
}

/// Parsed shareable room link:
/// `onetext://<host>:<port>/r/<room_id>?t=<token>[&p=1][#k=<b64key>]`
/// (also parses `ws://` and `wss://` links cleanly).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomLink {
    pub host_port: String,
    pub room_id: String,
    pub token: String,
    pub requires_passcode: bool,
    pub e2ee_key_b64: Option<String>,
}

impl RoomLink {
    pub fn format(&self) -> String {
        let mut url = format!(
            "onetext://{}/r/{}?t={}",
            self.host_port, self.room_id, self.token
        );
        if self.requires_passcode {
            url.push_str("&p=1");
        }
        if let Some(ref key) = self.e2ee_key_b64 {
            url.push_str("#k=");
            url.push_str(key);
        }
        url
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let rest = trimmed
            .strip_prefix("onetext://")
            .or_else(|| trimmed.strip_prefix("ws://"))
            .or_else(|| trimmed.strip_prefix("wss://"))?;

        // Split off `#fragment` FIRST (never sent to the relay server!).
        let (before_frag, frag) = match rest.split_once('#') {
            Some((b, f)) => (b, Some(f)),
            None => (rest, None),
        };

        let (before_query, query) = match before_frag.split_once('?') {
            Some((b, q)) => (b, Some(q)),
            None => (before_frag, None),
        };

        let (host_port, path) = before_query.split_once('/')?;
        if host_port.is_empty() {
            return None;
        }
        let room_id = path
            .strip_prefix("r/")
            .or_else(|| path.strip_prefix("room/"))
            .unwrap_or(path)
            .trim_matches('/');
        if room_id.is_empty() {
            return None;
        }

        let mut token = String::new();
        let mut requires_passcode = false;
        if let Some(q) = query {
            for pair in q.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    match k {
                        "t" | "token" => token = v.to_string(),
                        "p" | "pass" => requires_passcode = v == "1" || v == "true",
                        _ => {}
                    }
                }
            }
        }

        let e2ee_key_b64 = frag.and_then(|f| {
            f.split('&').find_map(|pair| {
                pair.strip_prefix("k=")
                    .or_else(|| pair.strip_prefix("key="))
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            })
        });

        Some(Self {
            host_port: host_port.to_string(),
            room_id: room_id.to_string(),
            token,
            requires_passcode,
            e2ee_key_b64,
        })
    }
}

/// Normalizes a relay server URL (e.g. `ws://1.2.3.4:18765`, `1.2.3.4:18765`, `onetext://1.2.3.4:18765`)
/// into a bare `host:port` string suitable for `TcpStream::connect`.
pub fn normalize_relay_addr(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }
    for prefix in ["onetext://", "ws://", "wss://", "http://", "https://"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest;
            break;
        }
    }
    let host_part = s.split('/').next().unwrap_or(s).trim();
    if host_part.is_empty() {
        return None;
    }
    if host_part.contains(':') {
        Some(host_part.to_string())
    } else {
        Some(format!("{host_part}:18765"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_link_roundtrip_preserves_key_fragment() {
        let link = RoomLink {
            host_port: "192.168.1.10:18765".into(),
            room_id: "abc123".into(),
            token: "tok_edit".into(),
            requires_passcode: true,
            e2ee_key_b64: Some("SECRETKEYB64".into()),
        };
        let s = link.format();
        assert_eq!(
            s,
            "onetext://192.168.1.10:18765/r/abc123?t=tok_edit&p=1#k=SECRETKEYB64"
        );
        assert_eq!(RoomLink::parse(&s), Some(link));
    }
}
