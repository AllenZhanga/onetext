//! Shared deterministic wrapping & GFM table column layout engine used identically
//! by `onetext-display-map`, `markdown_render.rs`, and mouse hit-testing.

use std::ops::Range;

use unicode_width::UnicodeWidthChar;

use crate::inline::{InlineRun, InlineStyle, parse_inline_runs};
use crate::slash_and_table::GfmTable;

/// Single wrapped inline run segment positioned on a visual sub-line.
#[derive(Clone, Debug)]
pub struct WrappedRunSegment {
    pub line_byte_range: Range<usize>,
    pub style: InlineStyle,
    pub display_override: Option<String>,
    pub x_offset_px: f32,
    pub width_px: f32,
}

/// One visual sub-line produced by [`wrap_inline_runs`].
#[derive(Clone, Debug, Default)]
pub struct WrappedVisualLine {
    pub segments: Vec<WrappedRunSegment>,
    pub width_px: f32,
}

/// Extra horizontal padding `(pad_left, pad_right)` reserved around pill-styled inline runs
/// (`` `code` ``, `$math$`, `==highlight==`) so measurement, rendering, and hit-testing agree identically.
#[inline]
pub fn inline_pill_extra_px(style: &InlineStyle) -> (f32, f32) {
    if style.has_pill() {
        (2.0, 4.0)
    } else {
        (0.0, 0.0)
    }
}

