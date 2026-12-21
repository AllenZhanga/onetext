use std::fmt::Write;
use std::ops::Range;
use std::path::Path;

use onetext_display_map::{MarkdownViewMode, compute_line_wrap_ranges};
use onetext_gpu::{
    FontFamily, GpuRenderer, QuadInstance, RenderLayer, Rgba, SceneBatch, TextShaper, TextStyle,
};
use onetext_rope::Point;
use onetext_syntax::{HighlightSpan, LanguageId};
use onetext_workspace::{TAB_SPACES, Workspace, WorkspaceModal};

use crate::chrome::{render_bottom_status_bar, render_top_tab_bar};
use crate::docks::{
    ACTIVITY_BAR_W, render_activity_bar, render_activity_tooltip, render_bottom_dock,
    render_extensible_left_panel, render_right_dock,
};
use crate::markdown_render::{
    measure_inline_run_px, render_live_markdown_cards, render_live_markdown_row,
};
use crate::menus::render_overlay_menus;
use crate::modals::render_active_modal;
use crate::sidebar::render_sidebar;
use crate::theme::Theme;
use crate::ui_types::{
    ContextTarget, FrameUiOutput, PaneLayout, Rect, TelemetryHud, UiAction,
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
        crate::icons::ensure_atlas_loaded(renderer);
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
                if ws.docks.active_left_panel == "onetext.maven" && !ws.maven.initialized {
                    ws.maven.refresh(ws.file_tree.projects());
                }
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

            // Synchronize DisplayMap for this pane (`O(1)` when version/height/wrap/mermaid unchanged)
            let mut pane_visible_content_w = (pane_rect.w - 80.0).max(160.0);
            let mut pane_content_max_w = pane_visible_content_w;
            {
                let doc_info = ws.doc(doc_id).map(|d| {
                    let rev_row = (is_focused_pane && d.md_reveal_active_line_syntax)
                        .then(|| d.primary_head_point().row);
                    (
                        d.snapshot(),
                        d.markdown.clone(),
                        rev_row,
                        d.md_expanded_mermaid_rows.clone(),
                    )
                });
                if let Some((snap, md_opt, active_rev_row, expanded_mermaid)) = doc_info {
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
                    let avail_text_px = (pane_rect.w - gutter_est - pad_est - 18.0).max(160.0);
                    pane_visible_content_w = avail_text_px;
                    let wrap_cols = ws
                        .soft_wrap
                        .then(|| ((avail_text_px / cell_w.max(4.0)).floor() as usize).max(16));

                    let pane = &mut ws.panes[pane_idx];
                    if is_live_md && let Some(ref md) = md_opt {
                        pane.display_map.sync_markdown_rich(
                            snap.rope(),
                            md,
                            base_lh,
                            base_metrics.font_size_px,
                            cell_w,
                            avail_text_px,
                            true,
                            wrap_cols,
                            TAB_SPACES,
                            active_rev_row,
                            &expanded_mermaid,
                            snap.version(),
                            |txt, st, fpx, bbold| measure_inline_run_px(shaper, txt, st, fpx, bbold),
                        );
                        pane_content_max_w = pane.display_map.max_content_width_px().max(avail_text_px);
                        if !ws.soft_wrap {
                            pane_content_max_w = pane_content_max_w
                                .max((snap.rope().max_line_bytes() as f32 + 8.0) * cell_w);
                        }
                    } else {
                        pane.display_map.sync_code_or_raw(
                            snap.rope(),
                            base_lh,
                            wrap_cols,
                            TAB_SPACES,
                            snap.version(),
                        );
                        pane_content_max_w = if ws.soft_wrap {
                            avail_text_px
                        } else {
                            ((snap.rope().max_line_bytes() as f32 + 8.0) * cell_w).max(avail_text_px)
                        };
                    }
                    let max_sx = (pane_content_max_w - avail_text_px).max(0.0);
                    pane.scroll_x_px = pane.scroll_x_px.clamp(0.0, max_sx);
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
                    content_max_w: pane_rect.w,
                    visible_content_w: pane_rect.w,
                    h_scrollbar_track: None,
                    h_scrollbar_thumb: None,
                    v_scrollbar_track: None,
                    v_scrollbar_thumb: None,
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

            let soft_wrap = ws.soft_wrap;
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

            let pane_out_idx = out.panes.len();
            out.panes.push(PaneLayout {
                pane_idx,
                rect: pane_rect,
                gutter_w,
                text_pad_left,
                live_markdown: is_live_md,
                is_text_editor: true,
                content_max_w: pane_content_max_w,
                visible_content_w: pane_visible_content_w,
                h_scrollbar_track: None,
                h_scrollbar_thumb: None,
                v_scrollbar_track: None,
                v_scrollbar_thumb: None,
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
            let remote_peers = doc.resolve_remote_peers_for_render();
            let md_doc_opt = doc.markdown.clone();
            let reveal_active_syntax = doc.md_reveal_active_line_syntax;
            let expanded_mermaid = doc.md_expanded_mermaid_rows.clone();
            let doc_dir = doc
                .file_path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(|| ws_root_dir.clone());
            let ime_preedit = doc.ime_preedit.clone();

            let text_origin_x = if is_live_md && soft_wrap {
                pane_rect.x + gutter_w + text_pad_left
            } else {
                pane_rect.x + gutter_w + text_pad_left - scroll_x
            };

            // Pre-render multi-row Markdown block cards (Callouts, Fenced Code, Mermaid Diagrams, Math, Frontmatter, Tables)
            if is_live_md && let Some(ref md) = md_doc_opt {
                render_live_markdown_cards(
                    first_row,
                    end_row,
                    pane_idx,
                    pane_rect,
                    gutter_w,
                    scroll_y,
                    scroll_x,
                    base_metrics.font_size_px,
                    primary_pt.row,
                    &dm,
                    md,
                    &snap,
                    &expanded_mermaid,
                    &theme,
                    ui_style,
                    ui_bold_style,
                    &hud,
                    shaper,
                    pane_layer,
                    &mut out,
                );
            }

            // Render visible rows
            let mut table_width_cache: Option<(u32, Vec<f32>, f32)> = None;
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
                    render_live_markdown_row(
                        row,
                        line_y,
                        line_h,
                        &self.line_scratch,
                        &rm,
                        &line_byte_range,
                        pane_idx,
                        pane_rect,
                        gutter_w,
                        text_origin_x,
                        scroll_x,
                        base_metrics.font_size_px,
                        cell_w,
                        is_focused_pane,
                        is_active_row,
                        reveal_active_syntax && is_active_row,
                        &selections_snapshot,
                        &snap,
                        md,
                        &expanded_mermaid,
                        doc_dir.as_deref(),
                        &theme,
                        &hud,
                        renderer,
                        shaper,
                        pane_layer,
                        &mut out,
                        &mut floating_format_anchor,
                        &mut self.fence_spans_scratch,
                        &mut self.wrap_scratch,
                        &mut table_width_cache,
                        shape_code_line_with_highlights,
                    );
                    if !remote_peers.is_empty() {
                        render_remote_peer_overlay(
                            &remote_peers,
                            &snap,
                            row,
                            &self.line_scratch,
                            0..self.line_scratch.len(),
                            line_byte_range.start,
                            line_byte_range.end + usize::from(row + 1 < total_lines),
                            true,
                            text_origin_x,
                            line_y,
                            rm.unit_line_height_px.max(1.0),
                            cell_w,
                            pane_rect,
                            gutter_w,
                            shaper,
                            pane_layer,
                        );
                    }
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

                    // M3 Remote collaborator selections, colored carets & floating name pills!
                    if !remote_peers.is_empty() {
                        render_remote_peer_overlay(
                            &remote_peers,
                            &snap,
                            row,
                            seg_str,
                            seg_r.clone(),
                            seg_abs_start,
                            seg_abs_end_with_nl,
                            is_last_seg,
                            text_origin_x,
                            sub_y,
                            unit_h,
                            cell_w,
                            pane_rect,
                            gutter_w,
                            shaper,
                            pane_layer,
                        );
                    }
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

            // Vertical & Horizontal Scrollbars for this pane (both draggable!)
            let total_content_h = dm.total_height_px();
            let has_h_scroll = pane_content_max_w > pane_visible_content_w + 2.0;
            let v_track_h = (pane_rect.h - if has_h_scroll { 10.0 } else { 0.0 }).max(24.0);
            if total_content_h > pane_rect.h as f64 {
                let track = Rect::new(pane_rect.x + pane_rect.w - 9.0, pane_rect.y + 2.0, 7.0, v_track_h - 4.0);
                let ratio = (pane_rect.h as f64 / total_content_h).clamp(0.03, 1.0);
                let thumb_h = ((track.h as f64) * ratio).max(24.0) as f32;
                let max_sc = (total_content_h - (pane_rect.h as f64) * 0.5).max(1.0);
                let prog = (scroll_y / max_sc).clamp(0.0, 1.0) as f32;
                let thumb_y = track.y + prog * (track.h - thumb_h).max(0.0);
                let thumb = Rect::new(track.x + 1.0, thumb_y, 5.0, thumb_h);
                let hov = track.contains(hud.mouse_x, hud.mouse_y);
                pane_layer.fg_quads.push(QuadInstance::rounded(
                    thumb.x, thumb.y, thumb.w, thumb.h, 2.5,
                    if hov { Rgba::from_hex(0x64748B, 0.90) } else { Rgba::from_hex(0x3B4358, 0.65) },
                    0.0, Rgba::TRANSPARENT,
                ));
                out.panes[pane_out_idx].v_scrollbar_track = Some(track);
                out.panes[pane_out_idx].v_scrollbar_thumb = Some(thumb);
            }
            if has_h_scroll {
                let track_x = pane_rect.x + gutter_w + 4.0;
                let track_w = (pane_rect.w - gutter_w - 16.0).max(40.0);
                let track = Rect::new(track_x, pane_rect.y + pane_rect.h - 9.0, track_w, 7.0);
                let ratio = (pane_visible_content_w / pane_content_max_w).clamp(0.05, 1.0);
                let thumb_w = (track.w * ratio).max(28.0);
                let max_sx = (pane_content_max_w - pane_visible_content_w).max(1.0);
                let prog = (scroll_x / max_sx).clamp(0.0, 1.0);
                let thumb_x = track.x + prog * (track.w - thumb_w).max(0.0);
                let thumb = Rect::new(thumb_x, track.y + 1.0, thumb_w, 5.0);
                let hov = track.contains(hud.mouse_x, hud.mouse_y);
                pane_layer.fg_quads.push(QuadInstance::rounded(
                    track.x, track.y, track.w, track.h, 3.0,
                    Rgba::from_hex(0x161B28, 0.65), 0.0, Rgba::TRANSPARENT,
                ));
                pane_layer.fg_quads.push(QuadInstance::rounded(
                    thumb.x, thumb.y, thumb.w, thumb.h, 2.5,
                    if hov { accent } else { Rgba::from_hex(0x475569, 0.85) },
                    0.0, Rgba::TRANSPARENT,
                ));
                out.panes[pane_out_idx].h_scrollbar_track = Some(track);
                out.panes[pane_out_idx].h_scrollbar_thumb = Some(thumb);
            }
        }

        // ====================================================================
        // Collapsible Bottom Panel Dock (`Ctrl+J`) & Right Auxiliary Dock (`Ctrl+Alt+B`)
        // ====================================================================
        if ws.docks.bottom_visible && bottom_dock_h > 40.0 {
            let bottom_rect = Rect::new(panes_area_x, main_y + panes_area_h, panes_area_w, bottom_dock_h);
            if ws.docks.active_bottom_panel == "onetext.terminal" {
                let strip_h = (base_lh + 10.0).round().max(30.0);
                let term_mono_px = (base_metrics.font_size_px * 0.90).clamp(11.5, 16.0);
                let term_metrics = shaper.style_metrics(TextStyle::mono(term_mono_px));
                let term_line_h = term_metrics.line_height_px.max(15.0);
                let term_cell_w = term_metrics.cell_width_px.max(6.0);
                let body_w = (bottom_rect.w - 20.0).max(120.0);
                let body_h = (bottom_rect.h - strip_h - 10.0).max(40.0);
                let cols = ((body_w / term_cell_w).floor() as u16).clamp(20, 400);
                let rows = ((body_h / term_line_h).floor() as u16).clamp(4, 200);
                ws.terminal.resize_pty(rows, cols);
                ws.ensure_terminal_started();
            }
            render_bottom_dock(
                ws,
                &theme,
                shaper,
                ui_style,
                ui_bold_style,
                bottom_rect,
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

fn decimal_digits(mut n: u32) -> u32 {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

/// Draws remote collaborator selection highlights, 2px colored carets, and floating name pills
/// (collapsing gracefully to a subtle 6px dot when idle > 3s so text remains unobstructed).
#[allow(clippy::too_many_arguments)]
fn render_remote_peer_overlay(
    peers: &[onetext_workspace::ResolvedRemotePeer],
    snap: &onetext_rope::BufferSnapshot,
    row: u32,
    seg_str: &str,
    seg_r: std::ops::Range<usize>,
    seg_abs_start: usize,
    seg_abs_end_with_nl: usize,
    is_last_seg: bool,
    text_origin_x: f32,
    sub_y: f32,
    unit_h: f32,
    cell_w: f32,
    pane_rect: Rect,
    gutter_w: f32,
    shaper: &mut TextShaper,
    pane_layer: &mut RenderLayer,
) {
    let pill_style = TextStyle {
        font_size_px: (shaper.metrics().font_size_px * 0.72).clamp(10.0, 12.0),
        family: FontFamily::Sans,
        bold: true,
        italic: false,
    };

    for peer in peers {
        // 1. Translucent selection highlight bar
        if let Some(ref sr) = peer.selection_range
            && sr.start < seg_abs_end_with_nl
            && sr.end > seg_abs_start
        {
            let ls = sr.start.saturating_sub(seg_abs_start);
            let le = sr.end.saturating_sub(seg_abs_start).min(seg_str.len());
            let cs = TextShaper::visual_column_at_byte(seg_str, ls, TAB_SPACES) as f32;
            let mut ce = TextShaper::visual_column_at_byte(seg_str, le, TAB_SPACES) as f32;
            if is_last_seg && sr.end > seg_abs_start + seg_str.len() {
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
                    Rgba::from_hex(peer.color_hex, 0.22),
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
        }

        // 2. Colored 2px remote caret + active name pill / idle dot
        let head_pt = snap.offset_to_point(peer.cursor_offset.min(snap.len()));
        let col_b = head_pt.column as usize;
        let on_seg = head_pt.row == row
            && col_b >= seg_r.start
            && (col_b < seg_r.end || (is_last_seg && col_b <= seg_r.end));
        if !on_seg {
            continue;
        }
        let local_col = col_b.saturating_sub(seg_r.start).min(seg_str.len());
        let vis_col = TextShaper::visual_column_at_byte(seg_str, local_col, TAB_SPACES) as f32;
        let cx = text_origin_x + vis_col * cell_w;
        if cx < pane_rect.x + gutter_w - 1.0 || cx > pane_rect.x + pane_rect.w {
            continue;
        }

        pane_layer.fg_quads.push(QuadInstance::rounded(
            cx.round(),
            sub_y + 1.0,
            2.0,
            (unit_h - 2.0).max(2.0),
            1.0,
            Rgba::from_hex(peer.color_hex, 0.95),
            0.0,
            Rgba::TRANSPARENT,
        ));

        if peer.recently_active {
            let label = if peer.display_name.chars().count() > 14 {
                let mut t: String = peer.display_name.chars().take(13).collect();
                t.push('…');
                t
            } else {
                peer.display_name.clone()
            };
            let tw = shaper.x_offset_for_styled_byte(&label, pill_style, label.len(), TAB_SPACES);
            let pw = (tw + 10.0).ceil();
            let ph = (pill_style.font_size_px + 6.0).ceil();
            let px = cx.round().min((pane_rect.x + pane_rect.w - pw - 2.0).max(pane_rect.x));
            let py = if sub_y >= pane_rect.y + ph + 2.0 {
                sub_y - ph + 2.0
            } else {
                sub_y + unit_h - 1.0
            };
            pane_layer.fg_quads.push(QuadInstance::rounded(
                px,
                py,
                pw,
                ph,
                4.0,
                Rgba::from_hex(peer.color_hex, 0.94),
                0.0,
                Rgba::TRANSPARENT,
            ));
            shaper.shape_styled(
                &label,
                pill_style,
                px + 5.0,
                py,
                ph,
                px,
                px + pw - 2.0,
                TAB_SPACES,
                Rgba::from_hex(0x0B1120, 1.0),
                &mut pane_layer.fg_mono_glyphs,
                &mut pane_layer.color_glyphs,
            );
        } else {
            pane_layer.fg_quads.push(QuadInstance::rounded(
                cx.round() - 2.0,
                sub_y - 2.0,
                6.0,
                6.0,
                3.0,
                Rgba::from_hex(peer.color_hex, 0.92),
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
    }
}

// Keep unused import guard clean
const _: Option<LanguageId> = None;
const _: FontFamily = FontFamily::Mono;
const _: Point = Point::ZERO;
