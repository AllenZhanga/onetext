//! Extensible Workbench Dock Shell:
//! 1. Left Activity Bar (`ACTIVITY_BAR_W = 42.0`): core navigation (`项目`, `搜索`, bottom `扩展`)
//!    + any installed plugin declaring `slot = "left"` (such as **`Maven`**).
//! 2. VS Code-style Extensions Marketplace (`扩展`): Logo + Short Name + Concise Description;
//!    clicking any item opens its full **Plugin Detail View** tab in the center pane.
//! 3. Left **`Maven`** Plugin Panel (`onetext.maven`, `slot = "left"`): `pom.xml` discovery & lifecycle runner.
//! 4. Bottom **`Terminal`** Built-in Plugin (`onetext.terminal`, `slot = "bottom"`, `Ctrl+J`):
//!    auto-detects Linux / Windows / macOS native terminal & shell, 1-click launches system terminal,
//!    and provides an interactive quick-command bar.

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, SceneBatch, TextShaper, TextStyle};
use onetext_workspace::{
    DockSlot, MAVEN_LIFECYCLE_GOALS, PanelDescriptor, TAB_SPACES, Workspace, discover_maven_modules,
};

use crate::icons::{VectorIcon, draw_icon};
use crate::menus::short_dir;
use crate::theme::Theme;
use crate::ui_types::{
    FrameUiOutput, Rect, TelemetryHud, UiAction, draw_icon_button, draw_pill_button,
    fit_text_ellipsis,
};

pub const ACTIVITY_BAR_W: f32 = 42.0;

/// Renders the far-left vertical Activity Bar (`0..42px`) and returns an optional
/// `(center_y, tooltip_label)` when hovering an icon.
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

/// Renders a floating tooltip badge next to a hovered Activity Bar icon.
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

/// Renders any non-Explorer Left Primary Panel (`onetext.search`, `onetext.extensions`, `onetext.maven`,
/// or third-party `slot = "left"` plugins).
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
    let active_id = ws.docks.active_left_panel.clone();
    let title = ws
        .extensions
        .panel_by_id(&active_id)
        .map_or("扩展".to_string(), |p| p.title.clone());

    let mut hdr_right_x = panel_x + panel_w - 8.0;
    if active_id == "onetext.extensions" {
        hdr_right_x = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_style,
            hdr_right_x,
            (main_y + (hdr_h - 22.0) * 0.5).round(),
            22.0,
            "刷新",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::ReloadPlugins,
            &mut out.hit_regions,
        ) - 6.0;
    } else if active_id == "onetext.maven" {
        hdr_right_x = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_style,
            hdr_right_x,
            (main_y + (hdr_h - 22.0) * 0.5).round(),
            22.0,
            "打开终端",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::OpenNativeTerminal(None),
            &mut out.hit_regions,
        ) - 6.0;
    }

    shaper.shape_styled(
        &title,
        ui_bold_style,
        panel_x + 12.0,
        main_y,
        hdr_h,
        panel_x + 6.0,
        hdr_right_x,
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

    let body_rect = Rect::new(
        panel_x,
        body_top,
        panel_w - 1.0,
        (main_y + main_h - body_top).max(1.0),
    );
    let body_layer = scene.push_layer(Some(body_rect.to_scissor()));

    match active_id.as_str() {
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
            body_layer,
            out,
        ),
        "onetext.extensions" => render_vscode_marketplace_list(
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
            body_layer,
            out,
        ),
        "onetext.maven" => render_maven_left_panel(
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
            body_layer,
            out,
        ),
        other => {
            if let Some(desc) = ws.extensions.panel_by_id(other) {
                render_generic_plugin_view(
                    desc,
                    theme,
                    shaper,
                    ui_style,
                    ui_bold_style,
                    Rect::new(panel_x + 10.0, body_top + 10.0, (panel_w - 21.0).max(80.0), 120.0),
                    base_lh,
                    body_layer,
                );
            }
        }
    }
}

