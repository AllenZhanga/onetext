//! Multi-Project Explorer Sidebar implementing `docs/UI_SPEC.md`:
//! - Minimalist `项目` header with vector action icons (`NewFile`, `FolderPlus`, `Plus` Add Project, `Sliders` Project Manager).
//! - Color-coded GPU vector icons for every file and directory.
//! - Hover quick-action triggers (`⋯` context menu trigger on files/folders, `×` detach on project roots).
//! - Full Right-Click [`ContextTarget`] hit-region registration.

use onetext_gpu::{QuadInstance, Rgba, SceneBatch, TextShaper, TextStyle};
use onetext_workspace::{TAB_SPACES, Workspace, WorkspaceModal, classify_file_icon};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{ContextTarget, FrameUiOutput, Rect, TelemetryHud, UiAction, draw_icon_button};

#[allow(clippy::too_many_arguments)]
pub fn render_sidebar(
    ws: &Workspace,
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
    let sb_rect = Rect::new(panel_x, main_y, panel_w, main_h);
    out.sidebar_rect = Some(sb_rect);
    // Register sidebar empty background for right-click (individual rows pushed later take precedence via `rev()`)
    out.context_regions
        .push((sb_rect, ContextTarget::SidebarEmpty));

    let sb = scene.push_layer(Some(sb_rect.to_scissor()));
    sb.bg_quads.push(QuadInstance::solid(
        sb_rect.x,
        sb_rect.y,
        sb_rect.w,
        sb_rect.h,
        theme.bg_sidebar,
    ));
    sb.fg_quads.push(QuadInstance::solid(
        sb_rect.x + sb_rect.w - 1.0,
        sb_rect.y,
        1.0,
        sb_rect.h,
        theme.border_hairline,
    ));

    // Clean Section Header: `项目` on left + 4 crisp vector icon buttons on right (Reference Image 2 style)
    let hdr_h = (base_lh + 12.0).round();
    let icon_btn_sz = (hdr_h - 8.0).clamp(22.0, 26.0);
    let btn_y = (main_y + (hdr_h - icon_btn_sz) * 0.5).round();
    let mut rx = panel_x + panel_w - 8.0;

    // 1. Project Manager / Recent Cache (`Sliders` icon from Reference Image 2)
    rx -= icon_btn_sz;
    draw_icon_button(
        sb,
        theme,
        Rect::new(rx, btn_y, icon_btn_sz, icon_btn_sz),
        VectorIcon::Sliders,
        matches!(ws.modal, WorkspaceModal::ProjectManager { .. }),
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::OpenProjectManager,
        &mut out.hit_regions,
    );

    // 2. Add Project Directory (`Plus` icon -> Native OS Folder Picker)
    rx -= icon_btn_sz + 2.0;
    draw_icon_button(
        sb,
        theme,
        Rect::new(rx, btn_y, icon_btn_sz, icon_btn_sz),
        VectorIcon::Plus,
        false,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::PickFolderNative,
        &mut out.hit_regions,
    );

    // 3. New Folder in active directory (`FolderPlus`)
    rx -= icon_btn_sz + 2.0;
    draw_icon_button(
        sb,
        theme,
        Rect::new(rx, btn_y, icon_btn_sz, icon_btn_sz),
        VectorIcon::FolderPlus,
        false,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::PromptNewFolder,
        &mut out.hit_regions,
    );

    // 4. New File in active directory (`NewFile`)
    rx -= icon_btn_sz + 2.0;
    draw_icon_button(
        sb,
        theme,
        Rect::new(rx, btn_y, icon_btn_sz, icon_btn_sz),
        VectorIcon::NewFile,
        false,
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::PromptNewFile,
        &mut out.hit_regions,
    );

    let proj_count = ws.file_tree.projects().len();
    let hdr_label = if proj_count > 0 {
        format!("项目 ({proj_count})")
    } else {
        "项目".to_string()
    };
    let title_rect = Rect::new(
        panel_x + 10.0,
        main_y + 2.0,
        (rx - panel_x - 14.0).max(36.0),
        hdr_h - 4.0,
    );
    shaper.shape_styled(
        &hdr_label,
        ui_bold_style,
        panel_x + 12.0,
        main_y,
        hdr_h,
        panel_x + 6.0,
        rx - 4.0,
        TAB_SPACES,
        theme.fg_secondary,
        &mut sb.mono_glyphs,
        &mut sb.color_glyphs,
    );
    out.hit_regions
        .push((title_rect, UiAction::OpenProjectManager));

    let list_top = main_y + hdr_h + 2.0;
    sb.bg_quads.push(QuadInstance::solid(
        panel_x,
        list_top - 2.0,
        panel_w - 1.0,
        1.0,
        theme.border_hairline,
    ));

    // Empty Onboarding Card when zero projects are mounted
    if ws.file_tree.projects().is_empty() {
        let card_x = panel_x + 10.0;
        let card_y = list_top + 14.0;
        let card_w = (panel_w - 21.0).max(80.0);
        let card_h = 134.0;
        sb.bg_quads.push(QuadInstance::rounded(
            card_x,
            card_y,
            card_w,
            card_h,
            8.0,
            Rgba::from_hex(0x161B26, 1.0),
            1.0,
            theme.border_hairline,
        ));
        shaper.shape_styled(
            "暂未打开项目",
            ui_bold_style,
            card_x + 12.0,
            card_y + 10.0,
            base_lh,
            card_x,
            card_x + card_w - 8.0,
            TAB_SPACES,
            theme.fg_primary,
            &mut sb.mono_glyphs,
            &mut sb.color_glyphs,
        );
        shaper.shape_styled(
            "支持多项目并存与历史缓存",
            ui_style,
            card_x + 12.0,
            card_y + 12.0 + base_lh,
            base_lh,
            card_x,
            card_x + card_w - 8.0,
            TAB_SPACES,
            theme.fg_secondary,
            &mut sb.mono_glyphs,
            &mut sb.color_glyphs,
        );

        let open_btn = Rect::new(card_x + 10.0, card_y + 62.0, card_w - 20.0, 28.0);
        let open_hov = open_btn.contains(hud.mouse_x, hud.mouse_y);
        sb.bg_quads.push(QuadInstance::rounded(
            open_btn.x,
            open_btn.y,
            open_btn.w,
            open_btn.h,
            5.0,
            if open_hov {
                Rgba::from_hex(0x1E3F63, 1.0)
            } else {
                theme.accent_bg
            } ,
            1.0,
            theme.accent_border,
        ));
        let open_lbl = "+ 选择项目目录";
        let otw =
            shaper.x_offset_for_styled_byte(open_lbl, ui_bold_style, open_lbl.len(), TAB_SPACES);
        shaper.shape_styled(
            open_lbl,
            ui_bold_style,
            open_btn.x + ((open_btn.w - otw) * 0.5).max(6.0),
            open_btn.y,
            open_btn.h,
            open_btn.x,
            open_btn.x + open_btn.w,
            TAB_SPACES,
            theme.accent,
            &mut sb.mono_glyphs,
            &mut sb.color_glyphs,
        );
        out.hit_regions.push((open_btn, UiAction::PickFolderNative));

        let hist_btn = Rect::new(card_x + 10.0, card_y + 96.0, card_w - 20.0, 26.0);
        let hist_hov = hist_btn.contains(hud.mouse_x, hud.mouse_y);
        sb.bg_quads.push(QuadInstance::rounded(
            hist_btn.x,
            hist_btn.y,
            hist_btn.w,
            hist_btn.h,
            5.0,
            if hist_hov {
                theme.bg_hover
            } else {
                theme.bg_titlebar
            },
            1.0,
            theme.border_hairline,
        ));
        let hist_lbl = if ws.file_tree.recent_projects().is_empty() {
            "浏览本地目录..."
        } else {
            "最近打开过的项目..."
        };
        let htw = shaper.x_offset_for_styled_byte(hist_lbl, ui_style, hist_lbl.len(), TAB_SPACES);
        shaper.shape_styled(
            hist_lbl,
            ui_style,
            hist_btn.x + ((hist_btn.w - htw) * 0.5).max(6.0),
            hist_btn.y,
            hist_btn.h,
            hist_btn.x,
            hist_btn.x + hist_btn.w,
            TAB_SPACES,
            if hist_hov {
                theme.fg_primary
            } else {
                theme.fg_secondary
            },
            &mut sb.mono_glyphs,
            &mut sb.color_glyphs,
        );
        out.hit_regions
            .push((hist_btn, UiAction::OpenProjectManager));
        return;
    }

    // Flattened Multi-Project Tree Rows
    let row_h = (base_lh * 1.20).round();
    let active_file_path = ws.active_doc().and_then(|d| d.file_path.clone());
    let selected_tree_path = ws.file_tree.selected_path.clone();
    let scroll_y = ws.file_tree.scroll_y_px;

    for (i, entry) in ws.file_tree.entries().iter().enumerate() {
        let ry = list_top + (i as f32) * row_h - scroll_y;
        if ry + row_h < list_top {
            continue;
        }
        if ry > main_y + main_h {
            break;
        }

        let row_rect = Rect::new(panel_x + 5.0, ry, panel_w - 11.0, row_h);
        let is_open_active = active_file_path.as_ref() == Some(&entry.path);
        let is_selected = selected_tree_path.as_ref() == Some(&entry.path);
        let is_hover = row_rect.contains(hud.mouse_x, hud.mouse_y) && ry >= list_top - 2.0;

        if entry.is_project_root || is_open_active || is_selected || is_hover {
            sb.bg_quads.push(QuadInstance::rounded(
                row_rect.x,
                row_rect.y + if entry.is_project_root { 1.0 } else { 0.0 },
                row_rect.w,
                row_rect.h - if entry.is_project_root { 2.0 } else { 0.0 },
                5.0,
                if is_open_active {
                    theme.bg_selected
                } else if entry.is_project_root {
                    if is_hover || is_selected {
                        theme.bg_hover
                    } else {
                        Rgba::from_hex(0x161D2A, 1.0)
                    }
                } else if is_selected {
                    Rgba::from_hex(0x1A2233, 1.0)
                } else {
                    Rgba::from_hex(0x192030, 0.85)
                },
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        if entry.is_project_root {
            sb.fg_quads.push(QuadInstance::rounded(
                row_rect.x + 1.5,
                row_rect.y + 5.0,
                2.5,
                (row_rect.h - 10.0).max(4.0),
                1.2,
                theme.accent,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        let indent_x = panel_x + 10.0 + (entry.depth as f32) * 14.0;
        let icon_y = (ry + (row_h - 14.0) * 0.5).round();

        let px_after_icon = if entry.is_dir {
            draw_icon(
                sb,
                if entry.expanded {
                    VectorIcon::ChevronDown
                } else {
                    VectorIcon::ChevronRight
                },
                indent_x,
                (ry + (row_h - 12.0) * 0.5).round(),
                12.0,
                if entry.is_project_root || entry.expanded {
                    theme.accent
                } else {
                    theme.fg_muted
                },
            );
            let folder_icon = if entry.is_project_root {
                VectorIcon::ProjectFolder
            } else if entry.expanded {
                VectorIcon::FolderOpen
            } else {
                VectorIcon::FolderClosed
            };
            draw_icon(sb, folder_icon, indent_x + 13.0, icon_y, 14.0, theme.accent);
            indent_x + 31.0
        } else {
            let fkind = classify_file_icon(&entry.path);
            draw_icon(
                sb,
                VectorIcon::FileType(fkind),
                indent_x + 13.0,
                icon_y,
                14.0,
                theme.accent,
            );
            indent_x + 31.0
        };

        let reserve_right = if is_hover || entry.is_project_root {
            if entry.is_project_root { 48.0 } else { 28.0 }
        } else {
            8.0
        };

        shaper.shape_styled(
            &entry.name,
            if entry.is_project_root || is_open_active {
                ui_bold_style
            } else {
                ui_style
            },
            px_after_icon,
            ry,
            row_h,
            panel_x + 6.0,
            panel_x + panel_w - reserve_right,
            TAB_SPACES,
            if entry.is_project_root || is_open_active {
                theme.fg_primary
            } else if entry.is_dir {
                Rgba::from_hex(0xCBD5E1, 1.0)
            } else {
                theme.fg_secondary
            },
            &mut sb.mono_glyphs,
            &mut sb.color_glyphs,
        );

        if ry >= list_top - row_h * 0.5 {
            let ctx_target = if entry.is_dir {
                ContextTarget::Folder {
                    path: entry.path.clone(),
                    is_project_root: entry.is_project_root,
                }
            } else {
                ContextTarget::File(entry.path.clone())
            };

            let left_action = if entry.is_dir {
                UiAction::ToggleTreeDir(entry.path.clone())
            } else {
                UiAction::OpenTreeFile(entry.path.clone())
            };
            out.hit_regions.push((row_rect, left_action));
            out.context_regions.push((row_rect, ctx_target.clone()));

            // Hover inline `⋯` context-menu button on EVERY row (+ `×` detach button on project roots)
            let btn_sz = (row_h - 6.0).clamp(16.0, 20.0);
            let btn_ry = (ry + (row_h - btn_sz) * 0.5).round();

            if entry.is_project_root && (is_hover || is_selected) {
                let detach_rect = Rect::new(panel_x + panel_w - 25.0, btn_ry, btn_sz, btn_sz);
                draw_icon_button(
                    sb,
                    theme,
                    detach_rect,
                    VectorIcon::Close,
                    false,
                    true,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::RemoveProject(entry.path.clone()),
                    &mut out.hit_regions,
                );

                let more_rect = Rect::new(detach_rect.x - btn_sz - 2.0, btn_ry, btn_sz, btn_sz);
                draw_icon_button(
                    sb,
                    theme,
                    more_rect,
                    VectorIcon::MoreDots,
                    false,
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::OpenContextMenu(more_rect.x, ry + row_h, ctx_target),
                    &mut out.hit_regions,
                );
            } else if is_hover {
                let more_rect = Rect::new(panel_x + panel_w - 26.0, btn_ry, btn_sz, btn_sz);
                draw_icon_button(
                    sb,
                    theme,
                    more_rect,
                    VectorIcon::MoreDots,
                    false,
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    UiAction::OpenContextMenu(more_rect.x - 160.0, ry + row_h, ctx_target),
                    &mut out.hit_regions,
                );
            }
        }
    }
}
