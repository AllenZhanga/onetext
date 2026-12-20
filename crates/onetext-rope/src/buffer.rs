use std::cmp::Ordering;
use std::io;
use std::ops::{Deref, Range};
use std::path::Path;

use crate::anchor::{Anchor, Bias, EditPatch, PersistentEditLog};
use crate::summary::{Point, Utf16Point};
use crate::tree::Rope;

/// Lock-free, immutable `O(1)` snapshot of a [`Buffer`] (`Send + Sync`).
///
/// Cloning a `BufferSnapshot` only increments `Arc` reference counts on the persistent
/// `Rope` root and `PersistentEditLog` (~10ns), allowing UI rendering, syntax parsing,
/// search, and disk IO to run concurrently with zero lock contention.
#[derive(Clone, Debug)]
pub struct BufferSnapshot {
    replica_id: u64,
    version: u64,
    rope: Rope,
    edits: PersistentEditLog,
}

impl BufferSnapshot {
    #[inline]
    pub fn replica_id(&self) -> u64 {
        self.replica_id
    }

    /// Logical edit version (`0` for initial unmodified buffer, incremented by `1` per edit).
    #[inline]
    pub fn version(&self) -> u64 {
        self.version
    }

    #[inline]
    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Creates a logical [`Anchor`] at UTF-8 byte `offset` (clamped to char boundary) with `bias`.
    #[inline]
    pub fn anchor_at(&self, offset: usize, bias: Bias) -> Anchor {
        let clamped = self.rope.floor_char_boundary(offset.min(self.rope.len()));
        Anchor::new(self.replica_id, self.version, clamped, bias)
    }

    /// Convenience helper for `anchor_at(offset, Bias::Left)`.
    #[inline]
    pub fn anchor_before(&self, offset: usize) -> Anchor {
        self.anchor_at(offset, Bias::Left)
    }

    /// Convenience helper for `anchor_at(offset, Bias::Right)`.
    #[inline]
    pub fn anchor_after(&self, offset: usize) -> Anchor {
        self.anchor_at(offset, Bias::Right)
    }

    /// Resolves a historical or current [`Anchor`] to a valid UTF-8 byte offset in this snapshot.
    pub fn resolve_anchor(&self, anchor: &Anchor) -> usize {
        if anchor.is_min() {
            return 0;
        }
        if anchor.is_max() {
            return self.rope.len();
        }
        if anchor.timestamp >= self.version {
            return self
                .rope
                .floor_char_boundary(anchor.offset.min(self.rope.len()));
        }

        let start_idx = anchor.timestamp as usize;
        let end_idx = (self.version as usize).min(self.edits.len());
        let mut offset = anchor.offset;
        for idx in start_idx..end_idx {
            if let Some(patch) = self.edits.get(idx) {
                offset = patch.transform_offset(offset, anchor.bias);
            }
        }
        self.rope.floor_char_boundary(offset.min(self.rope.len()))
    }

    /// Resolves `anchor` directly to `Point(row, column)` in this snapshot.
    #[inline]
    pub fn anchor_to_point(&self, anchor: &Anchor) -> Point {
        let offset = self.resolve_anchor(anchor);
        self.rope.offset_to_point(offset)
    }

    /// Resolves `anchor` directly to LSP `Utf16Point(row, utf16_col)` in this snapshot.
    #[inline]
    pub fn anchor_to_utf16(&self, anchor: &Anchor) -> Utf16Point {
        let offset = self.resolve_anchor(anchor);
        self.rope.offset_to_utf16(offset)
    }

    /// Orders two anchors in this snapshot, breaking ties at identical offsets by `Bias::Left < Bias::Right`.
    #[inline]
    pub fn cmp_anchors(&self, a: &Anchor, b: &Anchor) -> Ordering {
        let oa = self.resolve_anchor(a);
        let ob = self.resolve_anchor(b);
        oa.cmp(&ob).then_with(|| match (a.bias, b.bias) {
            (Bias::Left, Bias::Right) => Ordering::Less,
            (Bias::Right, Bias::Left) => Ordering::Greater,
            _ => Ordering::Equal,
        })
    }

