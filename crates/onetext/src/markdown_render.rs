//! Dedicated GPU renderer for Live Block Markdown cards, rich wrapped prose,
//! multi-line aligned GFM tables, native Mermaid diagrams, math blocks, and YAML frontmatter.

use std::ops::Range;
use std::path::{Path, PathBuf};

use onetext_display_map::{DisplayMap, ProjectedRowMetrics, compute_line_wrap_ranges};
use onetext_gpu::{
    GpuRenderer, ImageDraw, ImageInstance, QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle,
};
use onetext_markdown::{
    InlineStyle, MarkdownDocument, MdBlockKind, TableAlign, compute_table_column_widths,
    format_latex_readable, inline_pill_extra_px, parse_inline_runs, quote_content_start_in_line,
    wrap_inline_runs,
};
use onetext_rope::BufferSnapshot;
use onetext_syntax::{HighlightSpan, LanguageId, highlight_snippet_lexical};
use onetext_workspace::{Selection, TAB_SPACES};

use crate::mermaid_render::render_mermaid_diagram;
use crate::theme::Theme;
use crate::ui_types::{FrameUiOutput, Rect, TelemetryHud, UiAction, draw_pill_button};

pub type ShapeCodeLineFn = fn(
    &str,
    usize,
    &[HighlightSpan],
    TextStyle,
    f32,
    f32,
    f32,
    f32,
    f32,
    &mut TextShaper,
    &mut RenderLayer,
);

/// Maps a composable [`InlineStyle`] onto concrete GPU [`TextStyle`] and tint color.
#[inline]
pub fn style_for_inline(
    style: &InlineStyle,
    row_font_px: f32,
    base_bold: bool,
    default_tint: Rgba,
    theme: &Theme,
) -> (TextStyle, Rgba) {
    let bold = style.bold || base_bold;
    let t_style = if style.code {
        TextStyle {
            family: onetext_gpu::FontFamily::Mono,
            font_size_px: (row_font_px * 0.89).round().max(10.0),
            bold,
            italic: style.italic,
        }
    } else if style.math {
        TextStyle {
            family: onetext_gpu::FontFamily::Mono,
            font_size_px: (row_font_px * 0.92).round().max(10.0),
            bold,
            italic: true,
        }
    } else {
        TextStyle::sans(row_font_px, bold, style.italic)
    };

    let tint = if style.link_url.is_some() {
        theme.accent
    } else if style.code {
        Rgba::from_hex(0xF472B6, 1.0)
    } else if style.math {
        Rgba::from_hex(0x7FDBCA, 1.0)
    } else if style.highlight {
        Rgba::from_hex(0xFEF3C7, 1.0)
    } else if style.strikethrough {
        Rgba::from_hex(0x64748B, 1.0)
    } else if style.bold {
        Rgba::from_hex(0xF8FAFC, 1.0)
    } else {
        default_tint
    };
    (t_style, tint)
}

/// Exact text-width callback matching `style_for_inline` for `DisplayMap` & `wrap_inline_runs`.
#[inline]
pub fn measure_inline_run_px(
    shaper: &mut TextShaper,
    text: &str,
    style: &InlineStyle,
    row_font_px: f32,
    base_bold: bool,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let dummy_theme = Theme::dark();
    let (ts, _) = style_for_inline(style, row_font_px, base_bold, dummy_theme.fg_primary, &dummy_theme);
    shaper.x_offset_for_styled_byte(text, ts, text.len(), TAB_SPACES)
}

