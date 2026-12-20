//! Composable `DisplayMap` projection layer bridging uniform pure-text `Rope` buffers
//! and variable-height Feishu / Notion-style GPU Markdown rendering.
//!
//! - Code & Raw Source mode use `O(1)` uniform line-height math (`row * base_line_height_px`).
//! - Markdown Live Block mode maintains a cumulative prefix-sum pixel height index (`O(log N)`
//!   `pixel_y -> row` binary search and `O(1)` `row -> pixel_y` lookup), enabling `120Hz` smooth
//!   scrolling on `10,000+` line rich documents and `0ms` mode switching.

use onetext_markdown::{MarkdownDocument, MdBlockKind};
use onetext_rope::Rope;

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
    pub font_scale: f32,
    pub is_proportional: bool,
    pub bold: bool,
    /// True when this row is structurally collapsed in Live Mode (e.g. GFM table `| --- |` separator).
    pub collapsed: bool,
}

/// Variable-height projection map for an editor pane.
#[derive(Clone, Debug)]
pub struct DisplayMap {
    base_line_height_px: f32,
    variable_mode: bool,
    version: u64,
    row_count: u32,
    /// Cumulative `y` pixel offset of each row (`len == row_count + 1`). Empty in uniform `O(1)` mode.
    y_prefix: Vec<f64>,
    row_scales: Vec<(f32, bool, bool, bool)>, // (font_scale, proportional, bold, collapsed)
}

impl DisplayMap {
    pub fn new_uniform(base_line_height_px: f32, row_count: u32, version: u64) -> Self {
        Self {
            base_line_height_px: base_line_height_px.max(1.0),
            variable_mode: false,
            version,
            row_count: row_count.max(1),
            y_prefix: Vec::new(),
            row_scales: Vec::new(),
        }
    }

    /// Rebuilds or updates the projection from a parsed [`MarkdownDocument`] (`< 150µs` for 10,000 lines).
    pub fn sync_markdown(
        &mut self,
        rope: &Rope,
        md: &MarkdownDocument,
        base_line_height_px: f32,
        live_mode: bool,
        version: u64,
    ) {
        let base_h = base_line_height_px.max(1.0);
        let rows = rope.line_count().max(1);

        if !live_mode {
            self.base_line_height_px = base_h;
            self.variable_mode = false;
            self.version = version;
            self.row_count = rows;
            self.y_prefix.clear();
            self.row_scales.clear();
            return;
        }

        if self.variable_mode
            && self.version == version
            && self.row_count == rows
            && (self.base_line_height_px - base_h).abs() < 0.05
        {
            return;
        }

        self.base_line_height_px = base_h;
        self.variable_mode = true;
        self.version = version;
        self.row_count = rows;

        self.y_prefix.clear();
        self.y_prefix.reserve(rows as usize + 1);
        self.row_scales.clear();
        self.row_scales.reserve(rows as usize);

        let mut acc_y = 0.0f64;
        self.y_prefix.push(0.0);

        for r in 0..rows {
            let (h, scale, prop, bold, collapsed) = match md.block_at_row(r) {
                Some(block) => match &block.kind {
                    MdBlockKind::Blank
                    | MdBlockKind::TaskItem { .. }
                    | MdBlockKind::BulletItem { .. }
                    | MdBlockKind::OrderedItem { .. }
                    | MdBlockKind::BlockQuote
                    | MdBlockKind::Paragraph => ((base_h * 1.28).round(), 1.02, true, false, false),
                    MdBlockKind::Heading { level, .. } => match level {
                        1 => ((base_h * 2.20).round(), 1.78, true, true, false),
                        2 => ((base_h * 1.85).round(), 1.46, true, true, false),
                        3 => ((base_h * 1.56).round(), 1.24, true, true, false),
                        4 => ((base_h * 1.38).round(), 1.12, true, true, false),
                        _ => ((base_h * 1.28).round(), 1.04, true, true, false),
                    },
                    MdBlockKind::Callout { .. } => {
                        let is_first = r == block.row_range.start;
                        let row_h = if is_first {
                            (base_h * 1.48).round()
                        } else {
                            (base_h * 1.28).round()
                        };
                        (row_h, 1.0, true, is_first, false)
                    }
                    MdBlockKind::CodeFence { closed, .. } => {
                        if r == block.row_range.start {
                            // Compact header bar displaying language badge
                            ((base_h * 1.20).round(), 0.88, false, true, false)
                        } else if *closed && r + 1 == block.row_range.end {
                            // Slim bottom padding cap of fenced code card
                            (8.0, 0.85, false, false, true)
                        } else {
                            ((base_h * 1.06).round(), 0.96, false, false, false)
                        }
                    }
                    MdBlockKind::Table(tbl) => {
                        if r == tbl.separator_row {
                            // Collapse `| --- | --- |` delimiter line to 0px in visual table view!
                            (0.0, 1.0, true, false, true)
                        } else if r == tbl.start_row {
                            ((base_h * 1.48).round(), 1.0, true, true, false)
                        } else {
                            ((base_h * 1.38).round(), 1.0, true, false, false)
                        }
                    }
                    MdBlockKind::HorizontalRule => {
                        ((base_h * 1.10).round(), 1.0, true, false, false)
                    }
                    MdBlockKind::Image { .. } => (210.0, 0.92, true, false, false),
                },
                None => (base_h, 1.0, false, false, false),
            };

            acc_y += h as f64;
            self.y_prefix.push(acc_y);
            self.row_scales.push((scale, prop, bold, collapsed));
        }
    }

