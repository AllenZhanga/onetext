use std::fmt::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

use onetext_display_map::{MarkdownViewMode, compute_line_wrap_ranges};
use onetext_gpu::{
    FontFamily, GpuRenderer, ImageDraw, ImageInstance, QuadInstance, RenderLayer, Rgba,
    SceneBatch, TextShaper, TextStyle,
};
use onetext_markdown::{
    InlineRun, InlineStyle, MdBlockKind, parse_inline_runs, quote_content_start_in_line,
};
use onetext_rope::Point;
use onetext_syntax::{HighlightSpan, LanguageId, highlight_snippet_lexical};
use onetext_workspace::{TAB_SPACES, Workspace, WorkspaceModal};

use crate::chrome::{render_bottom_status_bar, render_top_tab_bar};
use crate::docks::{
    ACTIVITY_BAR_W, render_activity_bar, render_activity_tooltip, render_bottom_dock,
    render_extensible_left_panel, render_right_dock,
};
use crate::menus::render_overlay_menus;
use crate::modals::render_active_modal;
use crate::sidebar::render_sidebar;
use crate::theme::Theme;
use crate::ui_types::{
    ContextTarget, FrameUiOutput, PaneLayout, Rect, TelemetryHud, UiAction, draw_pill_button,
};
use crate::viewer::render_special_document_view;

/// Builds the full multi-layer GPU [`SceneBatch`] orchestrating modular Chrome, Sidebar,
/// Split Panes (Code + Live Feishu-style Markdown + Image Viewer + Binary Guard), and Overlay Menus.
pub struct WorkspaceSceneBuilder {
    theme: Theme,
    line_scratch: String,
    num_scratch: String,
    hud_scratch: String,
    spans_scratch: Vec<HighlightSpan>,
    fence_spans_scratch: Vec<HighlightSpan>,
    wrap_scratch: Vec<Range<usize>>,
}