    /// Iterates over all [`EditPatch`]es applied strictly after `since_version` up to `self.version`.
    pub fn edits_since(&self, since_version: u64) -> impl Iterator<Item = EditPatch> + '_ {
        let start = (since_version as usize).min(self.edits.len());
        let end = (self.version as usize).min(self.edits.len());
        (start..end).filter_map(|idx| self.edits.get(idx))
    }
}

impl Deref for BufferSnapshot {
    type Target = Rope;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.rope
    }
}

/// Mutable document handle pairing a persistent [`Rope`] with a logical [`Anchor`] history.
#[derive(Clone, Debug)]
pub struct Buffer {
    state: BufferSnapshot,
}

impl Buffer {
    /// Creates an empty `Buffer` for `replica_id`.
    pub fn new(replica_id: u64) -> Self {
        Self::from_rope(replica_id, Rope::new())
    }

    /// Creates a `Buffer` initialized with `text`.
    pub fn from_str(replica_id: u64, text: &str) -> Self {
        Self::from_rope(replica_id, Rope::from_str(text))
    }

    /// Wraps an existing [`Rope`] into a versioned `Buffer`.
    pub fn from_rope(replica_id: u64, rope: Rope) -> Self {
        Self {
            state: BufferSnapshot {
                replica_id,
                version: 0,
                rope,
                edits: PersistentEditLog::new(),
            },
        }
    }

    /// Loads a file from disk (using parallel `mmap` leaves for `>= 1 MiB` files).
    pub fn from_file(replica_id: u64, path: impl AsRef<Path>) -> io::Result<Self> {
        let rope = Rope::from_file(path)?;
        Ok(Self::from_rope(replica_id, rope))
    }

    /// Takes an `O(1)` lock-free immutable snapshot (~10ns).
    #[inline]
    pub fn snapshot(&self) -> BufferSnapshot {
        self.state.clone()
    }

    /// Applies a replacement of UTF-8 byte `range` with `new_text`, advancing `version`.
    pub fn edit(&mut self, range: Range<usize>, new_text: &str) -> EditPatch {
        let len = self.state.rope.len();
        let old_start = self.state.rope.floor_char_boundary(range.start.min(len));
        let old_end = self
            .state
            .rope
            .floor_char_boundary(range.end.min(len).max(old_start));

        let patch = EditPatch {
            base_timestamp: self.state.version,
            replica_id: self.state.replica_id,
            old_start,
            old_end,
            new_len: new_text.len(),
        };

        if old_start == old_end && new_text.is_empty() {
            return patch;
        }

        self.state.rope.replace(old_start..old_end, new_text);
        self.state.edits.push(patch);
        self.state.version += 1;
        patch
    }

    /// Inserts `text` at byte `offset`.
    #[inline]
    pub fn insert(&mut self, offset: usize, text: &str) -> EditPatch {
        self.edit(offset..offset, text)
    }

    /// Deletes byte `range`.
    #[inline]
    pub fn delete(&mut self, range: Range<usize>) -> EditPatch {
        self.edit(range, "")
    }

    /// Resolves `anchor_range` (`start..end`) and replaces it with `new_text`, returning a fresh right-biased cursor anchor.
    pub fn edit_anchor_range(
        &mut self,
        start: &Anchor,
        end: &Anchor,
        new_text: &str,
    ) -> (EditPatch, Anchor) {
        let a = self.state.resolve_anchor(start);
        let b = self.state.resolve_anchor(end);
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let patch = self.edit(lo..hi, new_text);
        let cursor = self.state.anchor_after(lo + new_text.len());
        (patch, cursor)
    }
}

impl Deref for Buffer {
    type Target = BufferSnapshot;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}
