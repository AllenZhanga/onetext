//! Pure standard Markdown (GFM + Callout) AST block analyzer, inline syntax-hiding run mapper,
//! `/` slash commands, visual GFM table engine, and block drag-and-drop transforms.

mod inline;
mod layout;
mod mermaid;
mod slash_and_table;

use std::ops::Range;

use onetext_rope::Rope;
use onetext_syntax::LanguageId;
use unicode_width::UnicodeWidthStr;

pub use inline::{InlineRun, InlineStyle, format_latex_readable, parse_inline_runs};
pub use layout::{
    WrappedRunSegment, WrappedVisualLine, compute_table_column_widths, inline_pill_extra_px,
    wrap_inline_runs,
};
pub use mermaid::{
    MermaidDiagramKind, MermaidEdgePath, MermaidEdgeStyle, MermaidLayout, MermaidLifeline,
    MermaidNodeBox, MermaidNodeShape, MermaidSubgraphBox, parse_and_layout_mermaid,
};
pub use slash_and_table::{
    GfmTable, SLASH_COMMANDS, SlashCommand, TableAlign, TableCell, filter_slash_commands,
};
use slash_and_table::{is_table_pipe_line, parse_table_row_cells, parse_table_separator};

/// GitHub / Obsidian / Feishu Callout semantic variants (`> [!NOTE]` etc.).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag.trim().to_ascii_uppercase().as_str() {
            "NOTE" | "INFO" | "ABSTRACT" | "SUMMARY" | "TLDR" | "TODO" | "QUOTE" => {
                Some(Self::Note)
            }
            "TIP" | "HINT" | "SUCCESS" | "DONE" | "CHECK" => Some(Self::Tip),
            "IMPORTANT" | "EXAMPLE" => Some(Self::Important),
            "WARNING" | "WARN" | "QUESTION" | "HELP" | "FAQ" => Some(Self::Warning),
            "CAUTION" | "DANGER" | "ERROR" | "BUG" | "FAILURE" | "FAIL" => Some(Self::Caution),
            _ => None,
        }
    }

    pub const fn accent_hex(self) -> u32 {
        match self {
            Self::Note => 0x38BDF8,
            Self::Tip => 0x34D399,
            Self::Important => 0xA78BFA,
            Self::Warning => 0xFBBF24,
            Self::Caution => 0xF87171,
        }
    }

    pub const fn bg_hex(self) -> u32 {
        match self {
            Self::Note => 0x132337,
            Self::Tip => 0x112924,
            Self::Important => 0x1F1A36,
            Self::Warning => 0x2B2212,
            Self::Caution => 0x2D161B,
        }
    }

    pub const fn default_title(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }
}

/// Structural block categories in a pure Markdown document.
#[derive(Clone, Debug, PartialEq)]
pub enum MdBlockKind {
    Blank,
    Frontmatter,
    MathBlock {
        closed: bool,
    },
    Heading {
        level: u8,
        content_byte_offset: usize,
    },
    TaskItem {
        indent_cols: u32,
        checked: bool,
        /// Exact 3-byte `[ ]` or `[x]` span in the document so a single mouse click toggles it.
        checkbox_byte_range: Range<usize>,
        content_byte_offset: usize,
    },
    BulletItem {
        indent_cols: u32,
        content_byte_offset: usize,
    },
    OrderedItem {
        indent_cols: u32,
        ordinal: u32,
        content_byte_offset: usize,
    },
    Callout {
        kind: CalloutKind,
        title: String,
    },
    BlockQuote,
    CodeFence {
        language_tag: String,
        language_id: LanguageId,
        closed: bool,
        mermaid: Option<Box<MermaidLayout>>,
    },
    Table(Box<GfmTable>),
    HorizontalRule,
    Image {
        alt: String,
        url: String,
    },
    Paragraph,
}

/// Contiguous structural block spanning `row_range` (`start_row..end_row` exclusive) and `byte_range`.
#[derive(Clone, Debug, PartialEq)]
pub struct MdBlock {
    pub index: usize,
    pub row_range: Range<u32>,
    pub byte_range: Range<usize>,
    pub kind: MdBlockKind,
}

/// Complete block-level projection of a Markdown [`Rope`], rebuilt incrementally on version changes.
#[derive(Clone, Debug, Default)]
pub struct MarkdownDocument {
    version: u64,
    blocks: Vec<MdBlock>,
    /// Fast `O(1)` lookup from buffer `row` -> `blocks[idx]`.
    row_to_block: Vec<u32>,
}

