//! Shared UI geometry, interactive action variants, top-left App Menu state,
//! and Right-Click Context Menu models.

use std::ops::Range;
use std::path::PathBuf;

use onetext_gpu::{QuadInstance, RenderLayer, TextShaper, TextStyle};
use onetext_workspace::{DocId, TAB_SPACES};

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;

/// Axis-aligned physical pixel rectangle for UI hit-testing and GPU scissor clipping.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    #[inline]
    pub fn to_scissor(self) -> [u32; 4] {
        [
            self.x.max(0.0).round() as u32,
            self.y.max(0.0).round() as u32,
            self.w.max(0.0).round() as u32,
            self.h.max(0.0).round() as u32,
        ]
    }
}

/// Top-level cascading categories in the top-left `[OneText ▾]` application menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMenuCategory {
    File,
    Edit,
    View,
    Projects,
}

/// Semantic target on which the user opened a right-click Context Menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextTarget {
    File(PathBuf),
    Folder {
        path: PathBuf,
        is_project_root: bool,
    },
    SidebarEmpty,
    EditorPane {
        pane_idx: usize,
    },
    Tab(DocId),
}

/// Active floating menu state (Top-left cascading App Menu or Right-Click Context Menu).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AppOverlayMenu {
    #[default]
    None,
    AppMenu {
        active_category: AppMenuCategory,
    },
    ContextMenu {
        x: f32,
        y: f32,
        target: ContextTarget,
    },
}

impl AppOverlayMenu {
    #[inline]
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Interactive UI action triggered by mouse clicks on chrome, menus, sidebar, or Markdown widgets.
#[derive(Clone, Debug)]
pub enum UiAction {
    // Top-left App Menu & Right-Click Overlay control
    ToggleAppMenu,
    HoverAppMenuCategory(AppMenuCategory),
    OpenContextMenu(f32, f32, ContextTarget),
    DismissOverlayMenu,

    // Chrome, Activity Bar, Marketplace, Terminal & Maven Plugins
    ToggleSidebar,
    SelectLeftActivity(String),
    ToggleBottomDock,
    SelectBottomPanel(String),
    ToggleRightDock,
    SelectRightPanel(String),
    ReloadPlugins,
    OpenPluginDetail(String),
    InstallPlugin(String),
    UninstallPlugin(String),
    OpenPluginPanel(String),
    OpenNativeTerminal(Option<PathBuf>),
    FocusTerminalInput,
    RestartTerminalShell,
    ClearTerminalOutput,
    RefreshMavenExplorer,
    ToggleMavenNode(String),
    ToggleMavenSkipTests,
    ToggleMavenOffline,
    ToggleMavenProfile(String),
    OpenMavenPom(PathBuf),
    RunMavenGoal {
        pom_path: PathBuf,
        dir: PathBuf,
        goal: String,
    },
    FocusTab(DocId),
    CloseTab(DocId),
    NewUntitledTab,
    CycleMarkdownMode,
    ToggleMdSyntaxReveal,
    ToggleSoftWrap,
    ToggleSplitPane,
    OpenFuzzyFinder,
    OpenInFileSearch,
    OpenWorkspaceSearch,
    FocusWorkspaceSearchField(onetext_workspace::SearchInputField),
    ToggleWorkspaceSearchCase,
    ReplaceAllInWorkspace,
    JumpToWorkspaceSearchHit {
        path: PathBuf,
        row: u32,
        byte_range: Range<usize>,
    },
    OpenOutlinePanel,
    JumpToOutlineOffset {
        row: u32,
        byte_offset: usize,
    },
    OpenProjectManager,

    // Project & File Tree operations
    PickFileNative,
    PickFolderNative,
    ForceOpenAsText(DocId),
    PromptOpenFolder,
    BrowseIntoFolder(PathBuf),
    ConfirmOpenFolder(PathBuf),
    AddProject(PathBuf),
    RemoveProject(PathBuf),
    FocusProject(PathBuf),
    ForgetRecentProject(PathBuf),
    PromptNewFile,
    PromptNewFolder,
    PromptRenameSelected,
    PromptDeleteSelected,
    NewFileIn(PathBuf),
    NewFolderIn(PathBuf),
    RenamePath(PathBuf),
    DeletePath(PathBuf),
    OpenInSplit(PathBuf),
    CopyText(String),
    ToggleTreeDir(PathBuf),
    OpenTreeFile(PathBuf),

    // Editor & Zoom menu commands
    EditorUndo,
    EditorRedo,
    EditorCut,
    EditorCopy,
    EditorPaste,
    EditorSelectAll,
    EditorSave,
    EditorSaveAs,
    ZoomDelta(i32),
    ZoomReset,
    QuitApp,

    // Image Preview Viewer controls
    ImageZoomStep(f32),
    ImageZoomFit,
    ImageZoomOneToOne,

