//! Floating Popovers & Modals:
//! 1. Top-Left Cascading Application Menu (`[OneText ▾]` -> `文件 / 编辑 / 视图 / 项目`).
//! 2. Right-Click Context Menu (`ContextTarget`: File, Folder, ProjectRoot, SidebarEmpty, EditorPane, Tab).
//! 3. Command & CRUD Modals (`Ctrl+P` Fuzzy Finder with File Icons, Project Manager, `Ctrl+F`, Rename/Create/Delete).

use std::path::Path;

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_workspace::{
    TAB_SPACES, Workspace, WorkspaceModal, classify_file_icon, fuzzy_match_multi_projects,
};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{
    AppMenuCategory, AppOverlayMenu, ContextTarget, Rect, TelemetryHud, UiAction, draw_pill_button,
};

enum MenuItemSpec {
    Command {
        icon: Option<VectorIcon>,
        label: String,
        shortcut: &'static str,
        danger: bool,
        action: UiAction,
    },
    Divider,
}

#[allow(clippy::too_many_arguments)]
pub fn render_overlay_menus(
    ws: &Workspace,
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
    match &hud.overlay_menu {
        AppOverlayMenu::None => {}
        AppOverlayMenu::AppMenu { active_category } => {
            // Full-screen transparent backdrop so clicking outside closes the menu
            hit_regions.push((
                Rect::new(0.0, tab_bar_h, vw, (vh - tab_bar_h).max(0.0)),
                UiAction::DismissOverlayMenu,
            ));

            render_cascading_app_menu(
                ws,
                *active_category,
                theme,
                shaper,
                ui_style,
                ui_bold,
                tab_bar_h,
                base_lh,
                hud,
                overlay,
                hit_regions,
            );
        }
        AppOverlayMenu::ContextMenu { x, y, target } => {
            hit_regions.push((Rect::new(0.0, 0.0, vw, vh), UiAction::DismissOverlayMenu));
            let items = build_context_menu_items(ws, target);
            render_menu_card(
                *x,
                *y,
                238.0,
                &items,
                theme,
                shaper,
                ui_style,
                ui_bold,
                vw,
                vh,
                base_lh,
                hud.mouse_x,
                hud.mouse_y,
                overlay,
                hit_regions,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_cascading_app_menu(
    ws: &Workspace,
    active_cat: AppMenuCategory,
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    tab_bar_h: f32,
    base_lh: f32,
    hud: &TelemetryHud,
    overlay: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    let mx = 8.0;
    let my = tab_bar_h + 4.0;
    let mw = 196.0;
    let row_h = (base_lh * 1.32).round().max(28.0);
    let categories: [(AppMenuCategory, &str); 4] = [
        (AppMenuCategory::File, "文件  File"),
        (AppMenuCategory::Edit, "编辑  Edit"),
        (AppMenuCategory::View, "视图  View"),
        (AppMenuCategory::Projects, "项目  Projects"),
    ];
    let mh = 12.0 + (categories.len() as f32) * row_h + 10.0 + row_h;

    overlay.bg_quads.push(QuadInstance::elevated(
        mx,
        my,
        mw,
        mh,
        9.0,
        theme.bg_elevated,
        1.0,
        theme.border_popover,
        14.0,
    ));

    let mut active_cat_y = my + 6.0;
    for (i, (cat, label)) in categories.into_iter().enumerate() {
        let ry = my + 6.0 + (i as f32) * row_h;
        let ir = Rect::new(mx + 6.0, ry, mw - 12.0, row_h);
        let hov = ir.contains(hud.mouse_x, hud.mouse_y);
        let is_cur = cat == active_cat;
        if is_cur {
            active_cat_y = ry - 6.0;
        }
        if is_cur || hov {
            overlay.fg_quads.push(QuadInstance::rounded(
                ir.x,
                ir.y,
                ir.w,
                ir.h,
                6.0,
                if is_cur {
                    theme.bg_selected
                } else {
                    theme.bg_hover
                },
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
        shaper.shape_styled(
            label,
            if is_cur { ui_bold } else { ui_style },
            ir.x + 10.0,
            ir.y,
            ir.h,
            ir.x,
            ir.x + ir.w - 20.0,
            TAB_SPACES,
            if is_cur {
                theme.fg_primary
            } else {
                theme.fg_secondary
            },
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
        draw_icon(
            overlay,
            VectorIcon::ChevronRight,
            ir.x + ir.w - 16.0,
            (ir.y + (ir.h - 11.0) * 0.5).round(),
            11.0,
            if is_cur {
                theme.accent
            } else {
                theme.fg_muted
            },
        );
        hit_regions.push((ir, UiAction::HoverAppMenuCategory(cat)));
    }

    let div_y = my + 8.0 + (categories.len() as f32) * row_h;
    overlay.fg_quads.push(QuadInstance::solid(
        mx + 10.0,
        div_y,
        mw - 20.0,
        1.0,
        theme.border_hairline,
    ));
    shaper.shape_styled(
        "OneText v0.2.0 · wgpu",
        ui_style,
        mx + 16.0,
        div_y + 4.0,
        row_h,
        mx,
        mx + mw - 8.0,
        TAB_SPACES,
        theme.fg_muted,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );

    // Secondary Cascading Submenu Card (to the right of primary menu)
    let sub_items = build_app_category_items(ws, active_cat);
    render_menu_card(
        mx + mw + 5.0,
        active_cat_y.max(my),
        256.0,
        &sub_items,
        theme,
        shaper,
        ui_style,
        ui_bold,
        10_000.0,
        10_000.0,
        base_lh,
        hud.mouse_x,
        hud.mouse_y,
        overlay,
        hit_regions,
    );
}

fn build_app_category_items(ws: &Workspace, cat: AppMenuCategory) -> Vec<MenuItemSpec> {
    match cat {
        AppMenuCategory::File => vec![
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Plus),
                label: "新建空白文档".into(),
                shortcut: "Ctrl+N",
                danger: false,
                action: UiAction::NewUntitledTab,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::NewFile),
                label: "在项目中新建文件...".into(),
                shortcut: "Ctrl+Alt+N",
                danger: false,
                action: UiAction::PromptNewFile,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::FolderPlus),
                label: "新建文件夹...".into(),
                shortcut: "Ctrl+Shift+N",
                danger: false,
                action: UiAction::PromptNewFolder,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Edit),
                label: "重命名侧栏选中项...".into(),
                shortcut: "F2",
                danger: false,
                action: UiAction::PromptRenameSelected,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Trash),
                label: "删除侧栏选中项...".into(),
                shortcut: "",
                danger: false,
                action: UiAction::PromptDeleteSelected,
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Search),
                label: "模糊搜索项目文件...".into(),
                shortcut: "Ctrl+P",
                danger: false,
                action: UiAction::OpenFuzzyFinder,
            },
            MenuItemSpec::Command {
                icon: None,
                label: "保存".into(),
                shortcut: "Ctrl+S",
                danger: false,
                action: UiAction::EditorSave,
            },
            MenuItemSpec::Command {
                icon: None,
                label: "另存为...".into(),
                shortcut: "Ctrl+Shift+S",
                danger: false,
                action: UiAction::EditorSaveAs,
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Close),
                label: "退出 OneText".into(),
                shortcut: "Ctrl+Q",
                danger: true,
                action: UiAction::QuitApp,
            },
        ],
        AppMenuCategory::Edit => vec![
            MenuItemSpec::Command {
                icon: None,
                label: "撤销".into(),
                shortcut: "Ctrl+Z",
                danger: false,
                action: UiAction::EditorUndo,
            },
            MenuItemSpec::Command {
                icon: None,
                label: "重做".into(),
                shortcut: "Ctrl+Y",
                danger: false,
                action: UiAction::EditorRedo,
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: None,
                label: "剪切".into(),
                shortcut: "Ctrl+X",
                danger: false,
                action: UiAction::EditorCut,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Copy),
                label: "复制".into(),
                shortcut: "Ctrl+C",
                danger: false,
                action: UiAction::EditorCopy,
            },
            MenuItemSpec::Command {
                icon: None,
                label: "粘贴".into(),
                shortcut: "Ctrl+V",
                danger: false,
                action: UiAction::EditorPaste,
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Search),
                label: "页内查找关键字".into(),
                shortcut: "Ctrl+F",
                danger: false,
                action: UiAction::OpenInFileSearch,
            },
        ],
        AppMenuCategory::View => vec![
            MenuItemSpec::Command {
                icon: Some(VectorIcon::SidebarPanel),
                label: "显示 / 隐藏左侧栏".into(),
                shortcut: "Ctrl+B",
                danger: false,
                action: UiAction::ToggleSidebar,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Terminal),
                label: "切换底部 Terminal 面板".into(),
                shortcut: "Ctrl+J",
                danger: false,
                action: UiAction::ToggleBottomDock,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Extensions),
                label: "打开扩展市场".into(),
                shortcut: "Ctrl+Shift+X",
                danger: false,
                action: UiAction::SelectLeftActivity("onetext.extensions".into()),
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::SplitColumns),
                label: "切换左右分屏".into(),
                shortcut: "Ctrl+\\",
                danger: false,
                action: UiAction::ToggleSplitPane,
            },
            MenuItemSpec::Command {
                icon: None,
                label: "切换 Markdown 视图模式".into(),
                shortcut: "Ctrl+Shift+M",
                danger: false,
                action: UiAction::CycleMarkdownMode,
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: None,
                label: "放大界面字号 / 图片".into(),
                shortcut: "Ctrl++",
                danger: false,
                action: UiAction::ZoomDelta(1),
            },
            MenuItemSpec::Command {
                icon: None,
                label: "缩小界面字号 / 图片".into(),
                shortcut: "Ctrl+-",
                danger: false,
                action: UiAction::ZoomDelta(-1),
            },
            MenuItemSpec::Command {
                icon: None,
                label: "重置默认字号缩放".into(),
                shortcut: "Ctrl+0",
                danger: false,
                action: UiAction::ZoomReset,
            },
        ],
        AppMenuCategory::Projects => {
            let mut list = vec![
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::Plus),
                    label: "添加并打开项目目录...".into(),
                    shortcut: "Ctrl+O",
                    danger: false,
                    action: UiAction::PickFolderNative,
                },
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::Sliders),
                    label: "项目管理与最近缓存...".into(),
                    shortcut: "Ctrl+Shift+O",
                    danger: false,
                    action: UiAction::OpenProjectManager,
                },
            ];
            let items = ws.project_manager_items();
            if !items.is_empty() {
                list.push(MenuItemSpec::Divider);
                for (path, mounted) in items.into_iter().take(6) {
                    let name = short_dir(&path);
                    list.push(MenuItemSpec::Command {
                        icon: Some(if mounted {
                            VectorIcon::ProjectFolder
                        } else {
                            VectorIcon::FolderClosed
                        }),
                        label: if mounted {
                            format!("{name} (已打开)")
                        } else {
                            name
                        },
                        shortcut: if mounted { "聚焦" } else { "重开" },
                        danger: false,
                        action: if mounted {
                            UiAction::FocusProject(path)
                        } else {
                            UiAction::AddProject(path)
                        },
                    });
                }
            }
            list
        }
    }
}

