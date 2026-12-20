use crate::doc::CrdtDoc;
use crate::id::{AnchorBias, CrdtAnchor};
use crate::op::{CrdtOp, LocalUndoAtom, TextPatch};

const MAX_UNDO_GROUPS: usize = 512;
const UNDO_COALESCE_MS: u64 = 550;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoKind {
    Discrete,
    Typing,
    Deleting,
}

#[derive(Clone, Debug)]
struct UndoGroup {
    atoms: Vec<LocalUndoAtom>,
    kind: UndoKind,
    recorded_at_ms: u64,
}

/// Per-replica collaborative undo/redo manager.
///
/// Reverts ONLY the local user's own operations without erasing concurrent edits by peers.
#[derive(Clone, Debug, Default)]
pub struct CollabUndoManager {
    undo_stack: Vec<UndoGroup>,
    redo_stack: Vec<UndoGroup>,
}

impl CollabUndoManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Records local undo atoms from a single edit transaction (coalescing rapid Typing/Deleting).
    pub fn record_local_tx(&mut self, atoms: Vec<LocalUndoAtom>, kind: UndoKind, now_ms: u64) {
        if atoms.is_empty() {
            return;
        }
        self.redo_stack.clear();

        if kind != UndoKind::Discrete
            && let Some(last) = self.undo_stack.last_mut()
            && last.kind == kind
            && now_ms.saturating_sub(last.recorded_at_ms) <= UNDO_COALESCE_MS
        {
            last.atoms.extend(atoms);
            last.recorded_at_ms = now_ms;
            return;
        }

        if self.undo_stack.len() >= MAX_UNDO_GROUPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoGroup {
            atoms,
            kind,
            recorded_at_ms: now_ms,
        });
    }

    /// Reverts the most recent local edit group, returning `(ops_to_broadcast, patches, suggested_cursor)`.
    pub fn undo(
        &mut self,
        doc: &mut CrdtDoc,
    ) -> Option<(Vec<CrdtOp>, Vec<TextPatch>, Option<usize>)> {
        let group = self.undo_stack.pop()?;
        let (ops, patches, inverse_atoms, cursor) = apply_inverse(doc, &group.atoms);
        if !inverse_atoms.is_empty() {
            if self.redo_stack.len() >= MAX_UNDO_GROUPS {
                self.redo_stack.remove(0);
            }
            self.redo_stack.push(UndoGroup {
                atoms: inverse_atoms,
                kind: UndoKind::Discrete,
                recorded_at_ms: 0,
            });
        }
        Some((ops, patches, cursor))
    }

    /// Re-applies the most recently undone local edit group.
    pub fn redo(
        &mut self,
        doc: &mut CrdtDoc,
    ) -> Option<(Vec<CrdtOp>, Vec<TextPatch>, Option<usize>)> {
        let group = self.redo_stack.pop()?;
        let (ops, patches, inverse_atoms, cursor) = apply_inverse(doc, &group.atoms);
        if !inverse_atoms.is_empty() {
            if self.undo_stack.len() >= MAX_UNDO_GROUPS {
                self.undo_stack.remove(0);
            }
            self.undo_stack.push(UndoGroup {
                atoms: inverse_atoms,
                kind: UndoKind::Discrete,
                recorded_at_ms: 0,
            });
        }
        Some((ops, patches, cursor))
    }
}

fn apply_inverse(
    doc: &mut CrdtDoc,
    atoms: &[LocalUndoAtom],
) -> (Vec<CrdtOp>, Vec<TextPatch>, Vec<LocalUndoAtom>, Option<usize>) {
    let mut ops = Vec::new();
    let mut patches = Vec::new();
    let mut inverse_atoms = Vec::new();
    let mut suggested_cursor = None;

    for atom in atoms.iter().rev() {
        match atom {
            LocalUndoAtom::Inserted { id, len } => {
                let (del_ops, del_patches, del_undo, cur) = doc.local_delete_by_op_ids(*id, *len);
                ops.extend(del_ops);
                patches.extend(del_patches);
                inverse_atoms.extend(del_undo);
                if let Some(c) = cur {
                    suggested_cursor = Some(c);
                }
            }
            LocalUndoAtom::Deleted { target, text } => {
                let off = doc.resolve_anchor(CrdtAnchor {
                    item: Some(*target),
                    bias: AnchorBias::Left,
                });
                let (ins_ops, ins_patches, ins_undo) = doc.local_insert_with_patch(off, text);
                ops.extend(ins_ops);
                patches.extend(ins_patches);
                inverse_atoms.extend(ins_undo);
                suggested_cursor = Some(off + text.len());
            }
        }
    }

    (ops, patches, inverse_atoms, suggested_cursor)
}
