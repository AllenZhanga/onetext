//! Non-text Document Views:
//! 1. Native 120Hz GPU Image Preview Viewer (`PNG` / `JPEG` / `WebP` / `GIF` / `BMP` / `ICO`).
//! 2. Friendly Unsupported / Binary / Oversized File Protection Card.

use std::path::Path;

use onetext_gpu::{GpuRenderer, ImageDraw, ImageInstance, QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_workspace::{DocId, DocumentViewKind, TAB_SPACES, format_file_size};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{Rect, UiAction, draw_pill_button};

#[allow(clippy::too_many_arguments)]
pub fn render_special_document_view(
    doc_id: DocId,
    title: &str,
    file_path: Option<&Path>,
    view_kind: &DocumentViewKind,
    pane_rect: Rect,
    theme: &Theme,
    renderer: &mut GpuRenderer,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    base_lh: f32,
    mouse_x: f32,
    mouse_y: f32,
    layer: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    match view_kind {
        DocumentViewKind::TextEditor => {}
        DocumentViewKind::ImagePreview {
            file_size_bytes,
            format_label,
            zoom,
        } => {
            render_image_viewer_pane(
                title,
                file_path,
                *file_size_bytes,
                format_label,
                *zoom,
                pane_rect,
                theme,
                renderer,
                shaper,
                ui_style,
                ui_bold,
                base_lh,
                mouse_x,
                mouse_y,
                layer,
                hit_regions,
            );
        }
        DocumentViewKind::UnsupportedFile {
            kind_label,
            reason,
            file_size_bytes,
        } => {
            render_unsupported_file_card(
                doc_id,
                title,
                file_path,
                kind_label,
                reason,
                *file_size_bytes,
                pane_rect,
                theme,
                shaper,
                ui_style,
                ui_bold,
                base_lh,
                mouse_x,
                mouse_y,
                layer,
                hit_regions,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_image_viewer_pane(
    title: &str,
    file_path: Option<&Path>,
    file_size_bytes: u64,
    format_label: &str,
    zoom: Option<f32>,
    pane_rect: Rect,
    theme: &Theme,
    renderer: &mut GpuRenderer,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    base_lh: f32,
    mouse_x: f32,
    mouse_y: f32,
    layer: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    let toolbar_h = (base_lh + 12.0).round();
    layer.bg_quads.push(QuadInstance::solid(
        pane_rect.x,
        pane_rect.y,
        pane_rect.w,
        toolbar_h,
        theme.bg_sidebar,
    ));
    layer.bg_quads.push(QuadInstance::solid(
        pane_rect.x,
        pane_rect.y + toolbar_h - 1.0,
        pane_rect.w,
        1.0,
        theme.border_hairline,
    ));

    let img_handle = file_path.and_then(|p| renderer.ensure_image_loaded(p));

    // Top-right Zoom Controls
    let mut rx = pane_rect.x + pane_rect.w - 12.0;
    let btn_y = pane_rect.y + 5.0;
    let btn_h = toolbar_h - 10.0;
    rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_bold,
        rx,
        btn_y,
        btn_h,
        "+",
        false,
        mouse_x,
        mouse_y,
        UiAction::ImageZoomStep(1.25),
        hit_regions,
    ) - 4.0;
    rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_bold,
        rx,
        btn_y,
        btn_h,
        "−",
        false,
        mouse_x,
        mouse_y,
        UiAction::ImageZoomStep(0.80),
        hit_regions,
    ) - 6.0;
    rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_style,
        rx,
        btn_y,
        btn_h,
        "1:1",
        zoom == Some(1.0),
        mouse_x,
        mouse_y,
        UiAction::ImageZoomOneToOne,
        hit_regions,
    ) - 4.0;
    rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_style,
        rx,
        btn_y,
        btn_h,
        "适应窗口",
        zoom.is_none(),
        mouse_x,
        mouse_y,
        UiAction::ImageZoomFit,
        hit_regions,
    ) - 10.0;

    let canvas_y = pane_rect.y + toolbar_h;
    let canvas_h = (pane_rect.h - toolbar_h).max(40.0);
    let avail_w = (pane_rect.w - 48.0).max(32.0);
    let avail_h = (canvas_h - 48.0).max(32.0);

    if let Some(handle) = img_handle {
        let iw = handle.width.max(1) as f32;
        let ih = handle.height.max(1) as f32;
        let fit_scale = (avail_w / iw).min(avail_h / ih).min(1.0);
        let eff_scale = zoom.unwrap_or(fit_scale);
        let draw_w = (iw * eff_scale).round().max(8.0);
        let draw_h = (ih * eff_scale).round().max(8.0);
        let draw_x = (pane_rect.x + (pane_rect.w - draw_w) * 0.5).round();
        let draw_y = (canvas_y + (canvas_h - draw_h) * 0.5).round();

        let meta = format!(
            "{title}  ·  {format_label}  ·  {} × {} px  ·  {}  ·  缩放 {:.0}%",
            handle.width,
            handle.height,
            format_file_size(file_size_bytes),
            eff_scale * 100.0
        );
        draw_icon(
            layer,
            VectorIcon::FileType(onetext_workspace::FileIconKind::Image),
            pane_rect.x + 12.0,
            pane_rect.y + (toolbar_h - 15.0) * 0.5,
            15.0,
            theme.success,
        );
        shaper.shape_styled(
            &meta,
            ui_style,
            pane_rect.x + 33.0,
            pane_rect.y,
            toolbar_h,
            pane_rect.x + 30.0,
            rx,
            TAB_SPACES,
            theme.fg_secondary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );

        // Subtle dark stage card framing transparent PNGs/icons cleanly
        layer.bg_quads.push(QuadInstance::rounded(
            draw_x - 8.0,
            draw_y - 8.0,
            draw_w + 16.0,
            draw_h + 16.0,
            8.0,
            Rgba::from_hex(0x161B26, 1.0),
            1.0,
            theme.border_popover,
        ));
        layer.images.push(ImageDraw {
            texture_id: handle.texture_id,
            instance: ImageInstance {
                bounds: [draw_x, draw_y, draw_w, draw_h],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                params: [4.0, 1.0, 0.0, 0.0],
            },
        });
    } else {
        shaper.shape_styled(
            &format!("{title}  ·  图像无法解码或已损坏"),
            ui_bold,
            pane_rect.x + 16.0,
            pane_rect.y,
            toolbar_h,
            pane_rect.x,
            rx,
            TAB_SPACES,
            theme.warning,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_unsupported_file_card(
    doc_id: DocId,
    title: &str,
    file_path: Option<&Path>,
    kind_label: &str,
    reason: &str,
    file_size_bytes: u64,
    pane_rect: Rect,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    base_lh: f32,
    mouse_x: f32,
    mouse_y: f32,
    layer: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    let card_w = 490.0f32.min((pane_rect.w - 36.0).max(220.0));
    let card_h = 186.0;
    let cx = (pane_rect.x + (pane_rect.w - card_w) * 0.5).round();
    let cy = (pane_rect.y + (pane_rect.h - card_h) * 0.42)
        .round()
        .max(pane_rect.y + 16.0);

    layer.bg_quads.push(QuadInstance::elevated(
        cx,
        cy,
        card_w,
        card_h,
        10.0,
        theme.bg_elevated,
        1.0,
        theme.border_popover,
        12.0,
    ));

    draw_icon(
        layer,
        VectorIcon::Warning,
        cx + 20.0,
        cy + 20.0,
        22.0,
        theme.warning,
    );

    shaper.shape_styled(
        "此文件不支持作为文本打开",
        ui_bold,
        cx + 50.0,
        cy + 17.0,
        base_lh + 6.0,
        cx,
        cx + card_w - 18.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    layer.bg_quads.push(QuadInstance::rounded(
        cx + 16.0,
        cy + 50.0,
        card_w - 32.0,
        base_lh + 8.0,
        5.0,
        theme.warning_bg,
        0.0,
        Rgba::TRANSPARENT,
    ));

    let info_line = format!(
        "{title}   ·   {kind_label}   ·   {}",
        format_file_size(file_size_bytes)
    );
    shaper.shape_styled(
        &info_line,
        ui_bold,
        cx + 20.0,
        cy + 54.0,
        base_lh,
        cx + 16.0,
        cx + card_w - 18.0,
        TAB_SPACES,
        theme.warning,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    shaper.shape_styled(
        reason,
        ui_style,
        cx + 20.0,
        cy + 80.0,
        base_lh,
        cx + 16.0,
        cx + card_w - 18.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    if let Some(p) = file_path {
        let p_str = p.to_string_lossy();
        shaper.shape_styled(
            &p_str,
            ui_style,
            cx + 20.0,
            cy + 106.0,
            base_lh,
            cx + 16.0,
            cx + card_w - 18.0,
            TAB_SPACES,
            theme.fg_muted,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
    }

    let mut rx = cx + card_w - 18.0;
    rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_style,
        rx,
        cy + card_h - 38.0,
        26.0,
        "关闭标签页",
        false,
        mouse_x,
        mouse_y,
        UiAction::CloseTab(doc_id),
        hit_regions,
    ) - 8.0;

    if let Some(p) = file_path {
        let _ = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_bold,
            rx,
            cy + card_h - 38.0,
            26.0,
            "复制文件路径",
            true,
            mouse_x,
            mouse_y,
            UiAction::CopyText(p.to_string_lossy().into_owned()),
            hit_regions,
        );
    }
}