fn build_context_menu_items(ws: &Workspace, target: &ContextTarget) -> Vec<MenuItemSpec> {
    match target {
        ContextTarget::File(path) => {
            let fkind = classify_file_icon(path);
            let parent_dir = path.parent().map(Path::to_path_buf);
            let mut items = vec![
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::FileType(fkind)),
                    label: "打开".into(),
                    shortcut: "Enter",
                    danger: false,
                    action: UiAction::OpenTreeFile(path.clone()),
                },
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::SplitColumns),
                    label: "在右侧分屏打开".into(),
                    shortcut: "",
                    danger: false,
                    action: UiAction::OpenInSplit(path.clone()),
                },
                MenuItemSpec::Divider,
            ];
            if let Some(dir) = parent_dir {
                items.push(MenuItemSpec::Command {
                    icon: Some(VectorIcon::NewFile),
                    label: "在同目录新建文件...".into(),
                    shortcut: "",
                    danger: false,
                    action: UiAction::NewFileIn(dir),
                });
            }
            items.extend([
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::Edit),
                    label: "重命名...".into(),
                    shortcut: "F2",
                    danger: false,
                    action: UiAction::RenamePath(path.clone()),
                },
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::Copy),
                    label: "复制完整路径".into(),
                    shortcut: "",
                    danger: false,
                    action: UiAction::CopyText(path.to_string_lossy().into_owned()),
                },
                MenuItemSpec::Divider,
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::Trash),
                    label: "删除文件...".into(),
                    shortcut: "Del",
                    danger: true,
                    action: UiAction::DeletePath(path.clone()),
                },
            ]);
            items
        }
        ContextTarget::Folder {
            path,
            is_project_root: false,
        } => vec![
            MenuItemSpec::Command {
                icon: Some(VectorIcon::NewFile),
                label: "在此新建文件...".into(),
                shortcut: "",
                danger: false,
                action: UiAction::NewFileIn(path.clone()),
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::FolderPlus),
                label: "在此新建文件夹...".into(),
                shortcut: "",
                danger: false,
                action: UiAction::NewFolderIn(path.clone()),
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Edit),
                label: "重命名文件夹...".into(),
                shortcut: "F2",
                danger: false,
                action: UiAction::RenamePath(path.clone()),
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Copy),
                label: "复制文件夹路径".into(),
                shortcut: "",
                danger: false,
                action: UiAction::CopyText(path.to_string_lossy().into_owned()),
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Trash),
                label: "删除文件夹...".into(),
                shortcut: "Del",
                danger: true,
                action: UiAction::DeletePath(path.clone()),
            },
        ],
        ContextTarget::Folder {
            path,
            is_project_root: true,
        } => vec![
            MenuItemSpec::Command {
                icon: Some(VectorIcon::NewFile),
                label: "在项目中新建文件...".into(),
                shortcut: "Ctrl+Alt+N",
                danger: false,
                action: UiAction::NewFileIn(path.clone()),
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::FolderPlus),
                label: "在项目中新建文件夹...".into(),
                shortcut: "Ctrl+Shift+N",
                danger: false,
                action: UiAction::NewFolderIn(path.clone()),
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Plus),
                label: "添加其他项目目录...".into(),
                shortcut: "Ctrl+O",
                danger: false,
                action: UiAction::PickFolderNative,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Copy),
                label: "复制项目根路径".into(),
                shortcut: "",
                danger: false,
                action: UiAction::CopyText(path.to_string_lossy().into_owned()),
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Close),
                label: "从工作台移除此项目".into(),
                shortcut: "",
                danger: true,
                action: UiAction::RemoveProject(path.clone()),
            },
        ],
        ContextTarget::SidebarEmpty => vec![
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Plus),
                label: "添加项目目录...".into(),
                shortcut: "Ctrl+O",
                danger: false,
                action: UiAction::PickFolderNative,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Sliders),
                label: "项目管理与历史缓存...".into(),
                shortcut: "Ctrl+Shift+O",
                danger: false,
                action: UiAction::OpenProjectManager,
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: Some(VectorIcon::NewFile),
                label: "新建空白标签页".into(),
                shortcut: "Ctrl+N",
                danger: false,
                action: UiAction::NewUntitledTab,
            },
        ],
        ContextTarget::EditorPane { .. } => vec![
            MenuItemSpec::Command {
                icon: None,
                label: "剪切".into(),
                shortcut: "Ctrl+X",
                danger: false,
                action: UiAction::EditorCut,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Copy),
                label: "复制".into(),
                shortcut: "Ctrl+C",
                danger: false,
                action: UiAction::EditorCopy,
            },
            MenuItemSpec::Command {
                icon: None,
                label: "粘贴".into(),
                shortcut: "Ctrl+V",
                danger: false,
                action: UiAction::EditorPaste,
            },
            MenuItemSpec::Divider,
            MenuItemSpec::Command {
                icon: None,
                label: "全选".into(),
                shortcut: "Ctrl+A",
                danger: false,
                action: UiAction::EditorSelectAll,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Search),
                label: "页内查找".into(),
                shortcut: "Ctrl+F",
                danger: false,
                action: UiAction::OpenInFileSearch,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::SplitColumns),
                label: "切换左右分屏".into(),
                shortcut: "Ctrl+\\",
                danger: false,
                action: UiAction::ToggleSplitPane,
            },
        ],
        ContextTarget::Tab(doc_id) => {
            let mut items = vec![
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::Close),
                    label: "关闭标签页".into(),
                    shortcut: "Ctrl+W",
                    danger: false,
                    action: UiAction::CloseTab(*doc_id),
                },
                MenuItemSpec::Command {
                    icon: Some(VectorIcon::Plus),
                    label: "新建空白标签页".into(),
                    shortcut: "Ctrl+N",
                    danger: false,
                    action: UiAction::NewUntitledTab,
                },
            ];
            if let Some(fp) = ws.doc(*doc_id).and_then(|d| d.file_path.clone()) {
                items.push(MenuItemSpec::Divider);
                items.push(MenuItemSpec::Command {
                    icon: Some(VectorIcon::SplitColumns),
                    label: "在右侧分屏打开".into(),
                    shortcut: "",
                    danger: false,
                    action: UiAction::OpenInSplit(fp.clone()),
                });
                items.push(MenuItemSpec::Command {
                    icon: Some(VectorIcon::Copy),
                    label: "复制文件路径".into(),
                    shortcut: "",
                    danger: false,
                    action: UiAction::CopyText(fp.to_string_lossy().into_owned()),
                });
            }
            items
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_menu_card(
    raw_x: f32,
    raw_y: f32,
    menu_w: f32,
    items: &[MenuItemSpec],
    theme: &Theme,
    shaper: &mut TextShaper,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    vw: f32,
    vh: f32,
    base_lh: f32,
    mouse_x: f32,
    mouse_y: f32,
    overlay: &mut RenderLayer,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    let row_h = (base_lh * 1.28).round().max(27.0);
    let div_h = 9.0;
    let mut total_h = 12.0;
    for item in items {
        total_h += match item {
            MenuItemSpec::Command { .. } => row_h,
            MenuItemSpec::Divider => div_h,
        };
    }

    let mx = raw_x.clamp(6.0, (vw - menu_w - 8.0).max(6.0)).round();
    let my = raw_y.clamp(6.0, (vh - total_h - 8.0).max(6.0)).round();

    overlay.bg_quads.push(QuadInstance::elevated(
        mx,
        my,
        menu_w,
        total_h,
        9.0,
        theme.bg_elevated,
        1.0,
        theme.border_popover,
        14.0,
    ));

    let mut cy = my + 6.0;
    for item in items {
        match item {
            MenuItemSpec::Divider => {
                overlay.fg_quads.push(QuadInstance::solid(
                    mx + 10.0,
                    (cy + div_h * 0.5).round(),
                    menu_w - 20.0,
                    1.0,
                    theme.border_hairline,
                ));
                cy += div_h;
            }
            MenuItemSpec::Command {
                icon,
                label,
                shortcut,
                danger,
                action,
            } => {
                let ir = Rect::new(mx + 6.0, cy, menu_w - 12.0, row_h);
                let hov = ir.contains(mouse_x, mouse_y);
                if hov {
                    overlay.fg_quads.push(QuadInstance::rounded(
                        ir.x,
                        ir.y,
                        ir.w,
                        ir.h,
                        5.5,
                        if *danger {
                            theme.danger_bg
                        } else {
                            theme.bg_hover
                        },
                        0.0,
                        Rgba::TRANSPARENT,
                    ));
                }

                let fg = if *danger {
                    theme.danger
                } else if hov {
                    theme.fg_primary
                } else {
                    theme.fg_secondary
                };

                if let Some(ic) = icon {
                    draw_icon(
                        overlay,
                        *ic,
                        ir.x + 8.0,
                        (ir.y + (ir.h - 14.0) * 0.5).round(),
                        14.0,
                        fg,
                    );
                }

                shaper.shape_styled(
                    label,
                    if hov { ui_bold } else { ui_style },
                    ir.x + 28.0,
                    ir.y,
                    ir.h,
                    ir.x + 26.0,
                    ir.x + ir.w - 64.0,
                    TAB_SPACES,
                    if *danger {
                        theme.danger
                    } else {
                        theme.fg_primary
                    },
                    &mut overlay.fg_mono_glyphs,
                    &mut overlay.color_glyphs,
                );

                if !shortcut.is_empty() {
                    let sw = shaper.x_offset_for_styled_byte(
                        shortcut,
                        ui_style,
                        shortcut.len(),
                        TAB_SPACES,
                    );
                    shaper.shape_styled(
                        shortcut,
                        ui_style,
                        ir.x + ir.w - sw - 8.0,
                        ir.y,
                        ir.h,
                        ir.x,
                        ir.x + ir.w,
                        TAB_SPACES,
                        theme.fg_muted,
                        &mut overlay.fg_mono_glyphs,
                        &mut overlay.color_glyphs,
                    );
                }

                hit_regions.push((ir, action.clone()));
                cy += row_h;
            }
        }
    }
}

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
            "页内搜索 (输入关键字)...".to_string()
        } else {
            format!("{query}▏")
        };
        shaper.shape_styled(
            &prompt,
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
            "搜索工作台项目文件 (输入文件名或路径缩写)...".to_string()
        } else {
            format!("{query_owned}▏")
        };
        shaper.shape_styled(
            &hdr,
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
            "✓ 添加为项目",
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

    // Single-line Folder CRUD & SaveAs Input / Confirmation Modals (Mouse Buttons + Enter/Esc)
    let is_save_as = matches!(ws.modal, WorkspaceModal::SaveAs { .. });
    let (icon, title, body, confirm_label, is_danger) = match &ws.modal {
        WorkspaceModal::NewFile { base_dir, input } => (
            VectorIcon::NewFile,
            format!("新建文件 (位于 {})", short_dir(base_dir)),
            format!("{input}▏"),
            "创建 (Enter)",
            false,
        ),
        WorkspaceModal::SaveAs {
            base_dir, input, ..
        } => (
            VectorIcon::Edit,
            format!("保存当前文档 (目录: {})", short_dir(base_dir)),
            format!("{input}▏"),
            "保存 (Enter)",
            false,
        ),
        WorkspaceModal::NewFolder { base_dir, input } => (
            VectorIcon::FolderPlus,
            format!("新建文件夹 (位于 {})", short_dir(base_dir)),
            format!("{input}▏"),
            "创建 (Enter)",
            false,
        ),
        WorkspaceModal::RenameEntry { target, input } => (
            VectorIcon::Edit,
            format!("重命名 {}", short_dir(target)),
            format!("{input}▏"),
            "确定 (Enter)",
            false,
        ),
        WorkspaceModal::ConfirmDelete { target } => (
            VectorIcon::Warning,
            "确认永久删除此项？".to_string(),
            target.to_string_lossy().into_owned(),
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
    shaper.shape_styled(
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

pub fn short_dir(p: &Path) -> String {
    p.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_else(|| p.to_str().unwrap_or("."))
        .to_string()
}
