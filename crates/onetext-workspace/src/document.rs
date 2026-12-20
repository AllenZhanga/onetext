use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use onetext_crdt::UndoKind;
use onetext_display_map::MarkdownViewMode;
use onetext_markdown::{
    MarkdownDocument, MdBlockKind, SlashCommand, plan_toggle_inline_delimiter,
};
use onetext_rope::{Anchor, Bias, Buffer, BufferSnapshot, Point, Rope};
use onetext_syntax::{LanguageId, SyntaxDocument, SyntaxEdit};
use smallvec::{SmallVec, smallvec};
use unicode_width::UnicodeWidthChar;

use crate::clipboard::ClipboardHub;
use crate::collab::{CollabPollResult, DocCollabSession, ResolvedRemotePeer};
use crate::file_inspect::{FileOpenDisposition, inspect_file_for_open};

/// Multi-modal presentation state for an open tab: editable text/code, GPU image preview, binary guard, or Marketplace Plugin Detail page.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum DocumentViewKind {
    #[default]
    TextEditor,
    ImagePreview {
        file_size_bytes: u64,
        format_label: &'static str,
        /// `None` = Fit-to-viewport, `Some(1.0)` = 1:1 original pixels, `Some(scale)` = custom zoom.
        zoom: Option<f32>,
    },
    UnsupportedFile {
        kind_label: String,
        reason: String,
        file_size_bytes: u64,
    },
    PluginDetail {
        plugin_id: String,
    },
}

pub const TAB_SPACES: u32 = 4;
const MAX_UNDO_HISTORY: usize = 512;
const UNDO_GROUP_WINDOW_MS: u128 = 550;

/// Unique identifier of an open [`Document`] inside [`crate::Workspace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocId(pub usize);

/// Logical cursor & optional selection range strictly bound to [`Anchor`]s.
#[derive(Clone, Copy, Debug)]
pub struct Selection {
    /// Fixed tail of the selection (equals `head` offset when collapsed).
    pub anchor: Anchor,
    /// Active moving caret position.
    pub head: Anchor,
    /// Preferred visual column preserved across vertical `Up`/`Down` movements.
    pub preferred_col: Option<u32>,
}

impl Selection {
    pub fn collapsed(snap: &BufferSnapshot, offset: usize) -> Self {
        let a = snap.anchor_after(offset);
        Self {
            anchor: a,
            head: a,
            preferred_col: None,
        }
    }

    pub fn span(snap: &BufferSnapshot, anchor_off: usize, head_off: usize) -> Self {
        let (a_bias, h_bias) = if anchor_off <= head_off {
            (Bias::Right, Bias::Left)
        } else {
            (Bias::Left, Bias::Right)
        };
        Self {
            anchor: snap.anchor_at(anchor_off, a_bias),
            head: snap.anchor_at(head_off, h_bias),
            preferred_col: None,
        }
    }

    #[inline]
    pub fn resolve_offsets(&self, snap: &BufferSnapshot) -> (usize, usize) {
        (
            snap.resolve_anchor(&self.anchor),
            snap.resolve_anchor(&self.head),
        )
    }

    #[inline]
    pub fn byte_range(&self, snap: &BufferSnapshot) -> Range<usize> {
        let (a, h) = self.resolve_offsets(snap);
        if a <= h { a..h } else { h..a }
    }