/// Wraps parsed [`InlineRun`]s into visual sub-lines within `max_width_px`, respecting CJK chars,
/// Latin word boundaries, `<br>` hard breaks, and atomic inline math/image overrides.
///
/// Always returns at least 1 [`WrappedVisualLine`].
pub fn wrap_inline_runs<F>(
    line: &str,
    runs: &[InlineRun],
    max_width_px: f32,
    first_line_indent_px: f32,
    mut measure_text: F,
) -> Vec<WrappedVisualLine>
where
    F: FnMut(&str, &InlineStyle) -> f32,
{
    let base_max_w = max_width_px.max(36.0);
    let mut lines: Vec<WrappedVisualLine> = Vec::with_capacity(2);
    let mut cur = WrappedVisualLine::default();
    let mut cur_x = 0.0f32;
    let mut line_max_w = (base_max_w - first_line_indent_px).max(36.0);

    let flush_line = |lines: &mut Vec<WrappedVisualLine>,
                      cur: &mut WrappedVisualLine,
                      cur_x: &mut f32,
                      line_max_w: &mut f32| {
        cur.width_px = *cur_x;
        lines.push(std::mem::take(cur));
        *cur_x = 0.0;
        *line_max_w = base_max_w;
    };

    for run in runs {
        if run.style.hard_break {
            flush_line(&mut lines, &mut cur, &mut cur_x, &mut line_max_w);
            continue;
        }

        let (pad_l, pad_r) = inline_pill_extra_px(&run.style);

        // Atomic override run (e.g. inline LaTeX math or inline image label)
        if let Some(ref ov) = run.display_override {
            let text_w = measure_text(ov, &run.style);
            let total_w = if ov.is_empty() {
                0.0
            } else {
                pad_l + text_w + pad_r
            };
            if cur_x > 0.0 && cur_x + total_w > line_max_w {
                flush_line(&mut lines, &mut cur, &mut cur_x, &mut line_max_w);
            }
            cur.segments.push(WrappedRunSegment {
                line_byte_range: run.line_byte_range.clone(),
                style: run.style.clone(),
                display_override: Some(ov.clone()),
                x_offset_px: cur_x,
                width_px: total_w,
            });
            cur_x += total_w;
            continue;
        }

        let rs = run.line_byte_range.start.min(line.len());
        let re = run.line_byte_range.end.min(line.len()).max(rs);
        if !line.is_char_boundary(rs) || !line.is_char_boundary(re) || rs == re {
            continue;
        }

        let full_slice = &line[rs..re];
        let full_w = measure_text(full_slice, &run.style) + pad_l + pad_r;
        // Fast path: whole run fits on the current visual line
        if cur_x + full_w <= line_max_w {
            cur.segments.push(WrappedRunSegment {
                line_byte_range: rs..re,
                style: run.style.clone(),
                display_override: None,
                x_offset_px: cur_x,
                width_px: full_w,
            });
            cur_x += full_w;
            continue;
        }

        // Keep short pill-styled runs (inline code) intact by wrapping to next line first
        if run.style.has_pill() && cur_x > 0.0 && full_w <= base_max_w {
            flush_line(&mut lines, &mut cur, &mut cur_x, &mut line_max_w);
            cur.segments.push(WrappedRunSegment {
                line_byte_range: rs..re,
                style: run.style.clone(),
                display_override: None,
                x_offset_px: 0.0,
                width_px: full_w,
            });
            cur_x = full_w;
            continue;
        }

        // Atomize `line[rs..re]` into CJK single-char tokens and Latin word tokens
        let atoms = split_breakable_atoms(full_slice);
        let mut chunk_start = 0usize;
        let mut chunk_end = 0usize;
        let mut chunk_w = 0.0f32;
        let mut chunk_has_pad = false;

        let commit_chunk = |cur: &mut WrappedVisualLine,
                            cur_x: &mut f32,
                            cs: usize,
                            ce: usize,
                            cw: f32,
                            style: &InlineStyle,
                            has_pad: bool| {
            if cs < ce {
                let extra = if has_pad { pad_l + pad_r } else { 0.0 };
                let w = cw + extra;
                cur.segments.push(WrappedRunSegment {
                    line_byte_range: (rs + cs)..(rs + ce),
                    style: style.clone(),
                    display_override: None,
                    x_offset_px: *cur_x,
                    width_px: w,
                });
                *cur_x += w;
            }
        };

        for atom in atoms {
            let mut a_s = atom.start;
            let a_e = atom.end;
            let atom_str = &full_slice[a_s..a_e];

            // Skip leading ASCII space when starting a wrapped continuation line
            if cur_x == 0.0 && chunk_start == chunk_end && !lines.is_empty() {
                let trimmed = atom_str.trim_start_matches(' ');
                if trimmed.is_empty() {
                    chunk_start = a_e;
                    chunk_end = a_e;
                    continue;
                }
                let lead = atom_str.len() - trimmed.len();
                a_s += lead;
                if chunk_start == atom.start {
                    chunk_start = a_s;
                }
            }

            let tok = &full_slice[a_s..a_e];
            let tok_w = measure_text(tok, &run.style);
            let pending_pad = if !chunk_has_pad { pad_l + pad_r } else { 0.0 };

            if cur_x + chunk_w + pending_pad + tok_w <= line_max_w {
                if chunk_start == chunk_end {
                    chunk_start = a_s;
                }
                chunk_end = a_e;
                chunk_w += tok_w;
                chunk_has_pad = true;
                continue;
            }

            // Flush accumulated chunk if any
            if chunk_start < chunk_end {
                commit_chunk(
                    &mut cur,
                    &mut cur_x,
                    chunk_start,
                    chunk_end,
                    chunk_w,
                    &run.style,
                    chunk_has_pad,
                );
                chunk_w = 0.0;
                chunk_has_pad = false;
            }

            // Start a new visual line if current line already has content
            if cur_x > 0.0 {
                flush_line(&mut lines, &mut cur, &mut cur_x, &mut line_max_w);
                let trimmed = tok.trim_start_matches(' ');
                let lead = tok.len() - trimmed.len();
                a_s += lead;
                if a_s >= a_e {
                    chunk_start = a_e;
                    chunk_end = a_e;
                    continue;
                }
            }

            let tok2 = &full_slice[a_s..a_e];
            let tok2_w = measure_text(tok2, &run.style);
            if tok2_w + pad_l + pad_r <= line_max_w {
                chunk_start = a_s;
                chunk_end = a_e;
                chunk_w = tok2_w;
                chunk_has_pad = true;
            } else {
                // Single oversized word/code token: split safely across UTF-8 char boundaries
                let mut cs = a_s;
                let mut cw = 0.0f32;
                let mut ch_buf = [0u8; 4];
                for (rel_c, ch) in tok2.char_indices() {
                    let abs_c = a_s + rel_c;
                    let ch_str = ch.encode_utf8(&mut ch_buf);
                    let ch_w = measure_text(ch_str, &run.style);
                    if abs_c > cs && cw + ch_w + pad_l + pad_r > line_max_w {
                        commit_chunk(
                            &mut cur,
                            &mut cur_x,
                            cs,
                            abs_c,
                            cw,
                            &run.style,
                            true,
                        );
                        flush_line(&mut lines, &mut cur, &mut cur_x, &mut line_max_w);
                        cs = abs_c;
                        cw = ch_w;
                    } else {
                        cw += ch_w;
                    }
                }
                chunk_start = cs;
                chunk_end = a_e;
                chunk_w = cw;
                chunk_has_pad = cs < a_e;
            }
        }

        if chunk_start < chunk_end {
            commit_chunk(
                &mut cur,
                &mut cur_x,
                chunk_start,
                chunk_end,
                chunk_w,
                &run.style,
                chunk_has_pad,
            );
        }
    }

    cur.width_px = cur_x;
    lines.push(cur);
    lines
}

