//! Non-text Document Views:
//! 1. Native 120Hz GPU Image Preview Viewer (`PNG` / `JPEG` / `WebP` / `GIF` / `BMP` / `ICO`).
//! 2. Friendly Unsupported / Binary / Oversized File Protection Card.
//! 3. VS Code-style Extension Marketplace Detail Page (`DocumentViewKind::PluginDetail`).

use std::path::Path;

use onetext_gpu::{
    GpuRenderer, ImageDraw, ImageInstance, QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle,
};
use onetext_workspace::{
    DetectedTerminalEnv, DocId, DocumentViewKind, MarketplacePlugin, TAB_SPACES, format_file_size,
};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{Rect, UiAction, draw_pill_button};

#[allow(clippy::too_many_arguments)]
pub fn render_special_document_view(
    doc_id: DocId,
    title: &str,
    file_path: Option<&Path>,
    view_kind: &DocumentViewKind,
    plugin_detail_opt: Option<&MarketplacePlugin>,
    term_env: &DetectedTerminalEnv,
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
        DocumentViewKind::PluginDetail { plugin_id } => {
            render_plugin_detail_page(
                doc_id,
                plugin_id,
                plugin_detail_opt,
                term_env,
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
        "-",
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
            instance: ImageInstance::new(
                [draw_x, draw_y, draw_w, draw_h],
                [0.0, 0.0, 1.0, 1.0],
                4.0,
                1.0,
            ),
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
        rx = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_style,
            rx,
            cy + card_h - 38.0,
            26.0,
            "复制文件路径",
            false,
            mouse_x,
            mouse_y,
            UiAction::CopyText(p.to_string_lossy().into_owned()),
            hit_regions,
        ) - 8.0;

        if file_size_bytes <= 16 * 1024 * 1024 {
            let _ = draw_pill_button(
                layer,
                shaper,
                theme,
                ui_bold,
                rx,
                cy + card_h - 38.0,
                26.0,
                "强制以文本打开",
                true,
                mouse_x,
                mouse_y,
                UiAction::ForceOpenAsText(doc_id),
                hit_regions,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_plugin_detail_page(
    doc_id: DocId,
    plugin_id: &str,
    plugin_opt: Option<&MarketplacePlugin>,
    term_env: &DetectedTerminalEnv,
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
    let pad_x = 36.0f32.min((pane_rect.w * 0.06).max(16.0));
    let cx = pane_rect.x + pad_x;
    let cw = (pane_rect.w - pad_x * 2.0).clamp(200.0, 720.0);
    let mut y = pane_rect.y + 28.0;

    let Some(plug) = plugin_opt else {
        shaper.shape_styled(
            &format!("未找到插件: {plugin_id}"),
            ui_bold,
            cx,
            y,
            base_lh,
            cx,
            cx + cw,
            TAB_SPACES,
            theme.warning,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        let _ = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_style,
            cx + 110.0,
            y + base_lh + 12.0,
            28.0,
            "关闭详情",
            false,
            mouse_x,
            mouse_y,
            UiAction::CloseTab(doc_id),
            hit_regions,
        );
        return;
    };

    // 1. Hero Logo (`54x54`) + Plugin Title + Version + Summary + Slot Badge
    let logo_sz = 54.0f32;
    let brand = Rgba::from_hex(plug.accent_hex, 1.0);
    layer.bg_quads.push(QuadInstance::rounded(
        cx,
        y,
        logo_sz,
        logo_sz,
        12.0,
        brand.with_alpha(0.16),
        1.2,
        brand.with_alpha(0.55),
    ));
    draw_icon(
        layer,
        VectorIcon::from_activity(plug.icon),
        cx + 14.0,
        y + 14.0,
        26.0,
        brand,
    );

    let info_x = cx + logo_sz + 18.0;
    let hero_font = TextStyle::sans((ui_bold.font_size_px * 1.38).round(), true, false);
    let name_end_x = shaper.shape_styled(
        &plug.name,
        hero_font,
        info_x,
        y - 2.0,
        base_lh * 1.3,
        info_x,
        cx + cw,
        TAB_SPACES,
        theme.fg_primary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    let meta_badge = format!(
        "  v{}  ·  {}  ·  显示位置: {}",
        plug.version,
        plug.author,
        plug.slot.display_label()
    );
    shaper.shape_styled(
        &meta_badge,
        ui_style,
        name_end_x + 6.0,
        y + 1.0,
        base_lh * 1.2,
        name_end_x,
        cx + cw,
        TAB_SPACES,
        theme.fg_muted,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    shaper.shape_styled(
        &plug.summary,
        ui_style,
        info_x,
        y + base_lh * 1.28,
        base_lh,
        info_x,
        cx + cw,
        TAB_SPACES,
        theme.fg_secondary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    // 2. Action Buttons Row (`[安装]` / `[打开面板]` / `[卸载]` / `[打开本地系统终端]`)
    let btn_y = y + logo_sz + 14.0;
    let btn_h = 30.0;
    let mut bx = info_x;

    if !plug.installed {
        let _ = draw_left_action_button(
            layer,
            shaper,
            ui_bold,
            bx,
            btn_y,
            btn_h,
            "安装",
            Rgba::from_hex(0x1D4ED8, 1.0),
            Rgba::from_hex(0x2563EB, 1.0),
            Rgba::from_hex(0x3B82F6, 1.0),
            Rgba::WHITE,
            mouse_x,
            mouse_y,
            UiAction::InstallPlugin(plug.id.clone()),
            hit_regions,
        );
    } else {
        let open_lbl = format!("打开 {}", plug.name);
        bx = draw_left_action_button(
            layer,
            shaper,
            ui_bold,
            bx,
            btn_y,
            btn_h,
            &open_lbl,
            theme.accent_bg,
            Rgba::from_hex(0x1E3F63, 1.0),
            theme.accent_border,
            theme.accent,
            mouse_x,
            mouse_y,
            UiAction::OpenPluginPanel(plug.id.clone()),
            hit_regions,
        ) + 10.0;

        if plug.id == "onetext.terminal" {
            bx = draw_left_action_button(
                layer,
                shaper,
                ui_bold,
                bx,
                btn_y,
                btn_h,
                "启动本地系统终端",
                theme.success.with_alpha(0.16),
                theme.success.with_alpha(0.28),
                theme.success.with_alpha(0.55),
                theme.success,
                mouse_x,
                mouse_y,
                UiAction::OpenNativeTerminal(None),
                hit_regions,
            ) + 10.0;
        }

        if plug.builtin {
            shaper.shape_styled(
                "已内置",
                ui_style,
                bx + 4.0,
                btn_y,
                btn_h,
                bx,
                cx + cw,
                TAB_SPACES,
                theme.success,
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
        } else {
            let _ = draw_left_action_button(
                layer,
                shaper,
                ui_style,
                bx,
                btn_y,
                btn_h,
                "卸载",
                theme.danger_bg,
                Rgba::from_hex(0x5C1D24, 1.0),
                theme.danger,
                theme.danger,
                mouse_x,
                mouse_y,
                UiAction::UninstallPlugin(plug.id.clone()),
                hit_regions,
            );
        }
    }

    y = btn_y + btn_h + 18.0;
    layer.bg_quads.push(QuadInstance::solid(
        cx,
        y,
        cw,
        1.0,
        theme.border_hairline,
    ));
    y += 18.0;

    // 3. Detailed Introduction Section (with clean multi-line wrapping)
    shaper.shape_styled(
        "插件介绍",
        ui_bold,
        cx,
        y,
        base_lh,
        cx,
        cx + cw,
        TAB_SPACES,
        theme.fg_primary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    y += base_lh + 10.0;

    let row_step = (base_lh * 1.25).round();
    for para in &plug.detail_intro {
        for wrapped_line in wrap_line_to_width(shaper, para, ui_style, cw - 8.0) {
            if y + row_step > pane_rect.y + pane_rect.h - 12.0 {
                break;
            }
            shaper.shape_styled(
                &wrapped_line,
                ui_style,
                cx + 2.0,
                y,
                base_lh,
                cx,
                cx + cw,
                TAB_SPACES,
                theme.fg_secondary,
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
            y += row_step;
        }
        y += 4.0;
    }

    // 4. Live OS Detection Card for `Terminal`
    if plug.id == "onetext.terminal" && y + 108.0 <= pane_rect.y + pane_rect.h {
        y += 10.0;
        let card_h = (base_lh * 4.2).round().max(96.0);
        layer.bg_quads.push(QuadInstance::rounded(
            cx,
            y,
            cw,
            card_h,
            8.0,
            Rgba::from_hex(0x141923, 1.0),
            1.0,
            theme.border_hairline,
        ));
        shaper.shape_styled(
            "当前系统环境自动识别结果",
            ui_bold,
            cx + 14.0,
            y + 8.0,
            base_lh,
            cx,
            cx + cw - 12.0,
            TAB_SPACES,
            theme.success,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        let details = [
            format!("操作系统       :  {}", term_env.os_label),
            format!("本地系统终端   :  {}", term_env.native_terminal_label),
            format!(
                "默认 Shell     :  {} ({})",
                term_env.shell_label, term_env.shell_program
            ),
        ];
        for (i, line) in details.iter().enumerate() {
            shaper.shape_styled(
                line,
                ui_style,
                cx + 14.0,
                y + 12.0 + ((i + 1) as f32) * base_lh,
                base_lh,
                cx,
                cx + cw - 12.0,
                TAB_SPACES,
                theme.fg_primary,
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_left_action_button(
    layer: &mut RenderLayer,
    shaper: &mut TextShaper,
    style: TextStyle,
    x: f32,
    y: f32,
    h: f32,
    label: &str,
    bg: Rgba,
    bg_hover: Rgba,
    border: Rgba,
    fg: Rgba,
    mouse_x: f32,
    mouse_y: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> f32 {
    let tw = shaper.x_offset_for_styled_byte(label, style, label.len(), TAB_SPACES);
    let w = (tw + 26.0).round();
    let rect = Rect::new(x, y, w, h);
    let hov = rect.contains(mouse_x, mouse_y);

    layer.bg_quads.push(QuadInstance::rounded(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        5.0,
        if hov { bg_hover } else { bg },
        1.0,
        border,
    ));
    shaper.shape_styled(
        label,
        style,
        rect.x + 13.0,
        rect.y,
        rect.h,
        rect.x,
        rect.x + rect.w,
        TAB_SPACES,
        fg,
        &mut layer.fg_mono_glyphs,
        &mut layer.color_glyphs,
    );
    hit_regions.push((rect, action));
    x + w
}

fn wrap_line_to_width(
    shaper: &mut TextShaper,
    text: &str,
    style: TextStyle,
    max_w: f32,
) -> Vec<String> {
    if text.is_empty() || max_w <= 40.0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut rem = text;
    while !rem.is_empty() {
        let full_w = shaper.x_offset_for_styled_byte(rem, style, rem.len(), TAB_SPACES);
        if full_w <= max_w {
            lines.push(rem.to_string());
            break;
        }
        let cut = shaper.byte_at_styled_x(rem, style, max_w, TAB_SPACES);
        let mut end = cut.min(rem.len());
        while end > 0 && !rem.is_char_boundary(end) {
            end -= 1;
        }
        if end == 0 {
            end = rem.chars().next().map_or(rem.len(), char::len_utf8);
        }
        lines.push(rem[..end].to_string());
        rem = rem[end..].trim_start();
    }
    lines
}
