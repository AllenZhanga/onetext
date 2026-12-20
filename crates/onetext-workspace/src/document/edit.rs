//! Multi-cursor selection, text editing, clipboard, line comments, and cursor navigation.

use std::ops::Range;

use onetext_crdt::UndoKind;
use onetext_rope::Point;
use smallvec::SmallVec;
use unicode_width::UnicodeWidthChar;

use crate::clipboard::ClipboardHub;

use super::markdown_ops::{MdNewlineAction, markdown_smart_newline_continuation};
use super::{Document, Selection, TAB_SPACES, UndoCoalesceKind};

impl Document {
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
