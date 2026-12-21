//! Extensible Workbench Dock Shell:
//! 1. Left Activity Bar (`ACTIVITY_BAR_W = 42.0`): core navigation (`项目`, `搜索`, bottom `扩展`)
//!    + any installed plugin declaring `slot = "left"` (such as **`Maven`**).
//! 2. VS Code-style Extensions Marketplace (`扩展`): Logo + Short Name + Concise Description;
//!    clicking any item opens its full **Plugin Detail View** tab in the center pane.
//! 3. Left **`Maven`** Plugin Panel (`onetext.maven`, `slot = "left"`): VS Code-style recursive multi-module
//!    Maven Explorer (`Lifecycle`, `Plugins`, `Dependencies`, `Profiles`, `Modules`, `-DskipTests`, `-o`).
//! 4. Bottom **`Terminal`** Built-in Plugin (`onetext.terminal`, `slot = "bottom"`, `Ctrl+J`):
//!    real interactive cross-platform PTY Shell (`portable-pty` + `vt100`) with full ANSI/256/TrueColor
//!    rendering, scrollback, cursor, plus 1-click launch of the external native OS terminal.

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, SceneBatch, TextShaper, TextStyle};
use onetext_workspace::{
    DockSlot, FileIconKind, MAVEN_LIFECYCLE_GOALS, MavenProjectNode, PanelDescriptor,
    SearchInputField, TAB_SPACES, Workspace, active_outline_index, classify_file_icon,
    extract_document_outline, vt100,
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
    } else if active_id == "onetext.search" {
        hdr_right_x = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_style,
            hdr_right_x,
            (main_y + (hdr_h - 22.0) * 0.5).round(),
            22.0,
            "搜文件名",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::OpenFuzzyFinder,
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
            main_y + main_h,
            panel_w,
            base_lh,
            hud,
            body_layer,
            out,
        ),
        "onetext.outline" => render_outline_left_panel(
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
    let x = panel_x + 8.0;
    let w = (panel_w - 17.0).max(80.0);
    let row_h = (base_lh * 1.18).round().max(24.0);
    let toolbar_h = 28.0;

    // Compact VS Code-style Maven Toolbar: [刷新] [-DskipTests] [-o]
    let tb_y = body_top + 6.0;
    let mut tx = x;
    tx = draw_maven_toggle_chip(
        layer,
        shaper,
        theme,
        ui_style,
        tx,
        tb_y,
        22.0,
        "刷新",
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::RefreshMavenExplorer,
        &mut out.hit_regions,
    ) + 5.0;
    tx = draw_maven_toggle_chip(
        layer,
        shaper,
        theme,
        ui_style,
        tx,
        tb_y,
        22.0,
        "-DskipTests",
        ws.maven.skip_tests,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleMavenSkipTests,
        &mut out.hit_regions,
    ) + 5.0;
    if tx + 28.0 < x + w {
        let _ = draw_maven_toggle_chip(
            layer,
            shaper,
            theme,
            ui_style,
            tx,
            tb_y,
            22.0,
            "-o",
            ws.maven.offline,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::ToggleMavenOffline,
            &mut out.hit_regions,
        );
    }

    let list_top = body_top + toolbar_h + 6.0;
    layer.bg_quads.push(QuadInstance::solid(
        panel_x,
        list_top - 2.0,
        panel_w - 1.0,
        1.0,
        theme.border_hairline,
    ));

    let mut y = list_top + 4.0 - ws.left_panel_scroll_y_px;
    let small_style = TextStyle::sans((ui_style.font_size_px - 1.0).max(10.0), false, false);

    if ws.maven.projects.is_empty() {
        let card_h = 128.0;
        let card_y = y + 8.0;
        layer.bg_quads.push(QuadInstance::rounded(
            x,
            card_y,
            w,
            card_h,
            8.0,
            Rgba::from_hex(0x161B26, 1.0),
            1.0,
            theme.border_hairline,
        ));
        shaper.shape_styled(
            "未检测到 pom.xml",
            ui_bold,
            x + 12.0,
            card_y + 10.0,
            base_lh,
            x,
            x + w - 8.0,
            TAB_SPACES,
            theme.fg_primary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        shaper.shape_styled(
            "请打开包含 Maven 项目的目录",
            small_style,
            x + 12.0,
            card_y + 12.0 + base_lh,
            base_lh,
            x,
            x + w - 8.0,
            TAB_SPACES,
            theme.fg_secondary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        let fallback_dir = ws.active_working_dir();
        let open_btn = Rect::new(x + 10.0, card_y + 56.0, w - 20.0, 26.0);
        let ohov = open_btn.contains(hud.mouse_x, hud.mouse_y);
        layer.bg_quads.push(QuadInstance::rounded(
            open_btn.x,
            open_btn.y,
            open_btn.w,
            open_btn.h,
            5.0,
            if ohov {
                Rgba::from_hex(0x285496, 1.0)
            } else {
                Rgba::from_hex(0x1F3E6E, 1.0)
            },
            1.0,
            theme.accent_border,
        ));
        shaper.shape_styled(
            "打开项目目录...",
            ui_bold,
            open_btn.x + 12.0,
            open_btn.y,
            open_btn.h,
            open_btn.x,
            open_btn.x + open_btn.w - 6.0,
            TAB_SPACES,
            theme.fg_primary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        out.hit_regions.push((open_btn, UiAction::PickFolderNative));

        let ver_btn = Rect::new(x + 10.0, card_y + 88.0, w - 20.0, 26.0);
        let vhov = ver_btn.contains(hud.mouse_x, hud.mouse_y);
        layer.bg_quads.push(QuadInstance::rounded(
            ver_btn.x,
            ver_btn.y,
            ver_btn.w,
            ver_btn.h,
            5.0,
            if vhov {
                theme.bg_hover
            } else {
                theme.bg_elevated
            },
            1.0,
            theme.border_hairline,
        ));
        shaper.shape_styled(
            "检查 Maven 环境 (mvn -v)",
            small_style,
            ver_btn.x + 12.0,
            ver_btn.y,
            ver_btn.h,
            ver_btn.x,
            ver_btn.x + ver_btn.w - 6.0,
            TAB_SPACES,
            theme.fg_secondary,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        out.hit_regions.push((
            ver_btn,
            UiAction::RunMavenGoal {
                pom_path: fallback_dir.join("pom.xml"),
                dir: fallback_dir,
                goal: "-v".into(),
            },
        ));
        return;
    }

    for proj in &ws.maven.projects {
        if y > max_y {
            break;
        }
        render_maven_project_tree(
            ws,
            proj,
            0,
            theme,
            shaper,
            ui_style,
            ui_bold,
            small_style,
            x,
            list_top,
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
fn draw_maven_toggle_chip(
    layer: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    style: TextStyle,
    x: f32,
    y: f32,
    h: f32,
    label: &str,
    active: bool,
    mouse_x: f32,
    mouse_y: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> f32 {
    let chip_style = TextStyle::sans((style.font_size_px - 1.5).max(10.0), active, false);
    let tw = shaper.x_offset_for_styled_byte(label, chip_style, label.len(), TAB_SPACES);
    let w = (tw + 14.0).round();
    let r = Rect::new(x, y, w, h);
    let hov = r.contains(mouse_x, mouse_y);
    layer.bg_quads.push(QuadInstance::rounded(
        r.x,
        r.y,
        r.w,
        r.h,
        4.0,
        if active {
            Rgba::from_hex(0x3B2314, 1.0)
        } else if hov {
            theme.bg_hover
        } else {
            theme.bg_elevated
        },
        1.0,
        if active {
            Rgba::from_hex(0xF97316, 0.85)
        } else {
            theme.border_hairline
        },
    ));
    shaper.shape_styled(
        label,
        chip_style,
        r.x + 7.0,
        r.y,
        r.h,
        r.x,
        r.x + r.w,
        TAB_SPACES,
        if active {
            Rgba::from_hex(0xFDBA74, 1.0)
        } else if hov {
            theme.fg_primary
        } else {
            theme.fg_secondary
        },
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    hit_regions.push((r, action));
    x + w
}

#[allow(clippy::too_many_arguments)]
fn draw_maven_tree_row(
    layer: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    style: TextStyle,
    x: f32,
    y: f32,
    w: f32,
    row_h: f32,
    indent: f32,
    list_top: f32,
    max_y: f32,
    chevron: Option<bool>,
    icon: VectorIcon,
    icon_color: Rgba,
    label: &str,
    label_color: Rgba,
    suffix: Option<&str>,
    hud: &TelemetryHud,
    action: Option<UiAction>,
    out: &mut FrameUiOutput,
) -> bool {
    if y + row_h < list_top || y > max_y {
        return false;
    }
    let rr = Rect::new(x, y, w, row_h);
    let hov = hud.mouse_y >= list_top && rr.contains(hud.mouse_x, hud.mouse_y);
    if hov && action.is_some() {
        layer.bg_quads.push(QuadInstance::rounded(
            rr.x,
            rr.y,
            rr.w,
            rr.h,
            4.0,
            theme.bg_hover,
            0.0,
            Rgba::TRANSPARENT,
        ));
    }
    let mut cx = x + indent;
    if let Some(expanded) = chevron {
        draw_icon(
            layer,
            if expanded {
                VectorIcon::ChevronDown
            } else {
                VectorIcon::ChevronRight
            },
            cx,
            (y + (row_h - 11.0) * 0.5).round(),
            11.0,
            theme.fg_muted,
        );
        cx += 13.0;
    } else {
        cx += 4.0;
    }
    draw_icon(
        layer,
        icon,
        cx,
        (y + (row_h - 13.0) * 0.5).round(),
        13.0,
        icon_color,
    );
    cx += 18.0;

    let max_text_x = x + w - 8.0;
    let avail = (max_text_x - cx).max(16.0);
    let fitted = fit_text_ellipsis(shaper, label, style, avail);
    let end_x = shaper.shape_styled(
        &fitted,
        style,
        cx,
        y,
        row_h,
        cx,
        max_text_x,
        TAB_SPACES,
        if hov && action.is_some() {
            theme.fg_primary
        } else {
            label_color
        },
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    if let Some(suf) = suffix
        && max_text_x - end_x > 26.0
    {
        let suf_style = TextStyle::sans((style.font_size_px - 1.5).max(9.5), false, false);
        let sf = fit_text_ellipsis(shaper, suf, suf_style, max_text_x - end_x - 6.0);
        shaper.shape_styled(
            &sf,
            suf_style,
            end_x + 6.0,
            y,
            row_h,
            end_x + 4.0,
            max_text_x,
            TAB_SPACES,
            theme.fg_muted,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
    }

    if let Some(act) = action
        && y + row_h > list_top
    {
        let hy = y.max(list_top);
        let hh = (y + row_h - hy).max(0.0);
        out.hit_regions.push((Rect::new(x, hy, w, hh), act));
    }
    hov
}

#[allow(clippy::too_many_arguments)]
fn render_maven_project_tree(
    ws: &Workspace,
    proj: &MavenProjectNode,
    depth: usize,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    small_style: TextStyle,
    x: f32,
    list_top: f32,
    y: &mut f32,
    max_y: f32,
    w: f32,
    row_h: f32,
    hud: &TelemetryHud,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    let base_indent = 4.0 + (depth as f32) * 12.0;
    let p_str = proj.pom_path.display().to_string();
    let proj_key = format!("proj:{p_str}");
    let proj_exp = ws.maven.is_expanded(&proj_key);

    // Project root row + quick-open `pom.xml` button
    let proj_y = *y;
    let pkg_badge = format!("[{}]", proj.packaging);
    let _ = draw_maven_tree_row(
        layer,
        shaper,
        theme,
        ui_bold,
        x,
        proj_y,
        w - 22.0,
        row_h,
        base_indent,
        list_top,
        max_y,
        Some(proj_exp),
        VectorIcon::Maven,
        Rgba::from_hex(0xF97316, 1.0),
        &proj.artifact_id,
        theme.fg_primary,
        Some(&pkg_badge),
        hud,
        Some(UiAction::ToggleMavenNode(proj_key)),
        out,
    );
    if proj_y + row_h >= list_top && proj_y <= max_y {
        let pom_btn = Rect::new(x + w - 21.0, proj_y + 2.0, 20.0, row_h - 4.0);
        draw_icon_button(
            layer,
            theme,
            pom_btn,
            VectorIcon::FileType(FileIconKind::Config),
            false,
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::OpenMavenPom(proj.pom_path.clone()),
            &mut out.hit_regions,
        );
    }
    *y += row_h + 1.0;

    if !proj_exp || *y > max_y {
        return;
    }

    let sec_indent = base_indent + 12.0;
    let leaf_indent = sec_indent + 14.0;

    // 1. Lifecycle (9 phases)
    let life_key = format!("life:{p_str}");
    let life_exp = ws.maven.is_expanded(&life_key);
    draw_maven_tree_row(
        layer,
        shaper,
        theme,
        ui_style,
        x,
        *y,
        w,
        row_h,
        sec_indent,
        list_top,
        max_y,
        Some(life_exp),
        VectorIcon::FolderClosed,
        Rgba::from_hex(0xFBBF24, 0.9),
        "Lifecycle",
        theme.fg_primary,
        None,
        hud,
        Some(UiAction::ToggleMavenNode(life_key)),
        out,
    );
    *y += row_h + 1.0;
    if life_exp {
        for goal in MAVEN_LIFECYCLE_GOALS {
            if *y > max_y {
                return;
            }
            draw_maven_tree_row(
                layer,
                shaper,
                theme,
                ui_style,
                x,
                *y,
                w,
                row_h,
                leaf_indent,
                list_top,
                max_y,
                None,
                VectorIcon::ChevronRight,
                Rgba::from_hex(0xF97316, 0.85),
                goal,
                theme.fg_secondary,
                None,
                hud,
                Some(UiAction::RunMavenGoal {
                    pom_path: proj.pom_path.clone(),
                    dir: proj.dir.clone(),
                    goal: goal.to_string(),
                }),
                out,
            );
            *y += row_h + 1.0;
        }
    }

    // 2. Plugins
    let plugs_key = format!("plugs:{p_str}");
    let plugs_exp = ws.maven.is_expanded(&plugs_key);
    let plugs_title = format!("Plugins ({})", proj.plugins.len());
    draw_maven_tree_row(
        layer,
        shaper,
        theme,
        ui_style,
        x,
        *y,
        w,
        row_h,
        sec_indent,
        list_top,
        max_y,
        Some(plugs_exp),
        VectorIcon::Layers,
        Rgba::from_hex(0x38BDF8, 0.9),
        &plugs_title,
        theme.fg_primary,
        None,
        hud,
        Some(UiAction::ToggleMavenNode(plugs_key)),
        out,
    );
    *y += row_h + 1.0;
    if plugs_exp {
        for plugin in &proj.plugins {
            if *y > max_y {
                return;
            }
            let pk = format!("plug:{p_str}:{}", plugin.artifact_id);
            let p_exp = ws.maven.is_expanded(&pk);
            draw_maven_tree_row(
                layer,
                shaper,
                theme,
                small_style,
                x,
                *y,
                w,
                row_h,
                leaf_indent,
                list_top,
                max_y,
                Some(p_exp),
                VectorIcon::Terminal,
                Rgba::from_hex(0x34D399, 0.85),
                &plugin.prefix,
                theme.fg_secondary,
                Some(&plugin.artifact_id),
                hud,
                Some(UiAction::ToggleMavenNode(pk)),
                out,
            );
            *y += row_h + 1.0;
            if p_exp {
                for goal in &plugin.goals {
                    if *y > max_y {
                        return;
                    }
                    draw_maven_tree_row(
                        layer,
                        shaper,
                        theme,
                        small_style,
                        x,
                        *y,
                        w,
                        row_h,
                        leaf_indent + 14.0,
                        list_top,
                        max_y,
                        None,
                        VectorIcon::ChevronRight,
                        Rgba::from_hex(0x34D399, 0.9),
                        goal,
                        theme.fg_secondary,
                        None,
                        hud,
                        Some(UiAction::RunMavenGoal {
                            pom_path: proj.pom_path.clone(),
                            dir: proj.dir.clone(),
                            goal: goal.clone(),
                        }),
                        out,
                    );
                    *y += row_h + 1.0;
                }
            }
        }
    }

    // 3. Dependencies
    let deps_key = format!("deps:{p_str}");
    let deps_exp = ws.maven.is_expanded(&deps_key);
    let deps_title = format!("Dependencies ({})", proj.dependencies.len());
    draw_maven_tree_row(
        layer,
        shaper,
        theme,
        ui_style,
        x,
        *y,
        w,
        row_h,
        sec_indent,
        list_top,
        max_y,
        Some(deps_exp),
        VectorIcon::FolderOpen,
        Rgba::from_hex(0xA78BFA, 0.9),
        &deps_title,
        theme.fg_primary,
        None,
        hud,
        Some(UiAction::ToggleMavenNode(deps_key)),
        out,
    );
    *y += row_h + 1.0;
    if deps_exp {
        draw_maven_tree_row(
            layer,
            shaper,
            theme,
            small_style,
            x,
            *y,
            w,
            row_h,
            leaf_indent,
            list_top,
            max_y,
            None,
            VectorIcon::Terminal,
            theme.accent,
            "查看依赖树 (dependency:tree)",
            theme.accent,
            None,
            hud,
            Some(UiAction::RunMavenGoal {
                pom_path: proj.pom_path.clone(),
                dir: proj.dir.clone(),
                goal: "dependency:tree".into(),
            }),
            out,
        );
        *y += row_h + 1.0;
        for dep in &proj.dependencies {
            if *y > max_y {
                return;
            }
            let dep_label = if dep.version.is_empty() {
                dep.artifact_id.clone()
            } else {
                format!("{}:{}", dep.artifact_id, dep.version)
            };
            let scope_opt = (!dep.scope.is_empty()).then_some(dep.scope.as_str());
            draw_maven_tree_row(
                layer,
                shaper,
                theme,
                small_style,
                x,
                *y,
                w,
                row_h,
                leaf_indent,
                list_top,
                max_y,
                None,
                VectorIcon::Layers,
                theme.fg_muted,
                &dep_label,
                theme.fg_secondary,
                scope_opt,
                hud,
                None,
                out,
            );
            *y += row_h + 1.0;
        }
    }

    // 4. Profiles (toggleable `-P<id>` flags)
    if !proj.profiles.is_empty() {
        let prof_key = format!("prof:{p_str}");
        let prof_exp = ws.maven.is_expanded(&prof_key);
        let prof_title = format!("Profiles ({})", proj.profiles.len());
        draw_maven_tree_row(
            layer,
            shaper,
            theme,
            ui_style,
            x,
            *y,
            w,
            row_h,
            sec_indent,
            list_top,
            max_y,
            Some(prof_exp),
            VectorIcon::Sliders,
            Rgba::from_hex(0x34D399, 0.9),
            &prof_title,
            theme.fg_primary,
            None,
            hud,
            Some(UiAction::ToggleMavenNode(prof_key)),
            out,
        );
        *y += row_h + 1.0;
        if prof_exp {
            for prof in &proj.profiles {
                if *y > max_y {
                    return;
                }
                let active = ws.maven.active_profiles.contains(prof);
                let py = *y;
                if py + row_h >= list_top && py <= max_y {
                    let cb_x = x + leaf_indent + 2.0;
                    let cb_y = (py + (row_h - 12.0) * 0.5).round();
                    layer.fg_quads.push(QuadInstance::rounded(
                        cb_x,
                        cb_y,
                        12.0,
                        12.0,
                        3.0,
                        if active {
                            Rgba::from_hex(0xF97316, 1.0)
                        } else {
                            theme.bg_input
                        },
                        1.0,
                        if active {
                            Rgba::from_hex(0xFB923C, 1.0)
                        } else {
                            theme.border_hairline
                        },
                    ));
                    shaper.shape_styled(
                        prof,
                        if active { ui_bold } else { small_style },
                        cb_x + 18.0,
                        py,
                        row_h,
                        cb_x + 16.0,
                        x + w - 8.0,
                        TAB_SPACES,
                        if active {
                            theme.fg_primary
                        } else {
                            theme.fg_secondary
                        },
                        &mut layer.mono_glyphs,
                        &mut layer.color_glyphs,
                    );
                    let hy = py.max(list_top);
                    let hh = (py + row_h - hy).max(0.0);
                    out.hit_regions.push((
                        Rect::new(x, hy, w, hh),
                        UiAction::ToggleMavenProfile(prof.clone()),
                    ));
                }
                *y += row_h + 1.0;
            }
        }
    }

    // 5. Child Modules
    if !proj.modules.is_empty() {
        let mods_key = format!("mods:{p_str}");
        let mods_exp = ws.maven.is_expanded(&mods_key);
        let mods_title = format!("Modules ({})", proj.modules.len());
        draw_maven_tree_row(
            layer,
            shaper,
            theme,
            ui_style,
            x,
            *y,
            w,
            row_h,
            sec_indent,
            list_top,
            max_y,
            Some(mods_exp),
            VectorIcon::ProjectFolder,
            Rgba::from_hex(0xF97316, 0.9),
            &mods_title,
            theme.fg_primary,
            None,
            hud,
            Some(UiAction::ToggleMavenNode(mods_key)),
            out,
        );
        *y += row_h + 1.0;
        if mods_exp {
            for child in &proj.modules {
                if *y > max_y {
                    return;
                }
                render_maven_project_tree(
                    ws,
                    child,
                    depth + 1,
                    theme,
                    shaper,
                    ui_style,
                    ui_bold,
                    small_style,
                    x,
                    list_top,
                    y,
                    max_y,
                    w,
                    row_h,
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
    max_y: f32,
    panel_w: f32,
    base_lh: f32,
    hud: &TelemetryHud,
    layer: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    let pad_x = panel_x + 8.0;
    let content_w = (panel_w - 17.0).max(96.0);
    let mut y = body_top + 8.0;

    // 1. Search Query Input Box + `Aa` Case-Sensitivity Toggle
    let box_h = (base_lh + 10.0).round().max(28.0);
    let aa_rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_bold,
        pad_x + content_w,
        y + 1.0,
        box_h - 2.0,
        "Aa",
        ws.project_search.case_sensitive,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleWorkspaceSearchCase,
        &mut out.hit_regions,
    ) - 5.0;

    let q_rect = Rect::new(pad_x, y, (aa_rx - pad_x).max(60.0), box_h);
    let q_focused = ws.project_search.active_field == SearchInputField::Query;
    layer.bg_quads.push(QuadInstance::rounded(
        q_rect.x,
        q_rect.y,
        q_rect.w,
        q_rect.h,
        5.0,
        theme.bg_input,
        1.0,
        if q_focused {
            theme.accent_border
        } else {
            theme.border_hairline
        },
    ));
    draw_icon(
        layer,
        VectorIcon::Search,
        q_rect.x + 8.0,
        (q_rect.y + (q_rect.h - 13.0) * 0.5).round(),
        13.0,
        if q_focused {
            theme.accent
        } else {
            theme.fg_muted
        },
    );
    let q_empty = ws.project_search.query.is_empty();
    let q_text = if q_empty {
        "全文搜索..."
    } else {
        ws.project_search.query.as_str()
    };
    let q_pen = shaper.shape_styled(
        q_text,
        ui_style,
        q_rect.x + 25.0,
        q_rect.y,
        q_rect.h,
        q_rect.x + 23.0,
        q_rect.x + q_rect.w - 6.0,
        TAB_SPACES,
        if q_empty {
            theme.fg_muted
        } else {
            theme.fg_primary
        },
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    if q_focused && hud.cursor_visible {
        let cx = if q_empty { q_rect.x + 25.0 } else { q_pen };
        if cx <= q_rect.x + q_rect.w - 5.0 {
            let ch = (q_rect.h - 10.0).max(12.0);
            layer.fg_quads.push(QuadInstance::solid(
                cx.round(),
                (q_rect.y + (q_rect.h - ch) * 0.5).round(),
                2.0,
                ch,
                theme.accent,
            ));
        }
    }
    out.hit_regions.push((
        q_rect,
        UiAction::FocusWorkspaceSearchField(SearchInputField::Query),
    ));
    y += box_h + 6.0;

    // 2. Replace Input Box + `全部替换` Action Pill
    let rep_rx = draw_pill_button(
        layer,
        shaper,
        theme,
        ui_style,
        pad_x + content_w,
        y + 1.0,
        box_h - 2.0,
        "全部替换",
        !ws.project_search.query.is_empty() && ws.project_search.total_matches > 0,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ReplaceAllInWorkspace,
        &mut out.hit_regions,
    ) - 5.0;

    let r_rect = Rect::new(pad_x, y, (rep_rx - pad_x).max(60.0), box_h);
    let r_focused = ws.project_search.active_field == SearchInputField::Replace;
    layer.bg_quads.push(QuadInstance::rounded(
        r_rect.x,
        r_rect.y,
        r_rect.w,
        r_rect.h,
        5.0,
        theme.bg_input,
        1.0,
        if r_focused {
            theme.accent_border
        } else {
            theme.border_hairline
        },
    ));
    let r_empty = ws.project_search.replace_text.is_empty();
    let r_text = if r_empty {
        "替换为..."
    } else {
        ws.project_search.replace_text.as_str()
    };
    let r_pen = shaper.shape_styled(
        r_text,
        ui_style,
        r_rect.x + 10.0,
        r_rect.y,
        r_rect.h,
        r_rect.x + 8.0,
        r_rect.x + r_rect.w - 6.0,
        TAB_SPACES,
        if r_empty {
            theme.fg_muted
        } else {
            theme.fg_primary
        },
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    if r_focused && hud.cursor_visible {
        let cx = if r_empty { r_rect.x + 10.0 } else { r_pen };
        if cx <= r_rect.x + r_rect.w - 5.0 {
            let ch = (r_rect.h - 10.0).max(12.0);
            layer.fg_quads.push(QuadInstance::solid(
                cx.round(),
                (r_rect.y + (r_rect.h - ch) * 0.5).round(),
                2.0,
                ch,
                theme.accent,
            ));
        }
    }
    out.hit_regions.push((
        r_rect,
        UiAction::FocusWorkspaceSearchField(SearchInputField::Replace),
    ));
    y += box_h + 6.0;

    // 3. Summary Header
    let summary_raw = if ws.project_search.searching {
        "正在检索项目文本...".to_string()
    } else if ws.project_search.query.is_empty() {
        let proj_n = ws.file_tree.projects().len();
        let files_n = ws.file_tree.multi_project_files().len();
        format!("已索引 {proj_n} 个项目 · {files_n} 个文件")
    } else if ws.project_search.total_matches == 0 {
        "未找到匹配结果".to_string()
    } else {
        format!(
            "{} 处匹配 (分布在 {} 个文件)",
            ws.project_search.total_matches, ws.project_search.files_matched
        )
    };
    let summary_fit = fit_text_ellipsis(shaper, &summary_raw, ui_style, content_w - 4.0);
    shaper.shape_styled(
        &summary_fit,
        ui_style,
        pad_x + 2.0,
        y,
        base_lh,
        pad_x,
        pad_x + content_w,
        TAB_SPACES,
        theme.fg_muted,
        &mut layer.mono_glyphs,
        &mut layer.color_glyphs,
    );
    y += base_lh + 6.0;

    layer.bg_quads.push(QuadInstance::solid(
        panel_x + 6.0,
        y - 2.0,
        panel_w - 13.0,
        1.0,
        theme.border_hairline,
    ));

    // 4. Scrollable Search Results List
    let results_top = y + 2.0;
    let item_h = (base_lh * 2.18).round().max(44.0);
    let mono_preview = TextStyle::mono((base_lh * 0.58).clamp(11.0, 14.5));
    let mut ry = results_top - ws.project_search.scroll_y_px;

    for hit in &ws.project_search.hits {
        if ry + item_h < results_top {
            ry += item_h + 3.0;
            continue;
        }
        if ry > max_y - 4.0 {
            break;
        }

        let item_r = Rect::new(pad_x - 2.0, ry, content_w + 4.0, item_h);
        let hov = hud.mouse_y >= results_top && item_r.contains(hud.mouse_x, hud.mouse_y);
        if hov {
            layer.bg_quads.push(QuadInstance::rounded(
                item_r.x,
                item_r.y,
                item_r.w,
                item_r.h,
                5.0,
                theme.bg_hover,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        if item_r.y >= results_top - item_h * 0.6 {
            let fkind = classify_file_icon(&hit.file_path);
            draw_icon(
                layer,
                VectorIcon::FileType(fkind),
                item_r.x + 6.0,
                item_r.y + 4.0,
                13.0,
                theme.accent,
            );

            let line_tag = format!(":{}", hit.row + 1);
            let tag_w =
                shaper.x_offset_for_styled_byte(&line_tag, ui_style, line_tag.len(), TAB_SPACES);
            let tag_x = item_r.x + item_r.w - tag_w - 6.0;
            if item_r.y >= results_top - 4.0 {
                shaper.shape_styled(
                    &line_tag,
                    ui_style,
                    tag_x,
                    item_r.y + 2.0,
                    base_lh,
                    item_r.x + 24.0,
                    item_r.x + item_r.w - 4.0,
                    TAB_SPACES,
                    theme.fg_muted,
                    &mut layer.mono_glyphs,
                    &mut layer.color_glyphs,
                );

                let file_fit = fit_text_ellipsis(
                    shaper,
                    &hit.display_rel,
                    ui_bold,
                    (tag_x - (item_r.x + 23.0) - 4.0).max(24.0),
                );
                shaper.shape_styled(
                    &file_fit,
                    ui_bold,
                    item_r.x + 23.0,
                    item_r.y + 2.0,
                    base_lh,
                    item_r.x + 22.0,
                    tag_x - 2.0,
                    TAB_SPACES,
                    if hov {
                        theme.accent
                    } else {
                        theme.fg_primary
                    },
                    &mut layer.mono_glyphs,
                    &mut layer.color_glyphs,
                );
            }

            // Highlighted match span inside preview line
            let prev_x = item_r.x + 12.0;
            let prev_y = item_r.y + 2.0 + base_lh;
            let prev_max_x = item_r.x + item_r.w - 6.0;
            if prev_y >= results_top - 4.0 {
                let mr = &hit.preview_match_range;
                if mr.end <= hit.preview.len() && mr.start < mr.end {
                    let ms_x = prev_x
                        + shaper.x_offset_for_styled_byte(
                            &hit.preview,
                            mono_preview,
                            mr.start,
                            TAB_SPACES,
                        );
                    let me_x = prev_x
                        + shaper.x_offset_for_styled_byte(
                            &hit.preview,
                            mono_preview,
                            mr.end,
                            TAB_SPACES,
                        );
                    let hs = ms_x.max(prev_x);
                    let he = me_x.min(prev_max_x);
                    if he > hs {
                        layer.bg_quads.push(QuadInstance::rounded(
                            hs - 1.0,
                            prev_y + 1.0,
                            he - hs + 2.0,
                            (base_lh - 2.0).max(12.0),
                            3.0,
                            Rgba::from_hex(0xF59E0B, 0.30),
                            0.0,
                            Rgba::TRANSPARENT,
                        ));
                    }
                }
                shaper.shape_styled(
                    &hit.preview,
                    mono_preview,
                    prev_x,
                    prev_y,
                    base_lh,
                    prev_x - 2.0,
                    prev_max_x,
                    TAB_SPACES,
                    theme.fg_secondary,
                    &mut layer.mono_glyphs,
                    &mut layer.color_glyphs,
                );
            }
        }

        if item_r.y + item_r.h > results_top {
            let hy = item_r.y.max(results_top);
            let hh = (item_r.y + item_r.h - hy).max(0.0);
            out.hit_regions.push((
                Rect::new(item_r.x, hy, item_r.w, hh),
                UiAction::JumpToWorkspaceSearchHit {
                    path: hit.file_path.clone(),
                    row: hit.row,
                    byte_range: hit.file_byte_range.clone(),
                },
            ));
        }

        ry += item_h + 3.0;
    }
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
            "外部终端",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::OpenNativeTerminal(None),
            &mut out.hit_regions,
        ) - 6.0;

        right_ctrl_x = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_style,
            right_ctrl_x,
            btn_y,
            btn_h,
            "清屏",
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
            "重启",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::RestartTerminalShell,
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
        if right_ctrl_x - tx > 90.0 {
            let env = &ws.terminal.env;
            let status_dot = if ws.terminal.is_alive() {
                "●"
            } else {
                "○"
            };
            let badge = fit_text_ellipsis(
                shaper,
                &format!(
                    "{status_dot} {} · {}",
                    env.shell_label,
                    short_dir(&ws.terminal.current_cwd)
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
                if ws.terminal.is_alive() {
                    theme.success
                } else {
                    theme.fg_muted
                },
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

fn vt100_color_to_rgba(color: vt100::Color, default_rgba: Rgba, bold_bright: bool) -> Rgba {
    const ANSI_16: [u32; 16] = [
        0x1E2430, // 0 black
        0xF87171, // 1 red
        0x34D399, // 2 green
        0xFBBF24, // 3 yellow
        0x60A5FA, // 4 blue
        0xC084FC, // 5 magenta
        0x22D3EE, // 6 cyan
        0xCBD5E1, // 7 white
        0x64748B, // 8 bright black
        0xFCA5A5, // 9 bright red
        0x6EE7B7, // 10 bright green
        0xFDE68A, // 11 bright yellow
        0x93C5FD, // 12 bright blue
        0xD8B4FE, // 13 bright magenta
        0x67E8F9, // 14 bright cyan
        0xF8FAFC, // 15 bright white
    ];
    match color {
        vt100::Color::Default => default_rgba,
        vt100::Color::Idx(idx) => {
            let i = if bold_bright && idx < 8 {
                (idx + 8) as usize
            } else {
                idx as usize
            };
            if i < 16 {
                Rgba::from_hex(ANSI_16[i], 1.0)
            } else if i < 232 {
                let c = i - 16;
                let r = c / 36;
                let g = (c % 36) / 6;
                let b = c % 6;
                let level = |v: usize| -> u8 {
                    if v == 0 {
                        0
                    } else {
                        (55 + v * 40) as u8
                    }
                };
                Rgba::from_srgb8(level(r), level(g), level(b), 1.0)
            } else {
                let v = (8 + (i - 232) * 10) as u8;
                Rgba::from_srgb8(v, v, v, 1.0)
            }
        }
        vt100::Color::Rgb(r, g, b) => Rgba::from_srgb8(r, g, b, 1.0),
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
    let default_bg = Rgba::from_hex(0x0E121A, 1.0);
    let default_fg = theme.fg_primary;
    let mono_px = (base_lh * 0.62).clamp(11.5, 16.0);
    let base_mono = TextStyle::mono(mono_px);
    let tm = shaper.style_metrics(base_mono);
    let line_h = tm.line_height_px.max(15.0);
    let cell_w = tm.cell_width_px.max(6.0);
    let pad_x = 10.0;
    let pad_y = 5.0;

    // Subtle focus accent bar along the left edge when PTY receives keyboard input
    if ws.terminal.input_focused {
        layer.fg_quads.push(QuadInstance::solid(
            area.x,
            area.y,
            2.0,
            area.h,
            theme.accent,
        ));
    }

    let rendered = ws.terminal.with_screen(|screen| {
        let (rows_nz, cols_nz) = screen.size();
        let rows = rows_nz.get();
        let cols = cols_nz.get();
        let max_rows = ((area.h - pad_y * 2.0) / line_h).floor().max(1.0) as u16;
        let vis_rows = rows.min(max_rows);
        let mut run_text = String::with_capacity(cols as usize);

        for r in 0..vis_rows {
            let ry = area.y + pad_y + (r as f32) * line_h;
            let mut c = 0u16;
            while c < cols {
                let Some(cell) = screen.cell(r, c) else {
                    c += 1;
                    continue;
                };
                if cell.is_wide_continuation() {
                    c += 1;
                    continue;
                }
                let inv = cell.inverse();
                let bold = cell.bold();
                let dim = cell.dim();
                let italic = cell.italic();
                let underline = cell.underline();
                let raw_fg = vt100_color_to_rgba(cell.fgcolor(), default_fg, bold);
                let raw_bg = vt100_color_to_rgba(cell.bgcolor(), default_bg, false);
                let (mut fg, bg) = if inv { (raw_bg, raw_fg) } else { (raw_fg, raw_bg) };
                if dim {
                    fg.0[3] *= 0.6;
                }
                let has_custom_bg = inv || !matches!(cell.bgcolor(), vt100::Color::Default);
                let start_c = c;
                run_text.clear();

                // Batch contiguous cells sharing identical visual attributes into one draw run
                loop {
                    let Some(cur) = screen.cell(r, c) else {
                        c += 1;
                        break;
                    };
                    if cur.is_wide_continuation() {
                        c += 1;
                        continue;
                    }
                    let same_attr = cur.inverse() == inv
                        && cur.bold() == bold
                        && cur.dim() == dim
                        && cur.italic() == italic
                        && cur.underline() == underline
                        && cur.fgcolor() == cell.fgcolor()
                        && cur.bgcolor() == cell.bgcolor();
                    if !same_attr {
                        break;
                    }
                    let ch_str = cur.contents();
                    if ch_str.is_empty() {
                        run_text.push(' ');
                    } else {
                        run_text.push_str(ch_str);
                    }
                    c += if cur.is_wide() { 2 } else { 1 };
                    if c >= cols {
                        break;
                    }
                }

                let span_cells = c.saturating_sub(start_c) as f32;
                let rx = area.x + pad_x + (start_c as f32) * cell_w;
                let rw = span_cells * cell_w;

                if has_custom_bg && rw > 0.0 {
                    layer.bg_quads.push(QuadInstance::solid(rx, ry, rw, line_h, bg));
                }
                if !run_text.chars().all(|ch| ch == ' ') {
                    let st = TextStyle {
                        family: onetext_gpu::FontFamily::Mono,
                        font_size_px: mono_px,
                        bold,
                        italic,
                    };
                    shaper.shape_styled(
                        &run_text,
                        st,
                        rx,
                        ry,
                        line_h,
                        area.x,
                        area.x + area.w - 4.0,
                        TAB_SPACES,
                        fg,
                        &mut layer.mono_glyphs,
                        &mut layer.color_glyphs,
                    );
                }
                if underline && rw > 0.0 {
                    layer.fg_quads.push(QuadInstance::solid(
                        rx,
                        ry + line_h - 2.0,
                        rw,
                        1.0,
                        fg,
                    ));
                }
            }
        }

        // Terminal cursor
        if !screen.hide_cursor() && ws.terminal.scroll_offset_lines == 0 && ws.terminal.is_alive() {
            let (cur_r, cur_c) = screen.cursor_position();
            if cur_r < vis_rows && cur_c < cols {
                let cx = area.x + pad_x + (cur_c as f32) * cell_w;
                let cy = area.y + pad_y + (cur_r as f32) * line_h;
                if ws.terminal.input_focused {
                    if hud.cursor_visible {
                        layer.fg_quads.push(QuadInstance::solid(
                            cx,
                            cy + 1.0,
                            cell_w.max(2.0),
                            (line_h - 2.0).max(8.0),
                            Rgba::from_hex(0x60A5FA, 0.55),
                        ));
                    }
                } else {
                    layer.fg_quads.push(QuadInstance::rounded(
                        cx,
                        cy + 1.0,
                        cell_w.max(4.0),
                        (line_h - 2.0).max(8.0),
                        1.0,
                        Rgba::TRANSPARENT,
                        1.0,
                        Rgba::from_hex(0x60A5FA, 0.65),
                    ));
                }
            }
        }
    });

    // Click anywhere inside the terminal body to focus the live PTY shell
    out.hit_regions.push((area, UiAction::FocusTerminalInput));

    // Scrollback indicator pill when viewing history
    if ws.terminal.scroll_offset_lines > 0 {
        let lbl = format!("↑ {} 行", ws.terminal.scroll_offset_lines);
        let tw = shaper.x_offset_for_styled_byte(&lbl, ui_style, lbl.len(), TAB_SPACES);
        let pw = (tw + 16.0).round();
        let px = area.x + area.w - pw - 12.0;
        let py = area.y + 8.0;
        layer.fg_quads.push(QuadInstance::rounded(
            px,
            py,
            pw,
            20.0,
            10.0,
            Rgba::from_hex(0x1E293B, 0.92),
            1.0,
            theme.accent_border,
        ));
        shaper.shape_styled(
            &lbl,
            ui_style,
            px + 8.0,
            py,
            20.0,
            px,
            px + pw,
            TAB_SPACES,
            theme.accent,
            &mut layer.fg_mono_glyphs,
            &mut layer.color_glyphs,
        );
    }

    // Banner when shell failed to spawn or exited
    if rendered.is_none() || !ws.terminal.is_alive() {
        let msg = ws
            .terminal
            .last_error
            .as_deref()
            .unwrap_or("Shell 会话已退出");
        let bw = 340.0f32.min((area.w - 24.0).max(160.0));
        let bx = area.x + (area.w - bw) * 0.5;
        let by = area.y + (area.h - 62.0) * 0.5;
        layer.fg_quads.push(QuadInstance::rounded(
            bx,
            by,
            bw,
            62.0,
            8.0,
            Rgba::from_hex(0x161B26, 0.96),
            1.0,
            theme.border_hairline,
        ));
        let fitted = fit_text_ellipsis(shaper, msg, ui_style, bw - 20.0);
        shaper.shape_styled(
            &fitted,
            ui_style,
            bx + 12.0,
            by + 8.0,
            20.0,
            bx,
            bx + bw - 8.0,
            TAB_SPACES,
            theme.fg_secondary,
            &mut layer.fg_mono_glyphs,
            &mut layer.color_glyphs,
        );
        let _ = draw_pill_button(
            layer,
            shaper,
            theme,
            ui_bold,
            bx + bw - 12.0,
            by + 33.0,
            22.0,
            "重启 Shell",
            true,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::RestartTerminalShell,
            &mut out.hit_regions,
        );
    }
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

/// Live Document Outline Panel (`onetext.outline`):
/// Renders hierarchical Markdown headings (`H1..H6`) or code declarations (`fn`, `struct`, `impl`, `class`, `def`),
/// highlights the active section containing the cursor, and jumps on click!
#[allow(clippy::too_many_arguments)]
fn render_outline_left_panel(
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
    let pad_x = panel_x + 8.0;
    let content_w = (panel_w - 17.0).max(88.0);

    let Some(doc) = ws.active_doc() else {
        return;
    };

    let items = extract_document_outline(doc);
    if items.is_empty() {
        let hint = if doc.is_markdown() {
            "当前文档暂无标题 (输入 # 一级标题 生成大纲)"
        } else if doc.is_text_editable() {
            "当前文件暂未检出结构化函数或章节"
        } else {
            "当前标签页不支持文档大纲"
        };
        let fit = fit_text_ellipsis(shaper, hint, ui_style, content_w - 8.0);
        shaper.shape_styled(
            &fit,
            ui_style,
            pad_x + 4.0,
            body_top + 12.0,
            base_lh,
            pad_x,
            pad_x + content_w,
            TAB_SPACES,
            theme.fg_muted,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );
        return;
    }

    let cursor_row = doc.primary_head_point().row;
    let active_idx = active_outline_index(&items, cursor_row);
    let row_h = (base_lh * 1.24).round().max(25.0);
    let badge_mono = TextStyle::mono((base_lh * 0.54).clamp(10.0, 13.0));
    let mut y = body_top + 6.0 - ws.left_panel_scroll_y_px;

    for (idx, item) in items.iter().enumerate() {
        if y + row_h < body_top {
            y += row_h + 2.0;
            continue;
        }
        if y > max_y - 4.0 {
            break;
        }

        let r = Rect::new(pad_x - 2.0, y, content_w + 4.0, row_h);
        let hov = hud.mouse_y >= body_top && r.contains(hud.mouse_x, hud.mouse_y);
        let is_cur = active_idx == Some(idx);

        if is_cur || hov {
            layer.bg_quads.push(QuadInstance::rounded(
                r.x,
                r.y,
                r.w,
                r.h,
                5.0,
                if is_cur {
                    theme.bg_selected
                } else {
                    theme.bg_hover
                },
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        if is_cur {
            layer.fg_quads.push(QuadInstance::rounded(
                r.x + 1.0,
                r.y + 5.0,
                2.5,
                (r.h - 10.0).max(8.0),
                1.2,
                theme.accent,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        let indent = ((item.level.saturating_sub(1)).min(5) as f32) * 11.0;
        let bx = r.x + 8.0 + indent;

        let badge_w =
            shaper.x_offset_for_styled_byte(item.badge, badge_mono, item.badge.len(), TAB_SPACES)
                + 10.0;
        let badge_h = (row_h - 8.0).clamp(15.0, 20.0);
        let badge_y = (r.y + (row_h - badge_h) * 0.5).round();
        let badge_col = match item.badge {
            "H1" | "struct" | "class" | "trait" | "iface" => theme.accent,
            "H2" | "impl" | "enum" | "mod" => theme.success,
            "fn" | "def" => theme.warning,
            _ => theme.fg_muted,
        };

        layer.bg_quads.push(QuadInstance::rounded(
            bx,
            badge_y,
            badge_w,
            badge_h,
            4.0,
            badge_col.with_alpha(0.15),
            0.0,
            Rgba::TRANSPARENT,
        ));
        shaper.shape_styled(
            item.badge,
            badge_mono,
            bx + 5.0,
            badge_y,
            badge_h,
            bx,
            bx + badge_w,
            TAB_SPACES,
            badge_col,
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );

        let tx = bx + badge_w + 7.0;
        let line_lbl = format!(":{}", item.row + 1);
        let lw = shaper.x_offset_for_styled_byte(&line_lbl, ui_style, line_lbl.len(), TAB_SPACES);
        let rx_limit = (r.x + r.w - lw - 10.0).max(tx + 24.0);

        let title_style = if item.level == 1 || is_cur {
            ui_bold
        } else {
            ui_style
        };
        let title_fit = fit_text_ellipsis(shaper, &item.title, title_style, rx_limit - tx);
        shaper.shape_styled(
            &title_fit,
            title_style,
            tx,
            r.y,
            r.h,
            tx - 1.0,
            rx_limit,
            TAB_SPACES,
            if is_cur {
                theme.accent
            } else if item.level == 1 {
                theme.fg_primary
            } else {
                theme.fg_secondary
            },
            &mut layer.mono_glyphs,
            &mut layer.color_glyphs,
        );

        if r.x + r.w - lw - 6.0 > tx + 20.0 {
            shaper.shape_styled(
                &line_lbl,
                ui_style,
                r.x + r.w - lw - 6.0,
                r.y,
                r.h,
                rx_limit,
                r.x + r.w - 4.0,
                TAB_SPACES,
                theme.fg_muted,
                &mut layer.mono_glyphs,
                &mut layer.color_glyphs,
            );
        }

        if r.y + r.h > body_top {
            let hy = r.y.max(body_top);
            let hh = (r.y + r.h - hy).max(0.0);
            out.hit_regions.push((
                Rect::new(r.x, hy, r.w, hh),
                UiAction::JumpToOutlineOffset {
                    row: item.row,
                    byte_offset: item.byte_offset,
                },
            ));
        }

        y += row_h + 2.0;
    }
}
