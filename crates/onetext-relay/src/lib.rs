//! Self-hostable WebSocket relay server, pure-Rust RFC 8439 ChaCha20-Poly1305 E2EE crypto,
//! append-only offline WAL, LAN auto-discovery, and async client transport for OneText M3.

mod client;
mod crypto;
mod lan_discovery;
mod protocol;
mod server;
mod transport;
mod wal;
mod ws;

pub use client::{
    CollabClientConfig, CollabClientEvent, CollabClientHandle, CollabConnectionStatus,
    CollabStartMode, WakeupCallback,
};
pub use crypto::{RoomKey, SealedBlob, random_passcode_6, random_token};
pub use lan_discovery::{
    DiscoveredLanRoom, LAN_DISCOVERY_PORT, LAN_MULTICAST_ADDR, LanAdvertiser, LanBeacon,
    LanScanner, detect_local_lan_ip,
};
pub use protocol::{
    ClientMsg, KnockRequestInfo, PeerRole, PeerSummary, PresencePayload, RoomLink, SequencedOp,
    ServerMsg, WireOpEnvelope, normalize_relay_addr,
};
pub use server::{DEFAULT_RELAY_PORT, EmbeddedRelayHandle, RelayServerConfig};
pub use transport::{
    CollabTransport, PlainWsTransport, TransportReader, TransportWriter, default_transport,
};
pub use wal::{CollabWal, WalSnapshot};
pub use ws::{WsFrame, WsReader, WsWriter, accept_ws, connect_ws};
