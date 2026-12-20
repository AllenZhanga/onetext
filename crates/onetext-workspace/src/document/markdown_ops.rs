//! Rich GFM Markdown interactive mutations (checkboxes, inline delimiters, links, slash commands, block drag, tables).

use std::ops::Range;

use onetext_crdt::UndoKind;
use onetext_markdown::{MdBlockKind, SlashCommand, plan_toggle_inline_delimiter};

use super::{Document, UndoCoalesceKind};

impl Document {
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
}

pub(super) enum MdNewlineAction {
    ContinueWith(String),
    ExitEmptyMarker(Range<usize>),
}

pub(super) fn markdown_smart_newline_continuation(line_prefix: &str) -> Option<MdNewlineAction> {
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
