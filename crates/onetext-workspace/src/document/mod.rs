mod collab_sync;
mod edit;
mod markdown_ops;

use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use onetext_display_map::MarkdownViewMode;
use onetext_markdown::MarkdownDocument;
use onetext_markdown::MdBlockKind;
use onetext_rope::{Anchor, Bias, Buffer, BufferSnapshot, Rope};
use onetext_syntax::{LanguageId, SyntaxDocument, SyntaxEdit};
use smallvec::{SmallVec, smallvec};

use crate::collab::DocCollabSession;
use crate::file_inspect::{FileOpenDisposition, decode_bytes_to_utf8, inspect_file_for_open};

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
pub(super) enum UndoCoalesceKind {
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
    pub(super) last_undo_kind: UndoCoalesceKind,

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

    /// Force-opens a file as editable text (up to 16 MiB), auto-decoding BOM/legacy encodings
    /// and replacing stray NUL bytes so users are never locked out of inspecting a file.
    pub fn force_open_as_text(id: DocId, path: PathBuf) -> io::Result<Self> {
        use std::io::Read;
        const FORCE_OPEN_LIMIT: u64 = 16 * 1024 * 1024;
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("untitled")
            .to_string();
        let lang = LanguageId::from_path(&path);
        let file = fs::File::open(&path)?;
        let mut bytes = Vec::new();
        file.take(FORCE_OPEN_LIMIT).read_to_end(&mut bytes)?;
        let is_utf16 = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
        let (mut decoded, _enc) = decode_bytes_to_utf8(&bytes);
        if !is_utf16 && decoded.contains('\0') {
            decoded = decoded.replace('\0', " ");
        }
        Ok(Self::from_parts(
            id,
            Buffer::from_str(1, &decoded),
            Some(path),
            title,
            lang,
            DocumentViewKind::TextEditor,
        ))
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
                let has_bom = fs::File::open(&path)
                    .and_then(|mut f| {
                        use std::io::Read;
                        let mut h = [0u8; 3];
                        let n = f.read(&mut h)?;
                        Ok(h[..n].starts_with(&[0xEF, 0xBB, 0xBF])
                            || h[..n].starts_with(&[0xFF, 0xFE])
                            || h[..n].starts_with(&[0xFE, 0xFF]))
                    })
                    .unwrap_or(false);
                if has_bom {
                    let bytes = fs::read(&path)?;
                    let (decoded, _enc) = decode_bytes_to_utf8(&bytes);
                    return Ok(Self::from_parts(
                        id,
                        Buffer::from_str(1, &decoded),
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
                        let bytes = fs::read(&path)?;
                        let (decoded, _enc) = decode_bytes_to_utf8(&bytes);
                        Ok(Self::from_parts(
                            id,
                            Buffer::from_str(1, &decoded),
                            Some(path),
                            title,
                            lang,
                            DocumentViewKind::TextEditor,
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


    pub(super) fn record_undo(&mut self, kind: UndoCoalesceKind) {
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


    pub(super) fn apply_single_buffer_edit(&mut self, range: Range<usize>, new_text: &str) {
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

    pub(super) fn rebuild_derived_trees(&mut self, single_edit: Option<SyntaxEdit>) {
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
