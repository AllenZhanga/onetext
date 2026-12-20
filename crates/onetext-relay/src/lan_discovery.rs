//! Zero-config LAN auto-discovery via lightweight UDP multicast + broadcast beacons.
//!
//! Security guarantee: Beacons broadcast ONLY `{ room_id, title, host_name, port, requires_passcode, requires_approval }`.
//! They NEVER expose capability tokens, E2EE keys, or document contents.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const LAN_MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 77);
pub const LAN_DISCOVERY_PORT: u16 = 18766;
const BEACON_MAGIC: &str = "ONETEXT_LAN_V1";
const ROOM_TTL: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanBeacon {
    pub magic: String,
    pub room_id: String,
    pub title: String,
    pub host_name: String,
    pub port: u16,
    pub requires_passcode: bool,
    pub requires_approval: bool,
}

impl LanBeacon {
    pub fn new(
        room_id: String,
        title: String,
        host_name: String,
        port: u16,
        requires_passcode: bool,
        requires_approval: bool,
    ) -> Self {
        Self {
            magic: BEACON_MAGIC.to_string(),
            room_id,
            title,
            host_name,
            port,
            requires_passcode,
            requires_approval,
        }
    }
}

/// Discovered room available on the local network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredLanRoom {
    pub addr: String,
    pub room_id: String,
    pub title: String,
    pub host_name: String,
    pub requires_passcode: bool,
    pub requires_approval: bool,
}

/// Broadcasts a single room's metadata on the LAN every 2.2s while active; stops cleanly on drop.
pub struct LanAdvertiser {
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl LanAdvertiser {
    pub fn start(beacon: LanBeacon) -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        let _ = socket.set_broadcast(true);
        let payload = serde_json::to_vec(&beacon).map_err(std::io::Error::other)?;
        let mcast_target = SocketAddrV4::new(LAN_MULTICAST_ADDR, LAN_DISCOVERY_PORT);
        let bcast_target = SocketAddrV4::new(Ipv4Addr::BROADCAST, LAN_DISCOVERY_PORT);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let join = thread::Builder::new()
            .name("onetext-lan-adv".into())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    let _ = socket.send_to(&payload, mcast_target);
                    let _ = socket.send_to(&payload, bcast_target);
                    // Sleep in short slices so drop stops immediately without stalling UI close.
                    for _ in 0..22 {
                        if stop_bg.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            })?;

        Ok(Self {
            stop,
            join: Some(join),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for LanAdvertiser {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Passively listens for LAN beacons ONLY while the Collaboration Modal is open (0% idle CPU otherwise!).
pub struct LanScanner {
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
    rooms: Arc<Mutex<HashMap<String, (DiscoveredLanRoom, Instant)>>>,
}

impl LanScanner {
    pub fn start(on_update: Option<Arc<dyn Fn() + Send + Sync>>) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(("0.0.0.0", LAN_DISCOVERY_PORT))?;
        let _ = socket.join_multicast_v4(&LAN_MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED);
        let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let rooms = Arc::new(Mutex::new(HashMap::new()));
        let rooms_bg = rooms.clone();

        let join = thread::Builder::new()
            .name("onetext-lan-scan".into())
            .spawn(move || {
                let mut buf = [0u8; 2048];
                while !stop_bg.load(Ordering::Relaxed) {
                    match socket.recv_from(&mut buf) {
                        Ok((len, src)) => {
                            if let Ok(beacon) = serde_json::from_slice::<LanBeacon>(&buf[..len])
                                && beacon.magic == BEACON_MAGIC
                            {
                                let ip = src.ip().to_string();
                                let entry = DiscoveredLanRoom {
                                    addr: format!("{ip}:{}", beacon.port),
                                    room_id: beacon.room_id.clone(),
                                    title: beacon.title,
                                    host_name: beacon.host_name,
                                    requires_passcode: beacon.requires_passcode,
                                    requires_approval: beacon.requires_approval,
                                };
                                let changed = if let Ok(mut map) = rooms_bg.lock() {
                                    let prev = map.insert(beacon.room_id, (entry.clone(), Instant::now()));
                                    prev.is_none_or(|(old, _)| old != entry)
                                } else {
                                    false
                                };
                                if changed
                                    && let Some(ref cb) = on_update
                                {
                                    cb();
                                }
                            }
                        }
                        Err(_) => {
                            // Prune expired beacons cleanly on read timeout.
                            if let Ok(mut map) = rooms_bg.lock() {
                                let now = Instant::now();
                                let before = map.len();
                                map.retain(|_, (_, seen)| now.duration_since(*seen) <= ROOM_TTL);
                                if map.len() != before
                                    && let Some(ref cb) = on_update
                                {
                                    cb();
                                }
                            }
                        }
                    }
                }
            })?;

        Ok(Self {
            stop,
            join: Some(join),
            rooms,
        })
    }

    pub fn snapshot(&self) -> Vec<DiscoveredLanRoom> {
        let Ok(mut map) = self.rooms.lock() else {
            return Vec::new();
        };
        let now = Instant::now();
        map.retain(|_, (_, seen)| now.duration_since(*seen) <= ROOM_TTL);
        let mut out: Vec<DiscoveredLanRoom> = map.values().map(|(r, _)| r.clone()).collect();
        out.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.host_name.cmp(&b.host_name)));
        out
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for LanScanner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Detects the machine's primary LAN IPv4 address via UDP routing lookup (sends 0 packets!).
pub fn detect_local_lan_ip() -> String {
    for probe in ["192.0.2.1:80", "8.8.8.8:80", "10.255.255.255:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect(probe).is_ok()
            && let Ok(local) = sock.local_addr()
            && !local.ip().is_loopback()
            && !local.ip().is_unspecified()
        {
            return local.ip().to_string();
        }
    }
    "127.0.0.1".to_string()
}
