//! Composable `DisplayMap` projection layer bridging uniform pure-text `Rope` buffers,
//! CJK & word-aware Soft Wrapping, and variable-height Feishu / Notion-style GPU Markdown rendering.
//!
//! - Unwrapped Code & Raw Source mode use `O(1)` uniform line-height math (`row * base_line_height_px`).
//! - Soft-Wrapped mode & Markdown Live Block mode maintain a cumulative prefix-sum pixel height index
//!   (`O(log N)` `pixel_y -> (row, sub_y)` binary search and `O(1)` `row -> pixel_y` lookup), enabling
//!   `120Hz` smooth scrolling on `10,000+` line documents and `0ms` mode switching.

use std::ops::Range;

use onetext_markdown::{
    InlineStyle, MarkdownDocument, MdBlockKind, compute_table_column_widths, parse_inline_runs,
    quote_content_start_in_line, wrap_inline_runs,
};
use onetext_rope::Rope;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Zero-overhead Markdown view modes (`0ms` toggle without copying or mutating the `Buffer`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarkdownViewMode {
    /// Feishu / Notion WYSIWYG rich block projection (default for `.md`).
    #[default]
    LiveBlock,
    /// Pure monospace programmer source view.
    RawSource,
    /// Zero-copy dual pane: Left `RawSource` + Right `LiveBlock` mounted on the same `Buffer`.
    SplitSync,
}

impl MarkdownViewMode {
    pub const fn cycle_next(self) -> Self {
        match self {
            Self::LiveBlock => Self::RawSource,
            Self::RawSource => Self::SplitSync,
            Self::SplitSync => Self::LiveBlock,
        }
    }

    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::LiveBlock => "融合块 Live",
            Self::RawSource => "纯源码 Raw",
            Self::SplitSync => "双栏对照 Split",
        }
    }
}

/// Visual layout style computed for an individual buffer row in `DisplayMap`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectedRowMetrics {
    pub top_y_px: f64,
    pub height_px: f32,
    /// Height of a single visual sub-line within this row (`height_px == pad_top*2 + unit_line_height_px * wrapped_lines`).
    pub unit_line_height_px: f32,
    /// Top padding inside the row box before the first visual sub-line (e.g. GFM table cell vertical padding).
    pub pad_top_px: f32,
    pub font_scale: f32,
    pub is_proportional: bool,
    pub bold: bool,
    /// True when this row is structurally collapsed in Live Mode (e.g. GFM table `| --- |` separator).
    pub collapsed: bool,
    /// Number of visual soft-wrapped sub-lines (`>= 1`).
    pub wrapped_lines: u16,
    /// Effective column budget used to wrap this row (`0` when unwrapped).
    pub wrap_max_cols: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RowStyleEntry {
    unit_h: f32,
    pad_top: f32,
    font_scale: f32,
    proportional: bool,
    bold: bool,
    collapsed: bool,
    wrapped_lines: u16,
    wrap_max_cols: u16,
}