impl MarkdownDocument {
    pub fn parse(rope: &Rope, version: u64) -> Self {
        // Single contiguous string + SIMD `memchr` line slicing eliminates `N` per-line heap allocations
        // and `2N` tree descents, accelerating 10,000-line Markdown parses by ~15x (< 150µs).
        let full_text = rope.to_string();
        let raw_bytes = full_text.as_bytes();
        let approx_rows = rope.line_count() as usize;
        let mut line_ranges: Vec<Range<usize>> = Vec::with_capacity(approx_rows);
        let mut line_start = 0usize;
        for nl in memchr::memchr_iter(b'\n', raw_bytes) {
            let end = if nl > line_start && raw_bytes[nl - 1] == b'\r' {
                nl - 1
            } else {
                nl
            };
            line_ranges.push(line_start..end);
            line_start = nl + 1;
        }
        line_ranges.push(line_start..raw_bytes.len());

        let total_rows = line_ranges.len();
        let mut blocks = Vec::with_capacity(total_rows / 2 + 4);
        let mut row_to_block = vec![0u32; total_rows];
        let mut r = 0u32;

        while (r as usize) < total_rows {
            let idx = blocks.len();
            let line_range = line_ranges[r as usize].clone();
            let line_text = &full_text[line_range.clone()];
            let trimmed = line_text.trim();

            // 0. YAML Frontmatter (`---` on row 0 closed by `---` or `...` within 128 lines)
            if r == 0 && trimmed == "---" {
                let limit = total_rows.min(128);
                let mut close_r = None;
                for check_r in 1..limit {
                    let ct = full_text[line_ranges[check_r].clone()].trim();
                    if ct == "---" || ct == "..." {
                        close_r = Some(check_r as u32);
                        break;
                    }
                }
                if let Some(cr) = close_r {
                    let end_r = cr + 1;
                    let end_b = line_ranges[cr as usize].end;
                    for slot in &mut row_to_block[0..end_r as usize] {
                        *slot = idx as u32;
                    }
                    blocks.push(MdBlock {
                        index: idx,
                        row_range: 0..end_r,
                        byte_range: line_range.start..end_b,
                        kind: MdBlockKind::Frontmatter,
                    });
                    r = end_r;
                    continue;
                }
            }

            // 1. Blank line
            if trimmed.is_empty() {
                row_to_block[r as usize] = idx as u32;
                blocks.push(MdBlock {
                    index: idx,
                    row_range: r..(r + 1),
                    byte_range: line_range,
                    kind: MdBlockKind::Blank,
                });
                r += 1;
                continue;
            }

            // 1b. Display Math Block (`$$...$$` single-line or multi-line `$$\n...\n$$`)
            if trimmed.starts_with("$$") {
                if trimmed.len() > 4 && trimmed.ends_with("$$") {
                    row_to_block[r as usize] = idx as u32;
                    blocks.push(MdBlock {
                        index: idx,
                        row_range: r..(r + 1),
                        byte_range: line_range,
                        kind: MdBlockKind::MathBlock { closed: true },
                    });
                    r += 1;
                    continue;
                }
                if trimmed == "$$" {
                    let start_r = r;
                    let start_b = line_range.start;
                    let mut end_b = line_range.end;
                    let mut closed = false;
                    r += 1;
                    while (r as usize) < total_rows {
                        let lr = &line_ranges[r as usize];
                        let lt = full_text[lr.clone()].trim();
                        end_b = lr.end;
                        if lt == "$$" {
                            closed = true;
                            r += 1;
                            break;
                        }
                        r += 1;
                    }
                    for slot in &mut row_to_block[start_r as usize..r as usize] {
                        *slot = idx as u32;
                    }
                    blocks.push(MdBlock {
                        index: idx,
                        row_range: start_r..r,
                        byte_range: start_b..end_b,
                        kind: MdBlockKind::MathBlock { closed },
                    });
                    continue;
                }
            }

            // 2. Fenced Code Block (``` or ~~~)
            if let Some((fence_char, fence_len, tag)) = parse_fence_open(line_text) {
                let start_r = r;
                let start_b = line_range.start;
                let mut end_b = line_range.end;
                let body_start_r = (r + 1) as usize;
                let mut body_end_r = body_start_r;
                let mut closed = false;
                r += 1;
                while (r as usize) < total_rows {
                    let lr = &line_ranges[r as usize];
                    let lt = &full_text[lr.clone()];
                    end_b = lr.end;
                    if is_fence_close(lt, fence_char, fence_len) {
                        closed = true;
                        body_end_r = r as usize;
                        r += 1;
                        break;
                    }
                    r += 1;
                    body_end_r = r as usize;
                }
                for slot in &mut row_to_block[start_r as usize..r as usize] {
                    *slot = idx as u32;
                }
                let lang_id = LanguageId::from_tag(&tag).unwrap_or(LanguageId::PlainText);
                let mermaid = if lang_id == LanguageId::Mermaid && body_start_r < body_end_r {
                    let body_s = line_ranges[body_start_r].start;
                    let body_e = line_ranges[body_end_r - 1].end;
                    parse_and_layout_mermaid(&full_text[body_s..body_e]).map(Box::new)
                } else {
                    None
                };
                blocks.push(MdBlock {
                    index: idx,
                    row_range: start_r..r,
                    byte_range: start_b..end_b,
                    kind: MdBlockKind::CodeFence {
                        language_tag: tag,
                        language_id: lang_id,
                        closed,
                        mermaid,
                    },
                });
                continue;
            }

            // 3. GFM Pipe Table (header row + separator row + 0..N data rows)
            if (r as usize + 1) < total_rows
                && is_table_pipe_line(line_text)
                && let Some(alignments) =
                    parse_table_separator(&full_text[line_ranges[r as usize + 1].clone()])
            {
                let start_r = r;
                let sep_r = r + 1;
                let col_count = alignments.len();
                let start_b = line_range.start;
                let mut end_b = line_ranges[sep_r as usize].end;

                let mut table_rows = Vec::new();
                table_rows.push((
                    start_r,
                    parse_table_row_cells(line_text, line_range.start, col_count),
                ));

                r += 2;
                while (r as usize) < total_rows
                    && is_table_pipe_line(&full_text[line_ranges[r as usize].clone()])
                {
                    let lr = &line_ranges[r as usize];
                    let lt = &full_text[lr.clone()];
                    end_b = lr.end;
                    table_rows.push((r, parse_table_row_cells(lt, lr.start, col_count)));
                    r += 1;
                }

                let mut col_display_widths = vec![4usize; col_count];
                for (_, cells) in &table_rows {
                    for (ci, cell) in cells.iter().enumerate() {
                        let runs = parse_inline_runs(&cell.text, 0, false);
                        let mut max_line_w = 0usize;
                        let mut cur_w = 0usize;
                        for run in &runs {
                            if run.style.hard_break {
                                max_line_w = max_line_w.max(cur_w);
                                cur_w = 0;
                            } else {
                                cur_w += UnicodeWidthStr::width(run.visible_text(&cell.text));
                            }
                        }
                        max_line_w = max_line_w.max(cur_w).max(4);
                        if max_line_w > col_display_widths[ci] {
                            col_display_widths[ci] = max_line_w;
                        }
                    }
                }

                for slot in &mut row_to_block[start_r as usize..r as usize] {
                    *slot = idx as u32;
                }

                let table = GfmTable {
                    start_row: start_r,
                    end_row: r,
                    separator_row: sep_r,
                    byte_range: start_b..end_b,
                    alignments,
                    col_display_widths,
                    rows: table_rows,
                };
                blocks.push(MdBlock {
                    index: idx,
                    row_range: start_r..r,
                    byte_range: start_b..end_b,
                    kind: MdBlockKind::Table(Box::new(table)),
                });
                continue;
            }

            // 4. Callout (`> [!NOTE] ...`) or BlockQuote (`> ...`)
            if trimmed.starts_with('>') {
                let start_r = r;
                let start_b = line_range.start;
                let mut end_b = line_range.end;
                let callout_header = parse_callout_header(trimmed);
                r += 1;
                while (r as usize) < total_rows
                    && full_text[line_ranges[r as usize].clone()]
                        .trim_start()
                        .starts_with('>')
                {
                    end_b = line_ranges[r as usize].end;
                    r += 1;
                }
                for slot in &mut row_to_block[start_r as usize..r as usize] {
                    *slot = idx as u32;
                }
                let kind = match callout_header {
                    Some((ck, title)) => MdBlockKind::Callout { kind: ck, title },
                    None => MdBlockKind::BlockQuote,
                };
                blocks.push(MdBlock {
                    index: idx,
                    row_range: start_r..r,
                    byte_range: start_b..end_b,
                    kind,
                });
                continue;
            }

            // 5. Horizontal Rule (`---`, `***`, `___`)
            if is_horizontal_rule(trimmed) {
                row_to_block[r as usize] = idx as u32;
                blocks.push(MdBlock {
                    index: idx,
                    row_range: r..(r + 1),
                    byte_range: line_range,
                    kind: MdBlockKind::HorizontalRule,
                });
                r += 1;
                continue;
            }

            // 6. ATX Heading (`# ` .. `###### `)
            if let Some((level, prefix_len)) = parse_atx_heading(line_text) {
                row_to_block[r as usize] = idx as u32;
                blocks.push(MdBlock {
                    index: idx,
                    row_range: r..(r + 1),
                    byte_range: line_range.clone(),
                    kind: MdBlockKind::Heading {
                        level,
                        content_byte_offset: line_range.start + prefix_len,
                    },
                });
                r += 1;
                continue;
            }

            // 7. Task Checkbox Item (`- [ ] ` / `- [x] `) or Bullet Item (`- ` / `* ` / `+ `)
            if let Some(list_kind) = parse_list_item(line_text, line_range.start) {
                row_to_block[r as usize] = idx as u32;
                blocks.push(MdBlock {
                    index: idx,
                    row_range: r..(r + 1),
                    byte_range: line_range,
                    kind: list_kind,
                });
                r += 1;
                continue;
            }

            // 8. Standalone Image (`![alt](url)`)
            if let Some((alt, url)) = parse_standalone_image(trimmed) {
                row_to_block[r as usize] = idx as u32;
                blocks.push(MdBlock {
                    index: idx,
                    row_range: r..(r + 1),
                    byte_range: line_range,
                    kind: MdBlockKind::Image { alt, url },
                });
                r += 1;
                continue;
            }

            // 9. Standard Paragraph line
            row_to_block[r as usize] = idx as u32;
            blocks.push(MdBlock {
                index: idx,
                row_range: r..(r + 1),
                byte_range: line_range,
                kind: MdBlockKind::Paragraph,
            });
            r += 1;
        }

        Self {
            version,
            blocks,
            row_to_block,
        }
    }

