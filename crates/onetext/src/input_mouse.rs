//! Mouse pointer, click/double-click/drag selection, scrollbar, right-click menu, and wheel handlers.

use std::time::Instant;

use onetext_display_map::compute_line_wrap_ranges;
use onetext_gpu::{TextShaper, TextStyle};
use onetext_markdown::{
    MdBlockKind, TableAlign, compute_table_column_widths, inline_pill_extra_px, parse_inline_runs,
    quote_content_start_in_line, wrap_inline_runs,
};
use onetext_rope::Point;
use onetext_workspace::{SearchInputField, TAB_SPACES};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseScrollDelta};
use winit::window::CursorIcon;

use crate::markdown_render::{measure_inline_run_px, style_for_inline};
use crate::ui_types::{AppOverlayMenu, ContextTarget, PaneLayout, UiAction};
use crate::{DOUBLE_CLICK_WINDOW, OneTextApp, ScrollbarDragSession};

impl OneTextApp {
    /// Maps a screen `(px, py)` inside `pane_layout` to an exact UTF-8 byte offset in that pane's document.
    pub(crate) fn screen_pos_to_doc_offset(&mut self, pane_layout: PaneLayout, px: f32, py: f32) -> Option<usize> {
        let (Some(ws), Some(shaper)) = (self.workspace.as_ref(), self.shaper.as_mut()) else {
            return None;
        };
        let pane = ws.panes.get(pane_layout.pane_idx)?;
        let doc = ws.doc(pane.doc_id)?;
        let snap = doc.snapshot();

        let rel_y = (py - pane_layout.rect.y).max(0.0) as f64 + pane.scroll_y_px;
        let (row, sub_y_off) = pane.display_map.row_at_pixel_y(rel_y);
        let rm = pane.display_map.row_metrics(row);
        let line_range = snap.line_range(row);
        let line = snap.slice_to_string(line_range.clone());

        let base_origin_x = if pane_layout.live_markdown && ws.soft_wrap {
            pane_layout.rect.x + pane_layout.gutter_w + pane_layout.text_pad_left
        } else {
            pane_layout.rect.x + pane_layout.gutter_w + pane_layout.text_pad_left - pane.scroll_x_px
        };

        if !pane_layout.live_markdown {
            let rel_x = (px - base_origin_x).max(0.0);
            let vis_col = rel_x / shaper.metrics().cell_width_px.max(1.0);
            if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
                let mut segs = Vec::with_capacity(8);
                compute_line_wrap_ranges(&line, 0, rm.wrap_max_cols as usize, TAB_SPACES, &mut segs);
                let sub_idx = ((sub_y_off / rm.unit_line_height_px.max(1.0)).floor() as usize)
                    .min(segs.len().saturating_sub(1));
                let seg_r = &segs[sub_idx];
                let seg_slice = &line[seg_r.clone()];
                let mut byte_in_seg =
                    TextShaper::byte_at_visual_column(seg_slice, vis_col, TAB_SPACES);
                if sub_idx + 1 < segs.len() && byte_in_seg >= seg_slice.len() && !seg_slice.is_empty() {
                    byte_in_seg = seg_slice
                        .char_indices()
                        .next_back()
                        .map_or(0, |(idx, _)| idx);
                }
                return Some(line_range.start + seg_r.start + byte_in_seg);
            }
            let byte_col = TextShaper::byte_at_visual_column(&line, vis_col, TAB_SPACES);
            return Some(snap.point_to_offset(Point::new(row, byte_col as u32)));
        }

        // Live Block Markdown proportional, syntax-hidden & soft-wrapped hit-testing
        let base_font_px = shaper.metrics().font_size_px;
        let cell_w = shaper.metrics().cell_width_px;
        let row_font_px = (base_font_px * rm.font_scale).round();
        let theme = crate::theme::Theme::dark();
        let clip_min = pane_layout.rect.x + pane_layout.gutter_w;
        let clip_max = pane_layout.rect.x + pane_layout.rect.w - 14.0;

        let mut content_start = 0usize;
        let mut pen_x = base_origin_x;
        let reveal_raw = doc.md_reveal_active_line_syntax && row == doc.primary_head_point().row;

