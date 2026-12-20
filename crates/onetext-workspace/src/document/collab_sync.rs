//! Real-time CRDT collaboration hooks on [`Document`].

use onetext_crdt::UndoKind;
use onetext_markdown::MarkdownDocument;
use onetext_rope::Bias;
use onetext_syntax::LanguageId;
use smallvec::SmallVec;
use std::path::Path;

use crate::collab::{CollabPollResult, DocCollabSession, ResolvedRemotePeer};

use super::{Document, Selection, UndoCoalesceKind};

impl Document {
    #[inline]
    pub fn is_collab_read_only(&self) -> bool {
        self.collab.as_ref().is_some_and(|c| !c.can_write())
    }

    /// Polls incoming collaboration events and applies remote CRDT patches onto the `Rope`.
    pub fn poll_collab(&mut self) -> CollabPollResult {
        let Some(ref mut collab) = self.collab else {
            return CollabPollResult::default();
        };
        let res = collab.poll();
        if !res.patches.is_empty() {
            let snap = self.buffer.snapshot();
            let mut offsets: SmallVec<[(usize, usize); 4]> = self
                .selections
                .iter()
                .map(|s| s.resolve_offsets(&snap))
                .collect();

            for patch in &res.patches {
                let r_start = self.buffer.floor_char_boundary(patch.byte_range.start.min(self.buffer.len()));
                let r_end = self.buffer.floor_char_boundary(patch.byte_range.end.min(self.buffer.len()).max(r_start));
                let ep = self.buffer.edit(r_start..r_end, &patch.replacement);
                for (a, h) in &mut offsets {
                    if *a == *h {
                        // Keep a collapsed local caret collapsed when remote text is inserted at it.
                        let next = ep.transform_offset(*a, Bias::Left);
                        *a = next;
                        *h = next;
                    } else {
                        *a = ep.transform_offset(*a, Bias::Left);
                        *h = ep.transform_offset(*h, Bias::Right);
                    }
                }
            }
            let new_snap = self.buffer.snapshot();
            self.selections.clear();
            for (a, h) in offsets {
                self.selections.push(Selection::span(&new_snap, a, h));
            }
            if self.selections.is_empty() {
                self.selections.push(Selection::collapsed(&new_snap, 0));
            }
            self.primary_selection = self.primary_selection.min(self.selections.len() - 1);
            self.dirty = true;
            self.rebuild_derived_trees(None);
        }
        // Sync guest tab title if host sent a cleaner title on Welcome.
        if let Some(ref c) = self.collab
            && self.file_path.is_none()
            && !c.room_title.is_empty()
            && self.title != c.room_title
        {
            self.title = c.room_title.clone();
            let new_lang = LanguageId::from_path(Path::new(&self.title));
            if new_lang != self.syntax.language() {
                let snap = self.buffer.snapshot();
                self.syntax.set_language(new_lang, snap.rope(), snap.version() + 1);
                if new_lang == LanguageId::Markdown {
                    self.markdown = Some(MarkdownDocument::parse(snap.rope(), snap.version() + 1));
                }
            }
        }
        res
    }

    /// Broadcasts local cursor/selection/viewport row to peers (throttled ~30Hz).
    pub fn broadcast_local_presence(&mut self, top_visible_row: u32) {
        if self.collab.is_none() {
            return;
        }
        let snap = self.buffer.snapshot();
        let prim = self.primary();
        let (a, h) = prim.resolve_offsets(&snap);
        let sel_opt = (a != h).then_some(a);
        if let Some(ref mut collab) = self.collab {
            collab.broadcast_presence(h, sel_opt, top_visible_row);
        }
    }

    /// Resolves all remote collaborator cursors/selections for direct GPU rendering in `scene.rs`.
    pub fn resolve_remote_peers_for_render(&self) -> Vec<ResolvedRemotePeer> {
        self.collab
            .as_ref()
            .map_or_else(Vec::new, DocCollabSession::resolve_peers)
    }


    pub(super) fn apply_crdt_patches_and_cursor(
        &mut self,
        patches: &[onetext_crdt::TextPatch],
        cursor: Option<usize>,
    ) {
        for patch in patches {
            let s = self.buffer.floor_char_boundary(patch.byte_range.start.min(self.buffer.len()));
            let e = self.buffer.floor_char_boundary(patch.byte_range.end.min(self.buffer.len()).max(s));
            self.buffer.edit(s..e, &patch.replacement);
        }
        self.dirty = true;
        self.rebuild_derived_trees(None);
        if let Some(c) = cursor {
            self.set_single_cursor(c.min(self.buffer.len()));
        }
    }

    #[inline]
    pub(super) fn current_collab_undo_kind(&self) -> UndoKind {
        match self.last_undo_kind {
            UndoCoalesceKind::Discrete => UndoKind::Discrete,
            UndoCoalesceKind::Typing => UndoKind::Typing,
            UndoCoalesceKind::Deleting => UndoKind::Deleting,
        }
    }
}