    #[inline]
    pub fn version(&self) -> u64 {
        self.version
    }

    #[inline]
    pub fn blocks(&self) -> &[MdBlock] {
        &self.blocks
    }

    #[inline]
    pub fn block_at_row(&self, row: u32) -> Option<&MdBlock> {
        let idx = *self.row_to_block.get(row as usize)? as usize;
        self.blocks.get(idx)
    }

    /// Computes a full-line atomic replacement `(delete_range, insert_pos, moved_text)` to drag `block_idx` before `target_row`.
    pub fn plan_block_move(
        &self,
        rope: &Rope,
        block_idx: usize,
        target_row: u32,
    ) -> Option<(Range<usize>, usize, String)> {
        let block = self.blocks.get(block_idx)?;
        if target_row >= block.row_range.start && target_row <= block.row_range.end {
            return None;
        }

        let total_rows = rope.line_count();
        let src_start = rope.line_range(block.row_range.start).start;
        let src_end = if block.row_range.end < total_rows {
            rope.line_range(block.row_range.end).start
        } else {
            rope.len()
        };

        let mut moved = rope.slice_to_string(src_start..src_end);
        if !moved.ends_with('\n') {
            moved.push('\n');
        }

        // If block was at EOF without trailing newline, also strip the preceding newline when deleting
        let actual_del_start = if block.row_range.end >= total_rows && src_start > 0 {
            src_start - 1
        } else {
            src_start
        };

        let dst_offset = if target_row >= total_rows {
            rope.len()
        } else {
            rope.line_range(target_row).start
        };

        Some((actual_del_start..src_end, dst_offset, moved))
    }
}