        if let Some(ref md) = doc.markdown
            && let Some(block) = md.block_at_row(row)
        {
            match &block.kind {
                MdBlockKind::CodeFence { mermaid, .. } => {
                    if mermaid.is_some()
                        && !doc.md_expanded_mermaid_rows.contains(&block.row_range.start)
                    {
                        return Some(line_range.start);
                    }
                    let code_style = TextStyle::mono((base_font_px * 0.94).round());
                    let card_x = clip_min + 4.0;
                    let card_w = (pane_layout.rect.w - pane_layout.gutter_w - 22.0).max(40.0);
                    let fence_line_w = shaper.x_offset_for_styled_byte(&line, code_style, line.len(), TAB_SPACES);
                    let fence_overflow = (fence_line_w + 32.0 - card_w).max(0.0);
                    let eff_sx = if rm.wrapped_lines > 1 { 0.0 } else { pane.scroll_x_px.min(fence_overflow) };
                    let text_x = card_x + 14.0 - eff_sx;
                    if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
                        let mut segs = Vec::with_capacity(8);
                        compute_line_wrap_ranges(
                            &line,
                            0,
                            rm.wrap_max_cols as usize,
                            TAB_SPACES,
                            &mut segs,
                        );
                        let sub_idx = ((sub_y_off / rm.unit_line_height_px.max(1.0)).floor()
                            as usize)
                            .min(segs.len().saturating_sub(1));
                        let seg_r = &segs[sub_idx];
                        let local_b = shaper.byte_at_styled_x(
                            &line[seg_r.clone()],
                            code_style,
                            (px - text_x).max(0.0),
                            TAB_SPACES,
                        );
                        return Some(line_range.start + seg_r.start + local_b);
                    }
                    let local_b =
                        shaper.byte_at_styled_x(&line, code_style, (px - text_x).max(0.0), TAB_SPACES);
                    return Some(line_range.start + local_b);
                }
                MdBlockKind::Table(tbl) if !reveal_raw => {
                    if let Some((logical_r, (_, cells))) = tbl
                        .rows
                        .iter()
                        .enumerate()
                        .find(|(_, (br, _))| *br == row)
                    {
                        let is_header = logical_r == 0;
                        let table_avail_w = (clip_max - clip_min - 12.0).max(200.0);
                        let (col_widths, total_table_w) =
                            compute_table_column_widths(tbl, table_avail_w, |txt, st, hdr| {
                                measure_inline_run_px(shaper, txt, st, base_font_px, hdr)
                            });
                        let eff_sx = pane.scroll_x_px.min((total_table_w - table_avail_w).max(0.0));
                        let mut cell_x = clip_min + 6.0 - eff_sx;
                        for (ci, cell) in cells.iter().enumerate() {
                            let col_w = col_widths.get(ci).copied().unwrap_or(120.0);
                            if px >= cell_x && px <= cell_x + col_w || ci + 1 == cells.len() {
                                let runs = parse_inline_runs(&cell.text, 0, false);
                                let inner_w = (col_w - 24.0).max(32.0);
                                let wrapped = wrap_inline_runs(&cell.text, &runs, inner_w, 0.0, |txt, st| {
                                    measure_inline_run_px(shaper, txt, st, base_font_px, is_header)
                                });
                                let v_idx = (((sub_y_off - rm.pad_top_px).max(0.0)
                                    / rm.unit_line_height_px.max(1.0))
                                    .floor() as usize)
                                    .min(wrapped.len().saturating_sub(1));
                                let vline = &wrapped[v_idx];
                                let align = tbl.alignments.get(ci).copied().unwrap_or(TableAlign::Left);
                                let align_dx = match align {
                                    TableAlign::Left => 0.0,
                                    TableAlign::Center => ((inner_w - vline.width_px) * 0.5).max(0.0),
                                    TableAlign::Right => (inner_w - vline.width_px).max(0.0),
                                };
                                let rel_x = px - (cell_x + 12.0 + align_dx);
                                if rel_x <= 0.0 || vline.segments.is_empty() {
                                    let first_b = vline.segments.first().map_or(0, |s| s.line_byte_range.start);
                                    return Some(cell.content_byte_range.start + first_b.min(cell.text.len()));
                                }
                                for seg in &vline.segments {
                                    if rel_x <= seg.x_offset_px + seg.width_px {
                                        if seg.display_override.is_some() {
                                            return Some(cell.content_byte_range.start + seg.line_byte_range.end.min(cell.text.len()));
                                        }
                                        let (pl, _) = inline_pill_extra_px(&seg.style);
                                        let (ts, _) = style_for_inline(&seg.style, base_font_px, is_header, theme.fg_primary, &theme);
                                        let slice = &cell.text[seg.line_byte_range.clone()];
                                        let sub_b = shaper.byte_at_styled_x(
                                            slice, ts, (rel_x - seg.x_offset_px - pl).max(0.0), TAB_SPACES,
                                        );
                                        return Some(cell.content_byte_range.start + seg.line_byte_range.start + sub_b);
                                    }
                                }
                                let end_b = vline.segments.last().map_or(cell.text.len(), |s| s.line_byte_range.end);
                                return Some(cell.content_byte_range.start + end_b.min(cell.text.len()));
                            }
                            cell_x += col_w;
                        }
                    }
                    return Some(line_range.start);
                }
                MdBlockKind::Heading {
                    content_byte_offset,
                    ..
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                }
                MdBlockKind::TaskItem {
                    indent_cols,
                    content_byte_offset,
                    ..
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                    let box_sz = (base_font_px * 1.05).round().clamp(14.0, 22.0);
                    pen_x += (*indent_cols as f32) * cell_w + box_sz + 9.0;
                }
                MdBlockKind::BulletItem {
                    indent_cols,
                    content_byte_offset,
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                    pen_x += (*indent_cols as f32) * cell_w + 18.0;
                }
                MdBlockKind::OrderedItem {
                    indent_cols,
                    ordinal,
                    content_byte_offset,
                } if !reveal_raw => {
                    content_start = content_byte_offset.saturating_sub(line_range.start);
                    let marker = format!("{ordinal}. ");
                    let mw = shaper.x_offset_for_styled_byte(
                        &marker,
                        TextStyle::sans(row_font_px, true, false),
                        marker.len(),
                        TAB_SPACES,
                    );
                    pen_x += (*indent_cols as f32) * cell_w + mw + 2.0;
                }
                MdBlockKind::Callout { .. } | MdBlockKind::BlockQuote if !reveal_raw => {
                    pen_x += 14.0;
                    content_start = quote_content_start_in_line(&line);
                }
                _ => {}
            }
        }

        let runs = parse_inline_runs(&line, content_start, reveal_raw);
        let mut segs = Vec::with_capacity(8);
        if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
            compute_line_wrap_ranges(
                &line,
                content_start,
                rm.wrap_max_cols as usize,
                TAB_SPACES,
                &mut segs,
            );
        } else {
            let cs = content_start.min(line.len());
            segs.push(cs..line.len());
        }
        let sub_idx = ((sub_y_off / rm.unit_line_height_px.max(1.0)).floor() as usize)
            .min(segs.len().saturating_sub(1));
        let seg_r = &segs[sub_idx];

        if runs.is_empty() || px <= pen_x {
            return Some(line_range.start + seg_r.start.min(line.len()));
        }

        for run in &runs {
            let ov_s = run.line_byte_range.start.max(seg_r.start);
            let ov_e = run.line_byte_range.end.min(seg_r.end);
            if ov_s >= ov_e {
                continue;
            }
            let vis_slice = if let Some(ref ov) = run.display_override {
                if ov_s == run.line_byte_range.start {
                    ov.as_str()
                } else {
                    continue;
                }
            } else {
                &line[ov_s..ov_e]
            };
            let (st, _) = style_for_inline(&run.style, row_font_px, rm.bold, theme.fg_primary, &theme);
            let (pl, pr) = inline_pill_extra_px(&run.style);
            let w = shaper.x_offset_for_styled_byte(vis_slice, st, vis_slice.len(), TAB_SPACES);
            if px <= pen_x + pl + w + pr {
                if run.display_override.is_some() {
                    return Some(line_range.start + ov_e);
                }
                let sub_b = shaper.byte_at_styled_x(vis_slice, st, (px - pen_x - pl).max(0.0), TAB_SPACES);
                return Some(line_range.start + ov_s + sub_b);
            }
            pen_x += pl + w + pr;
        }

        if sub_idx + 1 < segs.len() && seg_r.end > seg_r.start {
            let last_ch_start = line[seg_r.clone()]
                .char_indices()
                .next_back()
                .map_or(seg_r.start, |(idx, _)| seg_r.start + idx);
            return Some(line_range.start + last_ch_start);
        }
        Some(line_range.start + seg_r.end.min(line.len()))
    }

    pub(crate) fn handle_cursor_moved(&mut self, position: PhysicalPosition<f64>) {
        let logical = position.to_logical::<f64>(self.scale_factor.max(0.5));
        self.cursor_pos_logical = logical;
        let mx = logical.x as f32;
        let my = logical.y as f32;

        // Cascading App Menu auto-switches active category on hover (Reference Image 2 UX!)
        if let AppOverlayMenu::AppMenu { active_category } = self.overlay_menu
            && let Some((_, UiAction::HoverAppMenuCategory(cat))) = self
                .last_ui
                .hit_regions
                .iter()
                .rev()
                .find(|(r, _)| r.contains(mx, my))
            && *cat != active_category
        {
            self.overlay_menu = AppOverlayMenu::AppMenu {
                active_category: *cat,
            };
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }

        // Scrollbar thumb dragging (horizontal & vertical)
        if let Some(drag) = self.scrollbar_drag.as_ref()
            && let Some(pl) = self.last_ui.panes.iter().find(|p| p.pane_idx == drag.pane_idx).copied()
            && let Some(ref mut ws) = self.workspace
            && let Some(pane) = ws.panes.get_mut(drag.pane_idx)
        {
            if drag.horizontal {
                if let (Some(track), Some(thumb)) = (pl.h_scrollbar_track, pl.h_scrollbar_thumb) {
                    let travel = (track.w - thumb.w).max(1.0);
                    let prog = ((mx - drag.grab_offset_px - track.x) / travel).clamp(0.0, 1.0);
                    let max_sx = (pl.content_max_w - pl.visible_content_w).max(0.0);
                    pane.scroll_x_px = prog * max_sx;
                }
            } else if let (Some(track), Some(thumb)) = (pl.v_scrollbar_track, pl.v_scrollbar_thumb) {
                let travel = (track.h - thumb.h).max(1.0);
                let prog = ((my - drag.grab_offset_px - track.y) / travel).clamp(0.0, 1.0) as f64;
                let max_sy = (pane.display_map.total_height_px() - (pl.rect.h as f64) * 0.5).max(0.0);
                pane.scroll_y_px = prog * max_sy;
            }
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
            return;
        }

        // Update cursor icon based on hovered region
        if let Some(ref win) = self.window {
            let over_scrollbar = self.last_ui.panes.iter().any(|p| {
                p.h_scrollbar_track.is_some_and(|r| r.contains(mx, my))
                    || p.v_scrollbar_track.is_some_and(|r| r.contains(mx, my))
            });
            let over_button = self
                .last_ui
                .hit_regions
                .iter()
                .rev()
                .find(|(r, _)| r.contains(mx, my))
                .is_some_and(|(r, a)| {
                    let is_full_scrim = matches!(a, UiAction::CloseModal)
                        && r.x <= 1.0
                        && r.y <= 1.0
                        && r.w > 400.0
                        && r.h > 300.0;
                    !is_full_scrim
                        && !matches!(
                            a,
                            UiAction::DismissOverlayMenu | UiAction::ConsumeModalClick
                        )
                });
            let over_text_pane = self
                .last_ui
                .panes
                .iter()
                .any(|p| p.is_text_editor && p.rect.contains(mx, my));
            let icon = if self.block_drag.is_some() {
                CursorIcon::Grabbing
            } else if over_scrollbar {
                CursorIcon::Default
            } else if over_button {
                CursorIcon::Pointer
            } else if over_text_pane && !self.overlay_menu.is_open() {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            };
            win.set_cursor(icon);
        }

        // Live Markdown Block Drag-and-Drop tracking (`⋮⋮`)
        if let Some(ref mut drag) = self.block_drag {
            if let (Some(ws), Some(pl)) = (
                self.workspace.as_ref(),
                self.last_ui
                    .panes
                    .iter()
                    .find(|p| p.pane_idx == drag.pane_idx)
                    .copied(),
            ) && let Some(pane) = ws.panes.get(drag.pane_idx)
            {
                let rel_y = (my - pl.rect.y).max(0.0) as f64 + pane.scroll_y_px;
                let (row, _) = pane.display_map.row_at_pixel_y(rel_y);
                drag.drop_target_row = row;
            }
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
            return;
        }

        // Mouse drag text selection
        if let Some(p_idx) = self.mouse_selecting_pane
            && let Some(pl) = self.last_ui.panes.iter().find(|p| p.pane_idx == p_idx).copied()
            && let Some(off) = self.screen_pos_to_doc_offset(pl, mx, my)
            && let Some(ref mut ws) = self.workspace
            && let Some(doc) = ws.active_doc_mut()
        {
            let snap = doc.snapshot();
            let idx = doc.primary_selection;
            doc.selections[idx].head = snap.anchor_after(off);
            self.ensure_active_cursor_visible();
            self.note_user_activity();
        } else if self
            .last_ui
            .panes
            .iter()
            .any(|p| p.live_markdown && p.rect.contains(mx, my))
            || self
                .last_ui
                .hit_regions
                .iter()
                .any(|(r, _)| r.contains(mx, my))
        {
            // Redraw on hover for block gutter handles & interactive buttons
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }
    }

    pub(crate) fn handle_left_mouse(&mut self, state: ElementState) {
        match state {
            ElementState::Pressed => {
            let mx = self.cursor_pos_logical.x as f32;
            let my = self.cursor_pos_logical.y as f32;

            // Check hit regions front-to-back (`rev()` so close buttons & floating popups take precedence!)
            if let Some((_, action)) = self
                .last_ui
                .hit_regions
                .iter()
                .rev()
                .find(|(r, _)| r.contains(mx, my))
                .cloned()
            {
                self.dispatch_ui_action(action);
                return;
            }

            // Check pane scrollbars before editor text hit-testing
            for pl in self.last_ui.panes.iter().copied() {
                if let (Some(track), Some(thumb)) = (pl.h_scrollbar_track, pl.h_scrollbar_thumb)
                    && track.contains(mx, my)
                {
                    let grab = if thumb.contains(mx, my) {
                        mx - thumb.x
                    } else {
                        thumb.w * 0.5
                    };
                    if let Some(ref mut ws) = self.workspace
                        && let Some(pane) = ws.panes.get_mut(pl.pane_idx)
                    {
                        let travel = (track.w - thumb.w).max(1.0);
                        let prog = ((mx - grab - track.x) / travel).clamp(0.0, 1.0);
                        let max_sx = (pl.content_max_w - pl.visible_content_w).max(0.0);
                        pane.scroll_x_px = prog * max_sx;
                    }
                    self.scrollbar_drag = Some(ScrollbarDragSession {
                        pane_idx: pl.pane_idx,
                        horizontal: true,
                        grab_offset_px: grab,
                    });
                    self.note_user_activity();
                    return;
                }
                if let (Some(track), Some(thumb)) = (pl.v_scrollbar_track, pl.v_scrollbar_thumb)
                    && track.contains(mx, my)
                {
                    let grab = if thumb.contains(mx, my) {
                        my - thumb.y
                    } else {
                        thumb.h * 0.5
                    };
                    if let Some(ref mut ws) = self.workspace
                        && let Some(pane) = ws.panes.get_mut(pl.pane_idx)
                    {
                        let travel = (track.h - thumb.h).max(1.0);
                        let prog = ((my - grab - track.y) / travel).clamp(0.0, 1.0) as f64;
                        let max_sy = (pane.display_map.total_height_px() - (pl.rect.h as f64) * 0.5).max(0.0);
                        pane.scroll_y_px = prog * max_sy;
                    }
                    self.scrollbar_drag = Some(ScrollbarDragSession {
                        pane_idx: pl.pane_idx,
                        horizontal: false,
                        grab_offset_px: grab,
                    });
                    self.note_user_activity();
                    return;
                }
            }

            // Otherwise check if click landed inside an editor pane
            if let Some(pl) = self
                .last_ui
                .panes
                .iter()
                .find(|p| p.rect.contains(mx, my))
                .copied()
            {
                if let Some(ref mut ws) = self.workspace {
                    ws.active_pane = pl.pane_idx;
                    ws.slash_menu = None;
                    ws.terminal.input_focused = false;
                    ws.project_search.active_field = SearchInputField::None;
                }
                if pl.is_text_editor
                    && let Some(off) = self.screen_pos_to_doc_offset(pl, mx, my)
                {
                    let now = Instant::now();
                    let is_double_click = self.last_click.is_some_and(|(t, pos)| {
                        now.duration_since(t) <= DOUBLE_CLICK_WINDOW
                            && (pos.x - self.cursor_pos_logical.x).abs() < 6.0
                            && (pos.y - self.cursor_pos_logical.y).abs() < 6.0
                    });
                    self.last_click = Some((now, self.cursor_pos_logical));

                    let alt = self.modifiers.alt_key();
                    let shift = self.modifiers.shift_key();
                    if let Some(ref mut ws) = self.workspace
                        && let Some(doc) = ws.active_doc_mut()
                    {
                        if is_double_click {
                            let wr = doc.buffer.word_range_at(off);
                            doc.set_single_selection(wr.start, wr.end);
                            self.mouse_selecting_pane = None;
                        } else if alt {
                            doc.toggle_cursor_at(off);
                            self.mouse_selecting_pane = None;
                        } else if shift {
                            let snap = doc.snapshot();
                            let idx = doc.primary_selection;
                            doc.selections[idx].head = snap.anchor_after(off);
                            self.mouse_selecting_pane = Some(pl.pane_idx);
                        } else {
                            doc.set_single_cursor(off);
                            self.mouse_selecting_pane = Some(pl.pane_idx);
                        }
                    }
                    self.note_user_activity();
                }
            }
        }
            ElementState::Released => {
                self.mouse_selecting_pane = None;
                self.scrollbar_drag = None;
                if let Some(drag) = self.block_drag.take()
                    && let Some(ref mut ws) = self.workspace
                {
                    ws.active_pane = drag.pane_idx.min(ws.panes.len().saturating_sub(1));
                    if let Some(doc) = ws.active_doc_mut() {
                        doc.move_markdown_block(drag.block_idx, drag.drop_target_row);
                    }
                    self.note_user_activity();
                }
            }
        }
    }

    pub(crate) fn handle_right_mouse_pressed(&mut self) {
        let mx = self.cursor_pos_logical.x as f32;
        let my = self.cursor_pos_logical.y as f32;
        if let Some((_, target)) = self
            .last_ui
            .context_regions
            .iter()
            .rev()
            .find(|(r, _)| r.contains(mx, my))
            .cloned()
        {
            if let Some(ref mut ws) = self.workspace {
                match &target {
                    ContextTarget::File(p) | ContextTarget::Folder { path: p, .. } => {
                        ws.file_tree.selected_path = Some(p.clone());
                    }
                    ContextTarget::EditorPane { pane_idx } => {
                        ws.active_pane = *pane_idx;
                    }
                    _ => {}
                }
            }
            self.overlay_menu = AppOverlayMenu::ContextMenu {
                x: mx,
                y: my,
                target,
            };
            self.note_user_activity();
        }
    }

    pub(crate) fn handle_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        let mx = self.cursor_pos_logical.x as f32;
        let my = self.cursor_pos_logical.y as f32;
        let (Some(ws), Some(shaper)) = (self.workspace.as_mut(), self.shaper.as_ref())
        else {
            return;
        };
        let metrics = shaper.metrics();
        let (mut dx, mut dy) = match delta {
            MouseScrollDelta::LineDelta(lx, ly) => (
                -lx * metrics.cell_width_px * 3.0,
                -(ly as f64) * (metrics.line_height_px as f64) * 3.0,
            ),
            MouseScrollDelta::PixelDelta(px) => {
                let logical = px.to_logical::<f64>(self.scale_factor.max(0.5));
                (-logical.x as f32, -logical.y)
            }
        };
        if self.modifiers.shift_key() && dx.abs() < 0.01 && dy.abs() > 0.01 {
            dx = dy as f32;
            dy = 0.0;
        }

        // 1. Scroll Bottom Dock (`Terminal` output scrollback) if hovered — never leak wheel to editor!
        if let Some(bd_rect) = self.last_ui.bottom_dock_rect
            && bd_rect.contains(mx, my)
        {
            if ws.docks.active_bottom_panel == "onetext.terminal" {
                let line_step = (dy / (metrics.line_height_px as f64).max(12.0)).round() as isize;
                if line_step != 0 {
                    let max_off = ws.terminal.output_lines.len().saturating_sub(1);
                    // `dy < 0` means wheel up -> increase `scroll_offset_lines` into older output
                    let next = (ws.terminal.scroll_offset_lines as isize - line_step)
                        .clamp(0, max_off as isize)
                        as usize;
                    ws.terminal.scroll_offset_lines = next;
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
                }
            }
            return;
        }

        // 2. Consume wheel inside Right Dock if hovered
        if let Some(rd_rect) = self.last_ui.right_dock_rect
            && rd_rect.contains(mx, my)
        {
            return;
        }

        // 3. Scroll Left Dock if hovered (Explorer file tree, Maven modules, or Extensions list)
        if let Some(sb_rect) = self.last_ui.sidebar_rect
            && sb_rect.contains(mx, my)
        {
            if ws.docks.active_left_panel == "onetext.explorer" {
                let row_h = (metrics.line_height_px * 1.20).round();
                let max_sb =
                    ((ws.file_tree.entries().len() as f32) * row_h - sb_rect.h * 0.5)
                        .max(0.0);
                ws.file_tree.scroll_y_px =
                    (ws.file_tree.scroll_y_px + dy as f32).clamp(0.0, max_sb);
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            } else if ws.docks.active_left_panel == "onetext.search" {
                let max_sc = ((ws.project_search.hits.len() as f32) * 48.0
                    - sb_rect.h * 0.4)
                    .max(0.0);
                ws.project_search.scroll_y_px =
                    (ws.project_search.scroll_y_px + dy as f32).clamp(0.0, max_sc);
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            } else if matches!(
                ws.docks.active_left_panel.as_str(),
                "onetext.outline" | "onetext.maven" | "onetext.extensions"
            ) {
                ws.left_panel_scroll_y_px =
                    (ws.left_panel_scroll_y_px + dy as f32).clamp(0.0, 2400.0);
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            return;
        }

        // Scroll hovered (or active) Editor Pane
        let target_pane = self
            .last_ui
            .panes
            .iter()
            .find(|p| p.rect.contains(mx, my))
            .copied()
            .or_else(|| {
                self.last_ui
                    .panes
                    .iter()
                    .find(|p| p.pane_idx == ws.active_pane)
                    .copied()
            });

        if let Some(pl) = target_pane {
            if !pl.is_text_editor {
                // Smooth MouseWheel zoom inside GPU Image Preview tab!
                if let Some(doc_id) = ws.panes.get(pl.pane_idx).map(|p| p.doc_id)
                    && let Some(doc) = ws.doc_mut(doc_id)
                    && dy.abs() > 0.1
                    && doc.adjust_image_zoom(if dy < 0.0 { 1.12 } else { 0.89 })
                    && let Some(ref win) = self.window
                {
                    win.request_redraw();
                }
                return;
            }
            if let Some(pane) = ws.panes.get_mut(pl.pane_idx) {
                let max_y = (pane.display_map.total_height_px() - (pl.rect.h as f64) * 0.5)
                    .max(0.0);
                pane.scroll_y_px = (pane.scroll_y_px + dy).clamp(0.0, max_y);

                let max_x = (pl.content_max_w - pl.visible_content_w).max(0.0);
                if max_x > 0.0 || pane.scroll_x_px > 0.0 {
                    pane.scroll_x_px = (pane.scroll_x_px + dx).clamp(0.0, max_x);
                }
                // Manual user scrolling exits Follow Mode cleanly
                if dy.abs() > 0.5
                    && let Some(doc_id) = Some(pane.doc_id)
                    && let Some(doc) = ws.doc_mut(doc_id)
                    && let Some(ref mut c) = doc.collab
                    && c.follow_peer_id.is_some()
                {
                    c.follow_peer_id = None;
                    ws.status_notice = Some("已退出视角跟随".into());
                }
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
        }
    }
}
