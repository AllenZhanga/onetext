//! Lightweight append-only local Write-Ahead Log (WAL) for offline collaboration edits.
//!
//! Persists `last_server_seq` and unacknowledged local `CrdtOp`s under `<data_dir>/collab_wal/<room_id>.wal`
//! so offline edits survive even app restarts and replay seamlessly on reconnect.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use onetext_crdt::CrdtOp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
enum WalRecord {
    ServerSeq(u64),
    PendingOp(CrdtOp),
    AckAll(u64),
}

/// On-disk WAL state loaded when resuming a collaborative room session.
#[derive(Clone, Debug, Default)]
pub struct WalSnapshot {
    pub last_server_seq: u64,
    pub pending_ops: Vec<CrdtOp>,
}

pub struct CollabWal {
    path: PathBuf,
}

impl CollabWal {
    pub fn open(base_dir: &Path, room_id: &str) -> io::Result<Self> {
        let dir = base_dir.join("collab_wal");
        fs::create_dir_all(&dir)?;
        let safe_id: String = room_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let file = format!("{}.wal", if safe_id.is_empty() { "default" } else { &safe_id });
        Ok(Self {
            path: dir.join(file),
        })
    }

    pub fn load(&self) -> WalSnapshot {
        let Ok(file) = fs::File::open(&self.path) else {
            return WalSnapshot::default();
        };
        let reader = BufReader::new(file);
        let mut snap = WalSnapshot::default();
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(rec) = serde_json::from_str::<WalRecord>(&line) {
                match rec {
                    WalRecord::ServerSeq(seq) => snap.last_server_seq = snap.last_server_seq.max(seq),
                    WalRecord::PendingOp(op) => snap.pending_ops.push(op),
                    WalRecord::AckAll(seq) => {
                        snap.last_server_seq = snap.last_server_seq.max(seq);
                        snap.pending_ops.clear();
                    }
                }
            }
        }
        snap
    }

    pub fn append_pending(&self, ops: &[CrdtOp]) -> io::Result<()> {
        if ops.is_empty() {
            return Ok(());
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        for op in ops {
            let line = serde_json::to_string(&WalRecord::PendingOp(op.clone()))
                .map_err(io::Error::other)?;
            writeln!(file, "{line}")?;
        }
        file.flush()
    }

    pub fn record_server_seq(&self, seq: u64) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let line = serde_json::to_string(&WalRecord::ServerSeq(seq)).map_err(io::Error::other)?;
        writeln!(file, "{line}")?;
        file.flush()
    }

    /// Compacts the WAL once all local ops have been acknowledged by the relay server.
    pub fn compact_acked(&self, server_seq: u64) -> io::Result<()> {
        let mut file = fs::File::create(&self.path)?;
        let line = serde_json::to_string(&WalRecord::AckAll(server_seq)).map_err(io::Error::other)?;
        writeln!(file, "{line}")?;
        file.flush()
    }

    pub fn remove_file(&self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onetext_crdt::{OpId, Side};

    #[test]
    fn wal_persists_and_compacts_offline_ops() {
        let dir = std::env::temp_dir().join(format!("onetext_wal_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let wal = CollabWal::open(&dir, "room-42").unwrap();

        let op1 = CrdtOp::Insert {
            id: OpId::new(7, 1),
            parent: OpId::ROOT,
            side: Side::Right,
            text: "offline edit".into(),
        };
        wal.record_server_seq(5).unwrap();
        wal.append_pending(std::slice::from_ref(&op1)).unwrap();

        let loaded = wal.load();
        assert_eq!(loaded.last_server_seq, 5);
        assert_eq!(loaded.pending_ops, vec![op1]);

        wal.compact_acked(6).unwrap();
        let after = wal.load();
        assert_eq!(after.last_server_seq, 6);
        assert!(after.pending_ops.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