/// VS Code-style clean Extensions Marketplace list:
/// `[Logo Badge]` + `Short Name` + `Concise 1-Line Summary` + `[安装]` / `已安装` / `内置`.
/// Clicking any item opens its full Plugin Detail Tab in the center editor area!
#[allow(clippy::too_many_arguments)]
fn render_vscode_marketplace_list(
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
    let row_x = panel_x + 6.0;
    let row_w = (panel_w - 13.0).max(96.0);
    let row_h = (base_lh * 2.55).round().max(58.0);
    let mut y = body_top + 6.0 - ws.left_panel_scroll_y_px;
    let selected_id = ws.extensions.selected_marketplace_id.as_deref();

    for plug in ws.extensions.marketplace_plugins() {
        if y + row_h < body_top {
            y += row_h + 4.0;
            continue;
        }
        if y > max_y - 4.0 {
            break;
        }
        let row_r = Rect::new(row_x, y, row_w, row_h);
        let hov = hud.mouse_y >= body_top && row_r.contains(hud.mouse_x, hud.mouse_y);
        let is_sel = selected_id == Some(plug.id.as_str());

        if is_sel || hov {
            layer.bg_quads.push(QuadInstance::rounded(
                row_r.x,
                row_r.y,
                row_r.w,
                row_r.h,
                6.0,
                if is_sel {
                    theme.bg_selected
                } else {
                    theme.bg_hover
                },
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        // Row click opens the Plugin Detail Page in the center editor area (pushed BEFORE `[安装]` pill!)
        if row_r.y + row_r.h > body_top {
            let hit_y = row_r.y.max(body_top);
            let hit_h = (row_r.y + row_r.h - hit_y).max(0.0);
            out.hit_regions.push((
                Rect::new(row_r.x, hit_y, row_r.w, hit_h),
                UiAction::OpenPluginDetail(plug.id.clone()),
            ));
        }

        // 1. Plugin Logo Tile (`34x34`)
        let logo_sz = 34.0f32;
        let logo_x = row_r.x + 8.0;
        let logo_y = (row_r.y + (row_r.h - logo_sz) * 0.5).round();
        let brand = Rgba::from_hex(plug.accent_hex, 1.0);
        layer.bg_quads.push(QuadInstance::rounded(
            logo_x,
            logo_y,
            logo_sz,
            logo_sz,
            7.0,
            brand.with_alpha(0.16),
            1.0,
            brand.with_alpha(0.45),
        ));
        draw_icon(
            layer,
            VectorIcon::from_activity(plug.icon),
            logo_x + 8.0,
            logo_y + 8.0,
            18.0,
            brand,
        );

        // 2. Right-side compact status badge or clickable `[安装]` button
        let badge_right = row_r.x + row_r.w - 8.0;
        let badge_y = row_r.y + 7.0;
        let badge_h = 20.0;
        let title_limit_x = if !plug.installed {
            let install_lbl = "安装";
            let itw = shaper.x_offset_for_styled_byte(
                install_lbl,
                ui_style,
                install_lbl.len(),
                TAB_SPACES,
            );
            let iw = (itw + 16.0).round();
            let btn_r = Rect::new(badge_right - iw, badge_y, iw, badge_h);
            let btn_hov = btn_r.contains(hud.mouse_x, hud.mouse_y);
            layer.fg_quads.push(QuadInstance::rounded(
                btn_r.x,
                btn_r.y,
                btn_r.w,
                btn_r.h,
                4.0,
                if btn_hov {
                    Rgba::from_hex(0x2563EB, 1.0)
                } else {
                    Rgba::from_hex(0x1D4ED8, 0.92)
                },
                0.0,
                Rgba::TRANSPARENT,
            ));
            shaper.shape_styled(
                install_lbl,
                ui_style,
                btn_r.x + 8.0,
                btn_r.y,
                btn_r.h,
                btn_r.x,
                btn_r.x + btn_r.w,
                TAB_SPACES,
                Rgba::WHITE,
                &mut layer.fg_mono_glyphs,
                &mut layer.color_glyphs,
            );
            if btn_r.y + btn_r.h > body_top {
                let hy = btn_r.y.max(body_top);
                let hh = (btn_r.y + btn_r.h - hy).max(0.0);
                out.hit_regions.push((
                    Rect::new(btn_r.x, hy, btn_r.w, hh),
                    UiAction::InstallPlugin(plug.id.clone()),
                ));
            }
            btn_r.x - 6.0
        } else {
            let tag = if plug.builtin { "内置" } else { "已安装" };
            let ttw = shaper.x_offset_for_styled_byte(tag, ui_style, tag.len(), TAB_SPACES);
            let tw = (ttw + 12.0).round();
            let tag_x = badge_right - tw;
            let tag_col = if plug.builtin {
                theme.success
            } else {
                theme.accent
            };
            layer.bg_quads.push(QuadInstance::rounded(
                tag_x,
                badge_y,
                tw,
                badge_h,
                4.0,
                tag_col.with_alpha(0.14),
                0.0,
                Rgba::TRANSPARENT,
            ));
            shaper.shape_styled(
                tag,
                ui_style,
                tag_x + 6.0,
                badge_y,
                badge_h,
                tag_x,
                tag_x + tw,
                TAB_SPACES,
                tag_col,
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
            tag_x - 6.0
        };

        // 3. Short Plugin Name + Cleanly Ellipsized 1-Line Description
        let text_x = logo_x + logo_sz + 10.0;
        let name_fit = fit_text_ellipsis(shaper, &plug.name, ui_bold, (title_limit_x - text_x).max(24.0));
        shaper.shape_styled(
            &name_fit,
            ui_bold,
            text_x,
            row_r.y + 6.0,
            base_lh,
            text_x,
            title_limit_x,
            TAB_SPACES,
            theme.fg_primary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );

        let desc_max_w = (row_r.x + row_r.w - 8.0 - text_x).max(32.0);
        let desc_fit = fit_text_ellipsis(shaper, &plug.summary, ui_style, desc_max_w);
        shaper.shape_styled(
            &desc_fit,
            ui_style,
            text_x,
            row_r.y + 7.0 + base_lh,
            base_lh,
            text_x,
            row_r.x + row_r.w - 6.0,
            TAB_SPACES,
            theme.fg_secondary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );

        // Subtle separator hairline between Marketplace items
        layer.bg_quads.push(QuadInstance::solid(
            row_r.x + 8.0,
            row_r.y + row_r.h + 1.0,
            row_r.w - 16.0,
            1.0,
            theme.border_hairline.with_alpha(0.55),
        ));

        y += row_h + 4.0;
    }
}

/// Left `Maven` Plugin Panel (`slot = "left"`): discovers `pom.xml` modules & runs lifecycle goals in Bottom `Terminal`!
#[allow(clippy::too_many_arguments)]
fn render_maven_left_panel(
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
    let modules = discover_maven_modules(ws.file_tree.projects());
    let row_h = (base_lh * 1.24).round().max(26.0);
    let mut y = body_top + 8.0 - ws.left_panel_scroll_y_px;
    let x = panel_x + 8.0;
    let w = (panel_w - 17.0).max(80.0);

    if modules.is_empty() {
        let fallback_dir = ws.active_working_dir();
        let hint = fit_text_ellipsis(
            shaper,
            &format!("当前目录: {} (未检出 pom.xml)", short_dir(&fallback_dir)),
            ui_style,
            w - 8.0,
        );
        shaper.shape_styled(
            &hint,
            ui_style,
            x + 4.0,
            y,
            base_lh,
            x,
            x + w,
            TAB_SPACES,
            theme.fg_muted,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        y += base_lh + 8.0;

        render_maven_goal_list(
            &short_dir(&fallback_dir),
            &fallback_dir,
            true,
            theme,
            shaper,
            ui_style,
            ui_bold,
            x,
            body_top,
            &mut y,
            max_y,
            w,
            row_h,
            hud,
            layer,
            out,
        );
        return;
    }

    for module in modules {
        if y > max_y - 8.0 {
            break;
        }
        render_maven_goal_list(
            &module.display_name,
            &module.dir,
            false,
            theme,
            shaper,
            ui_style,
            ui_bold,
            x,
            body_top,
            &mut y,
            max_y,
            w,
            row_h,
            hud,
            layer,
            out,
        );
        y += 6.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn render_maven_goal_list(
    module_title: &str,
    dir: &std::path::Path,
    include_version_check: bool,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    x: f32,
    body_top: f32,
    y: &mut f32,
    max_y: f32,
    w: f32,
    row_h: f32,
    hud: &TelemetryHud,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    // Module Header
    if *y + row_h >= body_top && *y <= max_y {
        layer.bg_quads.push(QuadInstance::rounded(
            x,
            *y,
            w,
            row_h,
            5.0,
            Rgba::from_hex(0x161D2A, 1.0),
            0.0,
            Rgba::TRANSPARENT,
        ));
        draw_icon(
            layer,
            VectorIcon::Maven,
            x + 8.0,
            (*y + (row_h - 14.0) * 0.5).round(),
            14.0,
            Rgba::from_hex(0xF97316, 1.0),
        );
        let hdr_txt = fit_text_ellipsis(
            shaper,
            &format!("{module_title} · Lifecycle"),
            ui_bold,
            (w - 32.0).max(24.0),
        );
        shaper.shape_styled(
            &hdr_txt,
            ui_bold,
            x + 27.0,
            *y,
            row_h,
            x + 24.0,
            x + w - 6.0,
            TAB_SPACES,
            theme.fg_primary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
    }
    *y += row_h + 3.0;

    if include_version_check {
        if *y + row_h >= body_top && *y <= max_y {
            let vr = Rect::new(x + 6.0, *y, w - 6.0, row_h);
            let vhov = hud.mouse_y >= body_top && vr.contains(hud.mouse_x, hud.mouse_y);
            if vhov {
                layer.bg_quads.push(QuadInstance::rounded(
                    vr.x,
                    vr.y,
                    vr.w,
                    vr.h,
                    5.0,
                    theme.bg_hover,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
            draw_icon(
                layer,
                VectorIcon::Terminal,
                vr.x + 8.0,
                (vr.y + (row_h - 13.0) * 0.5).round(),
                13.0,
                theme.success,
            );
            shaper.shape_styled(
                "mvn -v (检查 Maven 环境)",
                ui_style,
                vr.x + 26.0,
                vr.y,
                row_h,
                vr.x + 24.0,
                vr.x + vr.w - 6.0,
                TAB_SPACES,
                if vhov {
                    theme.fg_primary
                } else {
                    theme.fg_secondary
                },
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
            if vr.y + vr.h > body_top {
                let hy = vr.y.max(body_top);
                let hh = (vr.y + vr.h - hy).max(0.0);
                out.hit_regions.push((
                    Rect::new(vr.x, hy, vr.w, hh),
                    UiAction::RunMavenGoal {
                        dir: dir.to_path_buf(),
                        goal: "-v".into(),
                    },
                ));
            }
        }
        *y += row_h + 1.0;
    }

    for goal in MAVEN_LIFECYCLE_GOALS {
        if *y > max_y - 4.0 {
            break;
        }
        if *y + row_h < body_top {
            *y += row_h + 1.0;
            continue;
        }
        let gr = Rect::new(x + 6.0, *y, w - 6.0, row_h);
        let ghov = hud.mouse_y >= body_top && gr.contains(hud.mouse_x, hud.mouse_y);
        if ghov {
            layer.bg_quads.push(QuadInstance::rounded(
                gr.x,
                gr.y,
                gr.w,
                gr.h,
                5.0,
                theme.bg_hover,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
        draw_icon(
            layer,
            VectorIcon::ChevronRight,
            gr.x + 8.0,
            (gr.y + (row_h - 11.0) * 0.5).round(),
            11.0,
            if ghov {
                Rgba::from_hex(0xF97316, 1.0)
            } else {
                theme.fg_muted
            },
        );
        shaper.shape_styled(
            goal,
            if ghov { ui_bold } else { ui_style },
            gr.x + 24.0,
            gr.y,
            row_h,
            gr.x + 22.0,
            gr.x + gr.w - 6.0,
            TAB_SPACES,
            if ghov {
                theme.fg_primary
            } else {
                theme.fg_secondary
            },
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        if gr.y + gr.h > body_top {
            let hy = gr.y.max(body_top);
            let hh = (gr.y + gr.h - hy).max(0.0);
            out.hit_regions.push((
                Rect::new(gr.x, hy, gr.w, hh),
                UiAction::RunMavenGoal {
                    dir: dir.to_path_buf(),
                    goal: goal.to_string(),
                },
            ));
        }
        *y += row_h + 1.0;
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
        134.0,
        8.0,
        Rgba::from_hex(0x161B26, 1.0),
        1.0,
        theme.border_hairline,
    ));

    let proj_n = ws.file_tree.projects().len();
    let files_n = ws.file_tree.multi_project_files().len();
    let summary = fit_text_ellipsis(
        shaper,
        &format!("已索引 {proj_n} 个项目 · {files_n} 个文件"),
        ui_style,
        cw - 20.0,
    );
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

    draw_full_width_btn(
        layer,
        shaper,
        theme,
        ui_bold,
        Rect::new(cx + 10.0, cy + 44.0, cw - 20.0, 28.0),
        "模糊搜文件 (Ctrl+P)",
        true,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::OpenFuzzyFinder,
        &mut out.hit_regions,
    );

    draw_full_width_btn(
        layer,
        shaper,
        theme,
        ui_style,
        Rect::new(cx + 10.0, cy + 80.0, cw - 20.0, 28.0),
        "页内查找 (Ctrl+F)",
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::OpenInFileSearch,
        &mut out.hit_regions,
    );
}

/// Renders the Bottom Panel Dock (`Ctrl+J`, below Center Editor Grid)
/// hosting the built-in cross-platform **`Terminal`** plugin (and any external `slot = "bottom"` plugins).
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
    out.bottom_dock_rect = Some(rect);
    let layer = scene.push_layer(Some(rect.to_scissor()));
    layer.bg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        Rgba::from_hex(0x0E121A, 1.0),
    ));
    layer.fg_quads.push(QuadInstance::solid(
        rect.x,
        rect.y,
        rect.w,
        1.0,
        theme.border_hairline,
    ));

    let strip_h = (base_lh + 10.0).round().max(30.0);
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

    let mut right_ctrl_x = close_rect.x - 8.0;
    if ws.docks.active_bottom_panel == "onetext.terminal" {
        let btn_h = (strip_h - 8.0).max(20.0);
        let btn_y = (rect.y + (strip_h - btn_h) * 0.5).round();
        right_ctrl_x = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_style,
            right_ctrl_x,
            btn_y,
            btn_h,
            "清空",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::ClearTerminalOutput,
            &mut out.hit_regions,
        ) - 6.0;

        right_ctrl_x = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_bold_style,
            right_ctrl_x,
            btn_y,
            btn_h,
            "打开本地系统终端",
            true,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::OpenNativeTerminal(None),
            &mut out.hit_regions,
        ) - 10.0;
    }

    let mut tx = rect.x + 10.0;
    for panel in ws.extensions.panels_for_slot(DockSlot::BottomPanel) {
        if tx + 80.0 > right_ctrl_x {
            break;
        }
        let tw = shaper.x_offset_for_styled_byte(&panel.title, ui_style, panel.title.len(), TAB_SPACES);
        let tab_w = (tw + 32.0).round();
        let tab_r = Rect::new(tx, rect.y + 2.0, tab_w, strip_h - 2.0);
        let is_cur = ws.docks.active_bottom_panel == panel.id;

        if is_cur {
            layer.fg_quads.push(QuadInstance::solid(
                tab_r.x + 5.0,
                rect.y + strip_h - 2.0,
                tab_r.w - 10.0,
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
                theme.success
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
        tx += tab_w + 8.0;
    }

    if ws.docks.active_bottom_panel == "onetext.terminal" {
        // Show detected OS & Terminal right next to the `Terminal` tab!
        if right_ctrl_x - tx > 90.0 {
            let env = &ws.terminal.env;
            let badge = fit_text_ellipsis(
                shaper,
                &format!(
                    "{} · 本地终端: {} · Shell: {}",
                    env.os_label, env.native_terminal_label, env.shell_label
                ),
                ui_style,
                right_ctrl_x - tx - 8.0,
            );
            shaper.shape_styled(
                &badge,
                ui_style,
                tx + 4.0,
                rect.y + 1.0,
                strip_h,
                tx,
                right_ctrl_x,
                TAB_SPACES,
                theme.fg_muted,
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
        }

        render_terminal_body(
            ws,
            theme,
            shaper,
            ui_style,
            ui_bold_style,
            Rect::new(
                rect.x,
                rect.y + strip_h + 1.0,
                rect.w,
                (rect.h - strip_h - 1.0).max(40.0),
            ),
            base_lh,
            hud,
            layer,
            out,
        );
    } else if let Some(active) = ws.extensions.panel_by_id(&ws.docks.active_bottom_panel) {
        render_generic_plugin_view(
            active,
            theme,
            shaper,
            ui_style,
            ui_bold_style,
            Rect::new(
                rect.x + 12.0,
                rect.y + strip_h + 10.0,
                (rect.w - 24.0).max(80.0),
                (rect.h - strip_h - 20.0).max(44.0),
            ),
            base_lh,
            layer,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_terminal_body(
    ws: &Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    area: Rect,
    base_lh: f32,
    hud: &TelemetryHud,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    let mono_style = TextStyle::mono((base_lh * 0.62).clamp(11.5, 16.0));
    let input_bar_h = (base_lh + 10.0).round().max(28.0);
    let log_h = (area.h - input_bar_h - 8.0).max(18.0);
    let line_h = (base_lh * 0.96).round().max(17.0);
    let max_lines = (log_h / line_h).floor().max(1.0) as usize;

    let lines = &ws.terminal.output_lines;
    let clamped_off = ws
        .terminal
        .scroll_offset_lines
        .min(lines.len().saturating_sub(1));
    let end_idx = lines.len().saturating_sub(clamped_off);
    let start_idx = end_idx.saturating_sub(max_lines);
    for (i, line) in lines[start_idx..end_idx].iter().enumerate() {
        let ly = area.y + 4.0 + (i as f32) * line_h;
        let is_prompt = line.starts_with("$ ") || line.contains(" $ ");
        let is_meta = line.starts_with("[Terminal]");
        shaper.shape_styled(
            line,
            mono_style,
            area.x + 12.0,
            ly,
            line_h,
            area.x + 8.0,
            area.x + area.w - 12.0,
            TAB_SPACES,
            if is_meta {
                theme.success
            } else if is_prompt {
                theme.accent
            } else {
                theme.fg_primary
            },
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
    }

    // Bottom interactive command input box
    let input_y = area.y + area.h - input_bar_h - 3.0;
    let mut btn_rx = area.x + area.w - 10.0;
    btn_rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_bold,
        btn_rx,
        input_y + 2.0,
        input_bar_h - 4.0,
        "执行",
        !ws.terminal.input_line.trim().is_empty(),
        hud.mouse_x,
        hud.mouse_y,
        UiAction::SubmitTerminalCommand,
        &mut out.hit_regions,
    ) - 6.0;

    if ws.terminal.running {
        let stop_lbl = "停止";
        let stw = shaper.x_offset_for_styled_byte(stop_lbl, ui_bold, stop_lbl.len(), TAB_SPACES);
        let sw = (stw + 18.0).round();
        let stop_r = Rect::new(btn_rx - sw, input_y + 2.0, sw, input_bar_h - 4.0);
        let shov = stop_r.contains(hud.mouse_x, hud.mouse_y);
        layer.bg_quads.push(QuadInstance::rounded(
            stop_r.x,
            stop_r.y,
            stop_r.w,
            stop_r.h,
            5.0,
            if shov {
                Rgba::from_hex(0x5C1D24, 1.0)
            } else {
                theme.danger_bg
            },
            1.0,
            theme.danger,
        ));
        shaper.shape_styled(
            stop_lbl,
            ui_bold,
            stop_r.x + 9.0,
            stop_r.y,
            stop_r.h,
            stop_r.x,
            stop_r.x + stop_r.w,
            TAB_SPACES,
            theme.danger,
            &mut layer.fg_mono_glyphs,
            &mut layer.color_glyphs,
        );
        out.hit_regions
            .push((stop_r, UiAction::StopTerminalCommand));
        btn_rx = stop_r.x - 8.0;
    } else {
        btn_rx -= 2.0;
    }

    let box_r = Rect::new(
        area.x + 10.0,
        input_y + 1.0,
        (btn_rx - area.x - 10.0).max(80.0),
        input_bar_h - 2.0,
    );
    let focused = ws.terminal.input_focused;
    layer.bg_quads.push(QuadInstance::rounded(
        box_r.x,
        box_r.y,
        box_r.w,
        box_r.h,
        5.0,
        theme.bg_input,
        1.0,
        if focused {
            theme.accent_border
        } else {
            theme.border_hairline
        },
    ));

    let cwd = ws.active_working_dir();
    let prompt_str = if focused || !ws.terminal.input_line.is_empty() {
        format!("{} $ {}", short_dir(&cwd), ws.terminal.input_line)
    } else {
        format!(
            "{} $ 点击此处输入命令并按 Enter 执行，或点击右上角「打开本地系统终端」",
            short_dir(&cwd)
        )
    };
    let pen_x = shaper.shape_styled(
        &prompt_str,
        if focused || !ws.terminal.input_line.is_empty() {
            mono_style
        } else {
            ui_style
        },
        box_r.x + 10.0,
        box_r.y,
        box_r.h,
        box_r.x + 6.0,
        box_r.x + box_r.w - 8.0,
        TAB_SPACES,
        if focused || !ws.terminal.input_line.is_empty() {
            theme.fg_primary
        } else {
            theme.fg_muted
        },
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    if focused && hud.cursor_visible && pen_x <= box_r.x + box_r.w - 6.0 {
        let ch = (box_r.h - 8.0).max(12.0);
        layer.fg_quads.push(QuadInstance::solid(
            pen_x.round(),
            (box_r.y + (box_r.h - ch) * 0.5).round(),
            2.0,
            ch,
            theme.accent,
        ));
    }
    out.hit_regions.push((box_r, UiAction::FocusTerminalInput));
}

/// Renders the Right Auxiliary Dock whenever an installed plugin declares `slot = "right"`.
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
    out.right_dock_rect = Some(rect);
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
        if tx + 64.0 > close_rect.x {
            break;
        }
        let tw = shaper.x_offset_for_styled_byte(&panel.title, ui_style, panel.title.len(), TAB_SPACES);
        let tab_w = (tw + 28.0).min((close_rect.x - tx - 4.0).max(56.0));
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
        render_generic_plugin_view(
            active,
            theme,
            shaper,
            ui_style,
            ui_bold_style,
            Rect::new(
                rect.x + 10.0,
                rect.y + strip_h + 12.0,
                (rect.w - 20.0).max(80.0),
                120.0,
            ),
            base_lh,
            layer,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_generic_plugin_view(
    panel: &PanelDescriptor,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    card: Rect,
    base_lh: f32,
    layer: &mut RenderLayer,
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
    let desc_fit = fit_text_ellipsis(shaper, &panel.description, ui_style, card.w - 24.0);
    shaper.shape_styled(
        &desc_fit,
        ui_style,
        card.x + 12.0,
        card.y + 14.0 + base_lh,
        base_lh,
        card.x + 8.0,
        card.x + card.w - 10.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_full_width_btn(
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