#[allow(clippy::too_many_arguments)]
pub fn render_live_markdown_cards(
    first_row: u32,
    end_row: u32,
    pane_idx: usize,
    pane_rect: Rect,
    gutter_w: f32,
    scroll_y: f64,
    scroll_x: f32,
    base_font_px: f32,
    primary_row: u32,
    dm: &DisplayMap,
    md: &MarkdownDocument,
    snap: &BufferSnapshot,
    expanded_mermaid_rows: &[u32],
    theme: &Theme,
    ui_style: TextStyle,
    ui_bold_style: TextStyle,
    hud: &TelemetryHud,
    shaper: &mut TextShaper,
    pane_layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    let accent = theme.accent;
    let fg_dim = theme.fg_muted;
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
        let card_h = ((last_m.top_y_px + last_m.height_px as f64) - top_m.top_y_px) as f32 - 4.0;
        let card_x = pane_rect.x + gutter_w + 4.0;
        let card_w = (pane_rect.w - gutter_w - 22.0).max(40.0);

        // Hover Block Gutter Handles (`+` and 6-dot GPU drag grip) — guard against scrolled-off ghost hit-regions
        if pane_rect.contains(hud.mouse_x, hud.mouse_y)
            && hud.mouse_y >= card_y - 2.0
            && hud.mouse_y <= card_y + card_h + 4.0
            && card_y + 1.0 >= pane_rect.y
            && card_y + 21.0 <= pane_rect.y + pane_rect.h
            && !matches!(block.kind, MdBlockKind::Blank)
        {
            let plus_r = Rect::new(pane_rect.x + 4.0, card_y + 1.0, 18.0, 20.0);
            let drag_r = Rect::new(pane_rect.x + 23.0, card_y + 1.0, 18.0, 20.0);
            let ph = plus_r.contains(hud.mouse_x, hud.mouse_y);
            let dh = drag_r.contains(hud.mouse_x, hud.mouse_y);

            if ph {
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    plus_r.x, plus_r.y, plus_r.w, plus_r.h, 4.0,
                    Rgba::from_hex(0x232B3E, 1.0), 0.0, Rgba::TRANSPARENT,
                ));
            }
            shaper.shape_styled(
                "+", ui_bold_style, plus_r.x + 4.0, plus_r.y, plus_r.h,
                pane_rect.x, pane_rect.x + gutter_w, TAB_SPACES,
                if ph { accent } else { fg_dim },
                &mut pane_layer.mono_glyphs, &mut pane_layer.color_glyphs,
            );

            if dh {
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    drag_r.x, drag_r.y, drag_r.w, drag_r.h, 4.0,
                    Rgba::from_hex(0x232B3E, 1.0), 0.0, Rgba::TRANSPARENT,
                ));
            }
            let dot_col = if dh { accent } else { fg_dim };
            for col_i in 0..2 {
                for row_i in 0..3 {
                    let dx = (drag_r.x + 5.5 + (col_i as f32) * 4.5).round();
                    let dy = (drag_r.y + 4.5 + (row_i as f32) * 4.5).round();
                    pane_layer.fg_quads.push(QuadInstance::rounded(
                        dx, dy, 2.4, 2.4, 1.2, dot_col, 0.0, Rgba::TRANSPARENT,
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
            MdBlockKind::Frontmatter => {
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    card_x, card_y, card_w, card_h.max(22.0), 6.0,
                    Rgba::from_hex(0x111622, 1.0), 1.0, Rgba::from_hex(0x232B3D, 1.0),
                ));
                let badge = "YAML";
                let bw = shaper.x_offset_for_styled_byte(badge, ui_bold_style, badge.len(), TAB_SPACES);
                shaper.shape_styled(
                    badge, ui_bold_style, card_x + card_w - bw - 12.0, card_y + 2.0, top_m.height_px,
                    card_x, card_x + card_w, TAB_SPACES, theme.fg_muted,
                    &mut pane_layer.mono_glyphs, &mut pane_layer.color_glyphs,
                );
            }
            MdBlockKind::MathBlock { .. } => {
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    card_x, card_y, card_w, card_h.max(28.0), 7.0,
                    Rgba::from_hex(0x131A29, 1.0), 1.0, Rgba::from_hex(0x2A3650, 1.0),
                ));
                let badge = "LaTeX";
                let bw = shaper.x_offset_for_styled_byte(badge, ui_bold_style, badge.len(), TAB_SPACES);
                shaper.shape_styled(
                    badge, ui_bold_style, card_x + card_w - bw - 12.0, card_y + 2.0, top_m.height_px.min(28.0),
                    card_x, card_x + card_w, TAB_SPACES, Rgba::from_hex(0x7FDBCA, 1.0),
                    &mut pane_layer.mono_glyphs, &mut pane_layer.color_glyphs,
                );
            }
            MdBlockKind::Callout { kind, .. } => {
                let bg = Rgba::from_hex(kind.bg_hex(), 0.92);
                let ac = Rgba::from_hex(kind.accent_hex(), 1.0);
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    card_x, card_y, card_w, card_h.max(18.0), 7.0,
                    bg, 1.0, Rgba::from_hex(kind.accent_hex(), 0.30),
                ));
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    card_x, card_y + 2.0, 4.0, (card_h - 4.0).max(12.0), 2.0,
                    ac, 0.0, Rgba::TRANSPARENT,
                ));
            }
            MdBlockKind::CodeFence {
                language_tag,
                language_id,
                closed,
                mermaid,
            } => {
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    card_x, card_y, card_w, card_h.max(24.0), 7.0,
                    Rgba::from_hex(0x131722, 1.0), 1.0, Rgba::from_hex(0x262E42, 1.0),
                ));

                let body_start = block.row_range.start + 1;
                let body_end = if *closed {
                    block.row_range.end.saturating_sub(1)
                } else {
                    block.row_range.end
                };
                let body_text = if body_start < body_end {
                    let s = snap.line_range(body_start).start;
                    let e = snap.line_range(body_end - 1).end;
                    snap.slice_to_string(s..e)
                } else {
                    String::new()
                };

                let pill_y = card_y + ((top_m.height_px - 20.0) * 0.5).max(2.0);
                let pill_visible = pill_y >= pane_rect.y && pill_y + 20.0 <= pane_rect.y + pane_rect.h;
                let mut rx = card_x + card_w - 8.0;
                let is_expanded = expanded_mermaid_rows.contains(&block.row_range.start);
                if pill_visible {
                    rx = draw_pill_button(
                        pane_layer, shaper, theme, ui_style, rx, pill_y, 20.0,
                        "复制", false, hud.mouse_x, hud.mouse_y,
                        UiAction::CopyText(body_text), &mut out.hit_regions,
                    ) - 5.0;

                    if mermaid.is_some() {
                        let toggle_lbl = if is_expanded { "图表" } else { "源码" };
                        rx = draw_pill_button(
                            pane_layer, shaper, theme, ui_style, rx, pill_y, 20.0,
                            toggle_lbl, !is_expanded, hud.mouse_x, hud.mouse_y,
                            UiAction::ToggleMermaidSource {
                                pane_idx,
                                start_row: block.row_range.start,
                            },
                            &mut out.hit_regions,
                        ) - 6.0;
                    }
                }

                let badge = if language_tag.is_empty() {
                    language_id.display_name()
                } else {
                    language_tag.as_str()
                };
                let bw = shaper.x_offset_for_styled_byte(badge, ui_bold_style, badge.len(), TAB_SPACES);
                shaper.shape_styled(
                    badge, ui_bold_style, (rx - bw - 4.0).max(card_x + 12.0), card_y + 2.0,
                    top_m.height_px, card_x + 8.0, rx, TAB_SPACES, accent,
                    &mut pane_layer.mono_glyphs, &mut pane_layer.color_glyphs,
                );

                // Native GPU Mermaid Diagram Canvas
                if let Some(layout) = mermaid
                    && !is_expanded
                {
                    let inner_w = (card_w - 20.0).max(80.0);
                    let overflow_x = (layout.width + 12.0 - inner_w).max(0.0);
                    let eff_sx = scroll_x.min(overflow_x);
                    let diag_x = card_x + 12.0 - eff_sx;
                    let diag_y = card_y + top_m.height_px + 4.0;
                    render_mermaid_diagram(
                        layout, diag_x, diag_y, card_x + 4.0, card_x + card_w - 4.0,
                        base_font_px, theme, shaper, pane_layer,
                    );
                }
            }
            MdBlockKind::BlockQuote => {
                pane_layer.bg_quads.push(QuadInstance::rounded(
                    card_x + 2.0, card_y + 2.0, 3.5, (card_h - 4.0).max(12.0), 1.5,
                    Rgba::from_hex(0x475569, 1.0), 0.0, Rgba::TRANSPARENT,
                ));
            }
            MdBlockKind::Table(_) => {
                let hovered_tbl = hud.mouse_y >= card_y - 6.0
                    && hud.mouse_y <= card_y + card_h + 6.0
                    && pane_rect.contains(hud.mouse_x, hud.mouse_y);
                let cursor_in_tbl = block.row_range.contains(&primary_row);
                if hovered_tbl || cursor_in_tbl {
                    let mut tx = card_x + card_w;
                    let pill_y = (card_y - 22.0).max(pane_rect.y + 2.0);
                    if pill_y >= pane_rect.y && pill_y + 20.0 <= pane_rect.y + pane_rect.h {
                        tx = draw_pill_button(
                            pane_layer, shaper, theme, ui_style, tx, pill_y, 20.0,
                            "对齐", false, hud.mouse_x, hud.mouse_y,
                            UiAction::TableFormat(pane_idx), &mut out.hit_regions,
                        ) - 4.0;
                        tx = draw_pill_button(
                            pane_layer, shaper, theme, ui_style, tx, pill_y, 20.0,
                            "+列", false, hud.mouse_x, hud.mouse_y,
                            UiAction::TableAddCol(pane_idx), &mut out.hit_regions,
                        ) - 4.0;
                        let _ = draw_pill_button(
                            pane_layer, shaper, theme, ui_style, tx, pill_y, 20.0,
                            "+行", false, hud.mouse_x, hud.mouse_y,
                            UiAction::TableAddRow(pane_idx), &mut out.hit_regions,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_live_markdown_row(
    row: u32,
    line_y: f32,
    line_h: f32,
    line_text: &str,
    rm: &ProjectedRowMetrics,
    line_byte_range: &Range<usize>,
    pane_idx: usize,
    pane_rect: Rect,
    gutter_w: f32,
    base_origin_x: f32,
    scroll_x: f32,
    base_font_px: f32,
    cell_w: f32,
    is_focused_pane: bool,
    is_active_row: bool,
    reveal_raw: bool,
    selections: &[Selection],
    snap: &BufferSnapshot,
    md: &MarkdownDocument,
    expanded_mermaid_rows: &[u32],
    doc_dir: Option<&Path>,
    theme: &Theme,
    hud: &TelemetryHud,
    renderer: &mut GpuRenderer,
    shaper: &mut TextShaper,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
    floating_format_anchor: &mut Option<(f32, f32)>,
    fence_spans_scratch: &mut Vec<HighlightSpan>,
    wrap_scratch: &mut Vec<Range<usize>>,
    table_width_cache: &mut Option<(u32, Vec<f32>, f32)>,
    shape_code_line: ShapeCodeLineFn,
) {
    let Some(block) = md.block_at_row(row) else {
        return;
    };

    let accent = theme.accent;
    let fg_text = Rgba::from_hex(0xE2E8F0, 1.0);
    let clip_min = pane_rect.x + gutter_w;
    let clip_max = pane_rect.x + pane_rect.w - 14.0;
    let card_x = clip_min + 4.0;
    let card_w = (pane_rect.w - gutter_w - 22.0).max(40.0);

    // 1. Horizontal Rule (`---`)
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

    // 2. Standalone Embedded Image (`![alt](url)`)
    if let MdBlockKind::Image { ref alt, ref url } = block.kind && !reveal_raw {
        let resolved = resolve_image_path(doc_dir, url);
        let img_x = clip_min + 6.0;
        let max_w = (clip_max - img_x - 16.0).clamp(80.0, 560.0);
        let max_h = (line_h - 16.0).max(40.0);

        if let Some(ref p) = resolved && let Some(img_handle) = renderer.ensure_image_loaded(p) {
            let scale = (max_w / img_handle.width as f32).min(max_h / img_handle.height as f32).min(1.0);
            let draw_w = (img_handle.width as f32 * scale).round();
            let draw_h = (img_handle.height as f32 * scale).round();
            let iy = line_y + (line_h - draw_h) * 0.5;
            layer.images.push(ImageDraw {
                texture_id: img_handle.texture_id,
                instance: ImageInstance {
                    bounds: [img_x, iy, draw_w, draw_h],
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    params: [8.0, 1.0, 0.0, 0.0],
                },
            });
        } else {
            layer.bg_quads.push(QuadInstance::rounded(
                img_x, line_y + 8.0, max_w, max_h, 8.0,
                Rgba::from_hex(0x161B28, 1.0), 1.0, Rgba::from_hex(0x2A344A, 1.0),
            ));
            let label = format!("[图片] {alt} ({url})");
            shaper.shape_styled(
                &label, TextStyle::sans(base_font_px * 0.95, false, false),
                img_x + 16.0, line_y + 8.0, max_h, img_x, img_x + max_w - 8.0,
                TAB_SPACES, Rgba::from_hex(0x94A3B8, 1.0),
                &mut layer.mono_glyphs, &mut layer.color_glyphs,
            );
        }
        if is_active_row {
            out.active_cursor_screen = (img_x, line_y, line_h);
        }
        return;
    }

    // 3. YAML Frontmatter
    if matches!(block.kind, MdBlockKind::Frontmatter) {
        if (row == block.row_range.start || row + 1 == block.row_range.end) && !reveal_raw {
            return;
        }
        let code_style = TextStyle::mono((base_font_px * 0.88).round().max(10.0));
        fence_spans_scratch.clear();
        highlight_snippet_lexical(LanguageId::Yaml, line_text, line_byte_range.start, fence_spans_scratch);
        shape_code_line(
            line_text, line_byte_range.start, fence_spans_scratch, code_style,
            card_x + 14.0, line_y, line_h, card_x + 6.0, card_x + card_w - 6.0, shaper, layer,
        );
        return;
    }

    // 4. Display Math Block (`$$...$$`)
    if let MdBlockKind::MathBlock { closed } = block.kind {
        let single_line = block.row_range.len() == 1;
        if !single_line && !reveal_raw && (row == block.row_range.start || (closed && row + 1 == block.row_range.end)) {
            if is_active_row {
                out.active_cursor_screen = (card_x + 14.0, line_y, line_h);
            }
            return;
        }
        let raw_expr = if single_line && !reveal_raw {
            line_text.trim().strip_prefix("$$").and_then(|s| s.strip_suffix("$$")).unwrap_or(line_text).trim()
        } else {
            line_text.trim()
        };
        let rendered = if reveal_raw {
            line_text.to_string()
        } else {
            format_latex_readable(raw_expr)
        };
        let math_style = TextStyle {
            family: onetext_gpu::FontFamily::Mono,
            font_size_px: (base_font_px * 1.02).round(),
            bold: false,
            italic: !reveal_raw,
        };
        let mw = shaper.x_offset_for_styled_byte(&rendered, math_style, rendered.len(), TAB_SPACES);
        let draw_x = if reveal_raw {
            card_x + 14.0
        } else {
            (card_x + (card_w - mw) * 0.5).max(card_x + 14.0)
        };
        shaper.shape_styled(
            &rendered, math_style, draw_x, line_y, line_h,
            card_x + 8.0, card_x + card_w - 8.0, TAB_SPACES,
            Rgba::from_hex(0x7FDBCA, 1.0),
            &mut layer.mono_glyphs, &mut layer.color_glyphs,
        );
        if is_active_row && hud.cursor_visible {
            out.active_cursor_screen = (draw_x, line_y + 4.0, (line_h - 8.0).max(16.0));
            layer.fg_quads.push(QuadInstance::rounded(
                draw_x.round(), line_y + 4.0, 2.0, (line_h - 8.0).max(16.0), 1.0,
                accent, 0.0, Rgba::TRANSPARENT,
            ));
        }
        return;
    }

    // 5. Fenced Code Block (` ```rust ... ``` ` or `mermaid`)
    if let MdBlockKind::CodeFence {
        language_id,
        closed,
        ref mermaid,
        ..
    } = block.kind
    {
        let show_diagram = mermaid.is_some() && !expanded_mermaid_rows.contains(&block.row_range.start);
        if show_diagram {
            if row == block.row_range.start && is_active_row {
                let cx = card_x + 14.0;
                out.active_cursor_screen = (cx, line_y, line_h);
                if hud.cursor_visible {
                    layer.fg_quads.push(QuadInstance::solid(cx, line_y + 5.0, 2.0, (line_h - 10.0).max(14.0), accent));
                }
            }
            return;
        }

        let code_style = TextStyle::mono((base_font_px * 0.94).round());
        let fence_line_w = shaper.x_offset_for_styled_byte(line_text, code_style, line_text.len(), TAB_SPACES);
        let fence_overflow = (fence_line_w + 32.0 - card_w).max(0.0);
        let eff_sx = if rm.wrapped_lines > 1 { 0.0 } else { scroll_x.min(fence_overflow) };
        let card_text_x = card_x + 14.0 - eff_sx;

        if row == block.row_range.start && !reveal_raw {
            if is_active_row {
                out.active_cursor_screen = (card_x + 14.0, line_y, line_h);
                if hud.cursor_visible {
                    layer.fg_quads.push(QuadInstance::solid(
                        card_x + 14.0, line_y + 4.0, 2.0, (line_h - 8.0).max(14.0), accent,
                    ));
                }
            }
            return;
        }
        if closed && row + 1 == block.row_range.end && !reveal_raw {
            return;
        }

        let fence_unit_h = rm.unit_line_height_px.max(1.0);
        fence_spans_scratch.clear();
        highlight_snippet_lexical(language_id, line_text, line_byte_range.start, fence_spans_scratch);
        if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
            compute_line_wrap_ranges(line_text, 0, rm.wrap_max_cols as usize, TAB_SPACES, wrap_scratch);
        } else {
            wrap_scratch.clear();
            wrap_scratch.push(0..line_text.len());
        }
        let f_seg_count = wrap_scratch.len();
        for (seg_i, seg_r) in wrap_scratch.iter().enumerate() {
            let sub_y = line_y + (seg_i as f32) * fence_unit_h;
            shape_code_line(
                &line_text[seg_r.clone()],
                line_byte_range.start + seg_r.start,
                fence_spans_scratch,
                code_style,
                card_text_x,
                sub_y,
                fence_unit_h,
                card_x + 6.0,
                card_x + card_w - 6.0,
                shaper,
                layer,
            );
            draw_mono_subline_selections_and_carets(
                row, sub_y, fence_unit_h, line_text, line_byte_range, seg_r,
                seg_i + 1 == f_seg_count, card_text_x, card_x + 6.0, card_x + card_w - 6.0,
                code_style, is_focused_pane, selections, snap, hud.cursor_visible,
                shaper, layer, out, floating_format_anchor,
            );
        }
        return;
    }

    // 6. Visual GFM Table Row (multi-line wrapped cells, nested inline styles, alignment, horizontal scroll!)
    if let MdBlockKind::Table(ref tbl) = block.kind
        && !reveal_raw
        && let Some((logical_r, (_, cells))) = tbl
            .rows
            .iter()
            .enumerate()
            .find(|(_, (br, _))| *br == row)
    {
        let is_header = logical_r == 0;
        let table_avail_w = (clip_max - clip_min - 12.0).max(200.0);
        if table_width_cache.as_ref().is_none_or(|c| c.0 != tbl.start_row) {
            let (cw, tw) = compute_table_column_widths(tbl, table_avail_w, |txt, st, hdr| {
                measure_inline_run_px(shaper, txt, st, base_font_px, hdr)
            });
            *table_width_cache = Some((tbl.start_row, cw, tw));
        }
        let (col_widths, total_table_w) = match table_width_cache.as_ref() {
            Some((_, cw, tw)) => (cw.as_slice(), *tw),
            None => (&[][..], table_avail_w),
        };
        let table_overflow_x = (total_table_w - table_avail_w).max(0.0);
        let eff_sx = scroll_x.min(table_overflow_x);
        let mut cell_x = clip_min + 6.0 - eff_sx;
        let unit_h = rm.unit_line_height_px.max(1.0);
        let pad_top = rm.pad_top_px;
        let head_off = selections.first().map_or(0, |s| snap.resolve_anchor(&s.head));
        let primary_sel_range = selections
            .first()
            .map(|s| s.byte_range(snap))
            .filter(|r| !r.is_empty());

        for (ci, cell) in cells.iter().enumerate() {
            let col_w = col_widths.get(ci).copied().unwrap_or(120.0);
            let cell_right = cell_x + col_w;
            if cell_right <= clip_min || cell_x >= clip_max {
                cell_x += col_w;
                continue;
            }
            let vis_l = cell_x.max(clip_min);
            let vis_r = cell_right.min(clip_max);
            let cell_focused = is_focused_pane
                && head_off >= cell.raw_slot_byte_range.start
                && head_off <= cell.raw_slot_byte_range.end;

            let bg_col = if cell_focused {
                Rgba::from_hex(0x1E293B, 0.95)
            } else if is_header {
                Rgba::from_hex(0x161C2A, 1.0)
            } else if logical_r % 2 == 0 {
                Rgba::from_hex(0x131826, 0.78)
            } else {
                Rgba::from_hex(0x10141F, 0.78)
            };
            layer.bg_quads.push(QuadInstance::rounded(
                vis_l, line_y, (vis_r - vis_l).max(1.0), line_h, 0.0,
                bg_col, 1.0,
                if cell_focused { accent } else { Rgba::from_hex(0x283147, 1.0) },
            ));

            let runs = parse_inline_runs(&cell.text, 0, false);
            let inner_w = (col_w - 24.0).max(32.0);
            let wrapped = wrap_inline_runs(&cell.text, &runs, inner_w, 0.0, |txt, st| {
                measure_inline_run_px(shaper, txt, st, base_font_px, is_header)
            });
            let align = tbl.alignments.get(ci).copied().unwrap_or(TableAlign::Left);
            let default_tint = if is_header {
                Rgba::from_hex(0xF8FAFC, 1.0)
            } else {
                fg_text
            };

            let mut caret_drawn = false;
            for (vi, vline) in wrapped.iter().enumerate() {
                let sub_y = line_y + pad_top + (vi as f32) * unit_h;
                let align_dx = match align {
                    TableAlign::Left => 0.0,
                    TableAlign::Center => ((inner_w - vline.width_px) * 0.5).max(0.0),
                    TableAlign::Right => (inner_w - vline.width_px).max(0.0),
                };
                let line_origin_x = cell_x + 12.0 + align_dx;
                let seg_clip_l = (vis_l + 2.0).min(vis_r);
                let seg_clip_r = (vis_r - 2.0).max(seg_clip_l);

                // Selection highlight inside focused GFM table cell
                if is_focused_pane
                    && let Some(ref psr) = primary_sel_range
                    && psr.start < cell.content_byte_range.end
                    && psr.end > cell.content_byte_range.start
                    && !vline.segments.is_empty()
                {
                    let sel_l_local = psr.start.saturating_sub(cell.content_byte_range.start);
                    let sel_r_local = psr
                        .end
                        .saturating_sub(cell.content_byte_range.start)
                        .min(cell.text.len());
                    let vl_s = vline.segments.first().map_or(0, |s| s.line_byte_range.start);
                    let vl_e = vline.segments.last().map_or(0, |s| s.line_byte_range.end);
                    let ov_l = sel_l_local.max(vl_s);
                    let ov_r = sel_r_local.min(vl_e);
                    if ov_l < ov_r {
                        let measure_x_in_vl = |target_b: usize, sh: &mut TextShaper| -> f32 {
                            let mut rx = line_origin_x;
                            for seg in &vline.segments {
                                if target_b <= seg.line_byte_range.start {
                                    return line_origin_x + seg.x_offset_px;
                                }
                                if target_b <= seg.line_byte_range.end {
                                    if seg.display_override.is_some() {
                                        return line_origin_x + seg.x_offset_px + seg.width_px;
                                    }
                                    let (pl, _) = inline_pill_extra_px(&seg.style);
                                    let (ts, _) = style_for_inline(
                                        &seg.style,
                                        base_font_px,
                                        is_header,
                                        default_tint,
                                        theme,
                                    );
                                    let mut safe_b = target_b.min(cell.text.len());
                                    while safe_b > seg.line_byte_range.start
                                        && !cell.text.is_char_boundary(safe_b)
                                    {
                                        safe_b -= 1;
                                    }
                                    let sub = &cell.text[seg.line_byte_range.start..safe_b];
                                    return line_origin_x
                                        + seg.x_offset_px
                                        + pl
                                        + sh.x_offset_for_styled_byte(
                                            sub, ts, sub.len(), TAB_SPACES,
                                        );
                                }
                                rx = line_origin_x + seg.x_offset_px + seg.width_px;
                            }
                            rx
                        };
                        let sx = measure_x_in_vl(ov_l, shaper).max(seg_clip_l);
                        let ex = measure_x_in_vl(ov_r, shaper).max(sx + 2.0).min(seg_clip_r);
                        if ex > sx {
                            layer.bg_quads.push(QuadInstance::rounded(
                                sx,
                                sub_y + 1.0,
                                ex - sx,
                                (unit_h - 2.0).max(12.0),
                                3.0,
                                Rgba::from_hex(0x264F78, 0.68),
                                0.0,
                                Rgba::TRANSPARENT,
                            ));
                        }
                    }
                }

                for seg in &vline.segments {
                    let vis_txt = seg
                        .display_override
                        .as_deref()
                        .unwrap_or_else(|| &cell.text[seg.line_byte_range.clone()]);
                    let (ts, tint) = style_for_inline(&seg.style, base_font_px, is_header, default_tint, theme);
                    let sx = line_origin_x + seg.x_offset_px;
                    draw_styled_segment(
                        vis_txt, &seg.style, ts, tint, sx, sub_y, unit_h,
                        seg_clip_l, seg_clip_r, shaper, layer,
                    );
                }

                // Exact caret placement inside wrapped cell!
                if cell_focused && !caret_drawn {
                    let local_b = head_off
                        .saturating_sub(cell.content_byte_range.start)
                        .min(cell.text.len());
                    let is_last_vl = vi + 1 == wrapped.len();
                    let vl_end = vline.segments.last().map_or(0, |s| s.line_byte_range.end);
                    if local_b <= vl_end || is_last_vl {
                        let mut cx = line_origin_x;
                        for seg in &vline.segments {
                            if local_b <= seg.line_byte_range.start {
                                cx = line_origin_x + seg.x_offset_px;
                                break;
                            }
                            if local_b <= seg.line_byte_range.end {
                                let (pl, _) = inline_pill_extra_px(&seg.style);
                                let (ts, _) = style_for_inline(&seg.style, base_font_px, is_header, default_tint, theme);
                                if seg.display_override.is_some() {
                                    cx = line_origin_x + seg.x_offset_px + seg.width_px;
                                } else {
                                    let mut safe_b = local_b.min(cell.text.len());
                                    while safe_b > seg.line_byte_range.start && !cell.text.is_char_boundary(safe_b) {
                                        safe_b -= 1;
                                    }
                                    let sub = &cell.text[seg.line_byte_range.start..safe_b];
                                    cx = line_origin_x + seg.x_offset_px + pl
                                        + shaper.x_offset_for_styled_byte(sub, ts, sub.len(), TAB_SPACES);
                                }
                                break;
                            }
                            cx = line_origin_x + seg.x_offset_px + seg.width_px;
                        }
                        let caret_h = (base_font_px * 1.28).round().clamp(15.0, (unit_h - 2.0).max(15.0));
                        let caret_y = (sub_y + (unit_h - caret_h) * 0.5).round();
                        out.active_cursor_screen = (cx, caret_y, caret_h);
                        if hud.cursor_visible && cx >= clip_min && cx <= clip_max {
                            layer.fg_quads.push(QuadInstance::rounded(
                                cx.round(), caret_y, 2.0, caret_h, 1.0, accent, 0.0, Rgba::TRANSPARENT,
                            ));
                        }
                        caret_drawn = true;
                    }
                }
            }

            cell_x += col_w;
        }
        return;
    }

    // 7. Rich Block & Inline Projection (Headings, Tasks, Lists, Callouts, Paragraphs)
    let unit_h = rm.unit_line_height_px.max(1.0);
    let mut content_start_in_line = 0usize;
    let mut pen_x = base_origin_x;
    let row_font_px = (base_font_px * rm.font_scale).round();
    let mut text_tint = fg_text;

    match &block.kind {
        MdBlockKind::Heading {
            level,
            content_byte_offset,
        } => {
            if !reveal_raw {
                content_start_in_line = content_byte_offset.saturating_sub(line_byte_range.start);
            }
            text_tint = Rgba::from_hex(0xF8FAFC, 1.0);
            if *level <= 2 {
                layer.bg_quads.push(QuadInstance::solid(
                    clip_min + 4.0, line_y + line_h - 2.0,
                    (clip_max - clip_min - 16.0).max(20.0), 1.0,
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
                content_start_in_line = content_byte_offset.saturating_sub(line_byte_range.start);
                let box_sz = (base_font_px * 1.05).round().clamp(14.0, 22.0);
                let box_y = line_y + (unit_h - box_sz) * 0.5;
                let cb_rect = Rect::new(pen_x, box_y, box_sz, box_sz);
                layer.bg_quads.push(QuadInstance::rounded(
                    cb_rect.x, cb_rect.y, cb_rect.w, cb_rect.h, 4.0,
                    if *checked { accent } else { Rgba::from_hex(0x182030, 1.0) },
                    1.5,
                    if *checked { accent } else { Rgba::from_hex(0x475569, 1.0) },
                ));
                if *checked {
                    let ck_col = Rgba::from_hex(0x0B0F17, 1.0);
                    let (bx, by) = (cb_rect.x, cb_rect.y);
                    for (dx, dy, w, h) in [
                        (3.2, 8.2, 2.2, 2.2), (4.8, 9.8, 2.2, 2.2),
                        (6.6, 8.0, 2.2, 2.2), (8.4, 6.2, 2.2, 2.2), (10.2, 4.4, 2.2, 2.2),
                    ] {
                        layer.fg_quads.push(QuadInstance::rounded(bx + dx, by + dy, w, h, 0.9, ck_col, 0.0, Rgba::TRANSPARENT));
                    }
                    text_tint = Rgba::from_hex(0x64748B, 1.0);
                }
                out.hit_regions.push((cb_rect, UiAction::ToggleCheckbox { pane_idx, row }));
                pen_x += box_sz + 9.0;
            }
        }
        MdBlockKind::BulletItem {
            indent_cols,
            content_byte_offset,
        } => {
            pen_x += (*indent_cols as f32) * cell_w;
            if !reveal_raw {
                content_start_in_line = content_byte_offset.saturating_sub(line_byte_range.start);
                let dot_sz = 5.5;
                layer.bg_quads.push(QuadInstance::rounded(
                    pen_x + 4.0, line_y + (unit_h - dot_sz) * 0.5, dot_sz, dot_sz, 3.0,
                    accent, 0.0, Rgba::TRANSPARENT,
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
                content_start_in_line = content_byte_offset.saturating_sub(line_byte_range.start);
                let marker = format!("{ordinal}. ");
                pen_x = shaper.shape_styled(
                    &marker, TextStyle::sans(row_font_px, true, false),
                    pen_x, line_y, unit_h, clip_min, clip_max, TAB_SPACES, accent,
                    &mut layer.mono_glyphs, &mut layer.color_glyphs,
                ) + 2.0;
            }
        }
        MdBlockKind::Callout { kind, title } => {
            pen_x += 14.0;
            if !reveal_raw {
                if row == block.row_range.start {
                    let ac = Rgba::from_hex(kind.accent_hex(), 1.0);
                    // Crisp GPU geometric badge icon (zero Unicode tofu!)
                    let icon_y = line_y + (unit_h - 10.0) * 0.5;
                    layer.fg_quads.push(QuadInstance::rounded(
                        pen_x, icon_y, 10.0, 10.0, 3.0, ac, 0.0, Rgba::TRANSPARENT,
                    ));
                    layer.fg_quads.push(QuadInstance::rounded(
                        pen_x + 3.0, icon_y + 3.0, 4.0, 4.0, 1.0,
                        Rgba::from_hex(kind.bg_hex(), 1.0), 0.0, Rgba::TRANSPARENT,
                    ));
                    shaper.shape_styled(
                        title, TextStyle::sans(row_font_px, true, false),
                        pen_x + 16.0, line_y, unit_h, clip_min, clip_max, TAB_SPACES, ac,
                        &mut layer.mono_glyphs, &mut layer.color_glyphs,
                    );
                    if is_active_row {
                        let caret_h = (row_font_px * 1.32).round().clamp(16.0, (unit_h - 2.0).max(16.0));
                        let caret_y = (line_y + (unit_h - caret_h) * 0.5).round();
                        out.active_cursor_screen = (pen_x + 16.0, caret_y, caret_h);
                        if hud.cursor_visible {
                            layer.fg_quads.push(QuadInstance::rounded(
                                (pen_x + 16.0).round(), caret_y, 2.0, caret_h, 1.0,
                                ac, 0.0, Rgba::TRANSPARENT,
                            ));
                        }
                    }
                    return;
                }
                content_start_in_line = quote_content_start_in_line(line_text);
            }
        }
        MdBlockKind::BlockQuote => {
            pen_x += 14.0;
            text_tint = Rgba::from_hex(0x94A3B8, 1.0);
            if !reveal_raw {
                content_start_in_line = quote_content_start_in_line(line_text);
            }
        }
        _ => {}
    }

    let runs = parse_inline_runs(line_text, content_start_in_line, reveal_raw);
    let content_origin_x = pen_x;

    if rm.wrapped_lines > 1 && rm.wrap_max_cols > 0 {
        compute_line_wrap_ranges(line_text, content_start_in_line, rm.wrap_max_cols as usize, TAB_SPACES, wrap_scratch);
    } else {
        let cs = content_start_in_line.min(line_text.len());
        wrap_scratch.clear();
        wrap_scratch.push(cs..line_text.len());
    }
    let seg_count = wrap_scratch.len();
    let mut sub_run_coords: Vec<(usize, Range<usize>, f32, f32, TextStyle, bool)> =
        Vec::with_capacity(runs.len() + seg_count);

    for (seg_i, seg_r) in wrap_scratch.iter().enumerate() {
        let sub_y = line_y + (seg_i as f32) * unit_h;
        let mut sub_pen_x = content_origin_x;

        for run in &runs {
            let ov_s = run.line_byte_range.start.max(seg_r.start);
            let ov_e = run.line_byte_range.end.min(seg_r.end);
            if ov_s >= ov_e && !(run.line_byte_range.is_empty() && ov_s == seg_r.start) {
                continue;
            }
            let vis_slice = if let Some(ref ov) = run.display_override {
                if ov_s == run.line_byte_range.start {
                    ov.as_str()
                } else {
                    continue;
                }
            } else {
                &line_text[ov_s..ov_e]
            };
            let (t_style, tint) = style_for_inline(&run.style, row_font_px, rm.bold, text_tint, theme);
            let start_x = sub_pen_x;
            let end_x = draw_styled_segment(
                vis_slice, &run.style, t_style, tint, start_x, sub_y, unit_h,
                clip_min, clip_max, shaper, layer,
            );
            sub_pen_x = end_x;
            let (pad_l, _) = inline_pill_extra_px(&run.style);
            sub_run_coords.push((
                seg_i,
                ov_s..ov_e,
                start_x + pad_l,
                end_x,
                t_style,
                run.display_override.is_some(),
            ));
        }
    }

    let map_byte_on_seg = |target_seg: usize, local_b: usize, sh: &mut TextShaper| -> f32 {
        let mut last_end = content_origin_x;
        for (si, r, sx, ex, st, is_ov) in &sub_run_coords {
            if *si != target_seg {
                continue;
            }
            if local_b <= r.start {
                return *sx;
            }
            if local_b <= r.end {
                if *is_ov {
                    return *ex;
                }
                let mut safe_b = local_b.min(line_text.len());
                while safe_b > r.start && !line_text.is_char_boundary(safe_b) {
                    safe_b -= 1;
                }
                let sub = &line_text[r.start..safe_b];
                return *sx + sh.x_offset_for_styled_byte(sub, *st, sub.len(), TAB_SPACES);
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
            let le_row = sr.end.saturating_sub(line_byte_range.start).min(line_text.len());
            for (seg_i, seg_r) in wrap_scratch.iter().enumerate() {
                let is_last = seg_i + 1 == seg_count;
                if le_row <= seg_r.start && !(is_last && sr.end > line_byte_range.end && ls_row <= seg_r.end) {
                    continue;
                }
                if ls_row >= seg_r.end && !is_last {
                    continue;
                }
                let sub_y = line_y + (seg_i as f32) * unit_h;
                let sx = map_byte_on_seg(seg_i, ls_row.max(seg_r.start), shaper).max(clip_min);
                let mut ex = map_byte_on_seg(seg_i, le_row.min(seg_r.end), shaper);
                if is_last && sr.end > line_byte_range.end {
                    ex += 6.0;
                }
                ex = ex.max(sx + 2.0).min(clip_max);
                if ex > sx {
                    layer.bg_quads.push(QuadInstance::rounded(
                        sx, sub_y + 1.0, ex - sx, unit_h - 2.0, 4.0,
                        Rgba::from_hex(0x264F78, 0.68), 0.0, Rgba::TRANSPARENT,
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
            for (si, seg_r) in wrap_scratch.iter().enumerate() {
                if col_b < seg_r.end || si + 1 == seg_count {
                    target_seg = si;
                    break;
                }
            }
            let sub_y = line_y + (target_seg as f32) * unit_h;
            let cx = map_byte_on_seg(target_seg, col_b, shaper);
            let caret_h = (row_font_px * 1.32).round().clamp(16.0, (unit_h - 2.0).max(16.0));
            let caret_y = (sub_y + (unit_h - caret_h) * 0.5).round();
            if sel_i == 0 {
                out.active_cursor_screen = (cx, caret_y, caret_h);
            }
            if hud.cursor_visible && cx >= clip_min - 2.0 {
                layer.fg_quads.push(QuadInstance::rounded(
                    cx.round(), caret_y, 2.0, caret_h, 1.0,
                    Rgba::from_hex(0x58A6FF, 1.0), 0.0, Rgba::TRANSPARENT,
                ));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_styled_segment(
    vis_text: &str,
    style: &InlineStyle,
    t_style: TextStyle,
    tint: Rgba,
    start_x: f32,
    sub_y: f32,
    unit_h: f32,
    clip_min: f32,
    clip_max: f32,
    shaper: &mut TextShaper,
    layer: &mut RenderLayer,
) -> f32 {
    if vis_text.is_empty() || style.hard_break {
        return start_x;
    }
    let (pad_l, pad_r) = inline_pill_extra_px(style);
    let mut pen_x = start_x;
    if style.has_pill() {
        let w = shaper.x_offset_for_styled_byte(vis_text, t_style, vis_text.len(), TAB_SPACES);
        let pill_l = (pen_x - 1.0).max(clip_min);
        let pill_r = (pen_x + w + pad_l + pad_r - 1.0).min(clip_max);
        if pill_r > pill_l + 2.0 {
            let (bg, border) = if style.highlight {
                (Rgba::from_hex(0xF59E0B, 0.24), Rgba::from_hex(0xF59E0B, 0.42))
            } else if style.math {
                (Rgba::from_hex(0x162436, 0.92), Rgba::from_hex(0x28435C, 0.95))
            } else {
                (Rgba::from_hex(0x1E2536, 0.95), Rgba::from_hex(0x2D374E, 1.0))
            };
            layer.bg_quads.push(QuadInstance::rounded(
                pill_l, sub_y + 3.0, pill_r - pill_l, (unit_h - 6.0).max(12.0),
                4.0, bg, 1.0, border,
            ));
        }
        pen_x += pad_l;
    }

    let end_x = shaper.shape_styled(
        vis_text, t_style, pen_x, sub_y, unit_h, clip_min, clip_max, TAB_SPACES, tint,
        &mut layer.mono_glyphs, &mut layer.color_glyphs,
    );

    if style.link_url.is_some() && end_x > pen_x {
        let ul_l = pen_x.max(clip_min);
        let ul_r = end_x.min(clip_max);
        if ul_r > ul_l {
            layer.bg_quads.push(QuadInstance::solid(
                ul_l, sub_y + unit_h - 4.0, ul_r - ul_l, 1.0,
                Rgba::from_hex(0x38BDF8, 0.65),
            ));
        }
    }
    if style.strikethrough && end_x > pen_x {
        let st_l = pen_x.max(clip_min);
        let st_r = end_x.min(clip_max);
        if st_r > st_l {
            layer.bg_quads.push(QuadInstance::solid(
                st_l, sub_y + unit_h * 0.52, st_r - st_l, 1.2,
                Rgba::from_hex(0x64748B, 0.9),
            ));
        }
    }

    if style.has_pill() {
        end_x + pad_r
    } else {
        end_x
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_mono_subline_selections_and_carets(
    row: u32,
    line_y: f32,
    line_h: f32,
    line_text: &str,
    line_byte_range: &Range<usize>,
    seg_r: &Range<usize>,
    is_last_seg: bool,
    origin_x: f32,
    clip_min: f32,
    clip_max: f32,
    style: TextStyle,
    is_focused_pane: bool,
    selections: &[Selection],
    snap: &BufferSnapshot,
    cursor_visible: bool,
    shaper: &mut TextShaper,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
    floating_format_anchor: &mut Option<(f32, f32)>,
) {
    let seg_slice = &line_text[seg_r.clone()];
    let row_end_nl = line_byte_range.end + 1;
    for (sel_i, sel) in selections.iter().enumerate() {
        let sr = sel.byte_range(snap);
        if !sr.is_empty() && sr.start < row_end_nl && sr.end > line_byte_range.start {
            let ls_row = sr.start.saturating_sub(line_byte_range.start);
            let le_row = sr.end.saturating_sub(line_byte_range.start).min(line_text.len());
            if !(le_row <= seg_r.start && !(is_last_seg && sr.end > line_byte_range.end && ls_row <= seg_r.end))
                && !(ls_row >= seg_r.end && !is_last_seg)
            {
                let sub_ls = ls_row.saturating_sub(seg_r.start).min(seg_slice.len());
                let sub_le = le_row.saturating_sub(seg_r.start).min(seg_slice.len());
                let sx = (origin_x + shaper.x_offset_for_styled_byte(seg_slice, style, sub_ls, TAB_SPACES)).max(clip_min);
                let ex = (origin_x + shaper.x_offset_for_styled_byte(seg_slice, style, sub_le, TAB_SPACES)).max(sx + 2.0).min(clip_max);
                if ex > sx {
                    layer.bg_quads.push(QuadInstance::rounded(
                        sx, line_y, ex - sx, line_h, 3.0,
                        Rgba::from_hex(0x264F78, 0.72), 0.0, Rgba::TRANSPARENT,
                    ));
                    if is_focused_pane && sel_i == 0 && floating_format_anchor.is_none() {
                        *floating_format_anchor = Some((sx, line_y));
                    }
                }
            }
        }
        let head_off = snap.resolve_anchor(&sel.head);
        let head_pt = snap.offset_to_point(head_off);
        if is_focused_pane && head_pt.row == row {
            let col_b = head_pt.column as usize;
            if col_b >= seg_r.start && (col_b < seg_r.end || is_last_seg) {
                let local_in_seg = col_b.saturating_sub(seg_r.start).min(seg_slice.len());
                let cx = origin_x + shaper.x_offset_for_styled_byte(seg_slice, style, local_in_seg, TAB_SPACES);
                if sel_i == 0 {
                    out.active_cursor_screen = (cx, line_y, line_h);
                }
                if cursor_visible && cx >= clip_min && cx <= clip_max {
                    layer.fg_quads.push(QuadInstance::rounded(
                        cx.round(), line_y + 1.0, 2.0, (line_h - 2.0).max(2.0), 1.0,
                        Rgba::from_hex(0x58A6FF, 1.0), 0.0, Rgba::TRANSPARENT,
                    ));
                }
            }
        }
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