impl Default for WorkspaceSceneBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceSceneBuilder {
    pub fn new() -> Self {
        Self {
            theme: Theme::dark(),
            line_scratch: String::with_capacity(1024),
            num_scratch: String::with_capacity(32),
            hud_scratch: String::with_capacity(256),
            spans_scratch: Vec::with_capacity(512),
            fence_spans_scratch: Vec::with_capacity(256),
            wrap_scratch: Vec::with_capacity(16),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build(
        &mut self,
        ws: &mut Workspace,
        renderer: &mut GpuRenderer,
        shaper: &mut TextShaper,
        viewport_w: u32,
        viewport_h: u32,
        hud: TelemetryHud,
        scene: &mut SceneBatch,
    ) -> FrameUiOutput {
        scene.clear();
        let mut out = FrameUiOutput::default();
        let theme = self.theme;

        let vw = viewport_w as f32;
        let vh = viewport_h as f32;
        let base_metrics = shaper.metrics();
        let base_lh = base_metrics.line_height_px;
        let cell_w = base_metrics.cell_width_px;

        let ui_font_px = (base_metrics.font_size_px * 0.90).clamp(11.0, 28.0);
        let ui_style = TextStyle::sans(ui_font_px, false, false);
        let ui_bold_style = TextStyle::sans(ui_font_px, true, false);

        let border_subtle = theme.border_hairline;
        let accent = theme.accent;
        let fg_primary = theme.fg_primary;
        let fg_muted = theme.fg_secondary;
        let fg_dim = theme.fg_muted;

        scene.clear_color = theme.bg_canvas;

        let tab_bar_h = (base_lh + 14.0).round();
        let status_bar_h = (base_lh + 8.0).round();
        let main_y = tab_bar_h;
        let main_h = (vh - tab_bar_h - status_bar_h).max(base_lh);

        let activity_w = ACTIVITY_BAR_W;
        let left_panel_w = if ws.sidebar_visible {
            ws.sidebar_width_px.min((vw * 0.36).max(180.0)).round()
        } else {
            0.0
        };
        let right_dock_w = if ws.docks.right_visible {
            ws.docks.right_width_px.min((vw * 0.32).max(180.0)).round()
        } else {
            0.0
        };
        let bottom_dock_h = if ws.docks.bottom_visible {
            ws.docks
                .bottom_height_px
                .min((main_h * 0.45).max(110.0))
                .round()
        } else {
            0.0
        };

        // Layer 0: Top Application & Tab Bar
        {
            let chrome = scene.push_layer(None);
            render_top_tab_bar(
                ws,
                &theme,
                renderer,
                shaper,
                ui_style,
                ui_bold_style,
                vw,
                tab_bar_h,
                &hud,
                chrome,
                &mut out,
            );
        }

        // Layer 1a: Far-Left Extensible Activity Bar (`0..42px`)
        let activity_tooltip =
            render_activity_bar(ws, &theme, main_y, main_h, &hud, scene, &mut out);

        // Layer 1b: Left Primary Dock Slot (Project Explorer or Registered Plugin Panel)
        if ws.sidebar_visible && left_panel_w > 40.0 {
            if ws.docks.active_left_panel == "onetext.explorer" {
                render_sidebar(
                    ws,
                    &theme,
                    shaper,
                    ui_style,
                    ui_bold_style,
                    activity_w,
                    main_y,
                    main_h,
                    left_panel_w,
                    base_lh,
                    &hud,
                    scene,
                    &mut out,
                );
            } else {
                render_extensible_left_panel(
                    ws,
                    &theme,
                    shaper,
                    ui_style,
                    ui_bold_style,
                    activity_w,
                    main_y,
                    main_h,
                    left_panel_w,
                    base_lh,
                    &hud,
                    scene,
                    &mut out,
                );
            }
        }

        // ====================================================================
        // Layer 2..N: Split Editor Panes (Code + Feishu/Notion Live Markdown)
        // ====================================================================
        let panes_area_x = activity_w + left_panel_w;
        let panes_area_w = (vw - panes_area_x - right_dock_w).max(80.0);
        let panes_area_h = (main_h - bottom_dock_h).max(base_lh);
        let pane_count = ws.panes.len().max(1);
        let single_pane_w = (panes_area_w / pane_count as f32).floor();

        let search_query = match &ws.modal {
            WorkspaceModal::InFileSearch { query } if !query.is_empty() => Some(query.clone()),
            _ => None,
        };

        let ws_root_dir = ws.file_tree.root().map(Path::to_path_buf);
        let mut floating_format_anchor: Option<(f32, f32)> = None;

        for pane_idx in 0..ws.panes.len() {
            let px = panes_area_x + (pane_idx as f32) * single_pane_w;
            let pw = if pane_idx + 1 == pane_count {
                (panes_area_x + panes_area_w - px).max(40.0)
            } else {
                single_pane_w
            };
            let pane_rect = Rect::new(px, main_y, pw, panes_area_h);
            let is_focused_pane = pane_idx == ws.active_pane;
            let md_mode = ws.pane_markdown_mode(pane_idx);

            let doc_id = ws.panes[pane_idx].doc_id;
            let is_live_md = ws
                .doc(doc_id)
                .is_some_and(|d| d.is_markdown() && md_mode == MarkdownViewMode::LiveBlock);

            // Synchronize DisplayMap for this pane (`O(1)` when version/height/wrap unchanged)
            {
                let doc_info = ws.doc(doc_id).map(|d| {
                    let rev_row = (is_focused_pane && d.md_reveal_active_line_syntax)
                        .then(|| d.primary_head_point().row);
                    (d.snapshot(), d.markdown.clone(), rev_row)
                });
                if let Some((snap, md_opt, active_rev_row)) = doc_info {
                    let digits_est = decimal_digits(snap.line_count()).max(3) as f32;
                    let gutter_est = if is_live_md {
                        (cell_w * 5.2).round().max(42.0)
                    } else {
                        ((digits_est + 3.0) * cell_w).round()
                    };
                    let pad_est = if is_live_md {
                        (cell_w * 1.5).round()
                    } else {
                        (cell_w * 1.2).round()
                    };
                    let avail_text_px = (pane_rect.w - gutter_est - pad_est - 18.0).max(80.0);
                    let wrap_cols = ws
                        .soft_wrap
                        .then(|| ((avail_text_px / cell_w.max(4.0)).floor() as usize).max(16));

                    let pane = &mut ws.panes[pane_idx];
                    if ws.soft_wrap {
                        pane.scroll_x_px = 0.0;
                    }
                    if is_live_md && let Some(ref md) = md_opt {
                        pane.display_map.sync_markdown(
                            snap.rope(),
                            md,
                            base_lh,
                            true,
                            wrap_cols,
                            TAB_SPACES,
                            active_rev_row,
                            snap.version(),
                        );
                    } else {
                        pane.display_map.sync_code_or_raw(
                            snap.rope(),
                            base_lh,
                            wrap_cols,
                            TAB_SPACES,
                            snap.version(),
                        );
                    }
                }
            }

            let pane_layer = scene.push_layer(Some(pane_rect.to_scissor()));

            // Vertical divider between split panes
            if pane_idx > 0 {
                pane_layer.fg_quads.push(QuadInstance::solid(
                    pane_rect.x,
                    pane_rect.y,
                    1.0,
                    pane_rect.h,
                    border_subtle,
                ));
            }

            let scroll_y = ws.panes[pane_idx].scroll_y_px;
            let scroll_x = ws.panes[pane_idx].scroll_x_px;
            let dm = ws.panes[pane_idx].display_map.clone();

            let special_view = ws.doc(doc_id).and_then(|d| {
                (!d.is_text_editable()).then(|| {
                    let plug_opt = match &d.view_kind {
                        onetext_workspace::DocumentViewKind::PluginDetail { plugin_id } => {
                            ws.extensions.marketplace_by_id(plugin_id).cloned()
                        }
                        _ => None,
                    };
                    (
                        d.title.clone(),
                        d.file_path.clone(),
                        d.view_kind.clone(),
                        plug_opt,
                    )
                })
            });

            if let Some((title_clone, path_clone, vk_clone, plug_opt)) = special_view {
                out.panes.push(PaneLayout {
                    pane_idx,
                    rect: pane_rect,
                    gutter_w: 0.0,
                    text_pad_left: 0.0,
                    live_markdown: false,
                    is_text_editor: false,
                });
                let term_env_clone = ws.terminal.env.clone();
                render_special_document_view(
                    doc_id,
                    &title_clone,
                    path_clone.as_deref(),
                    &vk_clone,
                    plug_opt.as_ref(),
                    &term_env_clone,
                    pane_rect,
                    &theme,
                    renderer,
                    shaper,
                    ui_style,
                    ui_bold_style,
                    base_lh,
                    hud.mouse_x,
                    hud.mouse_y,
                    pane_layer,
                    &mut out.hit_regions,
                );
                continue;
            }

            let Some(doc) = ws.doc_mut(doc_id) else {
                continue;
            };

            let snap = doc.snapshot();
            let total_lines = snap.line_count();
            let digits = decimal_digits(total_lines).max(3) as f32;
            let gutter_w = if is_live_md {
                (cell_w * 5.2).round().max(42.0) // Hover `+` and `⋮⋮` block handle gutter!
            } else {
                ((digits + 3.0) * cell_w).round()
            };
            let text_pad_left = if is_live_md {
                (cell_w * 1.5).round()
            } else {
                (cell_w * 1.2).round()
            };

            out.panes.push(PaneLayout {
                pane_idx,
                rect: pane_rect,
                gutter_w,
                text_pad_left,
                live_markdown: is_live_md,
                is_text_editor: true,
            });
            out.context_regions
                .push((pane_rect, ContextTarget::EditorPane { pane_idx }));

            if !is_live_md {
                pane_layer.bg_quads.push(QuadInstance::solid(
                    pane_rect.x,
                    pane_rect.y,
                    gutter_w,
                    pane_rect.h,
                    theme.bg_gutter,
                ));
                pane_layer.bg_quads.push(QuadInstance::solid(
                    pane_rect.x + gutter_w - 1.0,
                    pane_rect.y,
                    1.0,
                    pane_rect.h,
                    border_subtle,
                ));
            }

            // Determine visible row range via `O(log N)` DisplayMap lookup
            let (first_row, _) = dm.row_at_pixel_y(scroll_y);
            let mut end_row = first_row;
            while end_row < total_lines {
                let rm = dm.row_metrics(end_row);
                end_row += 1;
                if rm.top_y_px + (rm.height_px as f64) > scroll_y + (pane_rect.h as f64) + 64.0 {
                    break;
                }
            }

            // Extract syntax highlights for visible viewport byte range only!
            let vp_byte_start = snap.line_range(first_row).start;
            let vp_byte_end = snap.line_range(end_row.saturating_sub(1)).end;
            doc.syntax
                .highlight_range(snap.rope(), vp_byte_start..vp_byte_end, &mut self.spans_scratch);

            let search_hits = if let Some(ref q) = search_query {
                snap.find_all_in_range(q, vp_byte_start..vp_byte_end, 256)
            } else {
                Vec::new()
            };

            let primary_pt = doc.primary_head_point();
            let selections_snapshot = doc.selections.clone();
            let md_doc_opt = doc.markdown.clone();
            let reveal_active_syntax = doc.md_reveal_active_line_syntax;
            let doc_dir = doc
                .file_path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(|| ws_root_dir.clone());
            let ime_preedit = doc.ime_preedit.clone();

            let text_origin_x = pane_rect.x + gutter_w + text_pad_left - scroll_x;

            // Pre-render multi-row Markdown block cards (Callout backgrounds & Fenced Code cards)
            if is_live_md && let Some(ref md) = md_doc_opt {
                let mut seen_block = None;
                for r in first_row..end_row {
                    let Some(block) = md.block_at_row(r) else {
                        continue;
                    };
                    if seen_block == Some(block.index) {
                        continue;
                    }
                    seen_block = Some(block.index);

                    let top_m = dm.row_metrics(block.row_range.start);
                    let last_m = dm.row_metrics(block.row_range.end.saturating_sub(1));
                    let card_y = pane_rect.y + (top_m.top_y_px - scroll_y) as f32 + 2.0;
                    let card_h = ((last_m.top_y_px + last_m.height_px as f64) - top_m.top_y_px)
                        as f32
                        - 4.0;
                    let card_x = pane_rect.x + gutter_w + 4.0;
                    let card_w = (pane_rect.w - gutter_w - 22.0).max(40.0);

                    // Hover Block Gutter Handles (`+` and `⋮⋮`)
                    if pane_rect.contains(hud.mouse_x, hud.mouse_y)
                        && hud.mouse_y >= card_y - 2.0
                        && hud.mouse_y <= card_y + card_h + 4.0
                        && !matches!(block.kind, MdBlockKind::Blank)
                    {
                        let plus_r = Rect::new(pane_rect.x + 4.0, card_y + 1.0, 18.0, 20.0);
                        let drag_r = Rect::new(pane_rect.x + 23.0, card_y + 1.0, 18.0, 20.0);
                        let ph = plus_r.contains(hud.mouse_x, hud.mouse_y);
                        let dh = drag_r.contains(hud.mouse_x, hud.mouse_y);

                        // `+` Insert Handle + Crisp 6-Dot GPU Vector Drag Grip (never shows `?`!)
                        if ph {
                            pane_layer.bg_quads.push(QuadInstance::rounded(
                                plus_r.x,
                                plus_r.y,
                                plus_r.w,
                                plus_r.h,
                                4.0,
                                Rgba::from_hex(0x232B3E, 1.0),
                                0.0,
                                Rgba::TRANSPARENT,
                            ));
                        }
                        shaper.shape_styled(
                            "+",
                            ui_bold_style,
                            plus_r.x + 4.0,
                            plus_r.y,
                            plus_r.h,
                            pane_rect.x,
                            pane_rect.x + gutter_w,
                            TAB_SPACES,
                            if ph { accent } else { fg_dim },
                            &mut pane_layer.mono_glyphs,
                            &mut pane_layer.color_glyphs,
                        );

                        if dh {
                            pane_layer.bg_quads.push(QuadInstance::rounded(
                                drag_r.x,
                                drag_r.y,
                                drag_r.w,
                                drag_r.h,
                                4.0,
                                Rgba::from_hex(0x232B3E, 1.0),
                                0.0,
                                Rgba::TRANSPARENT,
                            ));
                        }
                        let dot_col = if dh { accent } else { fg_dim };
                        for col_i in 0..2 {
                            for row_i in 0..3 {
                                let dx = (drag_r.x + 5.5 + (col_i as f32) * 4.5).round();
                                let dy = (drag_r.y + 4.5 + (row_i as f32) * 4.5).round();
                                pane_layer.fg_quads.push(QuadInstance::rounded(
                                    dx,
                                    dy,
                                    2.4,
                                    2.4,
                                    1.2,
                                    dot_col,
                                    0.0,
                                    Rgba::TRANSPARENT,
                                ));
                            }
                        }
                        out.hit_regions.push((
                            plus_r,
                            UiAction::InsertBlockBelow {
                                pane_idx,
                                after_row: block.row_range.end.saturating_sub(1),
                            },
                        ));
                        out.hit_regions.push((
                            drag_r,
                            UiAction::StartBlockDrag {
                                pane_idx,
                                block_idx: block.index,
                            },
                        ));
                    }

                    match &block.kind {
                        MdBlockKind::Callout { kind, .. } => {
                            let bg = Rgba::from_hex(kind.bg_hex(), 0.92);
                            let ac = Rgba::from_hex(kind.accent_hex(), 1.0);
                            pane_layer.bg_quads.push(QuadInstance::rounded(
                                card_x,
                                card_y,
                                card_w,
                                card_h.max(18.0),
                                7.0,
                                bg,
                                1.0,
                                Rgba::from_hex(kind.accent_hex(), 0.30),
                            ));
                            pane_layer.bg_quads.push(QuadInstance::rounded(
                                card_x,
                                card_y + 2.0,
                                4.0,
                                (card_h - 4.0).max(12.0),
                                2.0,
                                ac,
                                0.0,
                                Rgba::TRANSPARENT,
                            ));
                        }
                        MdBlockKind::CodeFence {
                            language_tag,
                            language_id,
                            ..
                        } => {
                            pane_layer.bg_quads.push(QuadInstance::rounded(
                                card_x,
                                card_y,
                                card_w,
                                card_h.max(22.0),
                                7.0,
                                Rgba::from_hex(0x131722, 1.0),
                                1.0,
                                Rgba::from_hex(0x262E42, 1.0),
                            ));
                            let badge = if language_tag.is_empty() {
                                language_id.display_name()
                            } else {
                                language_tag.as_str()
                            };
                            let bw = shaper.x_offset_for_styled_byte(
                                badge,
                                ui_style,
                                badge.len(),
                                TAB_SPACES,
                            );
                            shaper.shape_styled(
                                badge,
                                ui_bold_style,
                                card_x + card_w - bw - 14.0,
                                card_y + 2.0,
                                top_m.height_px,
                                card_x,
                                card_x + card_w,
                                TAB_SPACES,
                                accent,
                                &mut pane_layer.mono_glyphs,
                                &mut pane_layer.color_glyphs,
                            );
                        }
                        MdBlockKind::BlockQuote => {
                            pane_layer.bg_quads.push(QuadInstance::rounded(
                                card_x + 2.0,
                                card_y + 2.0,
                                3.5,
                                (card_h - 4.0).max(12.0),
                                1.5,
                                Rgba::from_hex(0x475569, 1.0),
                                0.0,
                                Rgba::TRANSPARENT,
                            ));
                        }
                        MdBlockKind::Table(_) => {
                            // Floating mini table action pills on active/hovered table!
                            let hovered_tbl = hud.mouse_y >= card_y - 6.0
                                && hud.mouse_y <= card_y + card_h + 6.0
                                && pane_rect.contains(hud.mouse_x, hud.mouse_y);
                            let cursor_in_tbl = block.row_range.contains(&primary_pt.row);
                            if hovered_tbl || cursor_in_tbl {
                                let mut tx = card_x + card_w;
                                tx = draw_pill_button(
                                    pane_layer,
                                    shaper,
                                    &theme,
                                    ui_style,
                                    tx,
                                    (card_y - 22.0).max(pane_rect.y + 2.0),
                                    20.0,
                                    "对齐",
                                    false,
                                    hud.mouse_x,
                                    hud.mouse_y,
                                    UiAction::TableFormat(pane_idx),
                                    &mut out.hit_regions,
                                ) - 4.0;
                                tx = draw_pill_button(
                                    pane_layer,
                                    shaper,
                                    &theme,
                                    ui_style,
                                    tx,
                                    (card_y - 22.0).max(pane_rect.y + 2.0),
                                    20.0,
                                    "+列",
                                    false,
                                    hud.mouse_x,
                                    hud.mouse_y,
                                    UiAction::TableAddCol(pane_idx),
                                    &mut out.hit_regions,
                                ) - 4.0;
                                let _ = draw_pill_button(
                                    pane_layer,
                                    shaper,
                                    &theme,
                                    ui_style,
                                    tx,
                                    (card_y - 22.0).max(pane_rect.y + 2.0),
                                    20.0,
                                    "+行",
                                    false,
                                    hud.mouse_x,
                                    hud.mouse_y,
                                    UiAction::TableAddRow(pane_idx),
                                    &mut out.hit_regions,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }

            // Render visible rows
            for row in first_row..end_row {
                let rm = dm.row_metrics(row);
                if rm.collapsed && rm.height_px <= 1.0 {
                    continue;
                }
                let line_y = pane_rect.y + (rm.top_y_px - scroll_y) as f32;
                let line_h = rm.height_px;
                if line_y >= pane_rect.y + pane_rect.h {
                    break;
                }

                let is_active_row = is_focused_pane && row == primary_pt.row;
                let line_byte_range = snap.line_range(row);
                self.line_scratch.clear();
                snap.write_slice(line_byte_range.clone(), &mut self.line_scratch);

                if is_live_md && let Some(ref md) = md_doc_opt {
                    self.render_live_markdown_row(
                        row,
                        line_y,
                        line_h,
                        &rm,
                        &line_byte_range,
                        pane_idx,
                        pane_rect,
                        gutter_w,
                        text_origin_x,
                        base_metrics.font_size_px,
                        cell_w,
                        is_focused_pane,
                        is_active_row,
                        reveal_active_syntax && is_active_row,
                        &selections_snapshot,
                        &snap,
                        md,
                        doc_dir.as_deref(),
                        &hud,
                        renderer,
                        shaper,
                        pane_layer,
                        &mut out,
                        &mut floating_format_anchor,
                    );
                    continue;
                }

                // ============================================================
                // Standard Code / Raw Source Mode Row Rendering (supports Soft Wrap!)
                // ============================================================
                let unit_h = rm.unit_line_height_px.max(1.0);
                if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
                    compute_line_wrap_ranges(
                        &self.line_scratch,
                        0,
                        rm.wrap_max_cols as usize,
                        TAB_SPACES,
                        &mut self.wrap_scratch,
                    );
                } else {
                    self.wrap_scratch.clear();
                    self.wrap_scratch.push(0..self.line_scratch.len());
                }
                let seg_count = self.wrap_scratch.len();

                if is_active_row && selections_snapshot.iter().all(|s| s.is_empty(&snap)) {
                    pane_layer.bg_quads.push(QuadInstance::solid(
                        pane_rect.x + gutter_w,
                        line_y,
                        (pane_rect.w - gutter_w).max(0.0),
                        line_h,
                        Rgba::from_hex(0x191E2B, 0.88),
                    ));
                }

                // Gutter line number (anchored on first visual sub-line of this logical row)
                self.num_scratch.clear();
                let _ = write!(&mut self.num_scratch, "{}", row + 1);
                let num_cols = self.num_scratch.len() as f32;
                let num_x = pane_rect.x + (gutter_w - (1.4 + num_cols) * cell_w).max(4.0);
                shaper.shape_line(
                    &self.num_scratch,
                    num_x,
                    line_y,
                    pane_rect.x,
                    pane_rect.x + gutter_w,
                    TAB_SPACES,
                    if is_active_row {
                        Rgba::from_hex(0x94A3B8, 1.0)
                    } else {
                        Rgba::from_hex(0x4E576E, 1.0)
                    },
                    &mut pane_layer.mono_glyphs,
                    &mut pane_layer.color_glyphs,
                );

                let row_with_nl_end = if row + 1 < total_lines {
                    line_byte_range.end + 1
                } else {
                    line_byte_range.end
                };

                for seg_i in 0..seg_count {
                    let seg_r = self.wrap_scratch[seg_i].clone();
                    let sub_y = line_y + (seg_i as f32) * unit_h;
                    if sub_y + unit_h < pane_rect.y || sub_y > pane_rect.y + pane_rect.h {
                        continue;
                    }
                    let seg_str = &self.line_scratch[seg_r.clone()];
                    let seg_abs_start = line_byte_range.start + seg_r.start;
                    let is_last_seg = seg_i + 1 == seg_count;

                    // Search match highlights (`Ctrl + F`) within this visual sub-line
                    for hit in &search_hits {
                        if hit.start < line_byte_range.start + seg_r.end
                            && hit.end > seg_abs_start
                        {
                            let ls = hit.start.saturating_sub(seg_abs_start);
                            let le = hit
                                .end
                                .saturating_sub(seg_abs_start)
                                .min(seg_str.len());
                            let cs =
                                TextShaper::visual_column_at_byte(seg_str, ls, TAB_SPACES) as f32;
                            let ce =
                                TextShaper::visual_column_at_byte(seg_str, le, TAB_SPACES) as f32;
                            let sx = (text_origin_x + cs * cell_w).max(pane_rect.x + gutter_w);
                            let ex = (text_origin_x + ce * cell_w).min(pane_rect.x + pane_rect.w);
                            if ex > sx {
                                pane_layer.bg_quads.push(QuadInstance::rounded(
                                    sx,
                                    sub_y + 1.0,
                                    ex - sx,
                                    unit_h - 2.0,
                                    3.0,
                                    Rgba::from_hex(0xF59E0B, 0.36),
                                    1.0,
                                    Rgba::from_hex(0xFBBF24, 0.75),
                                ));
                            }
                        }
                    }

                    // Multi-cursor selection highlights & beam carets on this sub-line
                    let seg_abs_end_with_nl = if is_last_seg {
                        row_with_nl_end
                    } else {
                        line_byte_range.start + seg_r.end
                    };
                    for (sel_i, sel) in selections_snapshot.iter().enumerate() {
                        let sr = sel.byte_range(&snap);
                        if !sr.is_empty()
                            && sr.start < seg_abs_end_with_nl
                            && sr.end > seg_abs_start
                        {
                            let ls = sr.start.saturating_sub(seg_abs_start);
                            let le = sr
                                .end
                                .saturating_sub(seg_abs_start)
                                .min(seg_str.len());
                            let cs =
                                TextShaper::visual_column_at_byte(seg_str, ls, TAB_SPACES) as f32;
                            let mut ce =
                                TextShaper::visual_column_at_byte(seg_str, le, TAB_SPACES) as f32;
                            if is_last_seg && sr.end > line_byte_range.end {
                                ce += 1.0;
                            }
                            let sx = (text_origin_x + cs * cell_w).max(pane_rect.x + gutter_w);
                            let ex = (text_origin_x + ce * cell_w)
                                .max(sx + 2.0)
                                .min(pane_rect.x + pane_rect.w);
                            if ex > sx {
                                pane_layer.bg_quads.push(QuadInstance::rounded(
                                    sx,
                                    sub_y,
                                    ex - sx,
                                    unit_h,
                                    3.0,
                                    Rgba::from_hex(0x264F78, 0.75),
                                    0.0,
                                    Rgba::TRANSPARENT,
                                ));
                                if is_focused_pane
                                    && doc.is_markdown()
                                    && sel_i == doc.primary_selection
                                    && floating_format_anchor.is_none()
                                {
                                    floating_format_anchor = Some((sx, sub_y));
                                }
                            }
                        }

                        // Cursor caret on this visual sub-line
                        let head_off = snap.resolve_anchor(&sel.head);
                        let head_pt = snap.offset_to_point(head_off);
                        let col_b = head_pt.column as usize;
                        let on_this_seg = is_focused_pane
                            && head_pt.row == row
                            && col_b >= seg_r.start
                            && (col_b < seg_r.end || (is_last_seg && col_b <= seg_r.end));

                        if on_this_seg {
                            let local_col = col_b.saturating_sub(seg_r.start).min(seg_str.len());
                            let vis_col =
                                TextShaper::visual_column_at_byte(seg_str, local_col, TAB_SPACES)
                                    as f32;
                            let cx = text_origin_x + vis_col * cell_w;
                            if sel_i == doc.primary_selection {
                                out.active_cursor_screen = (cx, sub_y, unit_h);
                                if let Some(ref pre) = ime_preedit
                                    && !pre.is_empty()
                                {
                                    let end_x = shaper.shape_line(
                                        pre,
                                        cx,
                                        sub_y,
                                        pane_rect.x + gutter_w,
                                        pane_rect.x + pane_rect.w,
                                        TAB_SPACES,
                                        accent,
                                        &mut pane_layer.mono_glyphs,
                                        &mut pane_layer.color_glyphs,
                                    );
                                    pane_layer.fg_quads.push(QuadInstance::solid(
                                        cx.max(pane_rect.x + gutter_w),
                                        sub_y + unit_h - 2.0,
                                        (end_x - cx).max(cell_w),
                                        2.0,
                                        accent,
                                    ));
                                }
                            }
                            if hud.cursor_visible && cx >= pane_rect.x + gutter_w - 1.0 {
                                pane_layer.fg_quads.push(QuadInstance::rounded(
                                    cx.round(),
                                    sub_y + 1.0,
                                    2.0,
                                    (unit_h - 2.0).max(2.0),
                                    1.0,
                                    if sel_i == doc.primary_selection {
                                        Rgba::from_hex(0x58A6FF, 1.0)
                                    } else {
                                        Rgba::from_hex(0x38BDF8, 0.85)
                                    },
                                    0.0,
                                    Rgba::TRANSPARENT,
                                ));
                            }
                        }
                    }

                    // Syntax-highlighted code runs for this visual sub-line!
                    shape_code_line_with_highlights(
                        seg_str,
                        seg_abs_start,
                        &self.spans_scratch,
                        shaper.default_mono_style(),
                        text_origin_x,
                        sub_y,
                        unit_h,
                        pane_rect.x + gutter_w,
                        pane_rect.x + pane_rect.w,
                        shaper,
                        pane_layer,
                    );
                }
            }

            // Block Drag Drop-Target Indicator Line
            if is_live_md
                && let Some((_, target_row)) = hud.dragging_block
            {
                let drop_y = if target_row < total_lines {
                    pane_rect.y + (dm.row_metrics(target_row).top_y_px - scroll_y) as f32
                } else {
                    pane_rect.y + (dm.total_height_px() - scroll_y) as f32
                };
                if drop_y >= pane_rect.y && drop_y <= pane_rect.y + pane_rect.h {
                    pane_layer.fg_quads.push(QuadInstance::rounded(
                        pane_rect.x + gutter_w,
                        drop_y - 1.5,
                        pane_rect.w - gutter_w - 16.0,
                        3.0,
                        1.5,
                        accent,
                        0.0,
                        Rgba::TRANSPARENT,
                    ));
                }
            }

            // Scrollbar thumb for this pane
            let total_content_h = dm.total_height_px();
            if total_content_h > pane_rect.h as f64 {
                let ratio = (pane_rect.h as f64 / total_content_h).clamp(0.02, 1.0);
                let thumb_h = ((pane_rect.h as f64) * ratio).max(24.0) as f32;
                let max_sc = (total_content_h - (pane_rect.h as f64) * 0.5).max(1.0);
                let prog = (scroll_y / max_sc).clamp(0.0, 1.0) as f32;
                let thumb_y = pane_rect.y + prog * (pane_rect.h - thumb_h).max(0.0);
                pane_layer.fg_quads.push(QuadInstance::rounded(
                    pane_rect.x + pane_rect.w - 7.0,
                    thumb_y,
                    5.0,
                    thumb_h,
                    2.5,
                    Rgba::from_hex(0x3B4358, 0.65),
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
        }

        // ====================================================================
        // Collapsible Bottom Panel Dock (`Ctrl+J`) & Right Auxiliary Dock (`Ctrl+Alt+B`)
        // ====================================================================
        if ws.docks.bottom_visible && bottom_dock_h > 40.0 {
            render_bottom_dock(
                ws,
                &theme,
                shaper,
                ui_style,
                ui_bold_style,
                Rect::new(panes_area_x, main_y + panes_area_h, panes_area_w, bottom_dock_h),
                base_lh,
                &hud,
                scene,
                &mut out,
            );
        }

        if ws.docks.right_visible && right_dock_w > 40.0 {
            render_right_dock(
                ws,
                &theme,
                shaper,
                ui_style,
                ui_bold_style,
                Rect::new(vw - right_dock_w, main_y, right_dock_w, main_h),
                base_lh,
                &hud,
                scene,
                &mut out,
            );
        }

        // ====================================================================
        // Top Layer: Status Bar + Floating Popups + Modals + Cascading/Context Menus
        // ====================================================================
        let overlay = scene.push_layer(None);
        let status_y = vh - status_bar_h;

        render_bottom_status_bar(
            ws,
            &theme,
            shaper,
            ui_style,
            ui_bold_style,
            vw,
            vh,
            status_bar_h,
            &hud,
            &mut self.hud_scratch,
            overlay,
        );

        // 1. Floating Inline Format Toolbar (when text is selected in Markdown!)
        if let Some((sel_x, sel_y)) = floating_format_anchor
            && ws.slash_menu.is_none()
            && matches!(ws.modal, WorkspaceModal::None)
            && !hud.overlay_menu.is_open()
        {
            let bar_w = 228.0;
            let bar_h = 30.0;
            let bx = sel_x.clamp(
                panes_area_x + 8.0,
                (panes_area_x + panes_area_w - bar_w - 12.0).max(8.0),
            );
            let by = if sel_y - bar_h - 6.0 > tab_bar_h {
                sel_y - bar_h - 6.0
            } else {
                sel_y + base_lh + 6.0
            };
            overlay.bg_quads.push(QuadInstance::elevated(
                bx,
                by,
                bar_w,
                bar_h,
                7.0,
                theme.bg_elevated,
                1.0,
                theme.border_popover,
                6.0,
            ));

            let items: [(&str, UiAction); 5] = [
                ("B", UiAction::FormatInline("**")),
                ("I", UiAction::FormatInline("*")),
                ("S", UiAction::FormatInline("~~")),
                ("<>", UiAction::FormatInline("`")),
                ("Link", UiAction::FormatLink),
            ];
            let slot_w = (bar_w - 10.0) / 5.0;
            for (idx, (lbl, act)) in items.into_iter().enumerate() {
                let ir = Rect::new(
                    bx + 5.0 + (idx as f32) * slot_w,
                    by + 3.0,
                    slot_w - 2.0,
                    bar_h - 6.0,
                );
                let ih = ir.contains(hud.mouse_x, hud.mouse_y);
                if ih {
                    overlay.bg_quads.push(QuadInstance::rounded(
                        ir.x,
                        ir.y,
                        ir.w,
                        ir.h,
                        5.0,
                        theme.bg_hover,
                        0.0,
                        Rgba::TRANSPARENT,
                    ));
                }
                let tw =
                    shaper.x_offset_for_styled_byte(lbl, ui_bold_style, lbl.len(), TAB_SPACES);
                shaper.shape_styled(
                    lbl,
                    ui_bold_style,
                    ir.x + (ir.w - tw) * 0.5,
                    ir.y,
                    ir.h,
                    ir.x,
                    ir.x + ir.w,
                    TAB_SPACES,
                    if ih { accent } else { fg_primary },
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );
                out.hit_regions.push((ir, act));
            }
        }

        // 2. `/` Slash Command Floating Popup Menu
        if let Some(ref slash) = ws.slash_menu
            && !hud.overlay_menu.is_open()
        {
            let cmds = ws.current_slash_candidates();
            let show_n = cmds.len().min(8);
            if show_n > 0 {
                let row_h = (base_lh * 1.30).round();
                let menu_w = 276.0;
                let menu_h = (show_n as f32) * row_h + 12.0;
                let (cx, cy, clh) = out.active_cursor_screen;
                let mx = cx.clamp(
                    panes_area_x + 12.0,
                    (panes_area_x + panes_area_w - menu_w - 12.0).max(12.0),
                );
                let my = if cy + clh + menu_h + 12.0 < status_y {
                    cy + clh + 4.0
                } else {
                    (cy - menu_h - 4.0).max(tab_bar_h + 4.0)
                };

                overlay.bg_quads.push(QuadInstance::elevated(
                    mx,
                    my,
                    menu_w,
                    menu_h,
                    8.0,
                    theme.bg_elevated,
                    1.0,
                    theme.border_popover,
                    10.0,
                ));

                let sel_idx = slash.selected.min(show_n - 1);
                for (i, cmd) in cmds.iter().take(show_n).enumerate() {
                    let ir = Rect::new(mx + 6.0, my + 6.0 + (i as f32) * row_h, menu_w - 12.0, row_h);
                    let ih = ir.contains(hud.mouse_x, hud.mouse_y);
                    let active = i == sel_idx || ih;
                    if active {
                        overlay.fg_quads.push(QuadInstance::rounded(
                            ir.x,
                            ir.y,
                            ir.w,
                            ir.h,
                            5.0,
                            theme.bg_selected,
                            0.0,
                            Rgba::TRANSPARENT,
                        ));
                    }
                    shaper.shape_styled(
                        cmd.badge,
                        ui_bold_style,
                        ir.x + 8.0,
                        ir.y,
                        ir.h,
                        ir.x,
                        ir.x + 38.0,
                        TAB_SPACES,
                        accent,
                        &mut overlay.fg_mono_glyphs,
                        &mut overlay.color_glyphs,
                    );
                    shaper.shape_styled(
                        cmd.label,
                        if active { ui_bold_style } else { ui_style },
                        ir.x + 42.0,
                        ir.y,
                        ir.h,
                        ir.x + 40.0,
                        ir.x + ir.w - 6.0,
                        TAB_SPACES,
                        if active { fg_primary } else { fg_muted },
                        &mut overlay.fg_mono_glyphs,
                        &mut overlay.color_glyphs,
                    );
                    out.hit_regions
                        .push((ir, UiAction::ExecuteSlashCommand(i)));
                }
            }
        }

        // 2b. Floating Tooltip on hovered Activity Bar icon
        if let Some((tip_y, ref tip_label)) = activity_tooltip
            && !hud.overlay_menu.is_open()
            && matches!(ws.modal, WorkspaceModal::None)
        {
            render_activity_tooltip(
                tip_y,
                tip_label,
                &theme,
                shaper,
                ui_bold_style,
                base_lh,
                overlay,
            );
        }

        // 3. Command & CRUD Modals (`Ctrl+P`, Project Manager, `Ctrl+F`, Rename/Create/Delete)
        render_active_modal(
            ws,
            &theme,
            shaper,
            ui_style,
            ui_bold_style,
            vw,
            vh,
            tab_bar_h,
            base_lh,
            &hud,
            overlay,
            &mut out.hit_regions,
        );

        // 4. Topmost Overlay: Cascading App Menu (`[OneText ▾]`) or Right-Click Context Menu
        render_overlay_menus(
            ws,
            &theme,
            shaper,
            ui_style,
            ui_bold_style,
            vw,
            vh,
            tab_bar_h,
            base_lh,
            &hud,
            overlay,
            &mut out.hit_regions,
        );

        out
    }

    #[allow(clippy::too_many_arguments)]
    fn render_live_markdown_row(
        &mut self,
        row: u32,
        line_y: f32,
        line_h: f32,
        rm: &onetext_display_map::ProjectedRowMetrics,
        line_byte_range: &Range<usize>,
        pane_idx: usize,
        pane_rect: Rect,
        gutter_w: f32,
        base_origin_x: f32,
        base_font_px: f32,
        cell_w: f32,
        is_focused_pane: bool,
        is_active_row: bool,
        reveal_raw: bool,
        selections: &[onetext_workspace::Selection],
        snap: &onetext_rope::BufferSnapshot,
        md: &onetext_markdown::MarkdownDocument,
        doc_dir: Option<&Path>,
        hud: &TelemetryHud,
        renderer: &mut GpuRenderer,
        shaper: &mut TextShaper,
        layer: &mut RenderLayer,
        out: &mut FrameUiOutput,
        floating_format_anchor: &mut Option<(f32, f32)>,
    ) {
        let Some(block) = md.block_at_row(row) else {
            return;
        };

        let accent = Rgba::from_hex(0x38BDF8, 1.0);
        let fg_text = Rgba::from_hex(0xE2E8F0, 1.0);
        let clip_min = pane_rect.x + gutter_w;
        let clip_max = pane_rect.x + pane_rect.w - 12.0;

        // Special Block 1: Horizontal Rule (`---`)
        if matches!(block.kind, MdBlockKind::HorizontalRule) && !reveal_raw {
            layer.bg_quads.push(QuadInstance::solid(
                clip_min + 4.0,
                line_y + line_h * 0.5,
                (clip_max - clip_min - 12.0).max(20.0),
                1.5,
                Rgba::from_hex(0x2D3748, 1.0),
            ));
            if is_active_row {
                out.active_cursor_screen = (base_origin_x, line_y, line_h);
            }
            return;
        }

        // Special Block 2: Standalone Embedded Image (`![alt](url)`)
        if let MdBlockKind::Image { ref alt, ref url } = block.kind
            && !reveal_raw
        {
            let resolved = resolve_image_path(doc_dir, url);
            let card_x = clip_min + 6.0;
            let max_w = (clip_max - card_x - 16.0).clamp(80.0, 560.0);
            let max_h = (line_h - 16.0).max(40.0);

            if let Some(ref p) = resolved
                && let Some(img_handle) = renderer.ensure_image_loaded(p)
            {
                let scale = (max_w / img_handle.width as f32)
                    .min(max_h / img_handle.height as f32)
                    .min(1.0);
                let draw_w = (img_handle.width as f32 * scale).round();
                let draw_h = (img_handle.height as f32 * scale).round();
                let iy = line_y + (line_h - draw_h) * 0.5;
                layer.images.push(ImageDraw {
                    texture_id: img_handle.texture_id,
                    instance: ImageInstance {
                        bounds: [card_x, iy, draw_w, draw_h],
                        uv_rect: [0.0, 0.0, 1.0, 1.0],
                        params: [8.0, 1.0, 0.0, 0.0],
                    },
                });
            } else {
                layer.bg_quads.push(QuadInstance::rounded(
                    card_x,
                    line_y + 8.0,
                    max_w,
                    max_h,
                    8.0,
                    Rgba::from_hex(0x161B28, 1.0),
                    1.0,
                    Rgba::from_hex(0x2A344A, 1.0),
                ));
                let label = format!("[图片] {alt} ({url})");
                shaper.shape_styled(
                    &label,
                    TextStyle::sans(base_font_px * 0.95, false, false),
                    card_x + 16.0,
                    line_y + 8.0,
                    max_h,
                    card_x,
                    card_x + max_w - 8.0,
                    TAB_SPACES,
                    Rgba::from_hex(0x94A3B8, 1.0),
                    &mut layer.mono_glyphs,
                    &mut layer.color_glyphs,
                );
            }
            if is_active_row {
                out.active_cursor_screen = (card_x, line_y, line_h);
            }
            return;
        }

        // Special Block 3: Fenced Code Block (` ```rust ... ``` `) with Language Injection Highlighting!
        if let MdBlockKind::CodeFence {
            language_id,
            closed,
            ..
        } = block.kind
        {
            let card_text_x = clip_min + 18.0 - (pane_rect.x + gutter_w + cell_w * 1.5 - base_origin_x);
            if row == block.row_range.start && !reveal_raw {
                // Header row already shows language badge on the card; show cursor if active
                if is_active_row {
                    out.active_cursor_screen = (card_text_x, line_y, line_h);
                    if hud.cursor_visible {
                        layer.fg_quads.push(QuadInstance::solid(
                            card_text_x,
                            line_y + 4.0,
                            2.0,
                            line_h - 8.0,
                            accent,
                        ));
                    }
                }
                return;
            }
            if closed && row + 1 == block.row_range.end && !reveal_raw {
                return;
            }

            let code_style = TextStyle::mono((base_font_px * 0.94).round());
            let fence_unit_h = rm.unit_line_height_px.max(1.0);
            self.fence_spans_scratch.clear();
            highlight_snippet_lexical(
                language_id,
                &self.line_scratch,
                line_byte_range.start,
                &mut self.fence_spans_scratch,
            );
            if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
                compute_line_wrap_ranges(
                    &self.line_scratch,
                    0,
                    rm.wrap_max_cols as usize,
                    TAB_SPACES,
                    &mut self.wrap_scratch,
                );
            } else {
                self.wrap_scratch.clear();
                self.wrap_scratch.push(0..self.line_scratch.len());
            }
            let f_seg_count = self.wrap_scratch.len();
            for seg_i in 0..f_seg_count {
                let seg_r = self.wrap_scratch[seg_i].clone();
                let sub_y = line_y + (seg_i as f32) * fence_unit_h;
                let seg_str = &self.line_scratch[seg_r.clone()];
                let seg_abs = line_byte_range.start + seg_r.start;
                shape_code_line_with_highlights(
                    seg_str,
                    seg_abs,
                    &self.fence_spans_scratch,
                    code_style,
                    card_text_x,
                    sub_y,
                    fence_unit_h,
                    clip_min + 8.0,
                    clip_max - 8.0,
                    shaper,
                    layer,
                );
                self.draw_mono_selections_and_carets_on_subline(
                    row,
                    sub_y,
                    fence_unit_h,
                    line_byte_range,
                    &seg_r,
                    seg_i + 1 == f_seg_count,
                    card_text_x,
                    clip_min + 6.0,
                    clip_max,
                    code_style,
                    is_focused_pane,
                    selections,
                    snap,
                    hud.cursor_visible,
                    shaper,
                    layer,
                    out,
                    floating_format_anchor,
                );
            }
            return;
        }

        // Special Block 4: Visual GFM Table Row (`| A | B |`)
        if let MdBlockKind::Table(ref tbl) = block.kind
            && !reveal_raw
            && let Some((logical_r, (_, cells))) = tbl
                .rows
                .iter()
                .enumerate()
                .find(|(_, (br, _))| *br == row)
        {
            let is_header = logical_r == 0;
            let mut cell_x = clip_min + 6.0;
            let cell_style = TextStyle::sans(base_font_px, is_header, false);

            for (ci, cell) in cells.iter().enumerate() {
                let col_chars = tbl.col_display_widths.get(ci).copied().unwrap_or(6);
                let col_w = ((col_chars as f32) * cell_w + 28.0).clamp(84.0, 320.0);
                if cell_x >= clip_max {
                    break;
                }
                let cell_rect = Rect::new(cell_x, line_y, col_w, line_h);
                let head_off = selections
                    .first()
                    .map_or(0, |s| snap.resolve_anchor(&s.head));
                let cell_focused = is_focused_pane
                    && head_off >= cell.raw_slot_byte_range.start
                    && head_off <= cell.raw_slot_byte_range.end;

                layer.bg_quads.push(QuadInstance::rounded(
                    cell_rect.x,
                    cell_rect.y,
                    cell_rect.w,
                    cell_rect.h,
                    0.0,
                    if cell_focused {
                        Rgba::from_hex(0x1E293B, 0.95)
                    } else if is_header {
                        Rgba::from_hex(0x161C2A, 1.0)
                    } else {
                        Rgba::from_hex(0x111520, 0.75)
                    },
                    1.0,
                    if cell_focused {
                        accent
                    } else {
                        Rgba::from_hex(0x283147, 1.0)
                    },
                ));

                shaper.shape_styled(
                    &cell.text,
                    cell_style,
                    cell_rect.x + 12.0,
                    cell_rect.y,
                    cell_rect.h,
                    cell_rect.x + 4.0,
                    (cell_rect.x + cell_rect.w - 6.0).min(clip_max),
                    TAB_SPACES,
                    if is_header {
                        Rgba::from_hex(0xF8FAFC, 1.0)
                    } else {
                        fg_text
                    },
                    &mut layer.mono_glyphs,
                    &mut layer.color_glyphs,
                );

                if cell_focused {
                    let local_in_cell = head_off
                        .saturating_sub(cell.content_byte_range.start)
                        .min(cell.text.len());
                    let cx = cell_rect.x
                        + 12.0
                        + shaper.x_offset_for_styled_byte(
                            &cell.text,
                            cell_style,
                            local_in_cell,
                            TAB_SPACES,
                        );
                    let caret_h = (base_font_px * 1.32)
                        .round()
                        .clamp(16.0, (line_h - 4.0).max(16.0));
                    let caret_y = (line_y + (line_h - caret_h) * 0.5).round();
                    out.active_cursor_screen = (cx, caret_y, caret_h);
                    if hud.cursor_visible {
                        layer.fg_quads.push(QuadInstance::rounded(
                            cx.round(),
                            caret_y,
                            2.0,
                            caret_h,
                            1.0,
                            accent,
                            0.0,
                            Rgba::TRANSPARENT,
                        ));
                    }
                }

                out.hit_regions.push((
                    cell_rect,
                    UiAction::FocusTableCell {
                        pane_idx,
                        byte_range: cell.content_byte_range.clone(),
                    },
                ));
                cell_x += col_w;
            }
            return;
        }

        // ====================================================================
        // Rich Block & Inline Projection (Headings, Tasks, Lists, Callouts, Paragraphs)
        // Supports Multi-Subline Soft Wrapping with Hanging Indent!
        // ====================================================================
        let unit_h = rm.unit_line_height_px.max(1.0);
        let mut content_start_in_line = 0usize;
        let mut pen_x = base_origin_x;
        let row_font_px = (base_font_px * rm.font_scale).round();
        let base_row_style = TextStyle::sans(row_font_px, rm.bold, false);
        let mut text_tint = fg_text;

        match &block.kind {
            MdBlockKind::Heading {
                level,
                content_byte_offset,
            } => {
                if !reveal_raw {
                    content_start_in_line =
                        content_byte_offset.saturating_sub(line_byte_range.start);
                }
                text_tint = Rgba::from_hex(0xF8FAFC, 1.0);
                if *level <= 2 {
                    layer.bg_quads.push(QuadInstance::solid(
                        clip_min + 4.0,
                        line_y + line_h - 2.0,
                        (clip_max - clip_min - 16.0).max(20.0),
                        1.0,
                        Rgba::from_hex(0x1E2638, 1.0),
                    ));
                }
            }
            MdBlockKind::TaskItem {
                indent_cols,
                checked,
                content_byte_offset,
                ..
            } => {
                pen_x += (*indent_cols as f32) * cell_w;
                if !reveal_raw {
                    content_start_in_line =
                        content_byte_offset.saturating_sub(line_byte_range.start);
                    let box_sz = (base_font_px * 1.05).round().clamp(14.0, 22.0);
                    let box_y = line_y + (unit_h - box_sz) * 0.5;
                    let cb_rect = Rect::new(pen_x, box_y, box_sz, box_sz);
                    layer.bg_quads.push(QuadInstance::rounded(
                        cb_rect.x,
                        cb_rect.y,
                        cb_rect.w,
                        cb_rect.h,
                        4.0,
                        if *checked {
                            accent
                        } else {
                            Rgba::from_hex(0x182030, 1.0)
                        },
                        1.5,
                        if *checked {
                            accent
                        } else {
                            Rgba::from_hex(0x475569, 1.0)
                        },
                    ));
                    if *checked {
                        let ck_col = Rgba::from_hex(0x0B0F17, 1.0);
                        let bx = cb_rect.x;
                        let by = cb_rect.y;
                        for (dx, dy, w, h) in [
                            (3.2, 8.2, 2.2, 2.2),
                            (4.8, 9.8, 2.2, 2.2),
                            (6.6, 8.0, 2.2, 2.2),
                            (8.4, 6.2, 2.2, 2.2),
                            (10.2, 4.4, 2.2, 2.2),
                        ] {
                            layer.fg_quads.push(QuadInstance::rounded(
                                bx + dx,
                                by + dy,
                                w,
                                h,
                                0.9,
                                ck_col,
                                0.0,
                                Rgba::TRANSPARENT,
                            ));
                        }
                        text_tint = Rgba::from_hex(0x64748B, 1.0);
                    }
                    out.hit_regions
                        .push((cb_rect, UiAction::ToggleCheckbox { pane_idx, row }));
                    pen_x += box_sz + 9.0;
                }
            }
            MdBlockKind::BulletItem {
                indent_cols,
                content_byte_offset,
            } => {
                pen_x += (*indent_cols as f32) * cell_w;
                if !reveal_raw {
                    content_start_in_line =
                        content_byte_offset.saturating_sub(line_byte_range.start);
                    let dot_sz = 5.5;
                    layer.bg_quads.push(QuadInstance::rounded(
                        pen_x + 4.0,
                        line_y + (unit_h - dot_sz) * 0.5,
                        dot_sz,
                        dot_sz,
                        3.0,
                        accent,
                        0.0,
                        Rgba::TRANSPARENT,
                    ));
                    pen_x += 18.0;
                }
            }
            MdBlockKind::OrderedItem {
                indent_cols,
                ordinal,
                content_byte_offset,
            } => {
                pen_x += (*indent_cols as f32) * cell_w;
                if !reveal_raw {
                    content_start_in_line =
                        content_byte_offset.saturating_sub(line_byte_range.start);
                    let marker = format!("{ordinal}. ");
                    pen_x = shaper.shape_styled(
                        &marker,
                        TextStyle::sans(row_font_px, true, false),
                        pen_x,
                        line_y,
                        unit_h,
                        clip_min,
                        clip_max,
                        TAB_SPACES,
                        accent,
                        &mut layer.mono_glyphs,
                        &mut layer.color_glyphs,
                    ) + 2.0;
                }
            }
            MdBlockKind::Callout { kind, title } => {
                pen_x += 14.0;
                if !reveal_raw {
                    if row == block.row_range.start {
                        let ac = Rgba::from_hex(kind.accent_hex(), 1.0);
                        let hdr = format!("◆ {title}");
                        shaper.shape_styled(
                            &hdr,
                            TextStyle::sans(row_font_px, true, false),
                            pen_x,
                            line_y,
                            unit_h,
                            clip_min,
                            clip_max,
                            TAB_SPACES,
                            ac,
                            &mut layer.mono_glyphs,
                            &mut layer.color_glyphs,
                        );
                        if is_active_row {
                            let caret_h = (row_font_px * 1.32)
                                .round()
                                .clamp(16.0, (unit_h - 2.0).max(16.0));
                            let caret_y = (line_y + (unit_h - caret_h) * 0.5).round();
                            out.active_cursor_screen = (pen_x, caret_y, caret_h);
                            if hud.cursor_visible {
                                layer.fg_quads.push(QuadInstance::rounded(
                                    pen_x.round(),
                                    caret_y,
                                    2.0,
                                    caret_h,
                                    1.0,
                                    ac,
                                    0.0,
                                    Rgba::TRANSPARENT,
                                ));
                            }
                        }
                        return;
                    }
                    content_start_in_line = quote_content_start_in_line(&self.line_scratch);
                }
            }
            MdBlockKind::BlockQuote => {
                pen_x += 14.0;
                text_tint = Rgba::from_hex(0x94A3B8, 1.0);
                if !reveal_raw {
                    content_start_in_line = quote_content_start_in_line(&self.line_scratch);
                }
            }
            _ => {}
        }

        let runs = parse_inline_runs(&self.line_scratch, content_start_in_line, reveal_raw);
        let content_origin_x = pen_x;

        if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
            compute_line_wrap_ranges(
                &self.line_scratch,
                content_start_in_line,
                rm.wrap_max_cols as usize,
                TAB_SPACES,
                &mut self.wrap_scratch,
            );
        } else {
            let cs = content_start_in_line.min(self.line_scratch.len());
            self.wrap_scratch.clear();
            self.wrap_scratch.push(cs..self.line_scratch.len());
        }
        let seg_count = self.wrap_scratch.len();

        // `(seg_i, byte_range_in_line, start_x, end_x, TextStyle)` across all soft-wrapped sub-lines
        let mut sub_run_coords: Vec<(usize, Range<usize>, f32, f32, TextStyle)> =
            Vec::with_capacity(runs.len() + seg_count);

        for seg_i in 0..seg_count {
            let seg_r = self.wrap_scratch[seg_i].clone();
            let sub_y = line_y + (seg_i as f32) * unit_h;
            let mut sub_pen_x = content_origin_x;

            for InlineRun {
                line_byte_range: r_bytes,
                style: in_style,
            } in &runs
            {
                let ov_s = r_bytes.start.max(seg_r.start);
                let ov_e = r_bytes.end.min(seg_r.end);
                if ov_s >= ov_e && !(r_bytes.is_empty() && ov_s == seg_r.start) {
                    continue;
                }
                let slice = &self.line_scratch[ov_s..ov_e];
                let (t_style, tint) = match in_style {
                    InlineStyle::Normal => (base_row_style, text_tint),
                    InlineStyle::Bold => (
                        TextStyle::sans(row_font_px, true, base_row_style.italic),
                        Rgba::from_hex(0xF8FAFC, 1.0),
                    ),
                    InlineStyle::Italic => (
                        TextStyle::sans(row_font_px, base_row_style.bold, true),
                        text_tint,
                    ),
                    InlineStyle::BoldItalic => (
                        TextStyle::sans(row_font_px, true, true),
                        Rgba::from_hex(0xF8FAFC, 1.0),
                    ),
                    InlineStyle::Strikethrough => (base_row_style, Rgba::from_hex(0x64748B, 1.0)),
                    InlineStyle::InlineCode => (
                        TextStyle::mono((row_font_px * 0.90).round()),
                        Rgba::from_hex(0xF472B6, 1.0),
                    ),
                    InlineStyle::Link { .. } => (base_row_style, accent),
                };

                if matches!(in_style, InlineStyle::InlineCode) && !slice.is_empty() {
                    let w =
                        shaper.x_offset_for_styled_byte(slice, t_style, slice.len(), TAB_SPACES);
                    layer.bg_quads.push(QuadInstance::rounded(
                        sub_pen_x - 3.0,
                        sub_y + 3.0,
                        w + 6.0,
                        (unit_h - 6.0).max(12.0),
                        4.0,
                        Rgba::from_hex(0x1E2536, 0.95),
                        1.0,
                        Rgba::from_hex(0x2D374E, 1.0),
                    ));
                    sub_pen_x += 2.0;
                }

                let start_x = sub_pen_x;
                let end_x = shaper.shape_styled(
                    slice,
                    t_style,
                    start_x,
                    sub_y,
                    unit_h,
                    clip_min,
                    clip_max,
                    TAB_SPACES,
                    tint,
                    &mut layer.mono_glyphs,
                    &mut layer.color_glyphs,
                );

                if matches!(in_style, InlineStyle::InlineCode) && !slice.is_empty() {
                    sub_pen_x = end_x + 3.0;
                } else {
                    sub_pen_x = end_x;
                }

                if matches!(in_style, InlineStyle::Link { .. }) && end_x > start_x {
                    layer.bg_quads.push(QuadInstance::solid(
                        start_x.max(clip_min),
                        sub_y + unit_h - 4.0,
                        (end_x - start_x).max(2.0),
                        1.0,
                        Rgba::from_hex(0x38BDF8, 0.65),
                    ));
                }
                if matches!(in_style, InlineStyle::Strikethrough) && end_x > start_x {
                    layer.bg_quads.push(QuadInstance::solid(
                        start_x.max(clip_min),
                        sub_y + unit_h * 0.52,
                        (end_x - start_x).max(2.0),
                        1.2,
                        Rgba::from_hex(0x64748B, 0.9),
                    ));
                }

                sub_run_coords.push((seg_i, ov_s..ov_e, start_x, end_x, t_style));
            }
        }

        let map_byte_on_seg =
            |target_seg: usize, local_b: usize, sh: &mut TextShaper| -> f32 {
                let mut last_end = content_origin_x;
                for (si, r, sx, ex, st) in &sub_run_coords {
                    if *si != target_seg {
                        continue;
                    }
                    if local_b <= r.start {
                        return *sx;
                    }
                    if local_b <= r.end {
                        let mut safe_b = local_b.min(self.line_scratch.len());
                        while safe_b > r.start && !self.line_scratch.is_char_boundary(safe_b) {
                            safe_b -= 1;
                        }
                        let sub = &self.line_scratch[r.start..safe_b];
                        return *sx
                            + sh.x_offset_for_styled_byte(sub, *st, sub.len(), TAB_SPACES);
                    }
                    last_end = *ex;
                }
                last_end
            };

        let row_with_nl = line_byte_range.end + 1;
        for (sel_i, sel) in selections.iter().enumerate() {
            let sr = sel.byte_range(snap);
            if !sr.is_empty() && sr.start < row_with_nl && sr.end > line_byte_range.start {
                let ls_row = sr.start.saturating_sub(line_byte_range.start);
                let le_row = sr
                    .end
                    .saturating_sub(line_byte_range.start)
                    .min(self.line_scratch.len());

                for (seg_i, seg_r) in self.wrap_scratch.iter().enumerate() {
                    let is_last = seg_i + 1 == seg_count;
                    if le_row <= seg_r.start && !(is_last && sr.end > line_byte_range.end && ls_row <= seg_r.end) {
                        continue;
                    }
                    if ls_row >= seg_r.end && !is_last {
                        continue;
                    }
                    let sub_y = line_y + (seg_i as f32) * unit_h;
                    let sub_ls = ls_row.max(seg_r.start);
                    let sub_le = le_row.min(seg_r.end);
                    let sx = map_byte_on_seg(seg_i, sub_ls, shaper).max(clip_min);
                    let mut ex = map_byte_on_seg(seg_i, sub_le, shaper);
                    if is_last && sr.end > line_byte_range.end {
                        ex += 6.0;
                    }
                    ex = ex.max(sx + 2.0).min(clip_max);
                    if ex > sx {
                        layer.bg_quads.push(QuadInstance::rounded(
                            sx,
                            sub_y + 1.0,
                            ex - sx,
                            unit_h - 2.0,
                            4.0,
                            Rgba::from_hex(0x264F78, 0.68),
                            0.0,
                            Rgba::TRANSPARENT,
                        ));
                        if is_focused_pane && sel_i == 0 && floating_format_anchor.is_none() {
                            *floating_format_anchor = Some((sx, sub_y));
                        }
                    }
                }
            }

            let head_off = snap.resolve_anchor(&sel.head);
            let head_pt = snap.offset_to_point(head_off);
            if is_focused_pane && head_pt.row == row {
                let col_b = head_pt.column as usize;
                let mut target_seg = 0usize;
                for (si, seg_r) in self.wrap_scratch.iter().enumerate() {
                    if col_b < seg_r.end || si + 1 == seg_count {
                        target_seg = si;
                        break;
                    }
                }
                let sub_y = line_y + (target_seg as f32) * unit_h;
                let cx = map_byte_on_seg(target_seg, col_b, shaper);
                let caret_h = (row_font_px * 1.32)
                    .round()
                    .clamp(16.0, (unit_h - 2.0).max(16.0));
                let caret_y = (sub_y + (unit_h - caret_h) * 0.5).round();
                if sel_i == 0 {
                    out.active_cursor_screen = (cx, caret_y, caret_h);
                }
                if hud.cursor_visible && cx >= clip_min - 2.0 {
                    layer.fg_quads.push(QuadInstance::rounded(
                        cx.round(),
                        caret_y,
                        2.0,
                        caret_h,
                        1.0,
                        Rgba::from_hex(0x58A6FF, 1.0),
                        0.0,
                        Rgba::TRANSPARENT,
                    ));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_mono_selections_and_carets_on_subline(
        &self,
        row: u32,
        sub_y: f32,
        unit_h: f32,
        line_byte_range: &Range<usize>,
        seg_r: &Range<usize>,
        is_last_seg: bool,
        origin_x: f32,
        clip_min: f32,
        clip_max: f32,
        style: TextStyle,
        is_focused_pane: bool,
        selections: &[onetext_workspace::Selection],
        snap: &onetext_rope::BufferSnapshot,
        cursor_visible: bool,
        shaper: &mut TextShaper,
        layer: &mut RenderLayer,
        out: &mut FrameUiOutput,
        floating_format_anchor: &mut Option<(f32, f32)>,
    ) {
        let seg_str = &self.line_scratch[seg_r.clone()];
        let seg_abs_start = line_byte_range.start + seg_r.start;
        let seg_abs_end = if is_last_seg {
            line_byte_range.end + 1
        } else {
            line_byte_range.start + seg_r.end
        };

        for (sel_i, sel) in selections.iter().enumerate() {
            let sr = sel.byte_range(snap);
            if !sr.is_empty() && sr.start < seg_abs_end && sr.end > seg_abs_start {
                let ls = sr.start.saturating_sub(seg_abs_start);
                let le = sr.end.saturating_sub(seg_abs_start).min(seg_str.len());
                let sx = (origin_x
                    + shaper.x_offset_for_styled_byte(seg_str, style, ls, TAB_SPACES))
                .max(clip_min);
                let ex = (origin_x
                    + shaper.x_offset_for_styled_byte(seg_str, style, le, TAB_SPACES))
                .max(sx + 2.0)
                .min(clip_max);
                if ex > sx {
                    layer.bg_quads.push(QuadInstance::rounded(
                        sx,
                        sub_y,
                        ex - sx,
                        unit_h,
                        3.0,
                        Rgba::from_hex(0x264F78, 0.72),
                        0.0,
                        Rgba::TRANSPARENT,
                    ));
                    if is_focused_pane && sel_i == 0 && floating_format_anchor.is_none() {
                        *floating_format_anchor = Some((sx, sub_y));
                    }
                }
            }

            let head_off = snap.resolve_anchor(&sel.head);
            let head_pt = snap.offset_to_point(head_off);
            let col_b = head_pt.column as usize;
            if is_focused_pane
                && head_pt.row == row
                && col_b >= seg_r.start
                && (col_b < seg_r.end || (is_last_seg && col_b <= seg_r.end))
            {
                let local_col = col_b.saturating_sub(seg_r.start).min(seg_str.len());
                let cx = origin_x
                    + shaper.x_offset_for_styled_byte(seg_str, style, local_col, TAB_SPACES);
                if sel_i == 0 {
                    out.active_cursor_screen = (cx, sub_y, unit_h);
                }
                if cursor_visible && cx >= clip_min {
                    layer.fg_quads.push(QuadInstance::rounded(
                        cx.round(),
                        sub_y + 1.0,
                        2.0,
                        (unit_h - 2.0).max(2.0),
                        1.0,
                        Rgba::from_hex(0x58A6FF, 1.0),
                        0.0,
                        Rgba::TRANSPARENT,
                    ));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn shape_code_line_with_highlights(
    line: &str,
    line_abs_start: usize,
    spans: &[HighlightSpan],
    style: TextStyle,
    origin_x: f32,
    line_y: f32,
    line_h: f32,
    clip_min_x: f32,
    clip_max_x: f32,
    shaper: &mut TextShaper,
    layer: &mut RenderLayer,
) {
    if line.is_empty() {
        return;
    }
    let line_abs_end = line_abs_start + line.len();
    let default_fg = Rgba::from_hex(0xE2E8F0, 1.0);

    // Binary search first span ending after `line_abs_start`
    let mut idx = spans.partition_point(|s| s.range.end <= line_abs_start);
    if idx >= spans.len() || spans[idx].range.start >= line_abs_end {
        shaper.shape_styled(
            line,
            style,
            origin_x,
            line_y,
            line_h,
            clip_min_x,
            clip_max_x,
            TAB_SPACES,
            default_fg,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        return;
    }

    let mut cur_local = 0usize;
    let mut pen_x = origin_x;

    while idx < spans.len() && cur_local < line.len() {
        let sp = &spans[idx];
        if sp.range.start >= line_abs_end {
            break;
        }
        let mut s_local = sp.range.start.saturating_sub(line_abs_start).min(line.len());
        let mut e_local = sp.range.end.saturating_sub(line_abs_start).min(line.len());
        while s_local > cur_local && !line.is_char_boundary(s_local) {
            s_local -= 1;
        }
        while e_local < line.len() && !line.is_char_boundary(e_local) {
            e_local += 1;
        }

        if s_local > cur_local {
            pen_x = shaper.shape_styled(
                &line[cur_local..s_local],
                style,
                pen_x,
                line_y,
                line_h,
                clip_min_x,
                clip_max_x,
                TAB_SPACES,
                default_fg,
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
            cur_local = s_local;
        }

        if e_local > cur_local {
            pen_x = shaper.shape_styled(
                &line[cur_local..e_local],
                style,
                pen_x,
                line_y,
                line_h,
                clip_min_x,
                clip_max_x,
                TAB_SPACES,
                Rgba::from_hex(sp.kind.color_hex(), 1.0),
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
            cur_local = e_local;
        }

        if pen_x > clip_max_x {
            return;
        }
        idx += 1;
    }

    if cur_local < line.len() {
        shaper.shape_styled(
            &line[cur_local..],
            style,
            pen_x,
            line_y,
            line_h,
            clip_min_x,
            clip_max_x,
            TAB_SPACES,
            default_fg,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
    }
}

fn resolve_image_path(base_dir: Option<&Path>, raw_url: &str) -> Option<PathBuf> {
    let p = Path::new(raw_url);
    if p.is_absolute() && p.exists() {
        return Some(p.to_path_buf());
    }
    if let Some(dir) = base_dir {
        let joined = dir.join(p);
        if joined.exists() {
            return Some(joined);
        }
    }
    None
}

fn decimal_digits(mut n: u32) -> u32 {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

// Keep unused import guard clean
const _: Option<LanguageId> = None;
const _: FontFamily = FontFamily::Mono;
const _: Point = Point::ZERO;
