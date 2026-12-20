//! Command & File CRUD Modals:
//! 1. `Ctrl+F` Top-Right In-File Search Bar.
//! 2. `Ctrl+P` Multi-Project Fuzzy File Finder with File-Type Vector Icons.
//! 3. Multi-Project Manager & Cached History Modal.
//! 4. Interactive GPU Folder Browser Modal (`WorkspaceModal::OpenFolder`).
//! 5. Single-line File/Folder CRUD & `SaveAs` Modals (with clickable Confirm/Cancel buttons + `Enter`/`Esc` + GPU input carets).

use std::path::Path;

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_workspace::{
    TAB_SPACES, Workspace, WorkspaceModal, classify_file_icon, fuzzy_match_multi_projects,
};

use crate::icons::{VectorIcon, draw_icon};
use crate::menus::short_dir;
use crate::theme::Theme;
use crate::ui_types::{Rect, TelemetryHud, UiAction, draw_pill_button};

#[allow(clippy::too_many_arguments)]
pub fn render_active_modal(
    ws: &mut Workspace,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    vw: f32,
    vh: f32,
    tab_bar_h: f32,
    base_lh: f32,
    hud: &TelemetryHud,
    overlay: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    if matches!(ws.modal, WorkspaceModal::None) {
        return;
    }

    // Compact Top-Right Search Bar for `Ctrl + F`
    if let WorkspaceModal::InFileSearch { ref query } = ws.modal {
        let bw = 328.0f32.min(vw - 24.0);
        let bh = 38.0;
        let bx = (vw - bw - 20.0).max(8.0);
        let by = tab_bar_h + 8.0;
        overlay.bg_quads.push(QuadInstance::elevated(
            bx,
            by,
            bw,
            bh,
            8.0,
            theme.bg_elevated,
            1.0,
            theme.accent_border,
            10.0,
        ));
        draw_icon(
            overlay,
            VectorIcon::Search,
            bx + 11.0,
            by + 12.0,
            14.0,
            theme.accent,
        );
        let prompt = if query.is_empty() {
            "页内搜索 (输入关键字)..."
        } else {
            query.as_str()
        };
        let pen_x = shaper.shape_styled(
            prompt,
            ui_style,
            bx + 30.0,
            by,
            bh,
            bx + 28.0,
            bx + bw - 88.0,
            TAB_SPACES,
            if query.is_empty() {
                theme.fg_muted
            } else {
                theme.fg_primary
            },
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        if hud.cursor_visible {
            let cx = if query.is_empty() { bx + 30.0 } else { pen_x };
            if cx <= bx + bw - 88.0 {
                overlay.fg_quads.push(QuadInstance::solid(
                    cx.round(),
                    by + 10.0,
                    2.0,
                    18.0,
                    theme.accent,
                ));
            }
        }
        let mut rx = bx + bw - 8.0;
        rx = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_style,
            rx,
            by + 7.0,
            24.0,
            "×",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::CloseModal,
            hit_regions,
        ) - 4.0;
        rx = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_style,
            rx,
            by + 7.0,
            24.0,
            "↓",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::SearchStep(true),
            hit_regions,
        ) - 4.0;
        let _ = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_style,
            rx,
            by + 7.0,
            24.0,
            "↑",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::SearchStep(false),
            hit_regions,
        );
        return;
    }

    // Backdrop click outside modal closes it cleanly!
    hit_regions.push((
        Rect::new(0.0, tab_bar_h, vw, (vh - tab_bar_h).max(0.0)),
        UiAction::CloseModal,
    ));

    let mw = 540.0f32.min(vw - 32.0);
    let mx = ((vw - mw) * 0.5).round();
    let my = tab_bar_h + 14.0;

    // `Ctrl + P` Multi-Project Fuzzy File Finder (with File-Type Vector Icons)
    if let WorkspaceModal::FuzzyFinder {
        ref query,
        selected,
    } = ws.modal
    {
        let query_owned = query.clone();
        let sel_idx = selected;
        let proj_count = ws.file_tree.projects().len();
        let files = ws.file_tree.multi_project_files().to_vec();
        let matches = fuzzy_match_multi_projects(proj_count, &files, &query_owned, 10);

        let row_h = (base_lh * 1.28).round();
        let mh = 46.0 + (matches.len().max(1) as f32) * row_h + 10.0;
        overlay.bg_quads.push(QuadInstance::elevated(
            mx,
            my,
            mw,
            mh,
            10.0,
            theme.bg_elevated,
            1.0,
            theme.border_popover,
            14.0,
        ));
        // Prevent clicks inside modal body from triggering outside-close backdrop
        hit_regions.push((Rect::new(mx, my, mw, mh), UiAction::DismissOverlayMenu));

        draw_icon(
            overlay,
            VectorIcon::Search,
            mx + 14.0,
            my + 15.0,
            15.0,
            theme.accent,
        );
        let hdr = if query_owned.is_empty() {
            "搜索工作台项目文件 (输入文件名或路径缩写)..."
        } else {
            query_owned.as_str()
        };
        let pen_x = shaper.shape_styled(
            hdr,
            ui_bold,
            mx + 35.0,
            my + 6.0,
            34.0,
            mx + 32.0,
            mx + mw - 14.0,
            TAB_SPACES,
            if query_owned.is_empty() {
                theme.fg_muted
            } else {
                theme.fg_primary
            },
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        if hud.cursor_visible {
            let cx = if query_owned.is_empty() {
                mx + 35.0
            } else {
                pen_x
            };
            if cx <= mx + mw - 14.0 {
                overlay.fg_quads.push(QuadInstance::solid(
                    cx.round(),
                    my + 14.0,
                    2.0,
                    18.0,
                    theme.accent,
                ));
            }
        }
        overlay.fg_quads.push(QuadInstance::solid(
            mx + 8.0,
            my + 42.0,
            mw - 16.0,
            1.0,
            theme.border_hairline,
        ));

        if matches.is_empty() {
            shaper.shape_styled(
                "无匹配文件",
                ui_style,
                mx + 16.0,
                my + 46.0,
                row_h,
                mx,
                mx + mw,
                TAB_SPACES,
                theme.fg_muted,
                &mut overlay.fg_mono_glyphs,
                &mut overlay.color_glyphs,
            );
        } else {
            let clamped_sel = sel_idx.min(matches.len() - 1);
            for (i, m) in matches.into_iter().enumerate() {
                let ir = Rect::new(mx + 8.0, my + 46.0 + (i as f32) * row_h, mw - 16.0, row_h);
                let ih = ir.contains(hud.mouse_x, hud.mouse_y);
                if i == clamped_sel || ih {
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
                let fkind = classify_file_icon(&m.path);
                draw_icon(
                    overlay,
                    VectorIcon::FileType(fkind),
                    ir.x + 8.0,
                    (ir.y + (ir.h - 14.0) * 0.5).round(),
                    14.0,
                    theme.accent,
                );
                shaper.shape_styled(
                    &m.display_rel,
                    if i == clamped_sel { ui_bold } else { ui_style },
                    ir.x + 28.0,
                    ir.y,
                    ir.h,
                    ir.x + 26.0,
                    ir.x + ir.w - 8.0,
                    TAB_SPACES,
                    if i == clamped_sel {
                        theme.accent
                    } else {
                        theme.fg_primary
                    },
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );
                hit_regions.push((ir, UiAction::PickFuzzyFile(m.path)));
            }
        }
        return;
    }

    // Multi-Project Manager & Cached Recent History Modal
    if let WorkspaceModal::ProjectManager { selected } = ws.modal {
        let pm_w = 580.0f32.min(vw - 32.0);
        let pm_x = ((vw - pm_w) * 0.5).round();
        let items = ws.project_manager_items();
        let visible_items = items.len().min(10);
        let row_h = (base_lh * 1.38).round();
        let mh = 52.0 + (visible_items.max(1) as f32) * row_h + 14.0;

        overlay.bg_quads.push(QuadInstance::elevated(
            pm_x,
            my,
            pm_w,
            mh,
            10.0,
            theme.bg_elevated,
            1.0,
            theme.border_popover,
            14.0,
        ));
        hit_regions.push((Rect::new(pm_x, my, pm_w, mh), UiAction::DismissOverlayMenu));

        let mut btn_rx = pm_x + pm_w - 10.0;
        btn_rx = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_style,
            btn_rx,
            my + 10.0,
            26.0,
            "×",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::CloseModal,
            hit_regions,
        ) - 6.0;
        btn_rx = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_style,
            btn_rx,
            my + 10.0,
            26.0,
            "浏览目录...",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::PromptOpenFolder,
            hit_regions,
        ) - 6.0;
        btn_rx = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_bold,
            btn_rx,
            my + 10.0,
            26.0,
            "+ 添加项目",
            true,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::PickFolderNative,
            hit_regions,
        ) - 8.0;

        shaper.shape_styled(
            "项目管理与最近打开缓存",
            ui_bold,
            pm_x + 14.0,
            my + 8.0,
            30.0,
            pm_x + 10.0,
            btn_rx,
            TAB_SPACES,
            theme.fg_primary,
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        overlay.fg_quads.push(QuadInstance::solid(
            pm_x + 8.0,
            my + 44.0,
            pm_w - 16.0,
            1.0,
            theme.border_hairline,
        ));

        if items.is_empty() {
            shaper.shape_styled(
                "暂无已打开或历史项目，点击右上角「+ 添加项目」挂载项目目录",
                ui_style,
                pm_x + 16.0,
                my + 50.0,
                row_h,
                pm_x,
                pm_x + pm_w - 16.0,
                TAB_SPACES,
                theme.fg_secondary,
                &mut overlay.fg_mono_glyphs,
                &mut overlay.color_glyphs,
            );
        } else {
            let clamped_sel = selected.min(visible_items - 1);
            for (i, (proj_path, is_mounted)) in items.into_iter().take(visible_items).enumerate() {
                let ir = Rect::new(
                    pm_x + 8.0,
                    my + 48.0 + (i as f32) * row_h,
                    pm_w - 16.0,
                    row_h - 2.0,
                );
                let ih = ir.contains(hud.mouse_x, hud.mouse_y);
                let active = i == clamped_sel || ih;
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

                draw_icon(
                    overlay,
                    if is_mounted {
                        VectorIcon::ProjectFolder
                    } else {
                        VectorIcon::FolderClosed
                    },
                    ir.x + 10.0,
                    (ir.y + (ir.h - 14.0) * 0.5).round(),
                    14.0,
                    theme.accent,
                );

                let proj_name = short_dir(&proj_path);
                let status_badge = if is_mounted { "已打开" } else { "历史" };
                let mut pen_x = shaper.shape_styled(
                    status_badge,
                    ui_bold,
                    ir.x + 30.0,
                    ir.y,
                    ir.h,
                    ir.x,
                    ir.x + ir.w - 86.0,
                    TAB_SPACES,
                    if is_mounted {
                        theme.success
                    } else {
                        theme.fg_muted
                    },
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );
                pen_x = shaper.shape_styled(
                    &format!("  {proj_name}  "),
                    ui_bold,
                    pen_x,
                    ir.y,
                    ir.h,
                    ir.x,
                    ir.x + ir.w - 86.0,
                    TAB_SPACES,
                    if active {
                        theme.accent
                    } else {
                        theme.fg_primary
                    },
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );
                shaper.shape_styled(
                    &proj_path.to_string_lossy(),
                    ui_style,
                    pen_x,
                    ir.y,
                    ir.h,
                    pen_x,
                    ir.x + ir.w - 84.0,
                    TAB_SPACES,
                    theme.fg_secondary,
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );

                let row_action = if is_mounted {
                    UiAction::FocusProject(proj_path.clone())
                } else {
                    UiAction::AddProject(proj_path.clone())
                };
                hit_regions.push((ir, row_action));

                let sec_label = if is_mounted { "移除" } else { "清除" };
                let sec_action = if is_mounted {
                    UiAction::RemoveProject(proj_path)
                } else {
                    UiAction::ForgetRecentProject(proj_path)
                };
                let _ = draw_pill_button(
                    overlay,
                    shaper,
                    theme,
                    ui_style,
                    ir.x + ir.w - 6.0,
                    ir.y + ((ir.h - 22.0) * 0.5).max(2.0),
                    22.0,
                    sec_label,
                    false,
                    hud.mouse_x,
                    hud.mouse_y,
                    sec_action,
                    hit_regions,
                );
            }
        }
        return;
    }

    // Visual Interactive Folder Browser Modal (`WorkspaceModal::OpenFolder`)
    if let WorkspaceModal::OpenFolder {
        ref current_dir,
        ref subdirs,
        selected,
    } = ws.modal
    {
        let cur_dir = current_dir.clone();
        let sub_list = subdirs.clone();
        let sel_idx = selected;
        let row_h = (base_lh * 1.25).round();
        let visible_subdirs = sub_list.len().min(9);
        let total_rows = 1 + visible_subdirs;
        let mh = 52.0 + (total_rows as f32) * row_h + 12.0;

        overlay.bg_quads.push(QuadInstance::elevated(
            mx,
            my,
            mw,
            mh,
            10.0,
            theme.bg_elevated,
            1.0,
            theme.border_popover,
            14.0,
        ));
        hit_regions.push((Rect::new(mx, my, mw, mh), UiAction::DismissOverlayMenu));

        let mut btn_rx = mx + mw - 10.0;
        btn_rx = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_bold,
            btn_rx,
            my + 10.0,
            26.0,
            "+ 添加为项目",
            true,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::ConfirmOpenFolder(cur_dir.clone()),
            hit_regions,
        ) - 6.0;
        btn_rx = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_style,
            btn_rx,
            my + 10.0,
            26.0,
            "系统弹窗...",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::PickFolderNative,
            hit_regions,
        ) - 8.0;

        draw_icon(
            overlay,
            VectorIcon::ProjectFolder,
            mx + 14.0,
            my + 15.0,
            15.0,
            theme.accent,
        );
        shaper.shape_styled(
            &cur_dir.to_string_lossy(),
            ui_bold,
            mx + 34.0,
            my + 8.0,
            30.0,
            mx + 32.0,
            btn_rx,
            TAB_SPACES,
            theme.fg_primary,
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        overlay.fg_quads.push(QuadInstance::solid(
            mx + 8.0,
            my + 44.0,
            mw - 16.0,
            1.0,
            theme.border_hairline,
        ));

        if let Some(parent) = cur_dir.parent().map(Path::to_path_buf) {
            let ir = Rect::new(mx + 8.0, my + 48.0, mw - 16.0, row_h);
            let ih = ir.contains(hud.mouse_x, hud.mouse_y);
            if ih {
                overlay.fg_quads.push(QuadInstance::rounded(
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
            draw_icon(
                overlay,
                VectorIcon::FolderOpen,
                ir.x + 10.0,
                (ir.y + (ir.h - 14.0) * 0.5).round(),
                14.0,
                theme.accent,
            );
            shaper.shape_styled(
                ".. (返回上级目录)",
                ui_bold,
                ir.x + 30.0,
                ir.y,
                ir.h,
                ir.x,
                ir.x + ir.w - 8.0,
                TAB_SPACES,
                theme.accent,
                &mut overlay.fg_mono_glyphs,
                &mut overlay.color_glyphs,
            );
            hit_regions.push((ir, UiAction::BrowseIntoFolder(parent)));
        }

        let clamped_sel = sel_idx.min(visible_subdirs.saturating_sub(1));
        for (i, sub) in sub_list.into_iter().take(visible_subdirs).enumerate() {
            let ir = Rect::new(
                mx + 8.0,
                my + 48.0 + ((i + 1) as f32) * row_h,
                mw - 16.0,
                row_h,
            );
            let ih = ir.contains(hud.mouse_x, hud.mouse_y);
            let active = i == clamped_sel || ih;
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
            draw_icon(
                overlay,
                VectorIcon::FolderClosed,
                ir.x + 10.0,
                (ir.y + (ir.h - 14.0) * 0.5).round(),
                14.0,
                theme.accent,
            );
            let name = sub
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("folder");
            shaper.shape_styled(
                name,
                if active { ui_bold } else { ui_style },
                ir.x + 30.0,
                ir.y,
                ir.h,
                ir.x,
                ir.x + ir.w - 8.0,
                TAB_SPACES,
                if active {
                    theme.accent
                } else {
                    theme.fg_primary
                },
                &mut overlay.fg_mono_glyphs,
                &mut overlay.color_glyphs,
            );
            hit_regions.push((ir, UiAction::BrowseIntoFolder(sub)));
        }
        return;
    }

    // M3 Real-Time Collaboration Modal (`WorkspaceModal::Collab`)
    if let WorkspaceModal::Collab {
        tab,
        focused_field,
        ref join_url,
        ref passcode_input,
        ref relay_url_input,
        ref display_name_input,
        ref feedback,
    } = ws.modal
    {
        crate::collab_modal::render_collab_modal(
            ws,
            tab,
            focused_field,
            join_url,
            passcode_input,
            relay_url_input,
            display_name_input,
            feedback.as_deref(),
            theme,
            shaper,
            ui_style,
            ui_bold,
            vw,
            vh,
            hud,
            overlay,
            hit_regions,
        );
        return;
    }

    // Single-line Folder CRUD & SaveAs Input / Confirmation Modals (Mouse Buttons + Enter/Esc)
    let is_save_as = matches!(ws.modal, WorkspaceModal::SaveAs { .. });
    let (icon, title, body, show_caret, confirm_label, is_danger) = match &ws.modal {
        WorkspaceModal::NewFile { base_dir, input } => (
            VectorIcon::NewFile,
            format!("新建文件 (位于 {})", short_dir(base_dir)),
            input.clone(),
            true,
            "创建 (Enter)",
            false,
        ),
        WorkspaceModal::SaveAs {
            base_dir, input, ..
        } => (
            VectorIcon::Edit,
            format!("保存当前文档 (目录: {})", short_dir(base_dir)),
            input.clone(),
            true,
            "保存 (Enter)",
            false,
        ),
        WorkspaceModal::NewFolder { base_dir, input } => (
            VectorIcon::FolderPlus,
            format!("新建文件夹 (位于 {})", short_dir(base_dir)),
            input.clone(),
            true,
            "创建 (Enter)",
            false,
        ),
        WorkspaceModal::RenameEntry { target, input } => (
            VectorIcon::Edit,
            format!("重命名 {}", short_dir(target)),
            input.clone(),
            true,
            "确定 (Enter)",
            false,
        ),
        WorkspaceModal::ConfirmDelete { target } => (
            VectorIcon::Warning,
            "确认永久删除此项？".to_string(),
            target.to_string_lossy().into_owned(),
            false,
            "确认删除 (Enter)",
            true,
        ),
        _ => return,
    };

    let mh = 118.0;
    overlay.bg_quads.push(QuadInstance::elevated(
        mx,
        my,
        mw,
        mh,
        10.0,
        theme.bg_elevated,
        1.0,
        if is_danger {
            theme.danger
        } else {
            theme.accent_border
        },
        14.0,
    ));
    hit_regions.push((Rect::new(mx, my, mw, mh), UiAction::DismissOverlayMenu));

    draw_icon(
        overlay,
        icon,
        mx + 14.0,
        my + 13.0,
        15.0,
        if is_danger {
            theme.danger
        } else {
            theme.accent
        },
    );
    let mut title_max_x = mx + mw - 14.0;
    if is_save_as {
        title_max_x = draw_pill_button(
            overlay,
            shaper,
            theme,
            ui_style,
            mx + mw - 12.0,
            my + 8.0,
            24.0,
            "系统弹窗...",
            false,
            hud.mouse_x,
            hud.mouse_y,
            UiAction::EditorSaveAs,
            hit_regions,
        ) - 8.0;
    }

    shaper.shape_styled(
        &title,
        ui_bold,
        mx + 34.0,
        my + 6.0,
        28.0,
        mx + 32.0,
        title_max_x,
        TAB_SPACES,
        if is_danger {
            theme.danger
        } else {
            theme.accent
        },
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    overlay.fg_quads.push(QuadInstance::rounded(
        mx + 12.0,
        my + 38.0,
        mw - 24.0,
        30.0,
        5.0,
        theme.bg_input,
        1.0,
        theme.border_hairline,
    ));
    let pen_x = shaper.shape_styled(
        &body,
        ui_style,
        mx + 20.0,
        my + 38.0,
        30.0,
        mx + 16.0,
        mx + mw - 18.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    if show_caret && hud.cursor_visible && pen_x <= mx + mw - 18.0 {
        overlay.fg_quads.push(QuadInstance::solid(
            pen_x.round(),
            my + 44.0,
            2.0,
            18.0,
            theme.accent,
        ));
    }

    // Bottom-right clickable Confirm & Cancel buttons (keyboard Enter / Esc remain active!)
    let btn_y = my + 78.0;
    let btn_h = 28.0;
    let confirm_tw =
        shaper.x_offset_for_styled_byte(confirm_label, ui_bold, confirm_label.len(), TAB_SPACES);
    let confirm_w = (confirm_tw + 22.0).round();
    let confirm_rect = Rect::new(mx + mw - 12.0 - confirm_w, btn_y, confirm_w, btn_h);
    let confirm_hov = confirm_rect.contains(hud.mouse_x, hud.mouse_y);

    overlay.bg_quads.push(QuadInstance::rounded(
        confirm_rect.x,
        confirm_rect.y,
        confirm_rect.w,
        confirm_rect.h,
        6.0,
        if is_danger {
            if confirm_hov {
                Rgba::from_hex(0x5C1D24, 1.0)
            } else {
                theme.danger_bg
            }
        } else if confirm_hov {
            Rgba::from_hex(0x1E3F63, 1.0)
        } else {
            theme.accent_bg
        },
        1.0,
        if is_danger {
            theme.danger
        } else {
            theme.accent_border
        },
    ));
    shaper.shape_styled(
        confirm_label,
        ui_bold,
        confirm_rect.x + 11.0,
        confirm_rect.y,
        confirm_rect.h,
        confirm_rect.x,
        confirm_rect.x + confirm_rect.w,
        TAB_SPACES,
        if is_danger {
            theme.danger
        } else {
            theme.accent
        },
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    hit_regions.push((confirm_rect, UiAction::SubmitModal));

    let _ = draw_pill_button(
        overlay,
        shaper,
        theme,
        ui_style,
        confirm_rect.x - 8.0,
        btn_y,
        btn_h,
        "取消 (Esc)",
        false,
        hud.mouse_x,
        hud.mouse_y,
        UiAction::CloseModal,
        hit_regions,
    );
}
