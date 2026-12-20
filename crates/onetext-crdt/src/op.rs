use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::id::{OpId, Side};

/// Atomic replicable CRDT operation.
///
/// Character IDs are counted in Unicode scalar values (`char`s), matching `str::chars().count()`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CrdtOp {
    /// Inserts a contiguous run of UTF-8 text owning IDs `(id.replica, id.seq .. id.seq + char_len)`.
    Insert {
        id: OpId,
        parent: OpId,
        side: Side,
        text: String,
    },
    /// Tombstones characters `(target.replica, target.seq .. target.seq + len)`.
    /// Consumes `1` sequence number at `id`.
    Delete {
        id: OpId,
        target: OpId,
        len: u32,
    },
}

impl CrdtOp {
    #[inline]
    pub fn id(&self) -> OpId {
        match self {
            Self::Insert { id, .. } | Self::Delete { id, .. } => *id,
        }
    }

    /// Number of sequence slots consumed by this operation.
    #[inline]
    pub fn seq_len(&self) -> u32 {
        match self {
            Self::Insert { text, .. } => text.chars().count() as u32,
            Self::Delete { .. } => 1,
        }
    }
}

/// Exact UTF-8 byte replacement patch produced by CRDT integration or undo/redo.
///
/// When multiple patches are returned in a `Vec<TextPatch>`, they are ordered so they can be
/// applied **sequentially** (index `0`, then `1`, ...) onto `onetext_rope::Buffer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPatch {
    pub byte_range: Range<usize>,
    pub replacement: String,
}

/// Atom recorded for per-replica collaborative undo/redo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalUndoAtom {
    Inserted { id: OpId, len: u32 },
    Deleted { target: OpId, text: String },
}
