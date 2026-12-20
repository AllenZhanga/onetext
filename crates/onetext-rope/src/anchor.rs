use std::cmp::Ordering;
use std::ops::Range;
use std::sync::Arc;

use smallvec::SmallVec;

/// Directional affinity of a logical [`Anchor`] when text is inserted at or deleted around its position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Bias {
    /// Clings to the character immediately to the left (stays before insertions at the anchor).
    Left,
    /// Clings to the character immediately to the right (advances past insertions at the anchor).
    #[default]
    Right,
}

/// Logical document position bound to replica & logical edit timestamp rather than a raw byte index.
///
/// All cursors, selections, folds, diagnostics, and block references in OneText bind to `Anchor`
/// so concurrent or upstream edits automatically shift positions deterministically.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Anchor {
    pub replica_id: u64,
    pub timestamp: u64,
    pub offset: usize,
    pub bias: Bias,
}

impl Anchor {
    /// Document start boundary anchor (always resolves to byte offset `0`).
    pub const MIN: Self = Self {
        replica_id: 0,
        timestamp: 0,
        offset: 0,
        bias: Bias::Left,
    };

    /// Document end boundary anchor (always resolves to `snapshot.len()`).
    pub const MAX: Self = Self {
        replica_id: u64::MAX,
        timestamp: u64::MAX,
        offset: usize::MAX,
        bias: Bias::Right,
    };

    #[inline]
    pub const fn new(replica_id: u64, timestamp: u64, offset: usize, bias: Bias) -> Self {
        Self {
            replica_id,
            timestamp,
            offset,
            bias,
        }
    }

    #[inline]
    pub const fn is_min(&self) -> bool {
        self.timestamp == 0 && self.offset == 0 && matches!(self.bias, Bias::Left)
    }

    #[inline]
    pub const fn is_max(&self) -> bool {
        self.timestamp == u64::MAX && self.offset == usize::MAX
    }
}

/// Compact record of a single atomic edit transaction applied to a `Buffer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditPatch {
    /// Document version *before* this edit (`0` for the first edit `0 -> 1`).
    pub base_timestamp: u64,
    /// Replica that authored this edit.
    pub replica_id: u64,
    /// Replaced UTF-8 byte range in the `base_timestamp` document state.
    pub old_start: usize,
    pub old_end: usize,
    /// Byte length of the inserted text.
    pub new_len: usize,
}

impl EditPatch {
    #[inline]
    pub fn old_range(&self) -> Range<usize> {
        self.old_start..self.old_end
    }

    /// Projects a byte `offset` forward across this edit according to `bias`.
    #[inline]
    pub fn transform_offset(&self, offset: usize, bias: Bias) -> usize {
        if self.old_start == self.old_end {
            // Pure insertion at `self.old_start`.
            match offset.cmp(&self.old_start) {
                Ordering::Less => offset,
                Ordering::Greater => offset + self.new_len,
                Ordering::Equal => match bias {
                    Bias::Left => self.old_start,
                    Bias::Right => self.old_start + self.new_len,
                },
            }
        } else {
            // Deletion or replacement covering `[old_start..old_end]`.
            if offset <= self.old_start {
                offset
            } else if offset >= self.old_end {
                offset - (self.old_end - self.old_start) + self.new_len
            } else {
                // Strictly inside the replaced span `old_start < offset < old_end`.
                match bias {
                    Bias::Left => self.old_start,
                    Bias::Right => self.old_start + self.new_len,
                }
            }
        }
    }
}

const RADIX_BITS: u32 = 5;
const RADIX_WIDTH: usize = 1 << RADIX_BITS; // 32
const RADIX_MASK: usize = RADIX_WIDTH - 1;

#[derive(Clone, Debug)]
enum EditTreeNode {
    Leaf(Arc<SmallVec<[EditPatch; RADIX_WIDTH]>>),
    Branch(Arc<SmallVec<[EditTreeNode; RADIX_WIDTH]>>),
}

