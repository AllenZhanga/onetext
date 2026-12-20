use unicode_width::UnicodeWidthStr;

/// Supported `/` Slash Commands in Live Markdown Mode (searchable by English, Chinese, or Pinyin initials).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlashCommand {
    pub id: &'static str,
    pub label: &'static str,
    pub badge: &'static str,
    pub keywords: &'static str,
    pub template: &'static str,
    /// Cursor byte offset relative to start of `template` after insertion.
    pub cursor_offset: usize,
}

pub const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        id: "h1",
        label: "一级标题  Heading 1",
        badge: "H1",
        keywords: "h1 heading1 title yijibiaoti bt1 标题",
        template: "# ",
        cursor_offset: 2,
    },
    SlashCommand {
        id: "h2",
        label: "二级标题  Heading 2",
        badge: "H2",
        keywords: "h2 heading2 subtitle erjibiaoti bt2 标题",
        template: "## ",
        cursor_offset: 3,
    },
    SlashCommand {
        id: "h3",
        label: "三级标题  Heading 3",
        badge: "H3",
        keywords: "h3 heading3 sanjibiaoti bt3 标题",
        template: "### ",
        cursor_offset: 4,
    },
    SlashCommand {
        id: "todo",
        label: "待办事项  To-do List",
        badge: "[x]",
        keywords: "todo task checkbox check daiban db 待办 复选",
        template: "- [ ] ",
        cursor_offset: 6,
    },
    SlashCommand {
        id: "bullet",
        label: "无序列表  Bullet List",
        badge: "•",
        keywords: "bullet ul list wuxuliebiao lb 列表",
        template: "- ",
        cursor_offset: 2,
    },
    SlashCommand {
        id: "number",
        label: "有序列表  Numbered List",
        badge: "1.",
        keywords: "number ol ordered youxuliebiao yx 编号",
        template: "1. ",
        cursor_offset: 3,
    },
    SlashCommand {
        id: "code",
        label: "代码块    Code Block (Rust)",
        badge: "<>",
        keywords: "code rust fence snippet daimakuai dmk 代码",
        template: "```rust\n\n```",
        cursor_offset: 8,
    },
    SlashCommand {
        id: "table",
        label: "可视表格  Visual Table (3×2)",
        badge: "[#]",
        keywords: "table grid sheet biaoge bg 表格",
        template: "| 列 A | 列 B | 列 C |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |",
        cursor_offset: 2,
    },
    SlashCommand {
        id: "note",
        label: "信息高亮  Note Callout",
        badge: "◆",
        keywords: "note callout infogaoliang tishi ts 提示 高亮",
        template: "> [!NOTE]\n> ",
        cursor_offset: 12,
    },
    SlashCommand {
        id: "tip",
        label: "技巧高亮  Tip Callout",
        badge: "◆",
        keywords: "tip callout hint jiqiao jq 技巧",
        template: "> [!TIP]\n> ",
        cursor_offset: 11,
    },
    SlashCommand {
        id: "warning",
        label: "警告高亮  Warning Callout",
        badge: "!",
        keywords: "warning caution alert jinggao jg 警告",
        template: "> [!WARNING]\n> ",
        cursor_offset: 15,
    },
    SlashCommand {
        id: "quote",
        label: "引用段落  Blockquote",
        badge: ">",
        keywords: "quote blockquote cite yinyong yy 引用",
        template: "> ",
        cursor_offset: 2,
    },
    SlashCommand {
        id: "divider",
        label: "分割线    Divider",
        badge: "—",
        keywords: "hr divider rule line fengexian fgx 分割线",
        template: "---\n",
        cursor_offset: 4,
    },
    SlashCommand {
        id: "math",
        label: "公式块    LaTeX Math Block",
        badge: "∑",
        keywords: "math latex formula katex gongshi gs 公式 数学",
        template: "$$\n\n$$",
        cursor_offset: 3,
    },
    SlashCommand {
        id: "mermaid",
        label: "流程图    Mermaid Diagram",
        badge: "◇",
        keywords: "mermaid flowchart diagram sequence liuchengtu lct 流程图 图表",
        template: "```mermaid\nflowchart LR\n    A[Start] --> B[End]\n```",
        cursor_offset: 24,
    },
];

/// Filters `/` slash commands by fuzzy substring / Pinyin initials query (without leading `/`).
pub fn filter_slash_commands(query: &str) -> Vec<&'static SlashCommand> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return SLASH_COMMANDS.iter().collect();
    }

    let mut scored: Vec<(i32, &'static SlashCommand)> = SLASH_COMMANDS
        .iter()
        .filter_map(|cmd| {
            if cmd.id.starts_with(&q) {
                Some((100 - cmd.id.len() as i32, cmd))
            } else if cmd.keywords.contains(&q) || cmd.label.to_lowercase().contains(&q) {
                Some((60, cmd))
            } else if fuzzy_subsequence(&q, cmd.keywords) {
                Some((30, cmd))
            } else {
                None
            }
        })
        .collect();

    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().map(|(_, c)| c).collect()
}