/// Splits `line[start_byte..]` into contiguous UTF-8 byte ranges representing soft-wrapped visual sub-lines
/// within `max_cols` monospace/CJK columns.
///
/// - Guarantees `out` is non-empty, starts at `start_byte`, ends at `line.len()`, and `out[i].end == out[i + 1].start`
///   (zero dropped characters so cursor & selection ranges map bijectively).
/// - Prefers breaking after ASCII spaces/hyphens/slashes or CJK punctuation when wrapping prose & code.
pub fn compute_line_wrap_ranges(
    line: &str,
    start_byte: usize,
    max_cols: usize,
    tab_spaces: u32,
    out: &mut Vec<Range<usize>>,
) {
    out.clear();
    let mut start = start_byte.min(line.len());
    while start > 0 && !line.is_char_boundary(start) {
        start -= 1;
    }
    if start >= line.len() || max_cols == 0 {
        out.push(start..line.len());
        return;
    }

    let limit = max_cols.max(8);
    let tab_w = (tab_spaces as usize).max(1);
    let mut seg_start = start;
    let mut col = 0usize;
    let mut last_soft_break: Option<(usize, usize)> = None; // (byte_after_break, col_at_break)

    for (rel_idx, ch) in line[start..].char_indices() {
        let abs_idx = start + rel_idx;
        let ch_w = if ch == '\t' {
            tab_w - (col % tab_w)
        } else {
            UnicodeWidthChar::width(ch).unwrap_or(0)
        };

        if col > 0 && col + ch_w > limit {
            let brk = if let Some((sb_byte, sb_col)) = last_soft_break
                && sb_byte > seg_start
                && sb_byte <= abs_idx
                && sb_col * 5 >= limit * 2
            {
                sb_byte
            } else {
                abs_idx
            };

            out.push(seg_start..brk);
            seg_start = brk;
            last_soft_break = None;

            // Recompute column width of any carry-over bytes `line[brk..abs_idx]`
            col = 0;
            if brk < abs_idx {
                for carry_ch in line[brk..abs_idx].chars() {
                    col += if carry_ch == '\t' {
                        tab_w - (col % tab_w)
                    } else {
                        UnicodeWidthChar::width(carry_ch).unwrap_or(0)
                    };
                }
            }
            let new_ch_w = if ch == '\t' {
                tab_w - (col % tab_w)
            } else {
                UnicodeWidthChar::width(ch).unwrap_or(0)
            };
            col += new_ch_w;
        } else {
            col += ch_w;
        }

        if is_soft_break_after(ch) {
            last_soft_break = Some((abs_idx + ch.len_utf8(), col));
        }
    }

    if seg_start < line.len() || out.is_empty() {
        out.push(seg_start..line.len());
    }
}

#[inline]
fn is_soft_break_after(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t'
            | '-'
            | '/'
            | ','
            | ';'
            | ':'
            | ')'
            | ']'
            | '}'
            | '，'
            | '。'
            | '、'
            | '；'
            | '：'
            | '）'
            | '！'
            | '？'
    )
}

/// Variable-height projection map for an editor pane.
#[derive(Clone, Debug)]
pub struct DisplayMap {
    base_line_height_px: f32,
    variable_mode: bool,
    live_md_cached: bool,
    wrap_cols_cached: Option<usize>,
    content_width_cached: f32,
    max_content_width_px: f32,
    reveal_row_cached: Option<u32>,
    mermaid_toggle_sig: u64,
    version: u64,
    row_count: u32,
    /// Cumulative `y` pixel offset of each row (`len == row_count + 1`). Empty in uniform `O(1)` mode.
    y_prefix: Vec<f64>,
    row_styles: Vec<RowStyleEntry>,
}

