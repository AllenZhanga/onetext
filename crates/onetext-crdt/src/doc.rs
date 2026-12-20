use std::ops::Range;

use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::{SmallVec, smallvec};

use crate::id::{AnchorBias, CrdtAnchor, OpId, ReplicaId, SEED_REPLICA, Side, VersionVector};
use crate::op::{CrdtOp, LocalUndoAtom, TextPatch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockIdx(usize);

const ROOT_IDX: BlockIdx = BlockIdx(0);

#[derive(Clone, Debug)]
struct Block {
    id: OpId,
    char_len: u32,
    text: String,
    deleted: bool,
    parent: BlockIdx,
    side: Side,
    /// Left-children attached to the FIRST char (`self.id`), kept sorted ascending by `OpId`.
    left_children: SmallVec<[BlockIdx; 2]>,
    /// Right-children attached to the LAST char (`self.last_id()`), kept sorted ascending by `OpId`.
    right_children: SmallVec<[BlockIdx; 2]>,
    subtree_visible_bytes: usize,
}

impl Block {
    #[inline]
    fn own_visible_bytes(&self) -> usize {
        if self.deleted { 0 } else { self.text.len() }
    }

    #[inline]
    fn last_id(&self) -> OpId {
        if self.char_len == 0 {
            self.id
        } else {
            OpId::new(self.id.replica, self.id.seq + self.char_len - 1)
        }
    }
}

/// Run-compressed Tree-Fugue CRDT document with 100% iterative traversals.
#[derive(Clone, Debug)]
pub struct CrdtDoc {
    local_replica: ReplicaId,
    next_seq: u32,
    blocks: Vec<Block>,
    /// Per-replica sorted run index: `(start_seq, char_len, BlockIdx)`.
    replica_runs: FxHashMap<ReplicaId, Vec<(u32, u32, BlockIdx)>>,
    /// Already-integrated delete op IDs for exact idempotency under duplicate delivery.
    applied_deletes: FxHashSet<OpId>,
    /// Highest contiguous/seen sequence per replica (used for delta sync).
    version_vector: VersionVector,
    /// All integrated ops in causal integration order for delta sync (`ops_since`).
    op_log: Vec<CrdtOp>,
    /// Out-of-order ops waiting for their causal parent or target characters to arrive.
    pending: Vec<CrdtOp>,
}

impl CrdtDoc {
    /// Creates an empty CRDT document for `local_replica`.
    ///
    /// Note: `local_replica` must be non-zero (`SEED_REPLICA == 0` is reserved for canonical initial text).
    pub fn new(local_replica: ReplicaId) -> Self {
        let root = Block {
            id: OpId::ROOT,
            char_len: 0,
            text: String::new(),
            deleted: true,
            parent: ROOT_IDX,
            side: Side::Right,
            left_children: SmallVec::new(),
            right_children: SmallVec::new(),
            subtree_visible_bytes: 0,
        };
        Self {
            local_replica,
            next_seq: 1,
            blocks: vec![root],
            replica_runs: FxHashMap::default(),
            applied_deletes: FxHashSet::default(),
            version_vector: VersionVector::new(),
            op_log: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// Creates a CRDT document seeded with deterministic canonical initial text (`SEED_REPLICA = 0`).
    /// Returns the seed op (if `text` is non-empty) so a room host can broadcast it to joining peers.
    pub fn from_initial_text(local_replica: ReplicaId, text: &str) -> (Self, Option<CrdtOp>) {
        let mut doc = Self::new(local_replica);
        if text.is_empty() {
            return (doc, None);
        }
        let seed_op = CrdtOp::Insert {
            id: OpId::new(SEED_REPLICA, 1),
            parent: OpId::ROOT,
            side: Side::Right,
            text: text.to_string(),
        };
        let _ = doc.apply_remote(seed_op.clone());
        (doc, Some(seed_op))
    }

    #[inline]
    pub fn local_replica(&self) -> ReplicaId {
        self.local_replica
    }

    #[inline]
    pub fn version_vector(&self) -> &VersionVector {
        &self.version_vector
    }

    #[inline]
    pub fn len_bytes(&self) -> usize {
        self.blocks[ROOT_IDX.0].subtree_visible_bytes
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len_bytes() == 0
    }

    #[inline]
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    #[inline]
    pub fn op_log(&self) -> &[CrdtOp] {
        &self.op_log
    }

    /// Returns all ops in `op_log` that `remote_vv` has not yet observed.
    pub fn ops_since(&self, remote_vv: &VersionVector) -> Vec<CrdtOp> {
        self.op_log
            .iter()
            .filter(|op| {
                let id = op.id();
                let end_seq = id.seq.saturating_add(op.seq_len().saturating_sub(1));
                end_seq > remote_vv.get(id.replica)
            })
            .cloned()
            .collect()
    }

    /// Reconstructs the full visible UTF-8 document text iteratively.
    pub fn to_string_content(&self) -> String {
        let mut out = String::with_capacity(self.len_bytes());
        let mut stack: Vec<(BlockIdx, bool)> = Vec::with_capacity(64);
        stack.push((ROOT_IDX, false));

        while let Some((idx, emit_self_and_right)) = stack.pop() {
            let blk = &self.blocks[idx.0];
            if !emit_self_and_right {
                stack.push((idx, true));
                for &lc in blk.left_children.iter().rev() {
                    stack.push((lc, false));
                }
            } else {
                if !blk.deleted && !blk.text.is_empty() {
                    out.push_str(&blk.text);
                }
                for &rc in blk.right_children.iter().rev() {
                    stack.push((rc, false));
                }
            }
        }
        out
    }

    /// Performs a local insertion at UTF-8 `byte_offset`, returning `(ops_to_broadcast, undo_atoms)`.
    pub fn local_insert(&mut self, byte_offset: usize, text: &str) -> (Vec<CrdtOp>, Vec<LocalUndoAtom>) {
        if text.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let clamped = byte_offset.min(self.len_bytes());
        let (parent, side) = self.find_insert_origin(clamped);

        let char_len = text.chars().count() as u32;
        let id = OpId::new(self.local_replica, self.next_seq);
        self.next_seq = self.next_seq.saturating_add(char_len);

        let op = CrdtOp::Insert {
            id,
            parent,
            side,
            text: text.to_string(),
        };
        let _ = self.integrate_insert(id, parent, side, text.to_string());
        self.version_vector.observe(id, char_len);
        self.op_log.push(op.clone());

        (vec![op], vec![LocalUndoAtom::Inserted { id, len: char_len }])
    }

    /// Performs a local deletion of UTF-8 `byte_range`, returning `(ops_to_broadcast, undo_atoms)`.
    pub fn local_delete(
        &mut self,
        byte_range: Range<usize>,
    ) -> (Vec<CrdtOp>, Vec<LocalUndoAtom>) {
        let total = self.len_bytes();
        let start = byte_range.start.min(total);
        let end = byte_range.end.min(total).max(start);
        if start == end {
            return (Vec::new(), Vec::new());
        }

        let mut ops = Vec::new();
        let mut undo_atoms = Vec::new();
        let mut remaining = end - start;

        while remaining > 0 && start < self.len_bytes() {
            let (mut blk, local_start_raw) = self.find_visible_block_at_byte(start);
            let local_start = floor_char_boundary(&self.blocks[blk.0].text, local_start_raw);
            let own_len = self.blocks[blk.0].text.len();
            let raw_end = (local_start + remaining).min(own_len);
            let mut local_end = floor_char_boundary(&self.blocks[blk.0].text, raw_end);
            if local_end <= local_start {
                local_end = ceil_char_boundary(&self.blocks[blk.0].text, raw_end.max(local_start + 1).min(own_len));
            }
            if local_end <= local_start {
                break;
            }

            // Isolate the exact sub-slice `[local_start..local_end]` into its own block.
            if local_end < own_len {
                let end_char = self.blocks[blk.0].text[..local_end].chars().count() as u32;
                let _ = self.split_block(blk, end_char);
            }
            if local_start > 0 {
                let start_char = self.blocks[blk.0].text[..local_start].chars().count() as u32;
                blk = self.split_block(blk, start_char);
            }

            let target_id = self.blocks[blk.0].id;
            let target_len = self.blocks[blk.0].char_len;
            let deleted_text = self.blocks[blk.0].text.clone();
            let del_bytes = deleted_text.len();

            self.blocks[blk.0].deleted = true;
            self.update_ancestors(blk, -(del_bytes as isize));

            let op_id = OpId::new(self.local_replica, self.next_seq);
            self.next_seq = self.next_seq.saturating_add(1);
            let op = CrdtOp::Delete {
                id: op_id,
                target: target_id,
                len: target_len,
            };
            self.applied_deletes.insert(op_id);
            self.version_vector.observe(op_id, 1);
            self.op_log.push(op.clone());

            ops.push(op);
            undo_atoms.push(LocalUndoAtom::Deleted {
                target: target_id,
                text: deleted_text,
            });
            remaining = remaining.saturating_sub(del_bytes);
        }

        (ops, undo_atoms)
    }

    /// Deletes only still-visible characters within `(target.replica, target.seq .. target.seq + len)`.
    /// Used by per-replica collaborative undo so concurrent peer edits are never disturbed.
    pub(crate) fn local_delete_by_op_ids(
        &mut self,
        target: OpId,
        len: u32,
    ) -> (Vec<CrdtOp>, Vec<TextPatch>, Vec<LocalUndoAtom>, Option<usize>) {
        if len == 0 {
            return (Vec::new(), Vec::new(), Vec::new(), None);
        }
        let target_end = target.seq.saturating_add(len);
        let mut ops = Vec::new();
        let mut patches = Vec::new();
        let mut undo_atoms = Vec::new();
        let mut suggested_cursor = None;

        let mut cursor_seq = target.seq;
        while cursor_seq < target_end {
            let Some((mut blk, char_off)) = self.find_run(OpId::new(target.replica, cursor_seq)) else {
                // Skip missing gaps safely (shouldn't happen for local ops).
                cursor_seq += 1;
                continue;
            };
            if char_off > 0 {
                blk = self.split_block(blk, char_off);
            }
            let avail = self.blocks[blk.0].char_len;
            let take = avail.min(target_end - cursor_seq);
            if take < avail {
                let _ = self.split_block(blk, take);
            }

            if !self.blocks[blk.0].deleted {
                let byte_off = self.byte_offset_of_block(blk);
                let deleted_text = self.blocks[blk.0].text.clone();
                let del_bytes = deleted_text.len();

                self.blocks[blk.0].deleted = true;
                self.update_ancestors(blk, -(del_bytes as isize));

                let op_id = OpId::new(self.local_replica, self.next_seq);
                self.next_seq = self.next_seq.saturating_add(1);
                let op = CrdtOp::Delete {
                    id: op_id,
                    target: self.blocks[blk.0].id,
                    len: take,
                };
                self.applied_deletes.insert(op_id);
                self.version_vector.observe(op_id, 1);
                self.op_log.push(op.clone());

                ops.push(op);
                patches.push(TextPatch {
                    byte_range: byte_off..(byte_off + del_bytes),
                    replacement: String::new(),
                });
                undo_atoms.push(LocalUndoAtom::Deleted {
                    target: self.blocks[blk.0].id,
                    text: deleted_text,
                });
                if suggested_cursor.is_none() {
                    suggested_cursor = Some(byte_off);
                }
            }

            cursor_seq += take;
        }

        (ops, patches, undo_atoms, suggested_cursor)
    }

    /// Integrates a remote (or replayed) [`CrdtOp`], returning sequential [`TextPatch`]es to apply
    /// onto `onetext_rope::Buffer`. Out-of-order ops are buffered until causally ready.
    pub fn apply_remote(&mut self, op: CrdtOp) -> Vec<TextPatch> {
        let mut patches = Vec::new();
        if self.is_already_applied(&op) {
            return patches;
        }
        if !self.is_op_ready(&op) {
            // Avoid storing duplicate pending ops.
            if !self.pending.iter().any(|p| p.id() == op.id()) {
                self.pending.push(op);
            }
            return patches;
        }

        self.integrate_ready_op(op, &mut patches);
        self.drain_pending(&mut patches);
        patches
    }

    /// Integrates a batch of remote ops, returning sequential [`TextPatch`]es.
    pub fn apply_remote_batch(&mut self, ops: impl IntoIterator<Item = CrdtOp>) -> Vec<TextPatch> {
        let mut patches = Vec::new();
        for op in ops {
            if self.is_already_applied(&op) {
                continue;
            }
            if self.is_op_ready(&op) {
                self.integrate_ready_op(op, &mut patches);
                self.drain_pending(&mut patches);
            } else if !self.pending.iter().any(|p| p.id() == op.id()) {
                self.pending.push(op);
            }
        }
        self.drain_pending(&mut patches);
        patches
    }

    /// Creates a stable cross-replica [`CrdtAnchor`] at UTF-8 `byte_offset`.
    pub fn anchor_at(&self, byte_offset: usize, bias: AnchorBias) -> CrdtAnchor {
        let total = self.len_bytes();
        if total == 0 || (byte_offset == 0 && bias == AnchorBias::Left) {
            return CrdtAnchor::START;
        }
        if byte_offset >= total && bias == AnchorBias::Right {
            return CrdtAnchor::END;
        }

        match bias {
            AnchorBias::Left => {
                // Cling to the character immediately to the left -> right edge of that char.
                let probe = byte_offset.min(total).saturating_sub(1);
                let (blk, local_byte) = self.find_visible_block_at_byte(probe);
                let char_idx = floor_char_count(&self.blocks[blk.0].text, local_byte);
                let op_id = OpId::new(
                    self.blocks[blk.0].id.replica,
                    self.blocks[blk.0].id.seq + char_idx,
                );
                CrdtAnchor::after(op_id)
            }
            AnchorBias::Right => {
                if byte_offset >= total {
                    return CrdtAnchor::END;
                }
                let (blk, local_byte) = self.find_visible_block_at_byte(byte_offset);
                let char_idx = floor_char_count(&self.blocks[blk.0].text, local_byte);
                let op_id = OpId::new(
                    self.blocks[blk.0].id.replica,
                    self.blocks[blk.0].id.seq + char_idx,
                );
                CrdtAnchor::before(op_id)
            }
        }
    }

    /// Resolves a [`CrdtAnchor`] to an exact UTF-8 byte offset in the current document state.
    pub fn resolve_anchor(&self, anchor: CrdtAnchor) -> usize {
        let Some(item_id) = anchor.item else {
            return match anchor.bias {
                AnchorBias::Left => 0,
                AnchorBias::Right => self.len_bytes(),
            };
        };

        let Some((blk_idx, char_off)) = self.find_run(item_id) else {
            // Item not yet integrated locally (e.g. presence arrived slightly ahead of op).
            return match anchor.bias {
                AnchorBias::Left => 0,
                AnchorBias::Right => self.len_bytes(),
            };
        };

        let blk = &self.blocks[blk_idx.0];
        let base_off = self.byte_offset_of_block(blk_idx);
        if blk.deleted {
            return base_off;
        }
        let target_char = match anchor.bias {
            AnchorBias::Left => char_off,
            AnchorBias::Right => char_off.saturating_add(1),
        };
        let local_byte = char_to_byte(&blk.text, target_char);
        (base_off + local_byte).min(self.len_bytes())
    }

    /// Reconstructs the byte patch for a local insert (used by `CollabUndoManager` to know the exact offset).
    pub(crate) fn local_insert_with_patch(
        &mut self,
        byte_offset: usize,
        text: &str,
    ) -> (Vec<CrdtOp>, Vec<TextPatch>, Vec<LocalUndoAtom>) {
        if text.is_empty() {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        let clamped = byte_offset.min(self.len_bytes());
        let (ops, undo_atoms) = self.local_insert(clamped, text);
        let patch = TextPatch {
            byte_range: clamped..clamped,
            replacement: text.to_string(),
        };
        (ops, vec![patch], undo_atoms)
    }

    fn is_already_applied(&self, op: &CrdtOp) -> bool {
        match op {
            CrdtOp::Insert { id, .. } => self.find_run(*id).is_some(),
            CrdtOp::Delete { id, .. } => self.applied_deletes.contains(id),
        }
    }

    fn is_op_ready(&self, op: &CrdtOp) -> bool {
        match op {
            CrdtOp::Insert { parent, .. } => parent.is_root() || self.find_run(*parent).is_some(),
            CrdtOp::Delete { target, len, .. } => self.is_span_present(*target, *len),
        }
    }

    fn is_span_present(&self, target: OpId, len: u32) -> bool {
        if len == 0 {
            return true;
        }
        let Some(runs) = self.replica_runs.get(&target.replica) else {
            return false;
        };
        let mut cur = target.seq;
        let end = target.seq.saturating_add(len);
        let mut idx = runs.partition_point(|&(start, rlen, _)| start + rlen <= cur);
        while cur < end {
            let Some(&(start, rlen, _)) = runs.get(idx) else {
                return false;
            };
            if start > cur {
                return false;
            }
            cur = start + rlen;
            idx += 1;
        }
        true
    }

    fn integrate_ready_op(&mut self, op: CrdtOp, patches: &mut Vec<TextPatch>) {
        let id = op.id();
        let seq_len = op.seq_len();
        if id.replica == self.local_replica {
            self.next_seq = self.next_seq.max(id.seq.saturating_add(seq_len));
        }

        match &op {
            CrdtOp::Insert {
                id,
                parent,
                side,
                text,
            } => {
                if !text.is_empty() {
                    let patch = self.integrate_insert(*id, *parent, *side, text.clone());
                    patches.push(patch);
                }
            }
            CrdtOp::Delete { id, target, len } => {
                self.applied_deletes.insert(*id);
                self.integrate_delete(*target, *len, patches);
            }
        }

        self.version_vector.observe(id, seq_len);
        self.op_log.push(op);
    }

    fn drain_pending(&mut self, patches: &mut Vec<TextPatch>) {
        loop {
            let mut progressed = false;
            let mut still_pending = Vec::new();
            let pending = std::mem::take(&mut self.pending);
            for op in pending {
                if self.is_already_applied(&op) {
                    progressed = true;
                    continue;
                }
                if self.is_op_ready(&op) {
                    self.integrate_ready_op(op, patches);
                    progressed = true;
                } else {
                    still_pending.push(op);
                }
            }
            self.pending = still_pending;
            if !progressed {
                break;
            }
        }
    }

    fn integrate_insert(&mut self, id: OpId, parent: OpId, side: Side, text: String) -> TextPatch {
        let char_len = text.chars().count() as u32;
        let text_bytes = text.len();

        let parent_blk = if parent.is_root() {
            ROOT_IDX
        } else {
            let (mut p_blk, char_off) = self
                .find_run(parent)
                .expect("parent must exist before integrate_insert");
            match side {
                Side::Left => {
                    if char_off > 0 {
                        p_blk = self.split_block(p_blk, char_off);
                    }
                    p_blk
                }
                Side::Right => {
                    if char_off + 1 < self.blocks[p_blk.0].char_len {
                        let _ = self.split_block(p_blk, char_off + 1);
                    }
                    p_blk
                }
            }
        };

        let new_idx = BlockIdx(self.blocks.len());
        self.blocks.push(Block {
            id,
            char_len,
            text: text.clone(),
            deleted: false,
            parent: parent_blk,
            side,
            left_children: SmallVec::new(),
            right_children: SmallVec::new(),
            subtree_visible_bytes: text_bytes,
        });

        let insert_pos = match side {
            Side::Left => self.blocks[parent_blk.0]
                .left_children
                .partition_point(|&c| self.blocks[c.0].id < id),
            Side::Right => self.blocks[parent_blk.0]
                .right_children
                .partition_point(|&c| self.blocks[c.0].id < id),
        };
        match side {
            Side::Left => self.blocks[parent_blk.0].left_children.insert(insert_pos, new_idx),
            Side::Right => self.blocks[parent_blk.0].right_children.insert(insert_pos, new_idx),
        }

        self.insert_run_index(id.replica, id.seq, char_len, new_idx);
        self.update_ancestors(parent_blk, text_bytes as isize);

        let byte_off = self.byte_offset_of_block(new_idx);
        TextPatch {
            byte_range: byte_off..byte_off,
            replacement: text,
        }
    }

    fn integrate_delete(&mut self, target: OpId, len: u32, patches: &mut Vec<TextPatch>) {
        if len == 0 {
            return;
        }
        let target_end = target.seq.saturating_add(len);
        let mut cursor_seq = target.seq;

        while cursor_seq < target_end {
            let Some((mut blk, char_off)) = self.find_run(OpId::new(target.replica, cursor_seq)) else {
                break;
            };
            if char_off > 0 {
                blk = self.split_block(blk, char_off);
            }
            let avail = self.blocks[blk.0].char_len;
            let take = avail.min(target_end - cursor_seq);
            if take < avail {
                let _ = self.split_block(blk, take);
            }

            if !self.blocks[blk.0].deleted {
                let off = self.byte_offset_of_block(blk);
                let del_bytes = self.blocks[blk.0].text.len();
                self.blocks[blk.0].deleted = true;
                self.update_ancestors(blk, -(del_bytes as isize));
                patches.push(TextPatch {
                    byte_range: off..(off + del_bytes),
                    replacement: String::new(),
                });
            }

            cursor_seq += take;
        }
    }

    /// Finds `(parent, side)` for a local insertion at UTF-8 `byte_offset` using the exact
    /// Tree-Fugue adjacency rule over the FULL tree (including tombstones).
    fn find_insert_origin(&mut self, byte_offset: usize) -> (OpId, Side) {
        if byte_offset == 0 || self.is_empty() {
            return self.origin_after_block(ROOT_IDX);
        }

        // Locate the visible block containing the byte strictly BEFORE `byte_offset`.
        let (l_blk, local_byte_prev) = self.find_visible_block_at_byte(byte_offset - 1);
        let char_end_byte =
            ceil_char_boundary(&self.blocks[l_blk.0].text, local_byte_prev + 1);
        let own_len = self.blocks[l_blk.0].text.len();
        if char_end_byte < own_len {
            let split_char = self.blocks[l_blk.0].text[..char_end_byte].chars().count() as u32;
            let _ = self.split_block(l_blk, split_char);
        }
        // `l_blk` now ends exactly at `byte_offset`.
        if l_blk == ROOT_IDX {
            return self.origin_after_block(ROOT_IDX);
        }
        self.origin_after_block(l_blk)
    }

    fn origin_after_block(&self, blk_idx: BlockIdx) -> (OpId, Side) {
        let blk = &self.blocks[blk_idx.0];
        if blk.right_children.is_empty() {
            (blk.last_id(), Side::Right)
        } else {
            let m = self.leftmost_descendant(blk.right_children[0]);
            (self.blocks[m.0].id, Side::Left)
        }
    }

    fn leftmost_descendant(&self, mut cur: BlockIdx) -> BlockIdx {
        while let Some(&first_left) = self.blocks[cur.0].left_children.first() {
            cur = first_left;
        }
        cur
    }

    /// Splits `blk` at char offset `0 < k < blk.char_len`, returning the new right-half `BlockIdx`.
    fn split_block(&mut self, blk: BlockIdx, k: u32) -> BlockIdx {
        let (replica, start_seq, old_len, deleted, split_byte) = {
            let b = &self.blocks[blk.0];
            debug_assert!(k > 0 && k < b.char_len);
            (
                b.id.replica,
                b.id.seq,
                b.char_len,
                b.deleted,
                char_to_byte(&b.text, k),
            )
        };

        let right_text = self.blocks[blk.0].text.split_off(split_byte);
        let old_right_children = std::mem::take(&mut self.blocks[blk.0].right_children);
        let right_char_len = old_len - k;
        let right_id = OpId::new(replica, start_seq + k);

        let mut right_subtree = if deleted { 0 } else { right_text.len() };
        for &rc in &old_right_children {
            right_subtree += self.blocks[rc.0].subtree_visible_bytes;
        }

        let right_idx = BlockIdx(self.blocks.len());
        self.blocks.push(Block {
            id: right_id,
            char_len: right_char_len,
            text: right_text,
            deleted,
            parent: blk,
            side: Side::Right,
            left_children: SmallVec::new(),
            right_children: old_right_children,
            subtree_visible_bytes: right_subtree,
        });

        let rc_len = self.blocks[right_idx.0].right_children.len();
        for i in 0..rc_len {
            let rc = self.blocks[right_idx.0].right_children[i];
            self.blocks[rc.0].parent = right_idx;
        }

        self.blocks[blk.0].char_len = k;
        self.blocks[blk.0].right_children = smallvec![right_idx];

        // Update run index entry for `replica`: replace `(start_seq, old_len, blk)` with two contiguous runs.
        if let Some(runs) = self.replica_runs.get_mut(&replica) {
            let pos = runs
                .binary_search_by_key(&start_seq, |&(s, _, _)| s)
                .expect("split_block run must exist in index");
            runs[pos] = (start_seq, k, blk);
            runs.insert(pos + 1, (start_seq + k, right_char_len, right_idx));
        }

        right_idx
    }

    fn find_run(&self, id: OpId) -> Option<(BlockIdx, u32)> {
        if id.is_root() {
            return Some((ROOT_IDX, 0));
        }
        let runs = self.replica_runs.get(&id.replica)?;
        let pos = runs.partition_point(|&(start, _, _)| start <= id.seq);
        if pos == 0 {
            return None;
        }
        let (start, len, blk) = runs[pos - 1];
        if id.seq >= start && id.seq < start + len {
            Some((blk, id.seq - start))
        } else {
            None
        }
    }

    fn insert_run_index(&mut self, replica: ReplicaId, start_seq: u32, len: u32, blk: BlockIdx) {
        let runs = self.replica_runs.entry(replica).or_default();
        let pos = runs.partition_point(|&(s, _, _)| s < start_seq);
        runs.insert(pos, (start_seq, len, blk));
    }

    fn update_ancestors(&mut self, mut cur: BlockIdx, delta: isize) {
        if delta == 0 {
            return;
        }
        loop {
            let b = &mut self.blocks[cur.0];
            if delta >= 0 {
                b.subtree_visible_bytes += delta as usize;
            } else {
                b.subtree_visible_bytes = b.subtree_visible_bytes.saturating_sub((-delta) as usize);
            }
            if cur == ROOT_IDX {
                break;
            }
            cur = b.parent;
        }
    }

    /// Computes exact visible UTF-8 byte offset right BEFORE `blk`'s own text (100% iterative).
    fn byte_offset_of_block(&self, blk: BlockIdx) -> usize {
        let mut off = 0usize;
        for &lc in &self.blocks[blk.0].left_children {
            off += self.blocks[lc.0].subtree_visible_bytes;
        }
        let mut cur = blk;
        while cur != ROOT_IDX {
            let p = self.blocks[cur.0].parent;
            let side = self.blocks[cur.0].side;
            let parent_blk = &self.blocks[p.0];
            match side {
                Side::Left => {
                    for &lc in &parent_blk.left_children {
                        if lc == cur {
                            break;
                        }
                        off += self.blocks[lc.0].subtree_visible_bytes;
                    }
                }
                Side::Right => {
                    for &lc in &parent_blk.left_children {
                        off += self.blocks[lc.0].subtree_visible_bytes;
                    }
                    off += parent_blk.own_visible_bytes();
                    for &rc in &parent_blk.right_children {
                        if rc == cur {
                            break;
                        }
                        off += self.blocks[rc.0].subtree_visible_bytes;
                    }
                }
            }
            cur = p;
        }
        off
    }

    /// Finds the visible block covering `byte_pos` (`0 <= byte_pos < len_bytes()`), returning `(blk, local_byte)`.
    fn find_visible_block_at_byte(&self, byte_pos: usize) -> (BlockIdx, usize) {
        let mut cur = ROOT_IDX;
        let mut rem = byte_pos;

        'outer: loop {
            let blk = &self.blocks[cur.0];
            for &lc in &blk.left_children {
                let sub = self.blocks[lc.0].subtree_visible_bytes;
                if rem < sub {
                    cur = lc;
                    continue 'outer;
                }
                rem -= sub;
            }

            let own = blk.own_visible_bytes();
            if rem < own {
                return (cur, rem);
            }
            rem -= own;

            for &rc in &blk.right_children {
                let sub = self.blocks[rc.0].subtree_visible_bytes;
                if rem < sub {
                    cur = rc;
                    continue 'outer;
                }
                rem -= sub;
            }

            // Should only occur if `byte_pos >= len_bytes()`.
            return (cur, own);
        }
    }
}

#[inline]
fn char_to_byte(s: &str, char_idx: u32) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx as usize)
        .map_or(s.len(), |(b, _)| b)
}

#[inline]
fn floor_char_count(s: &str, byte_pos: usize) -> u32 {
    let clamped = floor_char_boundary(s, byte_pos);
    s[..clamped].chars().count() as u32
}

#[inline]
fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[inline]
fn ceil_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index < s.len() && !s.is_char_boundary(index) {
        index += 1;
    }
    index
}