fn split_breakable_atoms(text: &str) -> Vec<Range<usize>> {
    let mut atoms = Vec::with_capacity(text.len() / 3 + 2);
    let mut iter = text.char_indices().peekable();
    while let Some((start, ch)) = iter.next() {
        let is_cjk = ch >= '\u{2E80}' || UnicodeWidthChar::width(ch) == Some(2);
        if is_cjk {
            atoms.push(start..(start + ch.len_utf8()));
            continue;
        }
        let mut end = start + ch.len_utf8();
        if ch.is_ascii_whitespace() {
            while let Some(&(_, next_ch)) = iter.peek() {
                if next_ch.is_ascii_whitespace() {
                    let (_, nc) = iter.next().unwrap();
                    end += nc.len_utf8();
                } else {
                    break;
                }
            }
            atoms.push(start..end);
            continue;
        }
        while let Some(&(_, next_ch)) = iter.peek() {
            let next_cjk = next_ch >= '\u{2E80}' || UnicodeWidthChar::width(next_ch) == Some(2);
            if next_cjk || next_ch.is_ascii_whitespace() {
                break;
            }
            let (_, nc) = iter.next().unwrap();
            end += nc.len_utf8();
        }
        // Attach trailing spaces so line breaks happen naturally after words
        while let Some(&(_, next_ch)) = iter.peek() {
            if next_ch == ' ' {
                let (_, nc) = iter.next().unwrap();
                end += nc.len_utf8();
            } else {
                break;
            }
        }
        atoms.push(start..end);
    }
    atoms
}

/// Allocates proportional pixel widths for every column of a GFM table inside `available_w`.
///
/// - Short columns (`M0`, `阶段`) keep their exact compact natural width.
/// - Long columns share remaining width proportionally and wrap cleanly across lines with zero truncation.
/// - Tables with too many columns to fit comfortably keep readable minimum widths and return
///   `total_width > available_w` so the pane enables smooth horizontal scrolling.
pub fn compute_table_column_widths<F>(
    tbl: &GfmTable,
    available_w: f32,
    mut measure_visible_text: F,
) -> (Vec<f32>, f32)
where
    F: FnMut(&str, &InlineStyle, bool) -> f32,
{
    let cols = tbl.col_count().max(1);
    let avail = available_w.max(200.0);
    let mut natural_w = vec![64.0f32; cols];

    for (logical_r, (_, cells)) in tbl.rows.iter().enumerate() {
        let is_header = logical_r == 0;
        for (ci, cell) in cells.iter().enumerate().take(cols) {
            let runs = parse_inline_runs(&cell.text, 0, false);
            let mut max_seg_w = 0.0f32;
            let mut cur_w = 0.0f32;
            for r in &runs {
                if r.style.hard_break {
                    max_seg_w = max_seg_w.max(cur_w);
                    cur_w = 0.0;
                    continue;
                }
                let vis = r.visible_text(&cell.text);
                if !vis.is_empty() {
                    let (pl, pr) = inline_pill_extra_px(&r.style);
                    cur_w += measure_visible_text(vis, &r.style, is_header) + pl + pr;
                }
            }
            max_seg_w = max_seg_w.max(cur_w);
            let padded = (max_seg_w + 26.0).ceil();
            if padded > natural_w[ci] {
                natural_w[ci] = padded;
            }
        }
    }

    let min_w: Vec<f32> = natural_w
        .iter()
        .map(|&nw| nw.clamp(56.0, 120.0))
        .collect();
    let sum_nat: f32 = natural_w.iter().sum();

    if sum_nat <= avail {
        // Gently expand compact tables up to 1.25x so they sit balanced without stretching sparsely
        let target = avail.min(sum_nat * 1.25);
        let scale = if sum_nat > 0.0 {
            target / sum_nat
        } else {
            1.0
        };
        let widths: Vec<f32> = natural_w.iter().map(|&nw| (nw * scale).floor()).collect();
        let total = widths.iter().sum();
        return (widths, total);
    }

    let sum_min: f32 = min_w.iter().sum();
    if sum_min >= avail {
        // Too many columns to fit: keep readable widths so horizontal scrollbar activates cleanly
        let widths: Vec<f32> = natural_w
            .iter()
            .zip(min_w.iter())
            .map(|(&nw, &mw)| mw.max(nw.min(220.0)).ceil())
            .collect();
        let total = widths.iter().sum();
        return (widths, total);
    }

    // Iteratively lock columns whose natural width is at or below the remaining fair share
    let mut locked = vec![false; cols];
    let mut widths = natural_w.clone();
    let mut rem_avail = avail;
    let mut rem_cols = cols;

    loop {
        if rem_cols == 0 {
            break;
        }
        let fair = rem_avail / (rem_cols as f32);
        let mut locked_any = false;
        for ci in 0..cols {
            if !locked[ci] && natural_w[ci] <= fair {
                locked[ci] = true;
                widths[ci] = natural_w[ci].ceil();
                rem_avail -= widths[ci];
                rem_cols -= 1;
                locked_any = true;
            }
        }
        if !locked_any {
            break;
        }
    }

    // Distribute remaining width proportionally to `natural_w` among unlocked wide columns
    let unlocked_sum: f32 = (0..cols)
        .filter(|&ci| !locked[ci])
        .map(|ci| natural_w[ci])
        .sum();
    if unlocked_sum > 0.0 && rem_avail > 0.0 {
        for ci in 0..cols {
            if !locked[ci] {
                let share = rem_avail * (natural_w[ci] / unlocked_sum);
                widths[ci] = share.max(min_w[ci]).floor();
            }
        }
    }

    let total = widths.iter().sum();
    (widths, total)
}