fn hash_row_list(rows: &[u32]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &r in rows {
        h ^= r as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^ (rows.len() as u64)
}

impl DisplayMap {
    pub fn new_uniform(base_line_height_px: f32, row_count: u32, version: u64) -> Self {
        Self {
            base_line_height_px: base_line_height_px.max(1.0),
            variable_mode: false,
            live_md_cached: false,
            wrap_cols_cached: None,
            content_width_cached: 0.0,
            max_content_width_px: 0.0,
            reveal_row_cached: None,
            mermaid_toggle_sig: 0,
            version,
            row_count: row_count.max(1),
            y_prefix: Vec::new(),
            row_styles: Vec::new(),
        }
    }

    #[inline]
    pub fn max_content_width_px(&self) -> f32 {
        self.max_content_width_px
    }

    /// Rebuilds or updates the projection from a parsed [`MarkdownDocument`] using a lightweight
    /// `unicode_width` estimator (kept compatible with headless tests & callers without a `TextShaper`).
    #[allow(clippy::too_many_arguments)]
    pub fn sync_markdown(
        &mut self,
        rope: &Rope,
        md: &MarkdownDocument,
        base_line_height_px: f32,
        live_mode: bool,
        wrap_cols: Option<usize>,
        tab_spaces: u32,
        active_reveal_row: Option<u32>,
        version: u64,
    ) {
        let base_font_px = (base_line_height_px / 1.42).max(10.0);
        let cell_w = base_font_px * 0.6;
        let content_w = wrap_cols.map_or(900.0, |c| (c as f32) * cell_w).max(240.0);
        self.sync_markdown_rich(
            rope,
            md,
            base_line_height_px,
            base_font_px,
            cell_w,
            content_w,
            live_mode,
            wrap_cols,
            tab_spaces,
            active_reveal_row,
            &[],
            version,
            |text, style, font_px, _base_bold| {
                let cols = UnicodeWidthStr::width(text) as f32;
                let em = if style.code || style.math { 0.56 } else { 0.54 };
                cols * font_px * em
            },
        );
    }

    /// Full rich projection pass supporting multi-line wrapped GFM tables, native Mermaid diagram
    /// canvases, source-toggle invalidation, math/frontmatter blocks, and horizontal overflow tracking.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_markdown_rich<F>(
        &mut self,
        rope: &Rope,
        md: &MarkdownDocument,
        base_line_height_px: f32,
        base_font_px: f32,
        cell_w: f32,
        content_width_px: f32,
        live_mode: bool,
        wrap_cols: Option<usize>,
        tab_spaces: u32,
        active_reveal_row: Option<u32>,
        expanded_mermaid_rows: &[u32],
        version: u64,
        mut measure_text: F,
    ) where
        F: FnMut(&str, &InlineStyle, f32, bool) -> f32,
    {
        if !live_mode {
            self.sync_code_or_raw(rope, base_line_height_px, wrap_cols, tab_spaces, version);
            return;
        }

        let base_h = base_line_height_px.max(1.0);
        let rows = rope.line_count().max(1);
        let eff_content_w = content_width_px.max(180.0);
        let toggle_sig = hash_row_list(expanded_mermaid_rows);

        if self.variable_mode
            && self.live_md_cached
            && self.version == version
            && self.row_count == rows
            && self.wrap_cols_cached == wrap_cols
            && (self.content_width_cached - eff_content_w).abs() < 1.0
            && self.reveal_row_cached == active_reveal_row
            && self.mermaid_toggle_sig == toggle_sig
            && (self.base_line_height_px - base_h).abs() < 0.05
        {
            return;
        }

        self.base_line_height_px = base_h;
        self.variable_mode = true;
        self.live_md_cached = true;
        self.wrap_cols_cached = wrap_cols;
        self.content_width_cached = eff_content_w;
        self.max_content_width_px = 0.0;
        self.reveal_row_cached = active_reveal_row;
        self.mermaid_toggle_sig = toggle_sig;
        self.version = version;
        self.row_count = rows;

        self.y_prefix.clear();
        self.y_prefix.reserve(rows as usize + 1);
        self.row_styles.clear();
        self.row_styles.reserve(rows as usize);

        let mut acc_y = 0.0f64;
        self.y_prefix.push(0.0);
        let mut line_buf = String::with_capacity(256);
        let mut wrap_scratch = Vec::with_capacity(8);
        let mut cached_table: Option<(u32, Vec<f32>, f32)> = None;
        let table_avail_w = (eff_content_w - 12.0).max(200.0);

        for r in 0..rows {
            let reveal_raw = active_reveal_row == Some(r);
            let mut can_wrap = false;
            let mut prefix_cols = 0usize;
            let mut content_start_offset_abs: Option<usize> = None;
            let mut is_quote_like = false;
            let mut pad_top = 0.0f32;
            let mut forced_wrapped_lines: Option<u16> = None;

            let (unit_h, scale, prop, bold, collapsed) = match md.block_at_row(r) {
                Some(block) => match &block.kind {
                    MdBlockKind::Blank => ((base_h * 1.28).round(), 1.02, true, false, false),
                    MdBlockKind::Frontmatter => {
                        if r == block.row_range.start {
                            ((base_h * 1.20).round(), 0.88, false, true, false)
                        } else if r + 1 == block.row_range.end {
                            (8.0, 0.85, false, false, true)
                        } else {
                            ((base_h * 1.02).round(), 0.90, false, false, false)
                        }
                    }
                    MdBlockKind::MathBlock { closed } => {
                        let single_line = block.row_range.len() == 1;
                        if single_line {
                            let lr = rope.line_range(r);
                            let line_w = (lr.len() as f32) * cell_w * 0.95 + 48.0;
                            self.max_content_width_px = self.max_content_width_px.max(line_w);
                            ((base_h * 2.10).round(), 1.02, false, false, false)
                        } else if r == block.row_range.start {
                            ((base_h * 1.20).round(), 0.88, false, true, false)
                        } else if *closed && r + 1 == block.row_range.end {
                            (8.0, 0.85, false, false, true)
                        } else {
                            let lr = rope.line_range(r);
                            let line_w = (lr.len() as f32) * cell_w * 0.95 + 48.0;
                            self.max_content_width_px = self.max_content_width_px.max(line_w);
                            ((base_h * 1.44).round(), 1.02, false, false, false)
                        }
                    }
                    MdBlockKind::Paragraph => {
                        can_wrap = true;
                        ((base_h * 1.28).round(), 1.02, true, false, false)
                    }
                    MdBlockKind::TaskItem {
                        indent_cols,
                        content_byte_offset,
                        ..
                    } => {
                        can_wrap = true;
                        prefix_cols = *indent_cols as usize + 4;
                        if !reveal_raw {
                            content_start_offset_abs = Some(*content_byte_offset);
                        }
                        ((base_h * 1.28).round(), 1.02, true, false, false)
                    }
                    MdBlockKind::BulletItem {
                        indent_cols,
                        content_byte_offset,
                    } => {
                        can_wrap = true;
                        prefix_cols = *indent_cols as usize + 3;
                        if !reveal_raw {
                            content_start_offset_abs = Some(*content_byte_offset);
                        }
                        ((base_h * 1.28).round(), 1.02, true, false, false)
                    }
                    MdBlockKind::OrderedItem {
                        indent_cols,
                        content_byte_offset,
                        ..
                    } => {
                        can_wrap = true;
                        prefix_cols = *indent_cols as usize + 4;
                        if !reveal_raw {
                            content_start_offset_abs = Some(*content_byte_offset);
                        }
                        ((base_h * 1.28).round(), 1.02, true, false, false)
                    }
                    MdBlockKind::BlockQuote => {
                        can_wrap = true;
                        prefix_cols = 3;
                        is_quote_like = !reveal_raw;
                        ((base_h * 1.28).round(), 1.02, true, false, false)
                    }
                    MdBlockKind::Heading {
                        level,
                        content_byte_offset,
                    } => {
                        can_wrap = true;
                        if !reveal_raw {
                            content_start_offset_abs = Some(*content_byte_offset);
                        }
                        match level {
                            1 => ((base_h * 2.20).round(), 1.78, true, true, false),
                            2 => ((base_h * 1.85).round(), 1.46, true, true, false),
                            3 => ((base_h * 1.56).round(), 1.24, true, true, false),
                            4 => ((base_h * 1.38).round(), 1.12, true, true, false),
                            _ => ((base_h * 1.28).round(), 1.04, true, true, false),
                        }
                    }
                    MdBlockKind::Callout { .. } => {
                        let is_first = r == block.row_range.start;
                        let row_h = if is_first {
                            (base_h * 1.48).round()
                        } else {
                            can_wrap = true;
                            prefix_cols = 3;
                            is_quote_like = !reveal_raw;
                            (base_h * 1.28).round()
                        };
                        (row_h, 1.0, true, is_first, false)
                    }
                    MdBlockKind::CodeFence {
                        closed, mermaid, ..
                    } => {
                        let show_diagram = mermaid.is_some()
                            && !expanded_mermaid_rows.contains(&block.row_range.start);
                        if show_diagram && let Some(layout) = mermaid {
                            self.max_content_width_px =
                                self.max_content_width_px.max(layout.width + 44.0);
                            if r == block.row_range.start {
                                ((base_h * 1.36).round(), 0.88, false, true, false)
                            } else if r == block.row_range.start + 1 {
                                ((layout.height + 24.0).round(), 0.90, false, false, false)
                            } else {
                                (0.0, 0.85, false, false, true)
                            }
                        } else if r == block.row_range.start {
                            ((base_h * 1.36).round(), 0.88, false, true, false)
                        } else if *closed && r + 1 == block.row_range.end {
                            (8.0, 0.85, false, false, true)
                        } else {
                            let lr = rope.line_range(r);
                            if wrap_cols.is_some() && mermaid.is_none() {
                                can_wrap = true;
                                prefix_cols = 4;
                            } else {
                                let est_w = (lr.len() as f32) * cell_w * 0.95 + 56.0;
                                self.max_content_width_px = self.max_content_width_px.max(est_w);
                            }
                            ((base_h * 1.08).round(), 0.94, false, false, false)
                        }
                    }
                    MdBlockKind::Table(tbl) => {
                        if cached_table.as_ref().is_none_or(|c| c.0 != tbl.start_row) {
                            let (cw, tw) =
                                compute_table_column_widths(tbl, table_avail_w, |txt, st, hdr| {
                                    measure_text(txt, st, base_font_px, hdr)
                                });
                            self.max_content_width_px =
                                self.max_content_width_px.max(tw + 24.0);
                            cached_table = Some((tbl.start_row, cw, tw));
                        }
                        if r == tbl.separator_row {
                            (0.0, 1.0, true, false, true)
                        } else {
                            let is_header = r == tbl.start_row;
                            pad_top = if is_header { 8.0 } else { 6.0 };
                            let col_widths = cached_table
                                .as_ref()
                                .map(|c| c.1.as_slice())
                                .unwrap_or(&[]);
                            let mut max_lines = 1usize;
                            if let Some((_, cells)) = tbl.rows.iter().find(|(br, _)| *br == r) {
                                for (ci, cell) in cells.iter().enumerate() {
                                    let cell_w_budget = col_widths
                                        .get(ci)
                                        .copied()
                                        .unwrap_or(120.0);
                                    let inner_w = (cell_w_budget - 24.0).max(32.0);
                                    let runs = parse_inline_runs(&cell.text, 0, false);
                                    let wrapped = wrap_inline_runs(
                                        &cell.text,
                                        &runs,
                                        inner_w,
                                        0.0,
                                        |txt, st| measure_text(txt, st, base_font_px, is_header),
                                    );
                                    max_lines = max_lines.max(wrapped.len());
                                }
                            }
                            forced_wrapped_lines = Some(max_lines.max(1) as u16);
                            ((base_h * 1.24).round(), 1.0, true, is_header, false)
                        }
                    }
                    MdBlockKind::HorizontalRule => {
                        ((base_h * 1.10).round(), 1.0, true, false, false)
                    }
                    MdBlockKind::Image { .. } => (210.0, 0.92, true, false, false),
                },
                None => {
                    can_wrap = true;
                    (base_h, 1.0, false, false, false)
                }
            };

            let mut wrapped_lines = forced_wrapped_lines.unwrap_or(1u16);
            let mut wrap_max_cols = 0u16;

            if can_wrap
                && !collapsed
                && let Some(pane_cols) = wrap_cols
            {
                let scaled_cols = ((pane_cols as f32) / (scale * if prop { 1.05 } else { 1.0 }))
                    .floor() as usize;
                let eff_cols = scaled_cols.saturating_sub(prefix_cols).clamp(12, 4096);
                wrap_max_cols = eff_cols as u16;

                let lr = rope.line_range(r);
                if lr.len() > eff_cols / 2 {
                    rope.write_line(r, &mut line_buf);
                    let start_in_line = if let Some(abs_off) = content_start_offset_abs {
                        abs_off.saturating_sub(lr.start).min(line_buf.len())
                    } else if is_quote_like {
                        quote_content_start_in_line(&line_buf)
                    } else {
                        0
                    };
                    compute_line_wrap_ranges(
                        &line_buf,
                        start_in_line,
                        eff_cols,
                        tab_spaces,
                        &mut wrap_scratch,
                    );
                    wrapped_lines = (wrap_scratch.len() as u16).max(1);
                }
            }

            let total_row_h = pad_top * 2.0 + unit_h * (wrapped_lines as f32);
            acc_y += total_row_h as f64;
            self.y_prefix.push(acc_y);
            self.row_styles.push(RowStyleEntry {
                unit_h,
                pad_top,
                font_scale: scale,
                proportional: prop,
                bold,
                collapsed,
                wrapped_lines,
                wrap_max_cols,
            });
        }
    }

    /// Synchronizes uniform or soft-wrapped Code / Raw Source layout (`O(1)` when unwrapped or unchanged).
    pub fn sync_code_or_raw(
        &mut self,
        rope: &Rope,
        base_line_height_px: f32,
        wrap_cols: Option<usize>,
        tab_spaces: u32,
        version: u64,
    ) {
        let base_h = base_line_height_px.max(1.0);
        let rows = rope.line_count().max(1);

        let Some(pane_cols) = wrap_cols else {
            self.sync_uniform(base_h, rows, version);
            return;
        };

        if !self.live_md_cached
            && self.version == version
            && self.row_count == rows
            && self.wrap_cols_cached == Some(pane_cols)
            && (self.base_line_height_px - base_h).abs() < 0.05
            && (self.variable_mode || self.y_prefix.is_empty())
        {
            return;
        }

        self.base_line_height_px = base_h;
        self.live_md_cached = false;
        self.wrap_cols_cached = Some(pane_cols);
        self.content_width_cached = 0.0;
        self.max_content_width_px = 0.0;
        self.reveal_row_cached = None;
        self.mermaid_toggle_sig = 0;
        self.version = version;
        self.row_count = rows;

        let eff_cols = pane_cols.clamp(12, 4096);
        let tab_mul = (tab_spaces as usize).max(1);
        // Fast O(1) check: if the widest line in the entire Rope (in bytes) cannot exceed `eff_cols` even with tabs,
        // stay in zero-allocation `O(1)` uniform mode!
        if (rope.max_line_bytes() as usize).saturating_mul(tab_mul) <= eff_cols {
            self.variable_mode = false;
            self.y_prefix.clear();
            self.row_styles.clear();
            return;
        }

        self.variable_mode = true;
        self.y_prefix.clear();
        self.y_prefix.reserve(rows as usize + 1);
        self.row_styles.clear();
        self.row_styles.reserve(rows as usize);

        let mut acc_y = 0.0f64;
        self.y_prefix.push(0.0);
        let mut line_buf = String::with_capacity(256);
        let mut wrap_scratch = Vec::with_capacity(8);

        for r in 0..rows {
            let lr = rope.line_range(r);
            let wrapped_lines = if lr.len().saturating_mul(tab_mul) <= eff_cols {
                1u16
            } else {
                rope.write_line(r, &mut line_buf);
                compute_line_wrap_ranges(&line_buf, 0, eff_cols, tab_spaces, &mut wrap_scratch);
                (wrap_scratch.len() as u16).max(1)
            };
            acc_y += (base_h * (wrapped_lines as f32)) as f64;
            self.y_prefix.push(acc_y);
            self.row_styles.push(RowStyleEntry {
                unit_h: base_h,
                pad_top: 0.0,
                font_scale: 1.0,
                proportional: false,
                bold: false,
                collapsed: false,
                wrapped_lines,
                wrap_max_cols: eff_cols as u16,
            });
        }
    }

    pub fn sync_uniform(&mut self, base_line_height_px: f32, row_count: u32, version: u64) {
        self.base_line_height_px = base_line_height_px.max(1.0);
        self.variable_mode = false;
        self.live_md_cached = false;
        self.wrap_cols_cached = None;
        self.content_width_cached = 0.0;
        self.max_content_width_px = 0.0;
        self.reveal_row_cached = None;
        self.mermaid_toggle_sig = 0;
        self.version = version;
        self.row_count = row_count.max(1);
        self.y_prefix.clear();
        self.row_styles.clear();
    }

    #[inline]
    pub fn is_variable_mode(&self) -> bool {
        self.variable_mode
    }

    /// Total document content height in physical pixels (`O(1)`).
    #[inline]
    pub fn total_height_px(&self) -> f64 {
        if self.variable_mode && !self.y_prefix.is_empty() {
            *self.y_prefix.last().unwrap_or(&0.0)
        } else {
            (self.row_count as f64) * (self.base_line_height_px as f64)
        }
    }

    /// Looks up exact `(top_y_px, height_px)` and style/wrap metrics of `row` (`O(1)`).
    #[inline]
    pub fn row_metrics(&self, row: u32) -> ProjectedRowMetrics {
        let clamped = row.min(self.row_count.saturating_sub(1));
        if self.variable_mode && (clamped as usize + 1) < self.y_prefix.len() {
            let idx = clamped as usize;
            let top = self.y_prefix[idx];
            let h = (self.y_prefix[idx + 1] - top) as f32;
            let st = self.row_styles[idx];
            ProjectedRowMetrics {
                top_y_px: top,
                height_px: h,
                unit_line_height_px: st.unit_h,
                pad_top_px: st.pad_top,
                font_scale: st.font_scale,
                is_proportional: st.proportional,
                bold: st.bold,
                collapsed: st.collapsed,
                wrapped_lines: st.wrapped_lines,
                wrap_max_cols: st.wrap_max_cols,
            }
        } else {
            let h = self.base_line_height_px;
            let wrap_max_cols = self.wrap_cols_cached.unwrap_or(0).min(u16::MAX as usize) as u16;
            ProjectedRowMetrics {
                top_y_px: (clamped as f64) * (h as f64),
                height_px: h,
                unit_line_height_px: h,
                pad_top_px: 0.0,
                font_scale: 1.0,
                is_proportional: false,
                bold: false,
                collapsed: false,
                wrapped_lines: 1,
                wrap_max_cols,
            }
        }
    }

    /// Converts a vertical pixel position `pixel_y` into `(row, sub_row_offset_px)` in **`O(log N)`** (`O(1)` for unwrapped code).
    pub fn row_at_pixel_y(&self, pixel_y: f64) -> (u32, f32) {
        let y = pixel_y.max(0.0);
        if !self.variable_mode || self.y_prefix.len() < 2 {
            let lh = self.base_line_height_px as f64;
            let row = ((y / lh).floor() as u32).min(self.row_count.saturating_sub(1));
            let sub = (y - (row as f64) * lh) as f32;
            return (row, sub);
        }

        let max_row = self.row_count.saturating_sub(1) as usize;
        let upper = self.y_prefix.partition_point(|&off| off <= y);
        let mut row_idx = upper.saturating_sub(1).min(max_row);
        while row_idx < max_row && self.row_styles[row_idx].collapsed {
            row_idx += 1;
        }
        if self.row_styles[row_idx].collapsed && row_idx > 0 {
            row_idx -= 1;
        }
        let sub = (y - self.y_prefix[row_idx]).max(0.0) as f32;
        (row_idx as u32, sub)
    }

    /// Steps vertically from `from_row` by `delta_rows`, automatically skipping `0px` collapsed rows (like GFM table separators).
    pub fn step_visible_row(&self, from_row: u32, delta_rows: i32) -> u32 {
        if delta_rows == 0 || self.row_count <= 1 {
            return from_row.min(self.row_count.saturating_sub(1));
        }
        let max_row = self.row_count - 1;
        let mut cur = from_row.min(max_row);
        let dir = delta_rows.signum();
        let mut rem = delta_rows.unsigned_abs();

        while rem > 0 {
            let next = if dir < 0 {
                if cur == 0 {
                    break;
                }
                cur - 1
            } else {
                if cur >= max_row {
                    break;
                }
                cur + 1
            };
            cur = next;
            if !self.row_metrics(cur).collapsed {
                rem -= 1;
            }
        }
        if self.row_metrics(cur).collapsed {
            if dir > 0 && cur > 0 {
                cur -= 1;
            } else if dir < 0 && cur < max_row {
                cur += 1;
            }
        }
        cur
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_height_prefix_sum_and_collapsed_table_skip() {
        let src = "# Heading 1\nBody line\n| A | B |\n| --- | --- |\n| 1 | 2 |\n";
        let rope = Rope::from_str(src);
        let md = MarkdownDocument::parse(&rope, 1);
        let mut dm = DisplayMap::new_uniform(20.0, rope.line_count(), 1);
        dm.sync_markdown(&rope, &md, 20.0, true, None, 4, None, 1);

        assert!(dm.row_metrics(0).height_px > dm.row_metrics(1).height_px);
        assert_eq!(dm.row_metrics(3).height_px, 0.0);
        assert!(dm.row_metrics(3).collapsed);

        assert_eq!(dm.step_visible_row(2, 1), 4);
        assert_eq!(dm.step_visible_row(4, -1), 2);

        let m4 = dm.row_metrics(4);
        let (hit_row, sub) = dm.row_at_pixel_y(m4.top_y_px + 5.0);
        assert_eq!(hit_row, 4);
        assert!((sub - 5.0).abs() < 0.01);

        assert_eq!(dm.row_metrics(5).height_px, dm.row_metrics(1).height_px);
        assert_eq!(dm.row_metrics(5).font_scale, dm.row_metrics(1).font_scale);
    }

    #[test]
    fn cjk_and_word_soft_wrap_contiguous_byte_ranges_and_height_projection() {
        let long_md = "# Title\n这是一段用于验证飞书级纯标准 Markdown 自动软换行能力的很长中文与 English word wrapping 混合自然段文本，确保每一个字节都连续不丢失。\nShort line\n";
        let rope = Rope::from_str(long_md);
        let md = MarkdownDocument::parse(&rope, 1);
        let mut dm = DisplayMap::new_uniform(20.0, rope.line_count(), 1);
        dm.sync_markdown(&rope, &md, 20.0, true, Some(36), 4, None, 1);

        let m_long = dm.row_metrics(1);
        let m_short = dm.row_metrics(2);
        assert!(m_long.wrapped_lines >= 3);
        assert_eq!(m_short.wrapped_lines, 1);
        assert_eq!(
            m_long.height_px,
            m_long.unit_line_height_px * (m_long.wrapped_lines as f32)
        );

        let mut line = String::new();
        rope.write_line(1, &mut line);
        let mut ranges = Vec::new();
        compute_line_wrap_ranges(&line, 0, m_long.wrap_max_cols as usize, 4, &mut ranges);
        assert_eq!(ranges.len(), m_long.wrapped_lines as usize);
        assert_eq!(ranges.first().unwrap().start, 0);
        assert_eq!(ranges.last().unwrap().end, line.len());
        for pair in ranges.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
            assert!(line.is_char_boundary(pair[0].end));
        }
    }

    #[test]
    fn table_cell_wrapping_mermaid_toggle_and_overflow_width() {
        let src = concat!(
            "```mermaid\n",
            "flowchart LR\n",
            "    A[\"起点节点文本\"] --> B[\"中间处理节点\"] --> C[\"终点输出节点\"]\n",
            "    C --> D[\"最终落盘渲染\"]\n",
            "```\n",
            "\n",
            "| 阶段 | 核心交付内容 |\n",
            "| --- | --- |\n",
            "| M0 | 这是一段很长的表格单元格描述文字，应当在窄视口中自动换为多行显示而不会截断内容 |\n",
        );
        let rope = Rope::from_str(src);
        let md = MarkdownDocument::parse(&rope, 1);
        let mut dm = DisplayMap::new_uniform(20.0, rope.line_count(), 1);

        // Diagram mode: rows 2..=4 collapsed, row 1 holds rendered diagram canvas height
        dm.sync_markdown_rich(
            &rope, &md, 20.0, 15.0, 8.5, 420.0, true, Some(48), 4, None, &[], 1,
            |txt, _, fpx, _| (UnicodeWidthStr::width(txt) as f32) * fpx * 0.55,
        );
        assert!(dm.row_metrics(1).height_px > 60.0);
        assert!(dm.row_metrics(2).collapsed);
        assert!(dm.max_content_width_px() > 420.0);

        // Long table row 8 wraps into multiple lines
        let m_tbl = dm.row_metrics(8);
        assert!(m_tbl.wrapped_lines >= 2);
        assert!(m_tbl.pad_top_px > 0.0);

        // Expanded source mode: invalidates cache cleanly and reveals row 2
        dm.sync_markdown_rich(
            &rope, &md, 20.0, 15.0, 8.5, 420.0, true, Some(48), 4, None, &[0], 1,
            |txt, _, fpx, _| (UnicodeWidthStr::width(txt) as f32) * fpx * 0.55,
        );
        assert!(!dm.row_metrics(2).collapsed);
    }
}