/// Tail-optimized base-32 persistent vector of [`EditPatch`]es.
///
/// - `Clone` is strictly `O(1)` (`~10ns`, two `Arc` increments), matching `Rope` snapshot guarantees.
/// - `push` and `get` are `O(1)` (`<= 4` radix hops up to 1,000,000+ edits).
#[derive(Clone, Debug)]
pub(crate) struct PersistentEditLog {
    len: usize,
    shift: u32,
    root: Option<EditTreeNode>,
    tail: Arc<SmallVec<[EditPatch; RADIX_WIDTH]>>,
}

impl Default for PersistentEditLog {
    fn default() -> Self {
        Self::new()
    }
}

impl PersistentEditLog {
    pub(crate) fn new() -> Self {
        Self {
            len: 0,
            shift: RADIX_BITS,
            root: None,
            tail: Arc::new(SmallVec::new()),
        }
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn tail_offset(&self) -> usize {
        if self.len < RADIX_WIDTH {
            0
        } else {
            ((self.len - 1) >> RADIX_BITS) << RADIX_BITS
        }
    }

    pub(crate) fn get(&self, index: usize) -> Option<EditPatch> {
        if index >= self.len {
            return None;
        }
        let t_off = self.tail_offset();
        if index >= t_off {
            return Some(self.tail[index - t_off]);
        }
        let mut node = self.root.as_ref()?;
        let mut level = self.shift;
        loop {
            match node {
                EditTreeNode::Leaf(chunk) => {
                    return Some(chunk[index & RADIX_MASK]);
                }
                EditTreeNode::Branch(children) => {
                    let slot = (index >> level) & RADIX_MASK;
                    node = &children[slot];
                    level -= RADIX_BITS;
                }
            }
        }
    }

    pub(crate) fn push(&mut self, patch: EditPatch) {
        if self.tail.len() < RADIX_WIDTH {
            Arc::make_mut(&mut self.tail).push(patch);
            self.len += 1;
            return;
        }

        // Flush full 32-element tail into radix tree.
        let mut next_tail = SmallVec::new();
        next_tail.push(patch);
        let full_tail = std::mem::replace(&mut self.tail, Arc::new(next_tail));
        let tail_node = EditTreeNode::Leaf(full_tail);

        let tree_elems = self.len - RADIX_WIDTH;
        // Check if current radix tree capacity `1 << (shift + RADIX_BITS)` is full.
        if tree_elems > 0 && (tree_elems >> RADIX_BITS) == (1usize << self.shift) {
            let old_root = self.root.take().expect("non-empty radix tree must have root");
            let mut branches = SmallVec::new();
            branches.push(old_root);
            branches.push(new_path(self.shift, tail_node));
            self.root = Some(EditTreeNode::Branch(Arc::new(branches)));
            self.shift += RADIX_BITS;
        } else if let Some(old_root) = self.root.take() {
            self.root = Some(push_tail(self.shift, old_root, tree_elems, tail_node));
        } else {
            // First flushed block: wrap inside a single height-1 Branch so `shift == RADIX_BITS` holds.
            let mut branches = SmallVec::new();
            branches.push(tail_node);
            self.root = Some(EditTreeNode::Branch(Arc::new(branches)));
            self.shift = RADIX_BITS;
        }

        self.len += 1;
    }
}

fn new_path(level: u32, node: EditTreeNode) -> EditTreeNode {
    if level == 0 {
        node
    } else {
        let mut branches = SmallVec::new();
        branches.push(new_path(level - RADIX_BITS, node));
        EditTreeNode::Branch(Arc::new(branches))
    }
}

fn push_tail(
    level: u32,
    parent: EditTreeNode,
    tree_elems: usize,
    tail_node: EditTreeNode,
) -> EditTreeNode {
    let sub_idx = ((tree_elems) >> level) & RADIX_MASK;
    match parent {
        EditTreeNode::Branch(mut arc_children) => {
            let children = Arc::make_mut(&mut arc_children);
            if level == RADIX_BITS {
                debug_assert_eq!(sub_idx, children.len());
                children.push(tail_node);
            } else if sub_idx < children.len() {
                let existing = children[sub_idx].clone();
                children[sub_idx] = push_tail(level - RADIX_BITS, existing, tree_elems, tail_node);
            } else {
                children.push(new_path(level - RADIX_BITS, tail_node));
            }
            EditTreeNode::Branch(arc_children)
        }
        EditTreeNode::Leaf(_) => unreachable!("push_tail only traverses Branch nodes"),
    }
}
