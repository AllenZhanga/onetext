//! Native GPU vector renderer for parsed `MermaidLayout` diagrams.
//! Uses `QuadInstance` SDF geometry (zero missing-glyph Unicode tofu) and `TextShaper`.

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_markdown::{MermaidEdgeStyle, MermaidLayout, MermaidNodeShape};
use onetext_workspace::TAB_SPACES;

use crate::theme::Theme;

const PALETTE_HEX: [u32; 6] = [
    0x38BDF8, // sky
    0xA78BFA, // violet
    0x34D399, // emerald
    0xFBBF24, // amber
    0xF472B6, // pink
    0x60A5FA, // blue
];

#[allow(clippy::too_many_arguments)]
pub fn render_mermaid_diagram(
    layout: &MermaidLayout,
    origin_x: f32,
    origin_y: f32,
    clip_min_x: f32,
    clip_max_x: f32,
    base_font_px: f32,
    theme: &Theme,
    shaper: &mut TextShaper,
    layer: &mut RenderLayer,
) {
    let label_px = (base_font_px * 0.80).clamp(11.0, 14.5).round();
    let label_style = TextStyle::sans(label_px, false, false);
    let title_style = TextStyle::sans(label_px, true, false);
    let edge_lbl_px = (base_font_px * 0.74).clamp(10.0, 13.0).round();
    let edge_lbl_style = TextStyle::sans(edge_lbl_px, false, false);

    // 1. Subgraph container cards & header titles
    for sg in &layout.subgraphs {
        let sx = origin_x + sg.x;
        let sy = origin_y + sg.y;
        let accent_hex = PALETTE_HEX[sg.accent_idx % PALETTE_HEX.len()];
        let clipped_l = sx.max(clip_min_x);
        let clipped_r = (sx + sg.w).min(clip_max_x);
        if clipped_r > clipped_l {
            layer.bg_quads.push(QuadInstance::rounded(
                clipped_l,
                sy,
                clipped_r - clipped_l,
                sg.h,
                8.0,
                Rgba::from_hex(accent_hex, 0.06),
                1.0,
                Rgba::from_hex(accent_hex, 0.34),
            ));
            layer.bg_quads.push(QuadInstance::rounded(
                clipped_l,
                sy,
                clipped_r - clipped_l,
                26.0,
                8.0,
                Rgba::from_hex(accent_hex, 0.12),
                0.0,
                Rgba::TRANSPARENT,
            ));
            shaper.shape_styled(
                &sg.title,
                title_style,
                sx + 12.0,
                sy + 2.0,
                22.0,
                clip_min_x + 4.0,
                (sx + sg.w - 8.0).min(clip_max_x - 4.0),
                TAB_SPACES,
                Rgba::from_hex(accent_hex, 1.0),
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
        }
    }

    // 2. Sequence diagram dashed vertical lifelines
    let lifeline_col = Rgba::from_hex(0x334155, 0.85);
    for ll in &layout.lifelines {
        let lx = origin_x + ll.x;
        if lx < clip_min_x || lx > clip_max_x {
            continue;
        }
        let mut y = origin_y + ll.y_start;
        let y_end = origin_y + ll.y_end;
        while y < y_end {
            let seg_h = (6.0f32).min(y_end - y);
            layer.bg_quads.push(QuadInstance::solid(
                lx - 0.75,
                y,
                1.5,
                seg_h,
                lifeline_col,
            ));
            y += 10.0;
        }
    }

    // 3. Orthogonal edges + stepped SDF arrowheads + dark label pills
    let edge_col = Rgba::from_hex(0x64748B, 0.92);
    let thick_col = Rgba::from_hex(0x38BDF8, 0.92);
    for edge in &layout.edges {
        let stroke_w = match edge.style {
            MermaidEdgeStyle::Thick => 2.6,
            _ => 1.7,
        };
        let col = match edge.style {
            MermaidEdgeStyle::Thick => thick_col,
            _ => edge_col,
        };
        let dashed = matches!(edge.style, MermaidEdgeStyle::Dashed);

        for pair in edge.points.windows(2) {
            let (x1, y1) = (origin_x + pair[0].0, origin_y + pair[0].1);
            let (x2, y2) = (origin_x + pair[1].0, origin_y + pair[1].1);
            draw_ortho_segment(x1, y1, x2, y2, stroke_w, dashed, clip_min_x, clip_max_x, col, layer);
        }

        if edge.arrow_end && edge.points.len() >= 2 {
            let p_prev = edge.points[edge.points.len() - 2];
            let p_end = edge.points[edge.points.len() - 1];
            let ex = origin_x + p_end.0;
            let ey = origin_y + p_end.1;
            if ex >= clip_min_x - 4.0 && ex <= clip_max_x + 4.0 {
                draw_arrowhead(
                    origin_x + p_prev.0,
                    origin_y + p_prev.1,
                    ex,
                    ey,
                    col,
                    layer,
                );
            }
        }
        if edge.arrow_start && edge.points.len() >= 2 {
            let p_next = edge.points[1];
            let p_start = edge.points[0];
            let sx = origin_x + p_start.0;
            let sy = origin_y + p_start.1;
            if sx >= clip_min_x - 4.0 && sx <= clip_max_x + 4.0 {
                draw_arrowhead(
                    origin_x + p_next.0,
                    origin_y + p_next.1,
                    sx,
                    sy,
                    col,
                    layer,
                );
            }
        }

        if let Some(ref lbl) = edge.label {
            let tw = shaper.x_offset_for_styled_byte(lbl, edge_lbl_style, lbl.len(), TAB_SPACES);
            let pw = tw + 10.0;
            let ph = edge_lbl_px + 6.0;
            let lx = origin_x + edge.label_pos.0 - pw * 0.5;
            let ly = origin_y + edge.label_pos.1 - ph * 0.5;
            let cl = lx.max(clip_min_x);
            let cr = (lx + pw).min(clip_max_x);
            if cr > cl + 4.0 {
                layer.fg_quads.push(QuadInstance::rounded(
                    cl,
                    ly,
                    cr - cl,
                    ph,
                    4.0,
                    Rgba::from_hex(0x0F172A, 0.96),
                    1.0,
                    Rgba::from_hex(0x2A364E, 0.95),
                ));
                shaper.shape_styled(
                    lbl,
                    edge_lbl_style,
                    lx + 5.0,
                    ly,
                    ph,
                    cl,
                    cr,
                    TAB_SPACES,
                    theme.fg_primary,
                    &mut layer.fg_mono_glyphs,
                    &mut layer.color_glyphs,
                );
            }
        }
    }

    // 4. Node cards & centered multi-line text
    for node in &layout.nodes {
        let nx = origin_x + node.x;
        let ny = origin_y + node.y;
        let cl = nx.max(clip_min_x);
        let cr = (nx + node.w).min(clip_max_x);
        if cr <= cl + 2.0 {
            continue;
        }
        let accent_hex = PALETTE_HEX[node.accent_idx % PALETTE_HEX.len()];
        let radius = match node.shape {
            MermaidNodeShape::Rect => 4.0,
            MermaidNodeShape::Rounded => 8.0,
            MermaidNodeShape::Stadium | MermaidNodeShape::Circle => (node.h * 0.5).min(18.0),
            MermaidNodeShape::Diamond => 3.0,
        };
        let border_w = if matches!(node.shape, MermaidNodeShape::Diamond) {
            1.8
        } else {
            1.2
        };

        layer.fg_quads.push(QuadInstance::rounded(
            cl,
            ny,
            cr - cl,
            node.h,
            radius,
            Rgba::from_hex(0x162033, 0.98),
            border_w,
            Rgba::from_hex(accent_hex, 0.78),
        ));

        let line_h = (label_px + 4.0).max(16.0);
        let total_txt_h = (node.label_lines.len() as f32) * line_h;
        let mut ty = ny + (node.h - total_txt_h) * 0.5;
        for line in &node.label_lines {
            let tw = shaper.x_offset_for_styled_byte(line, label_style, line.len(), TAB_SPACES);
            let tx = nx + (node.w - tw) * 0.5;
            shaper.shape_styled(
                line,
                label_style,
                tx,
                ty,
                line_h,
                cl + 3.0,
                cr - 3.0,
                TAB_SPACES,
                theme.fg_primary,
                &mut layer.fg_mono_glyphs,
                &mut layer.color_glyphs,
            );
            ty += line_h;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ortho_segment(
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    thickness: f32,
    dashed: bool,
    clip_min_x: f32,
    clip_max_x: f32,
    color: Rgba,
    layer: &mut RenderLayer,
) {
    let half = thickness * 0.5;
    if (y1 - y2).abs() <= 1.0 {
        let mut left = x1.min(x2);
        let right = x1.max(x2);
        if right < clip_min_x || left > clip_max_x {
            return;
        }
        if !dashed {
            let cl = left.max(clip_min_x);
            let cr = right.min(clip_max_x);
            if cr > cl {
                layer
                    .bg_quads
                    .push(QuadInstance::solid(cl, y1 - half, cr - cl, thickness, color));
            }
        } else {
            while left < right {
                let seg_r = (left + 5.0).min(right);
                let cl = left.max(clip_min_x);
                let cr = seg_r.min(clip_max_x);
                if cr > cl {
                    layer
                        .bg_quads
                        .push(QuadInstance::solid(cl, y1 - half, cr - cl, thickness, color));
                }
                left += 9.0;
            }
        }
    } else if (x1 - x2).abs() <= 1.0 {
        if x1 < clip_min_x || x1 > clip_max_x {
            return;
        }
        let mut top = y1.min(y2);
        let bot = y1.max(y2);
        if !dashed {
            layer
                .bg_quads
                .push(QuadInstance::solid(x1 - half, top, thickness, bot - top, color));
        } else {
            while top < bot {
                let seg_b = (top + 5.0).min(bot);
                layer
                    .bg_quads
                    .push(QuadInstance::solid(x1 - half, top, thickness, seg_b - top, color));
                top += 9.0;
            }
        }
    }
}

fn draw_arrowhead(x_from: f32, y_from: f32, x_tip: f32, y_tip: f32, color: Rgba, layer: &mut RenderLayer) {
    let dx = x_tip - x_from;
    let dy = y_tip - y_from;
    if dx.abs() >= dy.abs() {
        let dir = if dx >= 0.0 { -1.0 } else { 1.0 };
        for step in 0..4 {
            let s = step as f32;
            let px = x_tip + dir * (s * 1.8);
            let h = 1.6 + s * 2.1;
            layer
                .fg_quads
                .push(QuadInstance::solid(px - 1.0, y_tip - h * 0.5, 2.0, h, color));
        }
    } else {
        let dir = if dy >= 0.0 { -1.0 } else { 1.0 };
        for step in 0..4 {
            let s = step as f32;
            let py = y_tip + dir * (s * 1.8);
            let w = 1.6 + s * 2.1;
            layer
                .fg_quads
                .push(QuadInstance::solid(x_tip - w * 0.5, py - 1.0, w, 2.0, color));
        }
    }
}