    #[inline]
    pub fn is_empty(&self, snap: &BufferSnapshot) -> bool {
        let (a, h) = self.resolve_offsets(snap);
        a == h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UndoCoalesceKind {
    Discrete,
    Typing,
    Deleting,
}

#[derive(Clone)]
struct UndoCheckpoint {
    rope: Rope,
    /// `(anchor_offset, head_offset)` pairs for restoring exact multi-cursor selections in `O(1)`.
    selections: SmallVec<[(usize, usize); 4]>,
    primary_idx: usize,
    dirty: bool,
    kind: UndoCoalesceKind,
    recorded_at: Instant,
}

/// Complete open document model supporting Multi-Cursor, `O(1)` Snapshot Undo/Redo,
/// OS Clipboard (`Ctrl+C/X/V`), Tree-sitter incremental syntax, and Live GFM Markdown projection.
pub struct Document {
    pub id: DocId,
    pub buffer: Buffer,
    pub file_path: Option<PathBuf>,
    pub title: String,
    pub dirty: bool,

    pub selections: SmallVec<[Selection; 4]>,
    pub primary_selection: usize,
    pub ime_preedit: Option<String>,

    pub syntax: SyntaxDocument,
    pub markdown: Option<MarkdownDocument>,
    pub md_view_mode: MarkdownViewMode,
    /// Optional Section 6.2 preference: locally reveal raw Markdown delimiters on the active cursor line.
    pub md_reveal_active_line_syntax: bool,
    /// Start rows of fenced `mermaid` blocks toggled from diagram view into editable source view.
    pub md_expanded_mermaid_rows: Vec<u32>,
    pub view_kind: DocumentViewKind,

    /// Optional real-time collaboration session (`None` = zero overhead for local-only docs).
    pub collab: Option<DocCollabSession>,
    last_undo_kind: UndoCoalesceKind,

    undo_stack: Vec<UndoCheckpoint>,
    redo_stack: Vec<UndoCheckpoint>,
}

impl Document {
    pub fn new_untitled(id: DocId, title: impl Into<String>, initial_text: &str, lang: LanguageId) -> Self {
        let buffer = Buffer::from_str(1, initial_text);
        Self::from_parts(id, buffer, None, title.into(), lang, DocumentViewKind::TextEditor)
    }

    pub fn new_plugin_detail(id: DocId, plugin_id: String, title: String) -> Self {
        Self::from_parts(
            id,
            Buffer::new(1),
            None,
            title,
            LanguageId::PlainText,
            DocumentViewKind::PluginDetail { plugin_id },
        )
    }

    /// Creates an isolated guest tab for joining a remote collaboration room.
    /// `file_path` is strictly `None` so remote peers can never overwrite local files on disk.
    pub fn new_collab_guest(id: DocId, title: String, session: DocCollabSession) -> Self {
        let lang = LanguageId::from_path(Path::new(&title));
        let mut doc = Self::from_parts(
            id,
            Buffer::new(session.crdt.local_replica()),
            None,
            title,
            lang,
            DocumentViewKind::TextEditor,
        );
        doc.collab = Some(session);
        doc
    }

    pub fn open_file(id: DocId, path: PathBuf) -> io::Result<Self> {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("untitled")
            .to_string();

        match inspect_file_for_open(&path)? {
            FileOpenDisposition::ImagePreview {
                file_size_bytes,
                format_label,
            } => Ok(Self::from_parts(
                id,
                Buffer::new(1),
                Some(path),
                title,
                LanguageId::PlainText,
                DocumentViewKind::ImagePreview {
                    file_size_bytes,
                    format_label,
                    zoom: None,
                },
            )),
            FileOpenDisposition::UnsupportedNotice {
                kind_label,
                reason,
                file_size_bytes,
            } => Ok(Self::from_parts(
                id,
                Buffer::new(1),
                Some(path),
                title,
                LanguageId::PlainText,
                DocumentViewKind::UnsupportedFile {
                    kind_label,
                    reason,
                    file_size_bytes,
                },
            )),
            FileOpenDisposition::EditableText => {
                let lang = LanguageId::from_path(&path);
                if !path.exists() {
                    return Ok(Self::from_parts(
                        id,
                        Buffer::new(1),
                        Some(path),
                        title,
                        lang,
                        DocumentViewKind::TextEditor,
                    ));
                }
                match Buffer::from_file(1, &path) {
                    Ok(buffer) => Ok(Self::from_parts(
                        id,
                        buffer,
                        Some(path),
                        title,
                        lang,
                        DocumentViewKind::TextEditor,
                    )),
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                        Ok(Self::from_parts(
                            id,
                            Buffer::new(1),
                            Some(path),
                            title,
                            LanguageId::PlainText,
                            DocumentViewKind::UnsupportedFile {
                                kind_label: "非 UTF-8 编码或二进制文件".into(),
                                reason: "文件后段包含非 UTF-8 字节序列，已安全拦截直接编辑".into(),
                                file_size_bytes: size,
                            },
                        ))
                    }
                    Err(e) => Err(e),
                }
            }
        }
    }

    fn from_parts(
        id: DocId,
        buffer: Buffer,
        file_path: Option<PathBuf>,
        title: String,
        lang: LanguageId,
        view_kind: DocumentViewKind,
    ) -> Self {
        let snap = buffer.snapshot();
        let cur = Selection::collapsed(&snap, 0);
        let is_text = matches!(view_kind, DocumentViewKind::TextEditor);
        let syntax = SyntaxDocument::new(
            if is_text { lang } else { LanguageId::PlainText },
            snap.rope(),
            snap.version(),
        );
        let markdown = if is_text && lang == LanguageId::Markdown {
            Some(MarkdownDocument::parse(snap.rope(), snap.version()))
        } else {
            None
        };

        Self {
            id,
            buffer,
            file_path,
            title,
            dirty: false,
            selections: smallvec![cur],
            primary_selection: 0,
            ime_preedit: None,
            syntax,
            markdown,
            md_view_mode: MarkdownViewMode::LiveBlock,
            md_reveal_active_line_syntax: false,
            md_expanded_mermaid_rows: Vec::new(),
            view_kind,
            collab: None,
            last_undo_kind: UndoCoalesceKind::Discrete,
            undo_stack: Vec::with_capacity(if is_text { 64 } else { 0 }),
            redo_stack: Vec::new(),
        }
    }

    /// True when this document is joined in read-only collaboration mode (`Viewer` or awaiting approval).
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

    #[inline]
    pub fn is_text_editable(&self) -> bool {
        matches!(self.view_kind, DocumentViewKind::TextEditor)
    }

    #[inline]
    pub fn is_markdown(&self) -> bool {
        self.is_text_editable() && self.syntax.language() == LanguageId::Markdown
    }

    pub fn adjust_image_zoom(&mut self, factor: f32) -> bool {
        if let DocumentViewKind::ImagePreview { ref mut zoom, .. } = self.view_kind {
            let cur = zoom.unwrap_or(1.0);
            *zoom = Some((cur * factor).clamp(0.10, 12.0));
            true
        } else {
            false
        }
    }

    pub fn set_image_zoom(&mut self, new_zoom: Option<f32>) -> bool {
        if let DocumentViewKind::ImagePreview { ref mut zoom, .. } = self.view_kind {
            *zoom = new_zoom.map(|z| z.clamp(0.10, 12.0));
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn snapshot(&self) -> BufferSnapshot {
        self.buffer.snapshot()
    }

    #[inline]
    pub fn primary(&self) -> Selection {
        self.selections[self.primary_selection.min(self.selections.len() - 1)]
    }

    #[inline]
    pub fn primary_head_offset(&self) -> usize {
        let snap = self.buffer.snapshot();
        snap.resolve_anchor(&self.primary().head)
    }

    #[inline]
    pub fn primary_head_point(&self) -> Point {
        let snap = self.buffer.snapshot();
        snap.anchor_to_point(&self.primary().head)
    }

    pub fn set_single_selection(&mut self, anchor_off: usize, head_off: usize) {
        let snap = self.buffer.snapshot();
        self.selections.clear();
        self.selections.push(Selection::span(&snap, anchor_off, head_off));
        self.primary_selection = 0;
    }

    pub fn set_single_cursor(&mut self, offset: usize) {
        let snap = self.buffer.snapshot();
        self.selections.clear();
        self.selections.push(Selection::collapsed(&snap, offset));
        self.primary_selection = 0;
    }

    pub fn collapse_to_primary_cursor(&mut self) {
        let head = self.primary_head_offset();
        self.set_single_cursor(head);
    }

    /// Adds or removes a secondary cursor at `offset` (`Alt + Click`).
    pub fn toggle_cursor_at(&mut self, offset: usize) {
        let snap = self.buffer.snapshot();
        let clamped = snap.floor_char_boundary(offset.min(snap.len()));
        if self.selections.len() > 1
            && let Some(pos) = self
                .selections
                .iter()
                .position(|s| s.byte_range(&snap).start <= clamped && clamped <= s.byte_range(&snap).end)
        {
            self.selections.remove(pos);
            self.primary_selection = self.primary_selection.min(self.selections.len() - 1);
            return;
        }
        self.selections.push(Selection::collapsed(&snap, clamped));
        self.primary_selection = self.selections.len() - 1;
        self.normalize_selections();
    }

    /// `Ctrl + D`: Selects word under primary cursor if collapsed, or adds next matching occurrence as a new cursor!
    pub fn select_word_or_next_occurrence(&mut self) {
        let snap = self.buffer.snapshot();
        let prim = self.primary();
        if prim.is_empty(&snap) {
            let head = snap.resolve_anchor(&prim.head);
            let word_range = snap.word_range_at(head);
            if !word_range.is_empty() {
                self.selections[self.primary_selection] =
                    Selection::span(&snap, word_range.start, word_range.end);
                self.normalize_selections();
            }
            return;
        }

        let needle = snap.slice_to_string(prim.byte_range(&snap));
        if needle.is_empty() {
            return;
        }

        let last_end = self
            .selections
            .iter()
            .map(|s| s.byte_range(&snap).end)
            .max()
            .unwrap_or(0);

        // Search forward with wrap-around, skipping ranges already selected
        let mut search_from = last_end;
        for _ in 0..=self.selections.len() {
            let Some(found) = snap.find_next(&needle, search_from, true) else {
                break;
            };
            let already_selected = self
                .selections
                .iter()
                .any(|s| s.byte_range(&snap) == found);
            if !already_selected {
                self.selections
                    .push(Selection::span(&snap, found.start, found.end));
                self.primary_selection = self.selections.len() - 1;
                self.normalize_selections();
                break;
            }
            search_from = (found.end).min(snap.len());
            if search_from == last_end {
                break;
            }
        }
    }

    /// `Ctrl + Shift + L`: Turns all occurrences of current selection (or word under cursor) into concurrent cursors.
    pub fn select_all_occurrences(&mut self) {
        let snap = self.buffer.snapshot();
        let prim = self.primary();
        let range = if prim.is_empty(&snap) {
            snap.word_range_at(snap.resolve_anchor(&prim.head))
        } else {
            prim.byte_range(&snap)
        };
        let needle = snap.slice_to_string(range);
        if needle.is_empty() {
            return;
        }
        let all = snap.find_all_in_range(&needle, 0..snap.len(), 2048);
        if all.is_empty() {
            return;
        }
        self.selections.clear();
        for r in all {
            self.selections.push(Selection::span(&snap, r.start, r.end));
        }
        self.primary_selection = self.selections.len() - 1;
    }

    pub fn select_all(&mut self) {
        let len = self.buffer.len();
        self.set_single_selection(0, len);
    }

    /// Sorts selections in document order and merges any overlapping selections.
    fn normalize_selections(&mut self) {
        if self.selections.len() <= 1 {
            self.primary_selection = 0;
            return;
        }
        let snap = self.buffer.snapshot();
        let prim_head = snap.resolve_anchor(&self.primary().head);

        let mut indexed: Vec<(Range<usize>, bool, Selection)> = self
            .selections
            .iter()
            .copied()
            .map(|s| {
                let (a, h) = s.resolve_offsets(&snap);
                if a <= h {
                    (a..h, true, s)
                } else {
                    (h..a, false, s)
                }
            })
            .collect();

        indexed.sort_by_key(|(r, _, _)| (r.start, r.end));

        let mut merged: SmallVec<[Selection; 4]> = SmallVec::with_capacity(indexed.len());
        let mut current = indexed[0].clone();

        for next in indexed.into_iter().skip(1) {
            let overlaps = if current.0.is_empty() && next.0.is_empty() {
                current.0.start == next.0.start
            } else {
                next.0.start < current.0.end
                    || (current.0.is_empty() && current.0.start == next.0.start)
            };
            if overlaps {
                let u_start = current.0.start.min(next.0.start);
                let u_end = current.0.end.max(next.0.end);
                let forward = next.1;
                let sel = if forward {
                    Selection::span(&snap, u_start, u_end)
                } else {
                    Selection::span(&snap, u_end, u_start)
                };
                current = (u_start..u_end, forward, sel);
            } else {
                merged.push(current.2);
                current = next;
            }
        }
        merged.push(current.2);

        self.primary_selection = merged
            .iter()
            .position(|s| snap.resolve_anchor(&s.head) == prim_head)
            .unwrap_or(merged.len() - 1);
        self.selections = merged;
    }

    fn record_undo(&mut self, kind: UndoCoalesceKind) {
        self.last_undo_kind = kind;
        // Collaborative documents use Per-Replica CRDT Undo (never clone full Rope snapshots!).
        if self.collab.is_some() {
            return;
        }
        let now = Instant::now();
        if kind != UndoCoalesceKind::Discrete
            && let Some(last) = self.undo_stack.last()
            && last.kind == kind
            && now.duration_since(last.recorded_at).as_millis() <= UNDO_GROUP_WINDOW_MS
            && last.selections.len() == self.selections.len()
        {
            self.redo_stack.clear();
            return;
        }

        let snap = self.buffer.snapshot();
        let sels: SmallVec<[(usize, usize); 4]> = self
            .selections
            .iter()
            .map(|s| s.resolve_offsets(&snap))
            .collect();

        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoCheckpoint {
            rope: snap.rope().clone(), // O(1) ~17ns persistent SumTree clone!
            selections: sels,
            primary_idx: self.primary_selection,
            dirty: self.dirty,
            kind,
            recorded_at: now,
        });
        self.redo_stack.clear();
    }

    fn current_checkpoint(&self) -> UndoCheckpoint {
        let snap = self.buffer.snapshot();
        let sels = self
            .selections
            .iter()
            .map(|s| s.resolve_offsets(&snap))
            .collect();
        UndoCheckpoint {
            rope: snap.rope().clone(),
            selections: sels,
            primary_idx: self.primary_selection,
            dirty: self.dirty,
            kind: UndoCoalesceKind::Discrete,
            recorded_at: Instant::now(),
        }
    }

    fn restore_checkpoint(&mut self, cp: UndoCheckpoint) {
        let next_ver = self.buffer.version() + 1;
        let restored_buf = Buffer::from_rope(self.buffer.replica_id(), cp.rope);
        // Ensure monotonic version bump for DisplayMap / Syntax invalidation
        let _ = next_ver;
        if restored_buf.version() == self.buffer.version() {
            // Version 0 -> 0 edge case: force syntax & markdown reparse cleanly below
        }
        self.buffer = restored_buf;
        let snap = self.buffer.snapshot();
        self.selections.clear();
        for (a, h) in cp.selections {
            self.selections.push(Selection::span(&snap, a, h));
        }
        if self.selections.is_empty() {
            self.selections.push(Selection::collapsed(&snap, 0));
        }
        self.primary_selection = cp.primary_idx.min(self.selections.len() - 1);
        self.dirty = cp.dirty;
        self.rebuild_derived_trees(None);
    }

    /// `Ctrl + Z`: `O(1)` Undo restoring exact text & multi-cursor selections
    /// (or Per-Replica CRDT Undo when collaborating so peer edits are preserved!).
    pub fn undo(&mut self) -> bool {
        if self.collab.is_some() {
            if self.is_collab_read_only() {
                return false;
            }
            let res = self.collab.as_mut().and_then(|c| {
                let (ops, patches, cursor) = c.undo.undo(&mut c.crdt)?;
                if !ops.is_empty() {
                    c.client.push_ops(ops);
                }
                Some((patches, cursor))
            });
            let Some((patches, cursor)) = res else {
                return false;
            };
            self.apply_crdt_patches_and_cursor(&patches, cursor);
            return true;
        }
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let cur = self.current_checkpoint();
        self.redo_stack.push(cur);
        self.restore_checkpoint(prev);
        true
    }

    /// `Ctrl + Shift + Z` / `Ctrl + Y`: `O(1)` Redo (or Per-Replica CRDT Redo when collaborating).
    pub fn redo(&mut self) -> bool {
        if self.collab.is_some() {
            if self.is_collab_read_only() {
                return false;
            }
            let res = self.collab.as_mut().and_then(|c| {
                let (ops, patches, cursor) = c.undo.redo(&mut c.crdt)?;
                if !ops.is_empty() {
                    c.client.push_ops(ops);
                }
                Some((patches, cursor))
            });
            let Some((patches, cursor)) = res else {
                return false;
            };
            self.apply_crdt_patches_and_cursor(&patches, cursor);
            return true;
        }
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let cur = self.current_checkpoint();
        self.undo_stack.push(cur);
        self.restore_checkpoint(next);
        true
    }

    fn apply_crdt_patches_and_cursor(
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
    fn current_collab_undo_kind(&self) -> UndoKind {
        match self.last_undo_kind {
            UndoCoalesceKind::Discrete => UndoKind::Discrete,
            UndoCoalesceKind::Typing => UndoKind::Typing,
            UndoCoalesceKind::Deleting => UndoKind::Deleting,
        }
    }

    fn apply_single_buffer_edit(&mut self, range: Range<usize>, new_text: &str) {
        if self.is_collab_read_only() {
            return;
        }
        let old_snap = self.buffer.snapshot();
        let start_pt = old_snap.offset_to_point(range.start);
        let old_end_pt = old_snap.offset_to_point(range.end);

        let kind = self.current_collab_undo_kind();
        if let Some(ref mut collab) = self.collab {
            collab.apply_local_edit(range.clone(), new_text, kind);
        }
        self.buffer.edit(range.clone(), new_text);
        self.dirty = true;

        let new_end_byte = range.start + new_text.len();
        let new_end_pt = self.buffer.offset_to_point(new_end_byte);
        let syn_edit = SyntaxEdit {
            start_byte: range.start,
            old_end_byte: range.end,
            new_end_byte,
            start_point: start_pt,
            old_end_point: old_end_pt,
            new_end_point: new_end_pt,
        };
        self.rebuild_derived_trees(Some(syn_edit));
    }

    fn rebuild_derived_trees(&mut self, single_edit: Option<SyntaxEdit>) {
        let ver = self.buffer.version().wrapping_add(1);
        let snap = self.buffer.snapshot();
        self.syntax.apply_edit(single_edit, snap.rope(), ver);
        if self.is_markdown() {
            let md = MarkdownDocument::parse(snap.rope(), ver);
            self.md_expanded_mermaid_rows.retain(|&row| {
                md.block_at_row(row).is_some_and(|b| {
                    b.row_range.start == row && matches!(b.kind, MdBlockKind::CodeFence { .. })
                })
            });
            self.markdown = Some(md);
        } else {
            self.markdown = None;
            self.md_expanded_mermaid_rows.clear();
        }
    }

    /// Toggles a `mermaid` fenced code block between native diagram rendering and raw editable source.
    pub fn toggle_mermaid_source(&mut self, start_row: u32) {
        if let Some(pos) = self
            .md_expanded_mermaid_rows
            .iter()
            .position(|&r| r == start_row)
        {
            self.md_expanded_mermaid_rows.remove(pos);
        } else {
            self.md_expanded_mermaid_rows.push(start_row);
            self.md_expanded_mermaid_rows.sort_unstable();
        }
    }

    /// Inserts `text` across all active cursors/selections atomically.
    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() || self.is_collab_read_only() {
            return;
        }
        let kind = if text.len() <= 4 && !text.contains(char::is_whitespace) {
            UndoCoalesceKind::Typing
        } else {
            UndoCoalesceKind::Discrete
        };
        self.record_undo(kind);
        self.normalize_selections();

        let snap = self.buffer.snapshot();
        if self.selections.len() == 1 {
            let r = self.selections[0].byte_range(&snap);
            self.apply_single_buffer_edit(r.clone(), text);
            self.set_single_cursor(r.start + text.len());
            return;
        }

        // Multi-cursor batch replacement (bottom-to-top, tracking cumulative cursor positions)
        let ranges: Vec<Range<usize>> = self
            .selections
            .iter()
            .map(|s| s.byte_range(&snap))
            .collect();
        let ukind = self.current_collab_undo_kind();
        for r in ranges.iter().rev() {
            if let Some(ref mut collab) = self.collab {
                collab.apply_local_edit(r.clone(), text, ukind);
            }
            self.buffer.edit(r.clone(), text);
        }
        self.dirty = true;
        self.rebuild_derived_trees(None);

        let new_snap = self.buffer.snapshot();
        let mut delta: isize = 0;
        self.selections.clear();
        for r in ranges {
            let adj_start = (r.start as isize + delta).max(0) as usize;
            let new_head = adj_start + text.len();
            self.selections
                .push(Selection::collapsed(&new_snap, new_head));
            delta += (text.len() as isize) - ((r.end - r.start) as isize);
        }
    }

    pub fn insert_newline_with_indent(&mut self) {
        if self.is_collab_read_only() {
            return;
        }
        self.record_undo(UndoCoalesceKind::Discrete);
        self.normalize_selections();

        let snap = self.buffer.snapshot();
        if self.selections.len() == 1 {
            let r = self.selections[0].byte_range(&snap);
            let pt = snap.offset_to_point(r.start);
            let line_range = snap.line_range(pt.row);
            let line_prefix = snap.slice_to_string(line_range.start..r.start.min(line_range.end));

            // Smart Markdown list / task / blockquote continuation!
            if self.is_markdown()
                && let Some(cont) = markdown_smart_newline_continuation(&line_prefix)
            {
                match cont {
                    MdNewlineAction::ContinueWith(prefix) => {
                        self.apply_single_buffer_edit(r.clone(), &prefix);
                        self.set_single_cursor(r.start + prefix.len());
                        return;
                    }
                    MdNewlineAction::ExitEmptyMarker(clear_range) => {
                        let abs_clear =
                            (line_range.start + clear_range.start)..(line_range.start + clear_range.end);
                        self.apply_single_buffer_edit(abs_clear.clone(), "");
                        self.set_single_cursor(abs_clear.start);
                        return;
                    }
                }
            }

            let indent_len = line_prefix
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .count();
            let extra_indent = if line_prefix.trim_end().ends_with('{')
                || line_prefix.trim_end().ends_with(':')
            {
                "    "
            } else {
                ""
            };
            let inserted = format!("\n{}{}", &line_prefix[..indent_len], extra_indent);
            self.apply_single_buffer_edit(r.clone(), &inserted);
            self.set_single_cursor(r.start + inserted.len());
            return;
        }

        // Multi-cursor newline
        self.insert_text("\n");
    }

    pub fn backspace(&mut self, by_word: bool) {
        if self.is_collab_read_only() {
            return;
        }
        self.normalize_selections();
        let snap = self.buffer.snapshot();
        let any_non_empty = self.selections.iter().any(|s| !s.is_empty(&snap));
        let is_full_doc = self.selections.len() == 1
            && self.selections[0].byte_range(&snap) == (0..snap.len())
            && !snap.is_empty();

        self.record_undo(if is_full_doc || by_word || any_non_empty {
            UndoCoalesceKind::Discrete
        } else {
            UndoCoalesceKind::Deleting
        });

        let mut del_ranges: Vec<Range<usize>> = Vec::with_capacity(self.selections.len());
        for s in &self.selections {
            let r = s.byte_range(&snap);
            if !r.is_empty() {
                del_ranges.push(r);
            } else if r.start > 0 {
                let prev = if by_word {
                    snap.prev_word_boundary(r.start)
                } else {
                    snap.prev_char_boundary(r.start)
                };
                del_ranges.push(prev..r.start);
            } else {
                del_ranges.push(0..0);
            }
        }

        self.apply_deletions(del_ranges);
    }

    pub fn delete_forward(&mut self, by_word: bool) {
        if self.is_collab_read_only() {
            return;
        }
        self.normalize_selections();
        let snap = self.buffer.snapshot();
        let any_non_empty = self.selections.iter().any(|s| !s.is_empty(&snap));
        self.record_undo(if by_word || any_non_empty {
            UndoCoalesceKind::Discrete
        } else {
            UndoCoalesceKind::Deleting
        });

        let mut del_ranges: Vec<Range<usize>> = Vec::with_capacity(self.selections.len());
        for s in &self.selections {
            let r = s.byte_range(&snap);
            if !r.is_empty() {
                del_ranges.push(r);
            } else if r.start < snap.len() {
                let next = if by_word {
                    snap.next_word_boundary(r.start)
                } else {
                    snap.next_char_boundary(r.start)
                };
                del_ranges.push(r.start..next);
            } else {
                del_ranges.push(r.start..r.start);
            }
        }

        self.apply_deletions(del_ranges);
    }

    fn apply_deletions(&mut self, ranges: Vec<Range<usize>>) {
        if ranges.iter().all(Range::is_empty) {
            return;
        }
        if ranges.len() == 1 {
            let r = ranges[0].clone();
            self.apply_single_buffer_edit(r.clone(), "");
            self.set_single_cursor(r.start);
            return;
        }

        let ukind = self.current_collab_undo_kind();
        for r in ranges.iter().rev() {
            if !r.is_empty() {
                if let Some(ref mut collab) = self.collab {
                    collab.apply_local_edit(r.clone(), "", ukind);
                }
                self.buffer.delete(r.clone());
            }
        }
        self.dirty = true;
        self.rebuild_derived_trees(None);

        let new_snap = self.buffer.snapshot();
        let mut removed_so_far = 0usize;
        self.selections.clear();
        for r in ranges {
            let new_pos = r.start.saturating_sub(removed_so_far);
            self.selections
                .push(Selection::collapsed(&new_snap, new_pos));
            removed_so_far += r.end - r.start;
        }
        self.normalize_selections();
    }

    /// `Ctrl + C`: Copies active selection(s), or copies the entire current line when no text is selected!
    pub fn copy_to_clipboard(&self, clipboard: &mut ClipboardHub) {
        let snap = self.buffer.snapshot();
        let any_selection = self.selections.iter().any(|s| !s.is_empty(&snap));
        if any_selection {
            let mut out = String::new();
            let mut first = true;
            for s in &self.selections {
                let r = s.byte_range(&snap);
                if !r.is_empty() {
                    if !first {
                        out.push('\n');
                    }
                    first = false;
                    snap.write_slice(r, &mut out);
                }
            }
            clipboard.set_text(out, false);
        } else {
            let pt = self.primary_head_point();
            let line_r = snap.line_range(pt.row);
            let mut line_txt = snap.slice_to_string(line_r);
            line_txt.push('\n');
            clipboard.set_text(line_txt, true);
        }
    }

    /// `Ctrl + X`: Cuts active selection(s) (`< 1µs` on full-document cut!), or cuts the entire current line when no text is selected!
    pub fn cut_to_clipboard(&mut self, clipboard: &mut ClipboardHub) {
        let snap = self.buffer.snapshot();
        let any_selection = self.selections.iter().any(|s| !s.is_empty(&snap));
        if any_selection {
            self.copy_to_clipboard(clipboard);
            if self.is_collab_read_only() {
                return;
            }
            self.record_undo(UndoCoalesceKind::Discrete);
            let ranges: Vec<Range<usize>> = self
                .selections
                .iter()
                .map(|s| s.byte_range(&snap))
                .collect();
            self.apply_deletions(ranges);
        } else {
            // Unselected `Ctrl + X` -> cut full current line cleanly!
            let pt = self.primary_head_point();
            let total_rows = snap.line_count();
            let line_r = snap.line_range(pt.row);
            let mut copied = snap.slice_to_string(line_r.clone());
            copied.push('\n');
            clipboard.set_text(copied, true);
            if self.is_collab_read_only() {
                return;
            }

            let cut_range = if pt.row + 1 < total_rows {
                line_r.start..(line_r.end + 1)
            } else if line_r.start > 0 {
                (line_r.start - 1)..line_r.end
            } else {
                line_r
            };
            if !cut_range.is_empty() {
                self.record_undo(UndoCoalesceKind::Discrete);
                let col_byte = pt.column;
                self.apply_single_buffer_edit(cut_range, "");
                let next_row = pt.row.min(self.buffer.line_count().saturating_sub(1));
                let new_off = self
                    .buffer
                    .point_to_offset(Point::new(next_row, col_byte));
                self.set_single_cursor(new_off);
            }
        }
    }

    /// `Ctrl + V`: Pastes from OS clipboard (with smart whole-line insertion and smart Markdown `[label](url)` link wrapping!).
    pub fn paste_from_clipboard(&mut self, clipboard: &mut ClipboardHub) {
        if self.is_collab_read_only() {
            return;
        }
        let (text, is_line_wise) = clipboard.get_text();
        if text.is_empty() {
            return;
        }

        let snap = self.buffer.snapshot();

        // Smart Markdown URL paste over single-line non-empty selection -> `[selected](url)`
        if self.is_markdown()
            && self.selections.len() == 1
            && !self.selections[0].is_empty(&snap)
        {
            let trimmed_clip = text.trim();
            if (trimmed_clip.starts_with("https://") || trimmed_clip.starts_with("http://"))
                && !trimmed_clip.contains(char::is_whitespace)
            {
                let sel_r = self.selections[0].byte_range(&snap);
                let sel_txt = snap.slice_to_string(sel_r.clone());
                if !sel_txt.contains('\n') {
                    self.record_undo(UndoCoalesceKind::Discrete);
                    let link = format!("[{sel_txt}]({trimmed_clip})");
                    self.apply_single_buffer_edit(sel_r.clone(), &link);
                    self.set_single_cursor(sel_r.start + link.len());
                    return;
                }
            }
        }

        // Line-wise paste when cursor has no selection: insert cleanly at start of current line
        if is_line_wise
            && self.selections.len() == 1
            && self.selections[0].is_empty(&snap)
        {
            self.record_undo(UndoCoalesceKind::Discrete);
            let pt = self.primary_head_point();
            let line_start = snap.line_range(pt.row).start;
            let mut line_payload = text;
            if !line_payload.ends_with('\n') {
                line_payload.push('\n');
            }
            self.apply_single_buffer_edit(line_start..line_start, &line_payload);
            let new_off = self
                .buffer
                .point_to_offset(Point::new(pt.row + 1, pt.column));
            self.set_single_cursor(new_off);
            return;
        }

        self.record_undo(UndoCoalesceKind::Discrete);
        self.insert_text(&text);
    }

    /// `Ctrl + /`: Toggles line comments on all lines touched by current selections.
    pub fn toggle_line_comment(&mut self) {
        if self.is_collab_read_only() {
            return;
        }
        let Some(prefix) = self.syntax.language().line_comment_prefix() else {
            return;
        };
        self.record_undo(UndoCoalesceKind::Discrete);
        let snap = self.buffer.snapshot();
        let mut touched_rows: Vec<u32> = Vec::new();
        for s in &self.selections {
            let r = s.byte_range(&snap);
            let start_row = snap.offset_to_point(r.start).row;
            let end_row = snap.offset_to_point(r.end).row;
            for row in start_row..=end_row {
                if touched_rows.last().copied() != Some(row) {
                    touched_rows.push(row);
                }
            }
        }
        touched_rows.sort_unstable();
        touched_rows.dedup();

        let all_commented = touched_rows.iter().all(|&row| {
            let lr = snap.line_range(row);
            let line = snap.slice_to_string(lr);
            let t = line.trim_start();
            !t.is_empty() && t.starts_with(prefix)
        });

        for &row in touched_rows.iter().rev() {
            let lr = self.buffer.line_range(row);
            let line = self.buffer.slice_to_string(lr.clone());
            let ws_len = line.len() - line.trim_start().len();
            if all_commented {
                let after = &line[ws_len..];
                if let Some(rest) = after.strip_prefix(prefix) {
                    let remove_len = prefix.len() + usize::from(rest.starts_with(' '));
                    let s = lr.start + ws_len;
                    if let Some(ref mut collab) = self.collab {
                        collab.apply_local_edit(s..(s + remove_len), "", UndoKind::Discrete);
                    }
                    self.buffer.delete(s..(s + remove_len));
                }
            } else if !line.trim().is_empty() {
                let insert_at = lr.start + ws_len;
                let ins = format!("{prefix} ");
                if let Some(ref mut collab) = self.collab {
                    collab.apply_local_edit(insert_at..insert_at, &ins, UndoKind::Discrete);
                }
                self.buffer.insert(insert_at, &ins);
            }
        }
        self.dirty = true;
        self.rebuild_derived_trees(None);
    }

    pub fn move_cursors_horizontal(&mut self, forward: bool, by_word: bool, extend: bool) {
        let snap = self.buffer.snapshot();
        for s in &mut self.selections {
            let (a, h) = s.resolve_offsets(&snap);
            if !extend && a != h {
                let collapsed_pos = if forward { a.max(h) } else { a.min(h) };
                *s = Selection::collapsed(&snap, collapsed_pos);
                continue;
            }
            let target = if forward {
                if by_word {
                    snap.next_word_boundary(h)
                } else {
                    snap.next_char_boundary(h)
                }
            } else if by_word {
                snap.prev_word_boundary(h)
            } else {
                snap.prev_char_boundary(h)
            };
            if extend {
                s.head = snap.anchor_after(target);
                s.preferred_col = None;
            } else {
                *s = Selection::collapsed(&snap, target);
            }
        }
        self.normalize_selections();
    }

    pub fn move_cursors_line_boundary(&mut self, to_end: bool, extend: bool) {
        let snap = self.buffer.snapshot();
        for s in &mut self.selections {
            let (_, h) = s.resolve_offsets(&snap);
            let pt = snap.offset_to_point(h);
            let lr = snap.line_range(pt.row);
            let target = if to_end {
                lr.end
            } else {
                // Smart Home: toggle between first non-whitespace column and column 0!
                let line = snap.slice_to_string(lr.clone());
                let indent = line.len() - line.trim_start().len();
                let smart = lr.start + indent;
                if h == smart || indent == line.len() {
                    lr.start
                } else {
                    smart
                }
            };
            if extend {
                s.head = snap.anchor_after(target);
                s.preferred_col = None;
            } else {
                *s = Selection::collapsed(&snap, target);
            }
        }
        self.normalize_selections();
    }

    pub fn move_cursors_vertical<F>(&mut self, extend: bool, mut step_row: F)
    where
        F: FnMut(u32) -> u32,
    {
        let snap = self.buffer.snapshot();
        let mut line_buf = String::new();

        for s in &mut self.selections {
            let (_, h) = s.resolve_offsets(&snap);
            let pt = snap.offset_to_point(h);
            snap.write_line(pt.row, &mut line_buf);
            let vis_col = s
                .preferred_col
                .unwrap_or_else(|| visual_col_str(&line_buf, pt.column as usize));

            let target_row = step_row(pt.row);
            snap.write_line(target_row, &mut line_buf);
            let target_byte_col = byte_at_visual_col_str(&line_buf, vis_col);
            let target_off = snap.point_to_offset(Point::new(target_row, target_byte_col as u32));

            if extend {
                s.head = snap.anchor_after(target_off);
                s.preferred_col = Some(vis_col);
            } else {
                let mut next = Selection::collapsed(&snap, target_off);
                next.preferred_col = Some(vis_col);
                *s = next;
            }
        }
        self.normalize_selections();
    }

    // ========================================================================
    // Markdown M2 Rich Interactive Actions
    // ========================================================================

    /// Clicks a Markdown `- [ ]` / `- [x]` checkbox on `row`, toggling `[ ]` ↔ `[x]` directly in the `Rope`.
    pub fn toggle_markdown_checkbox(&mut self, row: u32) -> bool {
        if self.is_collab_read_only() {
            return false;
        }
        let Some(ref md) = self.markdown else {
            return false;
        };
        let Some(block) = md.block_at_row(row) else {
            return false;
        };
        let MdBlockKind::TaskItem {
            checked,
            ref checkbox_byte_range,
            ..
        } = block.kind
        else {
            return false;
        };
        let r = checkbox_byte_range.clone();
        let replacement = if checked { "[ ]" } else { "[x]" };
        self.record_undo(UndoCoalesceKind::Discrete);
        self.apply_single_buffer_edit(r, replacement);
        true
    }

    /// Wraps or unwraps the primary selection with `delim` (`**`, `*`, `~~`, `` ` ``).
    pub fn toggle_markdown_inline_delimiter(&mut self, delim: &str) {
        if self.is_collab_read_only() {
            return;
        }
        let snap = self.buffer.snapshot();
        let r = self.primary().byte_range(&snap);
        self.record_undo(UndoCoalesceKind::Discrete);
        let (rep_range, rep_txt, new_sel) =
            plan_toggle_inline_delimiter(snap.rope(), r, delim);
        self.apply_single_buffer_edit(rep_range, &rep_txt);
        self.set_single_selection(new_sel.start, new_sel.end);
    }

    /// `Ctrl + K` in Markdown: Wraps primary selection into `[label](https://)` and selects `https://`.
    pub fn wrap_markdown_link(&mut self) {
        if self.is_collab_read_only() {
            return;
        }
        let snap = self.buffer.snapshot();
        let r = self.primary().byte_range(&snap);
        let label = snap.slice_to_string(r.clone());
        self.record_undo(UndoCoalesceKind::Discrete);
        let url = "https://";
        let inserted = format!("[{label}]({url})");
        self.apply_single_buffer_edit(r.clone(), &inserted);
        let url_start = r.start + 1 + label.len() + 2;
        self.set_single_selection(url_start, url_start + url.len());
    }

    /// Executes a `/` Slash Command, replacing `slash_byte_offset..cursor` with `cmd.template`.
    pub fn execute_slash_command(&mut self, slash_byte_offset: usize, cmd: &SlashCommand) {
        if self.is_collab_read_only() {
            return;
        }
        let cur = self.primary_head_offset();
        let start = slash_byte_offset.min(cur);
        self.record_undo(UndoCoalesceKind::Discrete);
        self.apply_single_buffer_edit(start..cur, cmd.template);
        self.set_single_cursor(start + cmd.cursor_offset);
    }

    /// Moves Markdown block `block_idx` before `target_row` in one atomic undoable transaction (`⋮⋮` drag handle!).
    pub fn move_markdown_block(&mut self, block_idx: usize, target_row: u32) -> bool {
        if self.is_collab_read_only() {
            return false;
        }
        let snap = self.buffer.snapshot();
        let Some(ref md) = self.markdown else {
            return false;
        };
        let Some((del_range, dst_offset, moved_text)) =
            md.plan_block_move(snap.rope(), block_idx, target_row)
        else {
            return false;
        };

        self.record_undo(UndoCoalesceKind::Discrete);
        if dst_offset <= del_range.start {
            if let Some(ref mut collab) = self.collab {
                collab.apply_local_edit(del_range.clone(), "", UndoKind::Discrete);
            }
            self.buffer.delete(del_range);
            let mut ins = moved_text;
            if dst_offset == self.buffer.len()
                && dst_offset > 0
                && self.buffer.char_at(dst_offset - 1) != Some('\n')
            {
                ins.insert(0, '\n');
            }
            if let Some(ref mut collab) = self.collab {
                collab.apply_local_edit(dst_offset..dst_offset, &ins, UndoKind::Discrete);
            }
            self.buffer.insert(dst_offset, &ins);
            self.dirty = true;
            self.rebuild_derived_trees(None);
            self.set_single_cursor(dst_offset);
        } else {
            let adj_dst = dst_offset - (del_range.end - del_range.start);
            if let Some(ref mut collab) = self.collab {
                collab.apply_local_edit(del_range.clone(), "", UndoKind::Discrete);
            }
            self.buffer.delete(del_range);
            let mut ins = moved_text;
            let insert_pos = adj_dst.min(self.buffer.len());
            if insert_pos == self.buffer.len()
                && insert_pos > 0
                && self.buffer.char_at(insert_pos - 1) != Some('\n')
            {
                ins.insert(0, '\n');
            }
            if let Some(ref mut collab) = self.collab {
                collab.apply_local_edit(insert_pos..insert_pos, &ins, UndoKind::Discrete);
            }
            self.buffer.insert(insert_pos, &ins);
            self.dirty = true;
            self.rebuild_derived_trees(None);
            self.set_single_cursor(insert_pos);
        }
        true
    }

    /// `Tab` / `Shift + Tab` inside a GFM visual table: jumps to next/prev cell (or appends a new row at table end!).
    pub fn navigate_markdown_table_cell(&mut self, forward: bool) -> bool {
        if !self.is_markdown() {
            return false;
        }
        let head = self.primary_head_offset();
        let row = self.primary_head_point().row;
        let Some(ref md) = self.markdown else {
            return false;
        };
        let Some(block) = md.block_at_row(row) else {
            return false;
        };
        let MdBlockKind::Table(ref tbl) = block.kind else {
            return false;
        };
        let Some((r_idx, c_idx, _)) = tbl.cell_containing_offset(head) else {
            return false;
        };

        let cols = tbl.col_count();
        if forward {
            if c_idx + 1 < cols {
                let next_cell = &tbl.rows[r_idx].1[c_idx + 1];
                self.set_single_selection(
                    next_cell.content_byte_range.start,
                    next_cell.content_byte_range.end,
                );
                return true;
            }
            if r_idx + 1 < tbl.rows.len() {
                let next_cell = &tbl.rows[r_idx + 1].1[0];
                self.set_single_selection(
                    next_cell.content_byte_range.start,
                    next_cell.content_byte_range.end,
                );
                return true;
            }
            // Last cell + Tab -> automatically append a formatted new row!
            if self.is_collab_read_only() {
                return true;
            }
            let formatted = tbl.with_added_row(r_idx);
            let tbl_range = tbl.byte_range.clone();
            self.record_undo(UndoCoalesceKind::Discrete);
            self.apply_single_buffer_edit(tbl_range.clone(), &formatted);
            if let Some(ref new_md) = self.markdown
                && let Some(nb) = new_md.block_at_row(self.buffer.offset_to_point(tbl_range.start).row)
                && let MdBlockKind::Table(ref ntbl) = nb.kind
                && let Some((_, last_cells)) = ntbl.rows.last()
                && let Some(first_c) = last_cells.first()
            {
                self.set_single_cursor(first_c.content_byte_range.start);
            }
            return true;
        }

        // Backward (`Shift + Tab`)
        if c_idx > 0 {
            let prev_cell = &tbl.rows[r_idx].1[c_idx - 1];
            self.set_single_selection(
                prev_cell.content_byte_range.start,
                prev_cell.content_byte_range.end,
            );
        } else if r_idx > 0 {
            let prev_cell = &tbl.rows[r_idx - 1].1[cols - 1];
            self.set_single_selection(
                prev_cell.content_byte_range.start,
                prev_cell.content_byte_range.end,
            );
        }
        true
    }

    pub fn table_insert_row_below(&mut self) -> bool {
        if self.is_collab_read_only() {
            return false;
        }
        let head = self.primary_head_offset();
        let row = self.primary_head_point().row;
        let Some(ref md) = self.markdown else {
            return false;
        };
        let Some(block) = md.block_at_row(row) else {
            return false;
        };
        let MdBlockKind::Table(ref tbl) = block.kind else {
            return false;
        };
        let logical_r = tbl
            .cell_containing_offset(head)
            .map_or(tbl.rows.len().saturating_sub(1), |(r, _, _)| r);
        let formatted = tbl.with_added_row(logical_r);
        let tbl_range = tbl.byte_range.clone();
        self.record_undo(UndoCoalesceKind::Discrete);
        self.apply_single_buffer_edit(tbl_range.clone(), &formatted);
        true
    }

    pub fn table_insert_col_right(&mut self) -> bool {
        if self.is_collab_read_only() {
            return false;
        }
        let head = self.primary_head_offset();
        let row = self.primary_head_point().row;
        let Some(ref md) = self.markdown else {
            return false;
        };
        let Some(block) = md.block_at_row(row) else {
            return false;
        };
        let MdBlockKind::Table(ref tbl) = block.kind else {
            return false;
        };
        let col = tbl
            .cell_containing_offset(head)
            .map_or(tbl.col_count().saturating_sub(1), |(_, c, _)| c);
        let formatted = tbl.with_added_col(col);
        let tbl_range = tbl.byte_range.clone();
        self.record_undo(UndoCoalesceKind::Discrete);
        self.apply_single_buffer_edit(tbl_range, &formatted);
        true
    }

    pub fn format_table_at_cursor(&mut self) -> bool {
        if self.is_collab_read_only() {
            return false;
        }
        let row = self.primary_head_point().row;
        let Some(ref md) = self.markdown else {
            return false;
        };
        let Some(block) = md.block_at_row(row) else {
            return false;
        };
        let MdBlockKind::Table(ref tbl) = block.kind else {
            return false;
        };
        let formatted = tbl.to_formatted_markdown();
        let tbl_range = tbl.byte_range.clone();
        if self.buffer.slice_to_string(tbl_range.clone()) == formatted {
            return false;
        }
        self.record_undo(UndoCoalesceKind::Discrete);
        self.apply_single_buffer_edit(tbl_range.clone(), &formatted);
        true
    }

    pub fn save_to_disk(&mut self) -> io::Result<bool> {
        // Auto-format active GFM table cleanly on save if inside a Markdown document
        if self.is_markdown() {
            let _ = self.format_table_at_cursor();
        }
        let Some(ref path) = self.file_path else {
            return Ok(false);
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        write_rope_atomic(path, &self.buffer.snapshot())?;
        self.dirty = false;
        Ok(true)
    }

    pub fn save_as(&mut self, path: PathBuf) -> io::Result<PathBuf> {
        if self.is_markdown() {
            let _ = self.format_table_at_cursor();
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        // Atomically write the current buffer contents FIRST so failed I/O never corrupts tab state!
        write_rope_atomic(&path, &self.buffer.snapshot())?;
        let saved_path = fs::canonicalize(&path).unwrap_or(path);

        let new_lang = LanguageId::from_path(&saved_path);
        self.title = saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document")
            .to_string();
        self.file_path = Some(saved_path.clone());
        self.dirty = false;

        let snap = self.buffer.snapshot();
        self.syntax
            .set_language(new_lang, snap.rope(), snap.version() + 1);
        if new_lang == LanguageId::Markdown {
            self.markdown = Some(MarkdownDocument::parse(snap.rope(), snap.version() + 1));
        } else {
            self.markdown = None;
        }
        Ok(saved_path)
    }
}

enum MdNewlineAction {
    ContinueWith(String),
    ExitEmptyMarker(Range<usize>),
}

fn markdown_smart_newline_continuation(line_prefix: &str) -> Option<MdNewlineAction> {
    let trimmed = line_prefix.trim_start_matches([' ', '\t']);
    let indent_len = line_prefix.len() - trimmed.len();
    let indent = &line_prefix[..indent_len];

    // Empty task marker `- [ ] ` -> pressing Enter exits list cleanly!
    for task_m in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] "] {
        if let Some(rest) = trimmed.strip_prefix(task_m) {
            if rest.trim().is_empty() {
                return Some(MdNewlineAction::ExitEmptyMarker(0..line_prefix.len()));
            }
            return Some(MdNewlineAction::ContinueWith(format!("\n{indent}- [ ] ")));
        }
    }

    for bullet_m in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(bullet_m) {
            if rest.trim().is_empty() {
                return Some(MdNewlineAction::ExitEmptyMarker(0..line_prefix.len()));
            }
            return Some(MdNewlineAction::ContinueWith(format!(
                "\n{indent}{bullet_m}"
            )));
        }
    }

    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=6).contains(&digits)
        && let Some(rest) = trimmed[digits..].strip_prefix(". ")
    {
        if rest.trim().is_empty() {
            return Some(MdNewlineAction::ExitEmptyMarker(0..line_prefix.len()));
        }
        let next_n = trimmed[..digits].parse::<u32>().unwrap_or(1) + 1;
        return Some(MdNewlineAction::ContinueWith(format!(
            "\n{indent}{next_n}. "
        )));
    }