fn fuzzy_subsequence(needle: &str, haystack: &str) -> bool {
    let mut n_chars = needle.chars().peekable();
    for hc in haystack.chars() {
        if n_chars.peek().copied() == Some(hc) {
            n_chars.next();
            if n_chars.peek().is_none() {
                return true;
            }
        }
    }
    n_chars.peek().is_none()
}

/// Column alignment in a GFM pipe table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Parsed cell inside a GFM visual table row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableCell {
    /// Absolute byte range of the trimmed cell content inside the `Rope` (editable span).
    pub content_byte_range: std::ops::Range<usize>,
    /// Absolute byte range between the enclosing `|` pipes.
    pub raw_slot_byte_range: std::ops::Range<usize>,
    pub text: String,
}

/// Parsed GFM pipe table model supporting click-to-edit cells, `Tab` navigation, row/col insertion, and pure-text auto-alignment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GfmTable {
    pub start_row: u32,
    pub end_row: u32, // exclusive
    pub separator_row: u32,
    pub byte_range: std::ops::Range<usize>,
    pub alignments: Vec<TableAlign>,
    /// Visual display width (in monospace cells) of each column across all rows.
    pub col_display_widths: Vec<usize>,
    /// Matrix of rows (row 0 = header, row 1.. = data rows; excludes `separator_row`).
    /// Each entry is `(buffer_row, Vec<TableCell>)`.
    pub rows: Vec<(u32, Vec<TableCell>)>,
}

impl GfmTable {
    #[inline]
    pub fn col_count(&self) -> usize {
        self.alignments.len()
    }

    /// Finds `(logical_table_row_idx, col_idx, &TableCell)` containing document `byte_offset`.
    pub fn cell_containing_offset(&self, byte_offset: usize) -> Option<(usize, usize, &TableCell)> {
        for (r_idx, (_, cells)) in self.rows.iter().enumerate() {
            for (c_idx, cell) in cells.iter().enumerate() {
                if byte_offset >= cell.raw_slot_byte_range.start
                    && byte_offset <= cell.raw_slot_byte_range.end
                {
                    return Some((r_idx, c_idx, cell));
                }
            }
        }
        None
    }

    /// Formats a matrix of cell strings + alignments into a cleanly aligned pure GFM table string (CJK width aware).
    pub fn format_matrix(rows: &[Vec<String>], alignments: &[TableAlign]) -> String {
        let cols = alignments
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(1));
        let mut widths = vec![3usize; cols];
        for r in rows {
            for (c, val) in r.iter().enumerate() {
                let w = UnicodeWidthStr::width(val.trim()).max(3);
                if w > widths[c] {
                    widths[c] = w;
                }
            }
        }

        let mut out = String::new();
        for (r_idx, r) in rows.iter().enumerate() {
            out.push('|');
            for (c_idx, &col_w) in widths.iter().enumerate().take(cols) {
                let cell_txt = r.get(c_idx).map_or("", |s| s.trim());
                let disp_w = UnicodeWidthStr::width(cell_txt);
                let pad = col_w.saturating_sub(disp_w);
                let align = alignments.get(c_idx).copied().unwrap_or(TableAlign::Left);
                out.push(' ');
                match align {
                    TableAlign::Left => {
                        out.push_str(cell_txt);
                        for _ in 0..pad {
                            out.push(' ');
                        }
                    }
                    TableAlign::Right => {
                        for _ in 0..pad {
                            out.push(' ');
                        }
                        out.push_str(cell_txt);
                    }
                    TableAlign::Center => {
                        let left_p = pad / 2;
                        let right_p = pad - left_p;
                        for _ in 0..left_p {
                            out.push(' ');
                        }
                        out.push_str(cell_txt);
                        for _ in 0..right_p {
                            out.push(' ');
                        }
                    }
                }
                out.push_str(" |");
            }
            if r_idx == 0 {
                out.push('\n');
                out.push('|');
                for (c_idx, &col_w) in widths.iter().enumerate().take(cols) {
                    let align = alignments.get(c_idx).copied().unwrap_or(TableAlign::Left);
                    out.push(' ');
                    match align {
                        TableAlign::Left => {
                            for _ in 0..col_w {
                                out.push('-');
                            }
                        }
                        TableAlign::Center => {
                            out.push(':');
                            for _ in 0..col_w.saturating_sub(2).max(1) {
                                out.push('-');
                            }
                            out.push(':');
                        }
                        TableAlign::Right => {
                            for _ in 0..col_w.saturating_sub(1).max(1) {
                                out.push('-');
                            }
                            out.push(':');
                        }
                    }
                    out.push_str(" |");
                }
            }
            if r_idx + 1 < rows.len() {
                out.push('\n');
            }
        }
        out
    }

    /// Re-serializes this table with optional structural mutation (add/remove row/col).
    pub fn to_formatted_markdown(&self) -> String {
        let matrix: Vec<Vec<String>> = self
            .rows
            .iter()
            .map(|(_, cells)| cells.iter().map(|c| c.text.clone()).collect())
            .collect();
        Self::format_matrix(&matrix, &self.alignments)
    }

    pub fn with_added_row(&self, after_logical_row: usize) -> String {
        let mut matrix: Vec<Vec<String>> = self
            .rows
            .iter()
            .map(|(_, cells)| cells.iter().map(|c| c.text.clone()).collect())
            .collect();
        let insert_idx = (after_logical_row + 1).min(matrix.len()).max(1);
        matrix.insert(insert_idx, vec![String::new(); self.col_count()]);
        Self::format_matrix(&matrix, &self.alignments)
    }

    pub fn with_added_col(&self, after_col: usize) -> String {
        let mut matrix: Vec<Vec<String>> = self
            .rows
            .iter()
            .enumerate()
            .map(|(r_idx, (_, cells))| {
                let mut row: Vec<String> = cells.iter().map(|c| c.text.clone()).collect();
                let idx = (after_col + 1).min(row.len());
                row.insert(
                    idx,
                    if r_idx == 0 {
                        format!("列 {}", idx + 1)
                    } else {
                        String::new()
                    },
                );
                row
            })
            .collect();
        let mut aligns = self.alignments.clone();
        let idx = (after_col + 1).min(aligns.len());
        aligns.insert(idx, TableAlign::Left);
        if matrix.is_empty() {
            matrix.push(vec!["列 1".into()]);
        }
        Self::format_matrix(&matrix, &aligns)
    }
}