    // Live Markdown & Modal widgets
    ToggleCheckbox {
        pane_idx: usize,
        row: u32,
    },
    InsertBlockBelow {
        pane_idx: usize,
        after_row: u32,
    },
    StartBlockDrag {
        pane_idx: usize,
        block_idx: usize,
    },
    TableAddRow(usize),
    TableAddCol(usize),
    TableFormat(usize),
    ToggleMermaidSource {
        pane_idx: usize,
        start_row: u32,
    },
    FormatInline(&'static str),
    FormatLink,
    ExecuteSlashCommand(usize),
    PickFuzzyFile(PathBuf),
    SearchStep(bool),
    SubmitModal,
    CloseModal,
    ConsumeModalClick,

    // M3 Real-Time Collaboration
    OpenCollabModal,
    SwitchCollabTab(onetext_workspace::CollabModalTab),
    FocusCollabField(onetext_workspace::CollabModalField),
    ToggleCollabLanDiscoverable,
    ToggleCollabRequireApproval,
    ToggleCollabE2ee,
    StartLocalCollabHost,
    StartRelayCollabHost,
    JoinCollabByUrl,
    JoinCollabLanRoom {
        addr: String,
        room_id: String,
        title: String,
    },
    CopyCollabLink {
        editable: bool,
    },
    LeaveOrCloseCollab,
    RotateCollabTokens,
    DecideCollabKnock {
        peer_id: u64,
        grant: Option<onetext_workspace::PeerRole>,
    },
    ToggleFollowPeer(u64),
    SetPeerRole {
        peer_id: u64,
        role: onetext_workspace::PeerRole,
    },
    KickCollabPeer(u64),
}

/// Per-pane geometry recorded during frame construction for accurate mouse hit-testing & scrolling.
#[derive(Clone, Copy, Debug)]
pub struct PaneLayout {
    pub pane_idx: usize,
    pub rect: Rect,
    pub gutter_w: f32,
    pub text_pad_left: f32,
    pub live_markdown: bool,
    pub is_text_editor: bool,
    pub content_max_w: f32,
    pub visible_content_w: f32,
    pub h_scrollbar_track: Option<Rect>,
    pub h_scrollbar_thumb: Option<Rect>,
    pub v_scrollbar_track: Option<Rect>,
    pub v_scrollbar_thumb: Option<Rect>,
}

#[derive(Clone, Debug, Default)]
pub struct TelemetryHud {
    pub ttff_ms: f64,
    pub last_frame_us: u64,
    pub rss_mb: f64,
    pub cursor_visible: bool,
    pub mouse_x: f32,
    pub mouse_y: f32,
    pub dragging_block: Option<(usize, u32)>,
    pub overlay_menu: AppOverlayMenu,
    pub software_renderer: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FrameUiOutput {
    pub sidebar_rect: Option<Rect>,
    pub bottom_dock_rect: Option<Rect>,
    pub right_dock_rect: Option<Rect>,
    pub panes: Vec<PaneLayout>,
    pub hit_regions: Vec<(Rect, UiAction)>,
    pub context_regions: Vec<(Rect, ContextTarget)>,
    pub active_cursor_screen: (f32, f32, f32),
}

/// Draws a right-aligned text pill button and registers its hit region. Returns the button's left `x`.
#[allow(clippy::too_many_arguments)]
pub fn draw_pill_button(
    layer: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    style: TextStyle,
    right_edge_x: f32,
    y: f32,
    h: f32,
    label: &str,
    active: bool,
    mouse_x: f32,
    mouse_y: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> f32 {
    let tw = shaper.x_offset_for_styled_byte(label, style, label.len(), TAB_SPACES);
    let w = (tw + 18.0).round();
    let x = right_edge_x - w;
    let rect = Rect::new(x, y, w, h);
    let hov = rect.contains(mouse_x, mouse_y);

    layer.bg_quads.push(QuadInstance::rounded(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        5.0,
        if active {
            theme.accent_bg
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
    shaper.shape_styled(
        label,
        style,
        rect.x + 9.0,
        rect.y,
        rect.h,
        rect.x,
        rect.x + rect.w,
        TAB_SPACES,
        if active || hov {
            theme.accent
        } else {
            theme.fg_secondary
        },
        &mut layer.fg_mono_glyphs,
        &mut layer.color_glyphs,
    );
    hit_regions.push((rect, action));
    x
}

/// Draws a square/compact GPU vector icon button with subtle hover feedback.
#[allow(clippy::too_many_arguments)]
pub fn draw_icon_button(
    layer: &mut RenderLayer,
    theme: &Theme,
    rect: Rect,
    icon: VectorIcon,
    active: bool,
    danger_hover: bool,
    mouse_x: f32,
    mouse_y: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> bool {
    let hov = rect.contains(mouse_x, mouse_y);
    if active || hov {
        layer.bg_quads.push(QuadInstance::rounded(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            5.0,
            if hov && danger_hover {
                theme.danger_bg
            } else if active {
                theme.accent_bg
            } else {
                theme.bg_hover
            },
            0.0,
            onetext_gpu::Rgba::TRANSPARENT,
        ));
    }
    let color = if hov && danger_hover {
        theme.danger
    } else if active {
        theme.accent
    } else if hov {
        theme.fg_primary
    } else {
        theme.fg_secondary
    };
    let icon_sz = (rect.h - 10.0).clamp(12.0, 16.0);
    let ix = (rect.x + (rect.w - icon_sz) * 0.5).round();
    let iy = (rect.y + (rect.h - icon_sz) * 0.5).round();
    draw_icon(layer, icon, ix, iy, icon_sz, color);
    hit_regions.push((rect, action));
    hov
}

/// Truncates `text` cleanly at UTF-8 character boundaries with `"..."` so it fits within `max_w` pixels
/// without ever slicing glyphs in half against a sidebar/card border.
pub fn fit_text_ellipsis(
    shaper: &mut TextShaper,
    text: &str,
    style: TextStyle,
    max_w: f32,
) -> String {
    if max_w <= 18.0 || text.is_empty() {
        return String::new();
    }
    let full_w = shaper.x_offset_for_styled_byte(text, style, text.len(), TAB_SPACES);
    if full_w <= max_w {
        return text.to_string();
    }
    let dots = "...";
    let dots_w = shaper.x_offset_for_styled_byte(dots, style, dots.len(), TAB_SPACES);
    let budget = (max_w - dots_w).max(4.0);
    let cut_byte = shaper.byte_at_styled_x(text, style, budget, TAB_SPACES);
    let mut end = cut_byte.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{dots}", text[..end].trim_end())
}