    pub fn sync_uniform(&mut self, base_line_height_px: f32, row_count: u32, version: u64) {
        self.base_line_height_px = base_line_height_px.max(1.0);
        self.variable_mode = false;
        self.version = version;
        self.row_count = row_count.max(1);
        self.y_prefix.clear();
        self.row_scales.clear();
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

    /// Looks up exact `(top_y_px, height_px)` and style metrics of `row` (`O(1)`).
    #[inline]
    pub fn row_metrics(&self, row: u32) -> ProjectedRowMetrics {
        let clamped = row.min(self.row_count.saturating_sub(1));
        if self.variable_mode && (clamped as usize + 1) < self.y_prefix.len() {
            let idx = clamped as usize;
            let top = self.y_prefix[idx];
            let h = (self.y_prefix[idx + 1] - top) as f32;
            let (font_scale, is_proportional, bold, collapsed) = self.row_scales[idx];
            ProjectedRowMetrics {
                top_y_px: top,
                height_px: h,
                font_scale,
                is_proportional,
                bold,
                collapsed,
            }
        } else {
            let h = self.base_line_height_px;
            ProjectedRowMetrics {
                top_y_px: (clamped as f64) * (h as f64),
                height_px: h,
                font_scale: 1.0,
                is_proportional: false,
                bold: false,
                collapsed: false,
            }
        }
    }

    /// Converts a vertical pixel position `pixel_y` into `(row, sub_row_offset_px)` in **`O(log N)`** (`O(1)` for code).
    pub fn row_at_pixel_y(&self, pixel_y: f64) -> (u32, f32) {
        let y = pixel_y.max(0.0);
        if !self.variable_mode || self.y_prefix.len() < 2 {
            let lh = self.base_line_height_px as f64;
            let row = ((y / lh).floor() as u32).min(self.row_count.saturating_sub(1));
            let sub = (y - (row as f64) * lh) as f32;
            return (row, sub);
        }

        let max_row = self.row_count.saturating_sub(1) as usize;
        // `partition_point` finds first index `i` where `y_prefix[i] > y`, so row is `i - 1`
        let upper = self.y_prefix.partition_point(|&off| off <= y);
        let mut row_idx = upper.saturating_sub(1).min(max_row);
        while row_idx < max_row && self.row_scales[row_idx].3 {
            row_idx += 1;
        }
        if self.row_scales[row_idx].3 && row_idx > 0 {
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
        // If we landed on a collapsed row at document boundary, step back onto nearest visible row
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
        dm.sync_markdown(&rope, &md, 20.0, true, 1);

        // H1 is taller than body line
        assert!(dm.row_metrics(0).height_px > dm.row_metrics(1).height_px);
        // Table separator row 3 is collapsed to 0px!
        assert_eq!(dm.row_metrics(3).height_px, 0.0);
        assert!(dm.row_metrics(3).collapsed);

        // Stepping down from row 2 (table header) skips row 3 and lands directly on row 4 (table data)!
        assert_eq!(dm.step_visible_row(2, 1), 4);
        assert_eq!(dm.step_visible_row(4, -1), 2);

        // Binary search pixel_y round-trip
        let m4 = dm.row_metrics(4);
        let (hit_row, sub) = dm.row_at_pixel_y(m4.top_y_px + 5.0);
        assert_eq!(hit_row, 4);
        assert!((sub - 5.0).abs() < 0.01);

        // Trailing blank line (row 5) MUST match Paragraph line height & font_scale (prevents tiny cursor & layout jump!)
        assert_eq!(dm.row_metrics(5).height_px, dm.row_metrics(1).height_px);
        assert_eq!(dm.row_metrics(5).font_scale, dm.row_metrics(1).font_scale);
    }
}
