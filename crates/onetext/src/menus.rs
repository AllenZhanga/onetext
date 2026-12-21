//! Floating Popovers:
//! 1. Top-Left Cascading Application Menu (`[OneText ▾]` -> `文件 / 编辑 / 视图 / 项目`).
//! 2. Right-Click Context Menu (`ContextTarget`: File, Folder, ProjectRoot, SidebarEmpty, EditorPane, Tab).

use std::path::Path;

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_workspace::{TAB_SPACES, Workspace, classify_file_icon};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{
    AppMenuCategory, AppOverlayMenu, ContextTarget, Rect, TelemetryHud, UiAction,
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
                icon: Some(VectorIcon::ProjectFolder),
                label: "打开文件...".into(),
                shortcut: "Ctrl+O",
                danger: false,
                action: UiAction::PickFileNative,
            },
            MenuItemSpec::Command {
                icon: Some(VectorIcon::FolderOpen),
                label: "打开项目文件夹...".into(),
                shortcut: "",
                danger: false,
                action: UiAction::PickFolderNative,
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
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Layers),
                label: "实时协作...".into(),
                shortcut: "",
                danger: false,
                action: UiAction::OpenCollabModal,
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
            MenuItemSpec::Command {
                icon: Some(VectorIcon::Search),
                label: "跨项目全文搜索与替换".into(),
                shortcut: "Ctrl+Shift+F",
                danger: false,
                action: UiAction::OpenWorkspaceSearch,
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
                icon: Some(VectorIcon::Layers),
                label: "打开文档结构大纲".into(),
                shortcut: "Ctrl+Alt+O",
                danger: false,
                action: UiAction::OpenOutlinePanel,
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
                icon: None,
                label: if ws.soft_wrap {
                    "关闭自动软换行".into()
                } else {
                    "开启自动软换行".into()
                },
                shortcut: "Alt+Z",
                danger: false,
                action: UiAction::ToggleSoftWrap,
            },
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

pub fn short_dir(p: &Path) -> String {
    p.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_else(|| p.to_str().unwrap_or("."))
        .to_string()
}