/// Toggles symmetric Markdown inline delimiter (`**`, `*`, `~~`, `` ` ``) around `selection` in `rope`.
/// Returns `(replace_range, replacement_string, new_inner_selection_range)`.
pub fn plan_toggle_inline_delimiter(
    rope: &Rope,
    selection: Range<usize>,
    delim: &str,
) -> (Range<usize>, String, Range<usize>) {
    let dlen = delim.len();
    let sel_text = rope.slice_to_string(selection.clone());

    // Case 1: Selection itself starts and ends with `delim`
    if sel_text.len() >= dlen * 2 && sel_text.starts_with(delim) && sel_text.ends_with(delim) {
        let stripped = sel_text[dlen..sel_text.len() - dlen].to_string();
        let new_end = selection.start + stripped.len();
        return (selection.clone(), stripped, selection.start..new_end);
    }

    // Case 2: Surrounding bytes immediately outside `selection` are `delim`
    if selection.start >= dlen && selection.end + dlen <= rope.len() {
        let before = rope.slice_to_string((selection.start - dlen)..selection.start);
        let after = rope.slice_to_string(selection.end..(selection.end + dlen));
        if before == delim && after == delim {
            let new_start = selection.start - dlen;
            let new_end = new_start + sel_text.len();
            return (
                (selection.start - dlen)..(selection.end + dlen),
                sel_text,
                new_start..new_end,
            );
        }
    }

    // Case 3: Wrap with `delim`
    let wrapped = format!("{delim}{sel_text}{delim}");
    let inner_start = selection.start + dlen;
    let inner_end = inner_start + sel_text.len();
    (selection, wrapped, inner_start..inner_end)
}