pub(crate) fn is_table_pipe_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t.starts_with('>') {
        return false;
    }
    let bytes = t.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'|' {
            return true;
        }
        i += 1;
    }
    false
}

pub(crate) fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    let t = line.trim();
    if !is_table_pipe_line(t) {
        return None;
    }
    let inner = t
        .strip_prefix('|')
        .unwrap_or(t);
    let inner = inner
        .strip_suffix('|')
        .unwrap_or(inner);
    if !inner.contains('|') && !(t.starts_with('|') && t.ends_with('|')) {
        return None;
    }
    let mut aligns = Vec::new();
    for part in inner.split('|') {
        let p = part.trim();
        if p.is_empty() {
            return None;
        }
        let stripped = p.trim_matches(':');
        if stripped.is_empty() || !stripped.bytes().all(|b| b == b'-') {
            return None;
        }
        let left = p.starts_with(':');
        let right = p.ends_with(':');
        let align = match (left, right) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            _ => TableAlign::Left,
        };
        aligns.push(align);
    }
    if aligns.is_empty() {
        None
    } else {
        Some(aligns)
    }
}

pub(crate) fn parse_table_row_cells(
    line: &str,
    line_abs_start: usize,
    expected_cols: usize,
) -> Vec<TableCell> {
    let bytes = line.as_bytes();
    let mut pipe_positions = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'|' {
            pipe_positions.push(i);
        }
        i += 1;
    }

    let trimmed = line.trim();
    let lead_ws = line.len() - line.trim_start().len();
    let trim_end = lead_ws + trimmed.len();
    let has_leading_pipe = trimmed.starts_with('|');
    let has_trailing_pipe = trimmed.ends_with('|') && pipe_positions.last().copied().is_some_and(|p| p + 1 == trim_end);

    let mut slot_bounds: Vec<(usize, usize)> = Vec::with_capacity(expected_cols);
    if !has_leading_pipe {
        let first_pipe = pipe_positions.first().copied().unwrap_or(line.len());
        slot_bounds.push((0, first_pipe));
    }
    for w in pipe_positions.windows(2) {
        slot_bounds.push((w[0] + 1, w[1]));
    }
    if !has_trailing_pipe && let Some(&last_pipe) = pipe_positions.last() {
        slot_bounds.push((last_pipe + 1, line.len()));
    }

    let mut cells = Vec::with_capacity(expected_cols);
    for (slot_s, slot_e) in slot_bounds {
        let raw_slice = &line[slot_s..slot_e];
        let trimmed_cell = raw_slice.trim();
        let c_lead = raw_slice.len() - raw_slice.trim_start().len();
        let content_s = slot_s + c_lead;
        let content_e = content_s + trimmed_cell.len();

        cells.push(TableCell {
            content_byte_range: (line_abs_start + content_s)..(line_abs_start + content_e),
            raw_slot_byte_range: (line_abs_start + slot_s)..(line_abs_start + slot_e),
            text: trimmed_cell.to_string(),
        });
    }

    while cells.len() < expected_cols {
        let end = line_abs_start + line.len();
        cells.push(TableCell {
            content_byte_range: end..end,
            raw_slot_byte_range: end..end,
            text: String::new(),
        });
    }
    cells.truncate(expected_cols);
    cells
}
