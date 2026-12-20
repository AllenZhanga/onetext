use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Globally unique peer replica identifier.
///
/// `0` is reserved for the virtual document root and canonical initial seed text.
/// Real clients always use a non-zero `ReplicaId`.
pub type ReplicaId = u64;

/// Reserved replica ID for virtual root and canonical initial document seed.
pub const SEED_REPLICA: ReplicaId = 0;

/// Generates a cryptographically random non-zero [`ReplicaId`].
pub fn random_replica_id() -> ReplicaId {
    let mut bytes = [0u8; 8];
    loop {
        if getrandom::fill(&mut bytes).is_err() {
            // Fallback only if OS entropy unexpectedly fails (virtually impossible).
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64);
            let id = nanos ^ 0x9E37_79B9_7F4A_7C15;
            return if id == 0 { 1 } else { id };
        }
        let id = u64::from_le_bytes(bytes);
        if id != SEED_REPLICA {
            return id;
        }
    }
}

/// Unique identifier for a character or operation in the Tree-Fugue event graph.
///
/// `seq` starts at `1` for real characters/ops. `OpId::ROOT` (`(0, 0)`) identifies the virtual root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OpId {
    pub replica: ReplicaId,
    pub seq: u32,
}

impl OpId {
    pub const ROOT: Self = Self {
        replica: SEED_REPLICA,
        seq: 0,
    };

    #[inline]
    pub const fn new(replica: ReplicaId, seq: u32) -> Self {
        Self { replica, seq }
    }

    #[inline]
    pub const fn is_root(self) -> bool {
        self.replica == SEED_REPLICA && self.seq == 0
    }

    #[inline]
    pub const fn advance(self, delta: u32) -> Self {
        Self {
            replica: self.replica,
            seq: self.seq.saturating_add(delta),
        }
    }
}

/// Attachment side relative to a parent character in Tree-Fugue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    Left,
    Right,
}

/// Directional affinity of a [`CrdtAnchor`] relative to its pinned character ID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnchorBias {
    /// Resolves immediately BEFORE the referenced character (or document start when `item` is `None`).
    Left,
    /// Resolves immediately AFTER the referenced character (or document end when `item` is `None`).
    #[default]
    Right,
}

/// Stable cross-replica logical position pinned to an immutable [`OpId`].
///
/// Even when the pinned character is deleted (tombstoned) or remote edits arrive concurrently,
/// `CrdtAnchor` resolves deterministically to the exact UTF-8 byte offset in any replica.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CrdtAnchor {
    pub item: Option<OpId>,
    pub bias: AnchorBias,
}

impl CrdtAnchor {
    pub const START: Self = Self {
        item: None,
        bias: AnchorBias::Left,
    };

    pub const END: Self = Self {
        item: None,
        bias: AnchorBias::Right,
    };

    #[inline]
    pub const fn before(id: OpId) -> Self {
        Self {
            item: Some(id),
            bias: AnchorBias::Left,
        }
    }

    #[inline]
    pub const fn after(id: OpId) -> Self {
        Self {
            item: Some(id),
            bias: AnchorBias::Right,
        }
    }
}

/// Compact summary of the highest logical sequence observed per replica.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionVector(pub BTreeMap<ReplicaId, u32>);

impl VersionVector {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    #[inline]
    pub fn get(&self, replica: ReplicaId) -> u32 {
        self.0.get(&replica).copied().unwrap_or(0)
    }

    /// Records observation of `len` sequence numbers starting at `id`.
    #[inline]
    pub fn observe(&mut self, id: OpId, len: u32) {
        if len == 0 {
            return;
        }
        let end = id.seq.saturating_add(len - 1);
        let entry = self.0.entry(id.replica).or_insert(0);
        if end > *entry {
            *entry = end;
        }
    }

    #[inline]
    pub fn contains(&self, id: OpId) -> bool {
        if id.is_root() {
            return true;
        }
        id.seq <= self.get(id.replica)
    }

    pub fn merge(&mut self, other: &Self) {
        for (&replica, &seq) in &other.0 {
            let entry = self.0.entry(replica).or_insert(0);
            if seq > *entry {
                *entry = seq;
            }
        }
    }

    pub fn dominates(&self, other: &Self) -> bool {
        other
            .0
            .iter()
            .all(|(&replica, &seq)| self.get(replica) >= seq)
    }
}