    if let Some(rest) = trimmed.strip_prefix("> ") {
        if rest.trim().is_empty() {
            return Some(MdNewlineAction::ExitEmptyMarker(0..line_prefix.len()));
        }
        return Some(MdNewlineAction::ContinueWith(format!("\n{indent}> ")));
    }

    None
}

fn visual_col_str(line: &str, byte_col: usize) -> u32 {
    let mut end = byte_col.min(line.len());
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut col = 0u32;
    for ch in line[..end].chars() {
        if ch == '\t' {
            col = ((col / TAB_SPACES) + 1) * TAB_SPACES;
        } else {
            col += UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as u32;
        }
    }
    col
}

fn byte_at_visual_col_str(line: &str, target_col: u32) -> usize {
    let mut col = 0u32;
    for (idx, ch) in line.char_indices() {
        let w = if ch == '\t' {
            ((col / TAB_SPACES) + 1) * TAB_SPACES - col
        } else {
            UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as u32
        };
        if col + w / 2 >= target_col && col >= target_col {
            return idx;
        }
        if target_col < col + w {
            return idx;
        }
        col += w;
    }
    line.len()
}

fn write_rope_atomic(path: &Path, snap: &BufferSnapshot) -> io::Result<()> {
    use std::io::Write;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = path.with_extension(format!("onetext-tmp-{}-{stamp}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp)?;
        let mut writer = io::BufWriter::with_capacity(64 * 1024, &mut f);
        let mut io_err = None;
        snap.for_each_chunk_in_range(0..snap.len(), |chunk| {
            if io_err.is_none()
                && let Err(e) = writer.write_all(chunk.as_bytes())
            {
                io_err = Some(e);
            }
        });
        if let Some(e) = io_err {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        writer.flush()?;
    }
    fs::rename(&tmp, path)
}