fn parse_fence_open(line: &str) -> Option<(u8, usize, String)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if indent > 3 || trimmed.len() < 3 {
        return None;
    }
    let first = trimmed.as_bytes()[0];
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    if count < 3 {
        return None;
    }
    let tag = trimmed[count..].trim();
    if first == b'`' && tag.contains('`') {
        return None;
    }
    Some((first, count, tag.to_string()))
}

fn is_fence_close(line: &str, ch: u8, min_len: usize) -> bool {
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let count = trimmed.bytes().take_while(|&b| b == ch).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn parse_callout_header(trimmed_quote: &str) -> Option<(CalloutKind, String)> {
    let after_gt = trimmed_quote.strip_prefix('>')?.trim_start();
    let after_open = after_gt.strip_prefix("[!")?;
    let close_idx = after_open.find(']')?;
    let tag = &after_open[..close_idx];
    let kind = CalloutKind::from_tag(tag)?;
    let custom_title = after_open[close_idx + 1..].trim();
    let title = if custom_title.is_empty() {
        kind.default_title().to_string()
    } else {
        custom_title.to_string()
    };
    Some((kind, title))
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    let mut marker_count = 0usize;
    for b in trimmed.bytes() {
        if b == first {
            marker_count += 1;
        } else if !b.is_ascii_whitespace() {
            return false;
        }
    }
    marker_count >= 3
}

fn parse_atx_heading(line: &str) -> Option<(u8, usize)> {
    let trimmed = line.trim_start_matches(' ');
    let lead_spaces = line.len() - trimmed.len();
    if lead_spaces > 3 {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if rest.is_empty() {
        return Some((hashes as u8, lead_spaces + hashes));
    }
    if rest.starts_with(' ') || rest.starts_with('\t') {
        let ws = rest.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
        return Some((hashes as u8, lead_spaces + hashes + ws));
    }
    None
}

fn parse_list_item(line: &str, line_abs_start: usize) -> Option<MdBlockKind> {
    let mut indent_cols = 0u32;
    let mut idx = 0usize;
    for b in line.bytes() {
        match b {
            b' ' => {
                indent_cols += 1;
                idx += 1;
            }
            b'\t' => {
                indent_cols += 4;
                idx += 1;
            }
            _ => break,
        }
    }
    let rest = &line[idx..];

    // Bullet or Task item
    if (rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ "))
        && rest.len() >= 2
    {
        let after_bullet = &rest[2..];
        if after_bullet.len() >= 4
            && matches!(
                &after_bullet.as_bytes()[..4],
                b"[ ] " | b"[x] " | b"[X] "
            )
        {
            let checked = after_bullet.as_bytes()[1] != b' ';
            let box_start = line_abs_start + idx + 2;
            return Some(MdBlockKind::TaskItem {
                indent_cols,
                checked,
                checkbox_byte_range: box_start..(box_start + 3),
                content_byte_offset: box_start + 4,
            });
        }
        return Some(MdBlockKind::BulletItem {
            indent_cols,
            content_byte_offset: line_abs_start + idx + 2,
        });
    }

    // Ordered item (`1. `, `12. `)
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=6).contains(&digits) && rest[digits..].starts_with(". ") {
        let ordinal = rest[..digits].parse::<u32>().unwrap_or(1);
        return Some(MdBlockKind::OrderedItem {
            indent_cols,
            ordinal,
            content_byte_offset: line_abs_start + idx + digits + 2,
        });
    }

    None
}

fn parse_standalone_image(trimmed: &str) -> Option<(String, String)> {
    let inner = trimmed.strip_prefix("![")?;
    let rb = inner.find("](")?;
    if !inner.ends_with(')') {
        return None;
    }
    let alt = inner[..rb].to_string();
    let url = inner[rb + 2..inner.len() - 1].trim().to_string();
    if url.is_empty() {
        return None;
    }
    Some((alt, url))
}

/// Strips leading `>` quote marker and optional single space from a blockquote/callout line, returning local byte offset.
pub fn quote_content_start_in_line(line: &str) -> usize {
    let trimmed = line.trim_start();
    let ws = line.len() - trimmed.len();
    if let Some(after) = trimmed.strip_prefix('>') {
        ws + 1 + usize::from(after.starts_with(' '))
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_callouts_tasks_fences_and_tables() {
        let md = concat!(
            "# 一级标题\n",
            "\n",
            "> [!NOTE] 核心提示\n",
            "> 支持飞书级块渲染\n",
            "\n",
            "- [ ] 未完成任务\n",
            "- [x] 已完成任务\n",
            "\n",
            "```rust\n",
            "fn demo() {}\n",
            "```\n",
            "\n",
            "| 模块 | 耗时 |\n",
            "| :--- | ---: |\n",
            "| Rope | 15us |\n",
        );
        let rope = Rope::from_str(md);
        let doc = MarkdownDocument::parse(&rope, 1);

        assert!(matches!(
            doc.block_at_row(0).unwrap().kind,
            MdBlockKind::Heading { level: 1, .. }
        ));
        assert!(matches!(
            doc.block_at_row(2).unwrap().kind,
            MdBlockKind::Callout {
                kind: CalloutKind::Note,
                ..
            }
        ));
        if let MdBlockKind::TaskItem {
            checked,
            ref checkbox_byte_range,
            ..
        } = doc.block_at_row(5).unwrap().kind
        {
            assert!(!checked);
            assert_eq!(rope.slice_to_string(checkbox_byte_range.clone()), "[ ]");
        } else {
            panic!("expected TaskItem on row 5");
        }
        assert!(matches!(
            doc.block_at_row(8).unwrap().kind,
            MdBlockKind::CodeFence {
                language_id: LanguageId::Rust,
                closed: true,
                ..
            }
        ));
        if let MdBlockKind::Table(ref tbl) = doc.block_at_row(12).unwrap().kind {
            assert_eq!(tbl.col_count(), 2);
            assert_eq!(tbl.rows.len(), 2);
            assert_eq!(tbl.rows[1].1[0].text, "Rope");
        } else {
            panic!("expected GfmTable on row 12");
        }
    }

    #[test]
    fn inline_syntax_hiding_and_toggle_wrap() {
        let line = "Hello **飞书** and `wgpu` [链接](https://a.b)!";
        let runs = parse_inline_runs(line, 0, false);
        let visible: String = runs
            .iter()
            .map(|r| &line[r.line_byte_range.clone()])
            .collect();
        assert_eq!(visible, "Hello 飞书 and wgpu 链接!");

        let mut rope = Rope::from_str("Hello world");
        let (rep, txt, sel) = plan_toggle_inline_delimiter(&rope, 6..11, "**");
        rope.replace(rep, &txt);
        assert_eq!(rope.to_string(), "Hello **world**");
        let (rep2, txt2, _) = plan_toggle_inline_delimiter(&rope, sel, "**");
        rope.replace(rep2, &txt2);
        assert_eq!(rope.to_string(), "Hello world");
    }

    #[test]
    fn slash_command_filtering_and_table_alignment() {
        let hits = filter_slash_commands("db");
        assert_eq!(hits[0].id, "todo");

        let formatted = GfmTable::format_matrix(
            &[
                vec!["模块".into(), "延迟".into()],
                vec!["OneText".into(), "130us".into()],
            ],
            &[TableAlign::Left, TableAlign::Right],
        );
        assert!(formatted.contains("| 模块    |  延迟 |"));
        assert!(formatted.contains("| OneText | 130us |"));
    }

    #[test]
    fn nested_inline_math_escapes_html_and_snake_case_safety() {
        // Bold wrapping inline code (`**`< 50ms`**`) + link wrapping bold + snake_case `_` safety
        let line = "**`< 50ms`** [**OneText**](https://example.com) foo_bar_baz ==hot== $O(n \\times m)$ \\| <br/>next";
        let runs = parse_inline_runs(line, 0, false);

        assert!(runs.iter().any(|r| r.style.bold && r.style.code && r.visible_text(line) == "< 50ms"));
        assert!(runs.iter().any(|r| r.style.bold && r.style.link_url.as_deref() == Some("https://example.com") && r.visible_text(line) == "OneText"));
        assert!(runs.iter().any(|r| !r.style.italic && r.visible_text(line).contains("foo_bar_baz")));
        assert!(runs.iter().any(|r| r.style.highlight && r.visible_text(line) == "hot"));
        assert!(runs.iter().any(|r| r.style.math && r.visible_text(line) == "O(n × m)"));
        assert!(runs.iter().any(|r| r.visible_text(line) == "|"));
        assert!(runs.iter().any(|r| r.style.hard_break));

        // Multi-backtick inline code
        let mb = "Use `` `code` `` here";
        let mb_runs = parse_inline_runs(mb, 0, false);
        assert!(mb_runs.iter().any(|r| r.style.code && r.visible_text(mb) == "`code`"));

        // Prices must NOT falsely trigger inline math
        let price = "Costs $100 and $200 today";
        let price_runs = parse_inline_runs(price, 0, false);
        assert!(!price_runs.iter().any(|r| r.style.math));

        // Multi-byte UTF-8 right after `<` must never panic
        let utf8_angle = "目标 <中文> 与 <小于50ms> 以及 <b>中文</b>";
        let utf8_runs = parse_inline_runs(utf8_angle, 0, false);
        assert!(utf8_runs.iter().any(|r| r.style.bold && r.visible_text(utf8_angle) == "中文"));
        assert!(utf8_runs.iter().any(|r| r.visible_text(utf8_angle).contains("小于50ms")));

        // Outer-pipe-optional GFM table + Frontmatter + MathBlock + Mermaid block
        let doc_src = concat!(
            "---\n",
            "title: AI Spec\n",
            "---\n",
            "\n",
            "$$\n",
            "E = mc^2\n",
            "$$\n",
            "\n",
            "A | B\n",
            "--- | ---\n",
            "1 | 2\n",
            "\n",
            "```mermaid\n",
            "flowchart LR\n",
            "    A[In] --> B[Out]\n",
            "```\n",
        );
        let rope = Rope::from_str(doc_src);
        let md = MarkdownDocument::parse(&rope, 1);
        assert!(matches!(md.block_at_row(0).unwrap().kind, MdBlockKind::Frontmatter));
        assert!(matches!(md.block_at_row(4).unwrap().kind, MdBlockKind::MathBlock { closed: true }));
        assert!(matches!(md.block_at_row(8).unwrap().kind, MdBlockKind::Table(_)));
        if let MdBlockKind::CodeFence { ref mermaid, .. } = md.block_at_row(12).unwrap().kind {
            assert!(mermaid.is_some());
        } else {
            panic!("expected CodeFence with MermaidLayout on row 12");
        }
    }

    #[test]
    fn table_column_allocation_and_cell_wrap() {
        let md = "| 阶段 | 核心交付内容 |\n| --- | --- |\n| M0 | 一段非常长的里程碑交付说明文本，需要自动换行而不截断 |\n";
        let rope = Rope::from_str(md);
        let parsed = MarkdownDocument::parse(&rope, 1);
        let Some(MdBlockKind::Table(tbl)) = parsed.block_at_row(0).map(|b| &b.kind) else {
            panic!("expected table");
        };

        let (widths, total) = compute_table_column_widths(tbl, 340.0, |s, _, _| (s.chars().count() as f32) * 10.0);
        assert!(widths[0] < widths[1]);
        assert!(total <= 341.0);

        let cell_text = &tbl.rows[1].1[1].text;
        let runs = parse_inline_runs(cell_text, 0, false);
        let wrapped = wrap_inline_runs(cell_text, &runs, (widths[1] - 24.0).max(40.0), 0.0, |s, _| (s.chars().count() as f32) * 10.0);
        assert!(wrapped.len() >= 2);
    }
}
