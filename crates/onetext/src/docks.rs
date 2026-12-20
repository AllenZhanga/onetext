//! 4-Zone Extensible Workbench Dock Shell (`docs/PLUGIN_ARCHITECTURE.md`):
//! 1. Left Activity Bar (`ACTIVITY_BAR_W = 42.0`): dynamic icon rail driven by [`ExtensionRegistry`]
//!    (Project Explorer, Global Search, Git/SCM, external `plugin.toml` plugins like Maven, + bottom-pinned Extensions).
//! 2. Extensible Left Primary Panels: Global Search launcher, Extension & Dock Slots Manager, and Plugin Slot Hosts.
//! 3. Collapsible Bottom Panel Dock (`Ctrl+J`): Terminal & Build/Task Output extension slots.
//! 4. Collapsible Right Auxiliary Dock (`Ctrl+Alt+B`): WebView Browser & Auxiliary extension slots.

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, SceneBatch, TextShaper, TextStyle};
use onetext_workspace::{DockSlot, PanelDescriptor, TAB_SPACES, Workspace};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{FrameUiOutput, Rect, TelemetryHud, UiAction, draw_icon_button};

pub const ACTIVITY_BAR_W: f32 = 42.0;

/// Renders the far-left vertical Activity Bar (`0..42px`) and returns an optional
/// `(center_y, tooltip_label)` if the user is hovering an Activity Bar icon.
pub fn render_activity_bar(
    ws: &Workspace,
    theme: &Theme,
    main_y: f32,
    main_h: f32,
    hud: &TelemetryHud,
    scene: &mut SceneBatch,
    out: &mut FrameUiOutput,
) -> Option<(f32, String)> {
    let rail_rect = Rect::new(0.0, main_y, ACTIVITY_BAR_W, main_h);
    let layer = scene.push_layer(Some(rail_rect.to_scissor()));
    layer.bg_quads.push(QuadInstance::solid(
        rail_rect.x,
        rail_rect.y,
        rail_rect.w,
        rail_rect.h,
        Rgba::from_hex(0x0E121B, 1.0),
    ));
    layer.fg_quads.push(QuadInstance::solid(
        rail_rect.w - 1.0,
        rail_rect.y,
        1.0,
        rail_rect.h,
        theme.border_hairline,
    ));

    let left_panels = ws.extensions.panels_for_slot(DockSlot::LeftPrimary);
    let btn_sz = 34.0f32;
    let btn_x = ((ACTIVITY_BAR_W - btn_sz) * 0.5).round();
    let mut top_y = main_y + 8.0;
    let bottom_ext_y = (main_y + main_h - btn_sz - 8.0).max(top_y);
    let mut hovered_tip: Option<(f32, String)> = None;

    for panel in left_panels {
        let is_extensions = panel.id == "onetext.extensions";
        let by = if is_extensions {
            bottom_ext_y
        } else {
            let cur = top_y;
            top_y += btn_sz + 6.0;
            if cur + btn_sz > bottom_ext_y - 8.0 {
                continue;
            }
            cur
        };

        if is_extensions && by > main_y + 52.0 {
            layer.bg_quads.push(QuadInstance::solid(
                9.0,
                by - 6.0,
                ACTIVITY_BAR_W - 19.0,
                1.0,
                theme.border_hairline,
            ));
        }

        let btn_rect = Rect::new(btn_x, by, btn_sz, btn_sz);
        let is_active = ws.sidebar_visible && ws.docks.active_left_panel == panel.id;
        let hov = btn_rect.contains(hud.mouse_x, hud.mouse_y);

        if is_active || hov {
            layer.bg_quads.push(QuadInstance::rounded(
                btn_rect.x,
                btn_rect.y,
                btn_rect.w,
                btn_rect.h,
                7.0,
                if is_active {
                    theme.accent_bg
                } else {
                    theme.bg_hover
                },
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        if is_active {
            layer.fg_quads.push(QuadInstance::rounded(
                0.5,
                by + 6.0,
                2.5,
                btn_sz - 12.0,
                1.2,
                theme.accent,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        let icon_sz = 17.0;
        draw_icon(
            layer,
            VectorIcon::from_activity(panel.icon),
            (btn_rect.x + (btn_sz - icon_sz) * 0.5).round(),
            (btn_rect.y + (btn_sz - icon_sz) * 0.5).round(),
            icon_sz,
            if is_active {
                theme.accent
            } else if hov {
                theme.fg_primary
            } else {
                theme.fg_muted
            },
        );

        if hov {
            hovered_tip = Some((by + btn_sz * 0.5, panel.title.clone()));
        }

        out.hit_regions
            .push((btn_rect, UiAction::SelectLeftActivity(panel.id.clone())));
    }

    hovered_tip
}

/// Renders a crisp floating tooltip badge next to a hovered Activity Bar icon.
pub fn render_activity_tooltip(
    center_y: f32,
    label: &str,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_bold: TextStyle,
    base_lh: f32,
    overlay: &mut RenderLayer,
) {
    let h = (base_lh + 6.0).round().max(24.0);
    let tw = shaper.x_offset_for_styled_byte(label, ui_bold, label.len(), TAB_SPACES);
    let w = (tw + 18.0).round();
    let x = ACTIVITY_BAR_W + 6.0;
    let y = (center_y - h * 0.5).round().max(6.0);

    overlay.bg_quads.push(QuadInstance::elevated(
        x,
        y,
        w,
        h,
        6.0,
        theme.bg_elevated,
        1.0,
        theme.border_popover,
        10.0,
    ));
    shaper.shape_styled(
        label,
        ui_bold,
        x + 9.0,
        y,
        h,
        x,
        x + w,
        TAB_SPACES,
        theme.fg_primary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
}

/// Renders any non-Explorer Left Primary Panel (`onetext.search`, `onetext.extensions`, `onetext.git`,
/// or external user plugins discovered via `plugin.toml` such as Maven).
#[allow(clippy::too_many_arguments)]
pub fn render_extensible_left_panel(
    ws: &mut Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold_style: TextStyle,
    panel_x: f32,
    main_y: f32,
    main_h: f32,
    panel_w: f32,
    base_lh: f32,
    hud: &TelemetryHud,
    scene: &mut SceneBatch,
    out: &mut FrameUiOutput,
) {
    let rect = Rect::new(panel_x, main_y, panel_w, main_h);
    out.sidebar_rect = Some(rect);
    let layer = scene.push_layer(Some(rect.to_scissor()));

    layer.bg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        theme.bg_sidebar,
    ));
    layer.fg_quads.push(QuadInstance::solid(
        rect.x + rect.w - 1.0,
        rect.y,
        1.0,
        rect.h,
        theme.border_hairline,
    ));

    let hdr_h = (base_lh + 12.0).round();
    let active_id = ws.docks.active_left_panel.as_str();
    let title = ws
        .extensions
        .panel_by_id(active_id)
        .map_or("扩展面板", |p| p.title.as_str());

    shaper.shape_styled(
        title,
        ui_bold_style,
        panel_x + 12.0,
        main_y,
        hdr_h,
        panel_x + 6.0,
        panel_x + panel_w - 10.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    let body_top = main_y + hdr_h + 2.0;
    layer.bg_quads.push(QuadInstance::solid(
        panel_x,
        body_top - 2.0,
        panel_w - 1.0,
        1.0,
        theme.border_hairline,
    ));

    match active_id {
        "onetext.search" => render_search_left_panel(
            ws,
            theme,
            shaper,
            ui_style,
            ui_bold_style,
            panel_x,
            body_top,
            panel_w,
            base_lh,
            hud,
            layer,
            out,
        ),
        "onetext.extensions" => render_extensions_manager_panel(
            ws,
            theme,
            shaper,
            ui_style,
            ui_bold_style,
            panel_x,
            body_top,
            main_y + main_h,
            panel_w,
            base_lh,
            hud,
            layer,
            out,
        ),
        _ => {
            if let Some(desc) = ws.extensions.panel_by_id(active_id) {
                render_plugin_slot_card(
                    desc,
                    theme,
                    shaper,
                    ui_style,
                    ui_bold_style,
                    Rect::new(panel_x + 10.0, body_top + 12.0, (panel_w - 21.0).max(80.0), 196.0),
                    base_lh,
                    true,
                    hud,
                    layer,
                    out,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_search_left_panel(
    ws: &mut Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    panel_x: f32,
    body_top: f32,
    panel_w: f32,
    base_lh: f32,
    hud: &TelemetryHud,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    let cx = panel_x + 10.0;
    let cw = (panel_w - 21.0).max(80.0);
    let cy = body_top + 12.0;

    layer.bg_quads.push(QuadInstance::rounded(
        cx,
        cy,
        cw,
        142.0,
        8.0,
        Rgba::from_hex(0x161B26, 1.0),
        1.0,
        theme.border_hairline,
    ));

    let proj_n = ws.file_tree.projects().len();
    let files_n = ws.file_tree.multi_project_files().len();
    let summary = format!("已索引 {proj_n} 个项目 · {files_n} 个文件");
    shaper.shape_styled(
        &summary,
        ui_style,
        cx + 12.0,
        cy + 10.0,
        base_lh,
        cx,
        cx + cw - 8.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    draw_full_width_action_btn(
        layer,
        shaper,
        theme,
        ui_bold,
        Rect::new(cx + 10.0, cy + 44.0, cw - 20.0, 30.0),
        "跨项目模糊搜文件 (Ctrl+P)",
        true,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::OpenFuzzyFinder,
        &mut out.hit_regions,
    );

    draw_full_width_action_btn(
        layer,
        shaper,
        theme,
        ui_style,
        Rect::new(cx + 10.0, cy + 84.0, cw - 20.0, 28.0),
        "当前文档内查找 (Ctrl+F)",
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::OpenInFileSearch,
        &mut out.hit_regions,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_extensions_manager_panel(
    ws: &Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    panel_x: f32,
    body_top: f32,
    max_y: f32,
    panel_w: f32,
    base_lh: f32,
    hud: &TelemetryHud,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    let cx = panel_x + 10.0;
    let cw = (panel_w - 21.0).max(80.0);
    let mut y = body_top + 10.0;

    // 1. Multi-Zone Dock Slots Quick Controller Card
    let dock_card_h = 136.0;
    layer.bg_quads.push(QuadInstance::rounded(
        cx,
        y,
        cw,
        dock_card_h,
        8.0,
        Rgba::from_hex(0x161B26, 1.0),
        1.0,
        theme.border_hairline,
    ));
    shaper.shape_styled(
        "四分区扩展停靠槽预览",
        ui_bold,
        cx + 10.0,
        y + 7.0,
        base_lh,
        cx,
        cx + cw - 8.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    draw_full_width_action_btn(
        layer,
        shaper,
        theme,
        ui_style,
        Rect::new(cx + 8.0, y + 34.0, cw - 16.0, 27.0),
        if ws.docks.bottom_visible {
            "隐藏底部终端/输出槽 (Ctrl+J)"
        } else {
            "打开底部终端/输出槽 (Ctrl+J)"
        },
        ws.docks.bottom_visible,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleBottomDock,
        &mut out.hit_regions,
    );

    draw_full_width_action_btn(
        layer,
        shaper,
        theme,
        ui_style,
        Rect::new(cx + 8.0, y + 67.0, cw - 16.0, 27.0),
        if ws.docks.right_visible {
            "隐藏右侧浏览器扩展槽 (Ctrl+Alt+B)"
        } else {
            "打开右侧浏览器扩展槽 (Ctrl+Alt+B)"
        },
        ws.docks.right_visible,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleRightDock,
        &mut out.hit_regions,
    );

    draw_full_width_action_btn(
        layer,
        shaper,
        theme,
        ui_style,
        Rect::new(cx + 8.0, y + 100.0, cw - 16.0, 26.0),
        "重扫外部插件目录 (plugins/*.toml)",
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ReloadPlugins,
        &mut out.hit_regions,
    );

    y += dock_card_h + 10.0;

    // 2. Installed Built-in Modules & Discovered External `plugin.toml` Extensions
    let plugins_dir_hint = ws
        .extensions
        .plugins_dir()
        .map(|p| format!("插件目录: {}", p.display()))
        .unwrap_or_else(|| "插件目录: ~/.config/onetext/plugins".into());
    shaper.shape_styled(
        &plugins_dir_hint,
        ui_style,
        cx + 2.0,
        y,
        base_lh,
        cx,
        cx + cw,
        TAB_SPACES,
        theme.fg_muted,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    y += base_lh + 6.0;

    let item_h = (base_lh * 2.35).round().max(52.0);
    for plug in ws.extensions.plugins() {
        if y + item_h > max_y - 4.0 {
            break;
        }
        layer.bg_quads.push(QuadInstance::rounded(
            cx,
            y,
            cw,
            item_h,
            7.0,
            Rgba::from_hex(0x151A24, 0.95),
            1.0,
            if plug.builtin {
                theme.border_hairline
            } else {
                theme.accent_border
            },
        ));

        let tag = if plug.builtin { "[内置]" } else { "[外部]" };
        let header = format!("{tag} {} v{}", plug.name, plug.version);
        shaper.shape_styled(
            &header,
            ui_bold,
            cx + 9.0,
            y + 4.0,
            base_lh,
            cx + 6.0,
            cx + cw - 8.0,
            TAB_SPACES,
            if plug.builtin {
                theme.fg_primary
            } else {
                theme.accent
            },
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        shaper.shape_styled(
            &plug.description,
            ui_style,
            cx + 9.0,
            y + 4.0 + base_lh,
            base_lh,
            cx + 6.0,
            cx + cw - 8.0,
            TAB_SPACES,
            theme.fg_secondary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        y += item_h + 6.0;
    }
}

/// Renders the collapsible Bottom Panel Dock (`Ctrl+J`, below Center Editor Grid)
/// for Terminal PTY, Maven/Cargo Build Output, and external `slot = "bottom"` plugins.
#[allow(clippy::too_many_arguments)]
pub fn render_bottom_dock(
    ws: &Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold_style: TextStyle,
    rect: Rect,
    base_lh: f32,
    hud: &TelemetryHud,
    scene: &mut SceneBatch,
    out: &mut FrameUiOutput,
) {
    let layer = scene.push_layer(Some(rect.to_scissor()));
    layer.bg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        Rgba::from_hex(0x11151E, 1.0),
    ));
    layer.fg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y,
        rect.w,
        1.0,
        theme.border_hairline,
    ));

    let strip_h = (base_lh + 10.0).round().max(28.0);
    layer.bg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y + 1.0,
        rect.w,
        strip_h,
        theme.bg_titlebar,
    ));
    layer.bg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y + strip_h,
        rect.w,
        1.0,
        theme.border_hairline,
    ));

    let close_sz = (strip_h - 6.0).clamp(18.0, 22.0);
    let close_rect = Rect::new(
        rect.x + rect.w - close_sz - 8.0,
        (rect.y + (strip_h - close_sz) * 0.5).round(),
        close_sz,
        close_sz,
    );
    draw_icon_button(
        layer,
        theme,
        close_rect,
        VectorIcon::Close,
        false,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleBottomDock,
        &mut out.hit_regions,
    );

    let mut tx = rect.x + 10.0;
    for panel in ws.extensions.panels_for_slot(DockSlot::BottomPanel) {
        if tx + 80.0 > close_rect.x {
            break;
        }
        let tw = shaper.x_offset_for_styled_byte(&panel.title, ui_style, panel.title.len(), TAB_SPACES);
        let tab_w = (tw + 34.0).round();
        let tab_r = Rect::new(tx, rect.y + 2.0, tab_w, strip_h - 2.0);
        let is_cur = ws.docks.active_bottom_panel == panel.id;
        let hov = tab_r.contains(hud.mouse_x, hud.mouse_y);

        if hov && !is_cur {
            layer.bg_quads.push(QuadInstance::rounded(
                tab_r.x,
                tab_r.y + 2.0,
                tab_r.w,
                tab_r.h - 4.0,
                4.0,
                theme.bg_hover,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
        if is_cur {
            layer.fg_quads.push(QuadInstance::solid(
                tab_r.x + 6.0,
                rect.y + strip_h - 2.0,
                tab_r.w - 12.0,
                2.0,
                theme.accent,
            ));
        }

        draw_icon(
            layer,
            VectorIcon::from_activity(panel.icon),
            tab_r.x + 7.0,
            (tab_r.y + (tab_r.h - 13.0) * 0.5).round(),
            13.0,
            if is_cur {
                theme.accent
            } else {
                theme.fg_muted
            },
        );
        shaper.shape_styled(
            &panel.title,
            if is_cur { ui_bold_style } else { ui_style },
            tab_r.x + 24.0,
            tab_r.y,
            tab_r.h,
            tab_r.x + 22.0,
            tab_r.x + tab_r.w - 4.0,
            TAB_SPACES,
            if is_cur {
                theme.fg_primary
            } else {
                theme.fg_secondary
            },
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        out.hit_regions
            .push((tab_r, UiAction::SelectBottomPanel(panel.id.clone())));
        tx += tab_w + 4.0;
    }

    if let Some(active) = ws.extensions.panel_by_id(&ws.docks.active_bottom_panel) {
        let body_y = rect.y + strip_h + 10.0;
        let body_h = (rect.h - strip_h - 18.0).max(46.0);
        render_plugin_slot_card(
            active,
            theme,
            shaper,
            ui_style,
            ui_bold_style,
            Rect::new(rect.x + 12.0, body_y, (rect.w - 24.0).max(100.0), body_h),
            base_lh,
            false,
            hud,
            layer,
            out,
        );
    }
}

/// Renders the collapsible Right Auxiliary Dock (`Ctrl+Alt+B`, right of Center Editor Grid)
/// for Embedded WebView Browser, Outline, AI Copilot, and external `slot = "right"` plugins.
#[allow(clippy::too_many_arguments)]
pub fn render_right_dock(
    ws: &Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold_style: TextStyle,
    rect: Rect,
    base_lh: f32,
    hud: &TelemetryHud,
    scene: &mut SceneBatch,
    out: &mut FrameUiOutput,
) {
    let layer = scene.push_layer(Some(rect.to_scissor()));
    layer.bg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        theme.bg_sidebar,
    ));
    layer.fg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y,
        1.0,
        rect.h,
        theme.border_hairline,
    ));

    let strip_h = (base_lh + 12.0).round().max(30.0);
    layer.bg_quads.push(QuadInstance::solid(
        rect.x + 1.0,
        rect.y + strip_h,
        rect.w - 1.0,
        1.0,
        theme.border_hairline,
    ));

    let close_sz = (strip_h - 8.0).clamp(18.0, 22.0);
    let close_rect = Rect::new(
        rect.x + rect.w - close_sz - 8.0,
        (rect.y + (strip_h - close_sz) * 0.5).round(),
        close_sz,
        close_sz,
    );
    draw_icon_button(
        layer,
        theme,
        close_rect,
        VectorIcon::Close,
        false,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleRightDock,
        &mut out.hit_regions,
    );

    let mut tx = rect.x + 8.0;
    for panel in ws.extensions.panels_for_slot(DockSlot::RightAuxiliary) {
        if tx + 70.0 > close_rect.x {
            break;
        }
        let tw = shaper.x_offset_for_styled_byte(&panel.title, ui_style, panel.title.len(), TAB_SPACES);
        let tab_w = (tw + 30.0).min((close_rect.x - tx - 4.0).max(60.0));
        let tab_r = Rect::new(tx, rect.y + 2.0, tab_w, strip_h - 2.0);
        let is_cur = ws.docks.active_right_panel == panel.id;

        if is_cur {
            layer.fg_quads.push(QuadInstance::solid(
                tab_r.x + 4.0,
                rect.y + strip_h - 2.0,
                tab_r.w - 8.0,
                2.0,
                theme.accent,
            ));
        }
        draw_icon(
            layer,
            VectorIcon::from_activity(panel.icon),
            tab_r.x + 6.0,
            (tab_r.y + (tab_r.h - 13.0) * 0.5).round(),
            13.0,
            if is_cur {
                theme.accent
            } else {
                theme.fg_muted
            },
        );
        shaper.shape_styled(
            &panel.title,
            if is_cur { ui_bold_style } else { ui_style },
            tab_r.x + 22.0,
            tab_r.y,
            tab_r.h,
            tab_r.x + 20.0,
            tab_r.x + tab_r.w - 4.0,
            TAB_SPACES,
            if is_cur {
                theme.fg_primary
            } else {
                theme.fg_secondary
            },
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        out.hit_regions
            .push((tab_r, UiAction::SelectRightPanel(panel.id.clone())));
        tx += tab_w + 4.0;
    }

    if let Some(active) = ws.extensions.panel_by_id(&ws.docks.active_right_panel) {
        render_plugin_slot_card(
            active,
            theme,
            shaper,
            ui_style,
            ui_bold_style,
            Rect::new(
                rect.x + 10.0,
                rect.y + strip_h + 12.0,
                (rect.w - 20.0).max(80.0),
                196.0,
            ),
            base_lh,
            true,
            hud,
            layer,
            out,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_plugin_slot_card(
    panel: &PanelDescriptor,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    card: Rect,
    base_lh: f32,
    show_ext_btn: bool,
    hud: &TelemetryHud,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    layer.bg_quads.push(QuadInstance::rounded(
        card.x,
        card.y,
        card.w,
        card.h,
        8.0,
        Rgba::from_hex(0x161B26, 0.96),
        1.0,
        theme.border_hairline,
    ));

    draw_icon(
        layer,
        VectorIcon::from_activity(panel.icon),
        card.x + 12.0,
        card.y + 12.0,
        16.0,
        theme.accent,
    );
    shaper.shape_styled(
        &panel.title,
        ui_bold,
        card.x + 34.0,
        card.y + 9.0,
        base_lh,
        card.x + 30.0,
        card.x + card.w - 10.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    let host_meta = if panel.builtin {
        format!("扩展槽已就绪 · Provider: {} (微内核预留槽)", panel.plugin_id)
    } else {
        format!("已加载外部插件 · ID: {} (plugin.toml)", panel.plugin_id)
    };
    shaper.shape_styled(
        &host_meta,
        ui_style,
        card.x + 12.0,
        card.y + 12.0 + base_lh,
        base_lh,
        card.x + 8.0,
        card.x + card.w - 10.0,
        TAB_SPACES,
        theme.accent,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    shaper.shape_styled(
        &panel.description,
        ui_style,
        card.x + 12.0,
        card.y + 16.0 + base_lh * 2.0,
        base_lh,
        card.x + 8.0,
        card.x + card.w - 10.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );

    if card.h >= 120.0 {
        shaper.shape_styled(
            "隔离机制: WASI 沙箱 / 独立子进程 JSON-RPC，零阻塞 120Hz 渲染",
            ui_style,
            card.x + 12.0,
            card.y + 18.0 + base_lh * 3.0,
            base_lh,
            card.x + 8.0,
            card.x + card.w - 10.0,
            TAB_SPACES,
            theme.fg_muted,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
    }

    if show_ext_btn && card.h >= 170.0 {
        draw_full_width_action_btn(
            layer,
            shaper,
            theme,
            ui_style,
            Rect::new(card.x + 10.0, card.y + card.h - 38.0, (card.w - 20.0).max(60.0), 28.0),
            "打开扩展与插件管理 (Ctrl+Shift+X)",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::SelectLeftActivity("onetext.extensions".into()),
            &mut out.hit_regions,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_full_width_action_btn(
    layer: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    style: TextStyle,
    rect: Rect,
    label: &str,
    active: bool,
    mouse_x: f32,
    mouse_y: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    let hov = rect.contains(mouse_x, mouse_y);
    layer.bg_quads.push(QuadInstance::rounded(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        5.0,
        if active {
            if hov {
                Rgba::from_hex(0x1E3F63, 1.0)
            } else {
                theme.accent_bg
            }
        } else if hov {
            theme.bg_hover
        } else {
            theme.bg_titlebar
        },
        1.0,
        if active {
            theme.accent_border
        } else {
            theme.border_hairline
        },
    ));
    let tw = shaper.x_offset_for_styled_byte(label, style, label.len(), TAB_SPACES);
    shaper.shape_styled(
        label,
        style,
        rect.x + ((rect.w - tw) * 0.5).max(8.0),
        rect.y,
        rect.h,
        rect.x + 4.0,
        rect.x + rect.w - 4.0,
        TAB_SPACES,
        if active || hov {
            theme.accent
        } else {
            theme.fg_secondary
        },
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    hit_regions.push((rect, action));
}
