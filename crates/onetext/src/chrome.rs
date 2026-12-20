//! Top Application Title/Tab Bar (Brand Menu Dropdown, Vector Quick Icons, Typed Tabs, View Mode Pills)
//! and Bottom Telemetry Status Bar.

use std::fmt::Write;
use std::path::Path;

use onetext_display_map::MarkdownViewMode;
use onetext_gpu::{
    GpuRenderer, ImageDraw, ImageInstance, QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle,
};
use onetext_workspace::{
    CollabConnectionStatus, DockSlot, DocumentViewKind, FileIconKind, PeerRole, TAB_SPACES,
    Workspace, classify_file_icon, format_file_size,
};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{
    AppOverlayMenu, ContextTarget, FrameUiOutput, Rect, TelemetryHud, UiAction, draw_icon_button,
    draw_pill_button,
};

#[allow(clippy::too_many_arguments)]
pub fn render_top_tab_bar(
    ws: &Workspace,
    theme: &Theme,
    renderer: &mut GpuRenderer,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold_style: TextStyle,
    vw: f32,
    tab_bar_h: f32,
    hud: &TelemetryHud,
    chrome: &mut RenderLayer,
    out: &mut FrameUiOutput,
) {
    chrome
        .bg_quads
        .push(QuadInstance::solid(0.0, 0.0, vw, tab_bar_h, theme.bg_titlebar));
    chrome.bg_quads.push(QuadInstance::solid(
        0.0,
        tab_bar_h - 1.0,
        vw,
        1.0,
        theme.border_hairline,
    ));

    let btn_y = 5.0;
    let btn_h = (tab_bar_h - 10.0).max(22.0);

    // 1. Top-Left Brand App Menu Dropdown `[BrandMark ▾]`
    let app_btn = Rect::new(6.0, btn_y, 42.0, btn_h);
    let app_menu_open = matches!(hud.overlay_menu, AppOverlayMenu::AppMenu { .. });
    let app_hov = app_btn.contains(hud.mouse_x, hud.mouse_y);
    chrome.bg_quads.push(QuadInstance::rounded(
        app_btn.x,
        app_btn.y,
        app_btn.w,
        app_btn.h,
        6.0,
        if app_menu_open {
            theme.accent_bg
        } else if app_hov {
            theme.bg_hover
        } else {
            Rgba::from_hex(0x1A202E, 0.85)
        },
        1.0,
        if app_menu_open {
            theme.accent_border
        } else {
            theme.border_hairline
        },
    ));
    let logo_sz = (btn_h - 6.0).clamp(16.0, 20.0);
    let logo_y = (app_btn.y + (app_btn.h - logo_sz) * 0.5).round();
    const BRAND_ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/onetext-64.png");
    if let Some(brand_tex) =
        renderer.ensure_embedded_png_loaded("::embedded::onetext_brand_64", BRAND_ICON_PNG)
    {
        chrome.images.push(ImageDraw {
            texture_id: brand_tex.texture_id,
            instance: ImageInstance::new(
                [app_btn.x + 5.0, logo_y, logo_sz, logo_sz],
                [0.0, 0.0, 1.0, 1.0],
                4.0,
                1.0,
            ),
        });
    }
    draw_icon(
        chrome,
        VectorIcon::ChevronDown,
        app_btn.x + 26.0,
        (app_btn.y + (app_btn.h - 12.0) * 0.5).round(),
        12.0,
        if app_menu_open || app_hov {
            theme.fg_primary
        } else {
            theme.fg_secondary
        },
    );
    out.hit_regions.push((app_btn, UiAction::ToggleAppMenu));

    // 2. Quick Vector Toolbar Icons (`[◧]` Sidebar Toggle + `[🔍]` Quick File Search)
    let sb_btn = Rect::new(app_btn.x + app_btn.w + 4.0, btn_y, btn_h + 2.0, btn_h);
    draw_icon_button(
        chrome,
        theme,
        sb_btn,
        VectorIcon::SidebarPanel,
        ws.sidebar_visible,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleSidebar,
        &mut out.hit_regions,
    );

    let search_btn = Rect::new(sb_btn.x + sb_btn.w + 2.0, btn_y, btn_h + 2.0, btn_h);
    draw_icon_button(
        chrome,
        theme,
        search_btn,
        VectorIcon::Search,
        false,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::OpenFuzzyFinder,
        &mut out.hit_regions,
    );

    // Subtle vertical separator before Tabs
    let sep_x = search_btn.x + search_btn.w + 5.0;
    chrome.bg_quads.push(QuadInstance::solid(
        sep_x,
        8.0,
        1.0,
        (tab_bar_h - 16.0).max(8.0),
        theme.border_hairline,
    ));

    // 3. Right-side Quick Controls (Right Auxiliary Dock + Bottom Panel Dock + Split Columns + Markdown Mode Pills)
    let mut right_cursor_x = vw - 8.0;
    let active_is_md = ws.active_doc().is_some_and(|d| d.is_markdown());
    let active_md_mode = ws
        .active_doc()
        .map_or(MarkdownViewMode::LiveBlock, |d| d.md_view_mode);
    let active_md_reveal = ws
        .active_doc()
        .is_some_and(|d| d.md_reveal_active_line_syntax);

    if ws.extensions.has_panels_in_slot(DockSlot::RightAuxiliary) {
        let right_dock_btn = Rect::new(right_cursor_x - (btn_h + 2.0), btn_y, btn_h + 2.0, btn_h);
        draw_icon_button(
            chrome,
            theme,
            right_dock_btn,
            VectorIcon::RightDockPanel,
            ws.docks.right_visible,
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::ToggleRightDock,
            &mut out.hit_regions,
        );
        right_cursor_x = right_dock_btn.x - 2.0;
    }

    if ws.extensions.has_panels_in_slot(DockSlot::BottomPanel) {
        let bottom_dock_btn = Rect::new(right_cursor_x - (btn_h + 2.0), btn_y, btn_h + 2.0, btn_h);
        draw_icon_button(
            chrome,
            theme,
            bottom_dock_btn,
            VectorIcon::Terminal,
            ws.docks.bottom_visible,
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::ToggleBottomDock,
            &mut out.hit_regions,
        );
        right_cursor_x = bottom_dock_btn.x - 2.0;
    }

    let split_btn = Rect::new(right_cursor_x - (btn_h + 4.0), btn_y, btn_h + 4.0, btn_h);
    draw_icon_button(
        chrome,
        theme,
        split_btn,
        VectorIcon::SplitColumns,
        ws.panes.len() > 1 && active_md_mode != MarkdownViewMode::SplitSync,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::ToggleSplitPane,
        &mut out.hit_regions,
    );
    right_cursor_x = split_btn.x - 6.0;

    if ws.active_doc().is_some_and(|d| d.is_text_editable()) {
        // M3 Real-Time Collaboration Status Pill (with crisp SDF status dot when active)
        let (collab_label, collab_active, dot_hex) = match ws.active_doc().and_then(|d| d.collab.as_ref()) {
            None => ("协作".to_string(), false, None),
            Some(c) => {
                let knocks = c.pending_knocks.len();
                let knock_suffix = if knocks > 0 {
                    format!(" · +{knocks}")
                } else {
                    String::new()
                };
                match &c.status {
                    CollabConnectionStatus::Connected => {
                        let role_sfx = if c.role == PeerRole::Viewer { " 只读" } else { "" };
                        (
                            format!("协作 · {}{role_sfx}{knock_suffix}", c.online_count()),
                            true,
                            Some(if knocks > 0 { 0xF87171 } else { 0x34D399 }),
                        )
                    }
                    CollabConnectionStatus::WaitingApproval => {
                        ("等待审批".to_string(), true, Some(0x38BDF8))
                    }
                    CollabConnectionStatus::Offline { pending_ops } => (
                        format!("离线({pending_ops})"),
                        true,
                        Some(0xFBBF24),
                    ),
                    CollabConnectionStatus::Reconnecting { .. } => {
                        ("重连中".to_string(), true, Some(0xFBBF24))
                    }
                    CollabConnectionStatus::Connecting => {
                        ("连接中".to_string(), true, Some(0x38BDF8))
                    }
                    CollabConnectionStatus::Rejected(_) | CollabConnectionStatus::Closed(_) => {
                        ("已断开".to_string(), true, Some(0xF87171))
                    }
                }
            }
        };
        let pill_style = if collab_active { ui_bold_style } else { ui_style };
        if let Some(dhex) = dot_hex {
            let text_w =
                shaper.x_offset_for_styled_byte(&collab_label, pill_style, collab_label.len(), TAB_SPACES);
            let pw = (text_w + 30.0).ceil();
            let px = right_cursor_x - pw;
            let rect = Rect::new(px, btn_y, pw, btn_h);
            let hov = rect.contains(hud.mouse_x, hud.mouse_y);
            let bg = if hov {
                Rgba::from_hex(dhex, 0.24)
            } else {
                Rgba::from_hex(dhex, 0.14)
            };
            let border = Rgba::from_hex(dhex, 0.55);
            chrome.bg_quads.push(QuadInstance::rounded(
                px, btn_y, pw, btn_h, 6.0, bg, 1.0, border,
            ));
            chrome.fg_quads.push(QuadInstance::rounded(
                px + 8.0,
                btn_y + (btn_h - 7.0) * 0.5,
                7.0,
                7.0,
                3.5,
                Rgba::from_hex(dhex, 1.0),
                0.0,
                Rgba::TRANSPARENT,
            ));
            shaper.shape_styled(
                &collab_label,
                pill_style,
                px + 20.0,
                btn_y,
                btn_h,
                px,
                px + pw - 6.0,
                TAB_SPACES,
                theme.fg_primary,
                &mut chrome.fg_mono_glyphs,
                &mut chrome.color_glyphs,
            );
            out.hit_regions.push((rect, UiAction::OpenCollabModal));
            right_cursor_x = px - 6.0;
        } else {
            right_cursor_x = draw_pill_button(
                chrome,
                shaper,
                theme,
                pill_style,
                right_cursor_x,
                btn_y,
                btn_h,
                &collab_label,
                false,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::OpenCollabModal,
                &mut out.hit_regions,
            ) - 6.0;
        }

        right_cursor_x = draw_pill_button(
            chrome,
            shaper,
            theme,
            ui_style,
            right_cursor_x,
            btn_y,
            btn_h,
            "自动换行",
            ws.soft_wrap,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::ToggleSoftWrap,
            &mut out.hit_regions,
        ) - 6.0;
    }

    if active_is_md {
        if active_md_mode != MarkdownViewMode::RawSource {
            right_cursor_x = draw_pill_button(
                chrome,
                shaper,
                theme,
                ui_style,
                right_cursor_x,
                btn_y,
                btn_h,
                "语法浮现",
                active_md_reveal,
                hud.mouse_x,
                hud.mouse_y,
                UiAction::ToggleMdSyntaxReveal,
                &mut out.hit_regions,
            ) - 6.0;
        }

        right_cursor_x = draw_pill_button(
            chrome,
            shaper,
            theme,
            ui_bold_style,
            right_cursor_x,
            btn_y,
            btn_h,
            active_md_mode.badge_label(),
            true,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::CycleMarkdownMode,
            &mut out.hit_regions,
        ) - 8.0;
    }

    // 4. Typed Document Tabs (with File-Type Vector Icons & Right-Click Context Target)
    let active_doc_id = ws.active_doc_id();
    let mut tab_x = sep_x + 7.0;
    for &tab_id in &ws.tabs {
        if tab_x + 86.0 > right_cursor_x {
            break;
        }
        let (title, dirty, tab_icon) = ws.doc(tab_id).map_or_else(
            || {
                (
                    "untitled".to_string(),
                    false,
                    VectorIcon::FileType(FileIconKind::PlainText),
                )
            },
            |d| {
                let icon = match &d.view_kind {
                    DocumentViewKind::PluginDetail { .. } => VectorIcon::Extensions,
                    _ => {
                        let kind = match d.file_path.as_deref() {
                            Some(p) => classify_file_icon(p),
                            None if d.is_markdown() => FileIconKind::Markdown,
                            None => FileIconKind::PlainText,
                        };
                        VectorIcon::FileType(kind)
                    }
                };
                (d.title.clone(), d.dirty, icon)
            },
        );
        let is_active = tab_id == active_doc_id;
        let text_w = shaper.x_offset_for_styled_byte(&title, ui_style, title.len(), TAB_SPACES);
        let tab_w = (text_w + 52.0).clamp(98.0, 224.0);
        let tab_rect = Rect::new(tab_x, 4.0, tab_w, tab_bar_h - 5.0);
        let hovered = tab_rect.contains(hud.mouse_x, hud.mouse_y);

        chrome.bg_quads.push(QuadInstance::rounded(
            tab_rect.x,
            tab_rect.y,
            tab_rect.w,
            tab_rect.h,
            6.0,
            if is_active {
                theme.bg_canvas
            } else if hovered {
                theme.bg_hover
            } else {
                Rgba::from_hex(0x161B26, 0.55)
            },
            if is_active { 1.0 } else { 0.0 },
            theme.border_hairline,
        ));
        if is_active {
            chrome.fg_quads.push(QuadInstance::solid(
                tab_rect.x + 8.0,
                tab_rect.y,
                tab_rect.w - 16.0,
                2.0,
                theme.accent,
            ));
        }

        draw_icon(
            chrome,
            tab_icon,
            tab_rect.x + 8.0,
            (tab_rect.y + (tab_rect.h - 14.0) * 0.5).round(),
            14.0,
            theme.accent,
        );

        shaper.shape_styled(
            &title,
            if is_active { ui_bold_style } else { ui_style },
            tab_rect.x + 26.0,
            tab_rect.y,
            tab_rect.h,
            tab_rect.x + 24.0,
            tab_rect.x + tab_rect.w - 22.0,
            TAB_SPACES,
            if is_active {
                theme.fg_primary
            } else {
                theme.fg_secondary
            },
            &mut chrome.mono_glyphs,
            &mut chrome.color_glyphs,
        );

        out.hit_regions.push((tab_rect, UiAction::FocusTab(tab_id)));
        out.context_regions
            .push((tab_rect, ContextTarget::Tab(tab_id)));

        let close_rect = Rect::new(
            tab_rect.x + tab_rect.w - 21.0,
            tab_rect.y + ((tab_rect.h - 16.0) * 0.5).round(),
            16.0,
            16.0,
        );
        let close_hov = close_rect.contains(hud.mouse_x, hud.mouse_y);
        if dirty && !close_hov && !hovered {
            // Crisp VS Code-style 7px GPU SDF dirty indicator dot (never renders giant font `●`!)
            chrome.fg_quads.push(QuadInstance::rounded(
                (close_rect.x + 4.5).round(),
                (close_rect.y + 4.5).round(),
                7.0,
                7.0,
                3.5,
                theme.accent,
                0.0,
                Rgba::TRANSPARENT,
            ));
        } else if is_active || hovered {
            if close_hov {
                chrome.bg_quads.push(QuadInstance::rounded(
                    close_rect.x,
                    close_rect.y,
                    close_rect.w,
                    close_rect.h,
                    4.0,
                    theme.bg_hover,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
            draw_icon(
                chrome,
                VectorIcon::Close,
                close_rect.x + 2.0,
                close_rect.y + 2.0,
                12.0,
                if close_hov {
                    theme.fg_primary
                } else {
                    theme.fg_muted
                },
            );
        }
        out.hit_regions
            .push((close_rect, UiAction::CloseTab(tab_id)));

        tab_x += tab_w + 4.0;
    }

    // 5. `[+]` New Tab Vector Icon Button
    if tab_x + 28.0 <= right_cursor_x {
        let plus_rect = Rect::new(tab_x, btn_y, 26.0, btn_h);
        draw_icon_button(
            chrome,
            theme,
            plus_rect,
            VectorIcon::Plus,
            false,
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::NewUntitledTab,
            &mut out.hit_regions,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_bottom_status_bar(
    ws: &Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold_style: TextStyle,
    vw: f32,
    vh: f32,
    status_bar_h: f32,
    hud: &TelemetryHud,
    hud_scratch: &mut String,
    overlay: &mut RenderLayer,
) {
    let status_y = vh - status_bar_h;
    overlay.bg_quads.push(QuadInstance::solid(
        0.0,
        status_y,
        vw,
        status_bar_h,
        theme.bg_titlebar,
    ));
    overlay.bg_quads.push(QuadInstance::solid(
        0.0,
        status_y,
        vw,
        1.0,
        theme.border_hairline,
    ));

    let badge_end_x = shaper.shape_styled(
        " OneText ",
        ui_bold_style,
        6.0,
        status_y,
        status_bar_h,
        0.0,
        vw,
        TAB_SPACES,
        theme.accent,
        &mut overlay.mono_glyphs,
        &mut overlay.color_glyphs,
    );

    hud_scratch.clear();
    if let Some(doc) = ws.active_doc() {
        let sw_tag = if hud.software_renderer {
            "  |  CPU 软渲染"
        } else {
            ""
        };
        let notice_tag = ws.status_notice.as_deref().map_or_else(
            || sw_tag.to_string(),
            |n| format!("{sw_tag}  |  {n}"),
        );
        match &doc.view_kind {
            DocumentViewKind::TextEditor => {
                let pt = doc.primary_head_point();
                let cursors_len = doc.selections.len();
                let cursor_tag = if cursors_len > 1 {
                    format!(" ({cursors_len} 光标)")
                } else {
                    String::new()
                };
                let collab_tag = doc.collab.as_ref().map_or_else(String::new, |c| {
                    let e2ee = if c.e2ee_enabled { " · E2EE" } else { "" };
                    let follow = c
                        .follow_peer_id
                        .and_then(|pid| c.remote_peers.get(&pid))
                        .map_or_else(String::new, |p| format!(" · 跟随:{}", p.display_name));
                    format!("  |  协作:{}{e2ee}{follow}", c.role.display_label())
                });
                let _ = write!(
                    hud_scratch,
                    "|  {} [{}]  |  Ln {}, Col {}{}  |  {} lines  |  TTFF {:.1}ms  |  Frame {}us  |  Heap {:.1}MB{}{}",
                    doc.title,
                    doc.syntax.language().display_name(),
                    pt.row + 1,
                    pt.column + 1,
                    cursor_tag,
                    doc.buffer.line_count(),
                    hud.ttff_ms,
                    hud.last_frame_us,
                    hud.rss_mb,
                    collab_tag,
                    notice_tag,
                );
            }
            DocumentViewKind::ImagePreview {
                file_size_bytes,
                format_label,
                ..
            } => {
                let _ = write!(
                    hud_scratch,
                    "|  {} [{}]  |  {}  |  滚轮或 Ctrl+/- 缩放  |  Frame {}us  |  Heap {:.1}MB{}",
                    doc.title,
                    format_label,
                    format_file_size(*file_size_bytes),
                    hud.last_frame_us,
                    hud.rss_mb,
                    notice_tag,
                );
            }
            DocumentViewKind::UnsupportedFile {
                kind_label,
                file_size_bytes,
                ..
            } => {
                let _ = write!(
                    hud_scratch,
                    "|  {} [{}]  |  {}  |  已安全拦截非文本加载{}",
                    doc.title,
                    kind_label,
                    format_file_size(*file_size_bytes),
                    notice_tag,
                );
            }
            DocumentViewKind::PluginDetail { plugin_id } => {
                let _ = write!(
                    hud_scratch,
                    "|  {} ({})  |  Frame {}us  |  Heap {:.1}MB{}",
                    doc.title,
                    plugin_id,
                    hud.last_frame_us,
                    hud.rss_mb,
                    notice_tag,
                );
            }
        }
    }
    let _ = Path::new("");
    shaper.shape_styled(
        hud_scratch,
        ui_style,
        badge_end_x + 4.0,
        status_y,
        status_bar_h,
        0.0,
        vw - 8.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut overlay.mono_glyphs,
        &mut overlay.color_glyphs,
    );
}
