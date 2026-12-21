//! Workspace orchestrator for OneText: Multi-Tab & Split Panes, Multi-Cursor & Undo/Redo Documents,
//! OS Clipboard, Folder Explorer CRUD (`notify` live watch), `Ctrl+P` Fuzzy Finder, `Ctrl+F` Search,
//! `/` Slash Menu state, and Hot-Exit crash recovery persistence.

mod clipboard;
mod collab;
mod document;
mod extension;
mod file_inspect;
mod file_tree;
mod finder;
mod maven;
mod outline;
mod plugins_host;
mod project_search;

use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use onetext_display_map::{DisplayMap, MarkdownViewMode};
use onetext_markdown::{SlashCommand, filter_slash_commands};
use onetext_syntax::LanguageId;
use serde::{Deserialize, Serialize};

pub use clipboard::ClipboardHub;
pub use collab::{
    CollabConfig, CollabModalField, CollabModalTab, CollabPollResult, DocCollabSession,
    RemotePeerView, ResolvedRemotePeer, RoomShareInfo, WorkspaceCollabHub,
};
pub use document::{DocId, Document, DocumentViewKind, Selection, TAB_SPACES};
pub use onetext_relay::{
    CollabConnectionStatus, DiscoveredLanRoom, KnockRequestInfo, PeerRole, RoomLink,
    WakeupCallback, normalize_relay_addr,
};
pub use extension::{
    ActivityIconId, DockSlot, ExtensionRegistry, MarketplacePlugin, PanelDescriptor,
    WorkbenchDockState,
};
pub use file_inspect::{
    FileIconKind, FileOpenDisposition, MAX_DIRECT_OPEN_BYTES, classify_file_icon,
    decode_bytes_to_utf8, format_file_size, inspect_file_for_open,
};
pub use file_tree::{FileTree, FlatTreeEntry, ProjectRoot};
pub use finder::{FuzzyMatch, fuzzy_match_files, fuzzy_match_multi_projects};
pub use maven::{
    MAVEN_LIFECYCLE_GOALS, MavenDependency, MavenExplorerState, MavenPluginEntry,
    MavenProjectModule, MavenProjectNode, discover_maven_modules, discover_maven_projects,
    parse_pom_xml, resolve_maven_invocation,
};
pub use outline::{OutlineItem, active_outline_index, extract_document_outline};
pub use plugins_host::{DetectedTerminalEnv, TerminalPluginHost};
pub use vt100;
pub use project_search::{
    InMemoryDocOverlay, ProjectSearchHit, ProjectSearchState, SearchInputField, replace_all_in_text,
};

/// Resolves the cross-platform persistent user config directory for OneText
/// (`~/.config/onetext` on Linux/SpinelOS, `~/Library/Application Support/onetext` on macOS,
/// `%APPDATA%\onetext` on Windows, or `$ONETEXT_CONFIG_DIR` when overridden).
pub fn default_config_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("ONETEXT_CONFIG_DIR")
        && !override_dir.trim().is_empty()
    {
        return PathBuf::from(override_dir);
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support/onetext");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("onetext");
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join("onetext");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("onetext");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config/onetext");
    }
    std::env::temp_dir().join("onetext-config")
}

/// Independent viewport pane mounted onto a [`DocId`] (enables zero-copy Split Panes & Markdown Split Sync).
pub struct EditorPane {
    pub doc_id: DocId,
    pub display_map: DisplayMap,
    /// Optional per-pane Markdown view override (used in `SplitSync` so Pane 0 = Raw and Pane 1 = Live).
    pub md_mode_override: Option<MarkdownViewMode>,
    pub scroll_y_px: f64,
    pub scroll_x_px: f32,
}

impl EditorPane {
    pub fn new(doc_id: DocId, base_line_h: f32, row_count: u32, version: u64) -> Self {
        Self {
            doc_id,
            display_map: DisplayMap::new_uniform(base_line_h, row_count, version),
            md_mode_override: None,
            scroll_y_px: 0.0,
            scroll_x_px: 0.0,
        }
    }
}

/// Active floating modal / prompt in the workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WorkspaceModal {
    #[default]
    None,
    FuzzyFinder {
        query: String,
        selected: usize,
    },
    InFileSearch {
        query: String,
    },
    NewFile {
        base_dir: PathBuf,
        input: String,
    },
    SaveAs {
        doc_id: DocId,
        base_dir: PathBuf,
        input: String,
    },
    NewFolder {
        base_dir: PathBuf,
        input: String,
    },
    RenameEntry {
        target: PathBuf,
        input: String,
    },
    ConfirmDelete {
        target: PathBuf,
    },
    OpenFolder {
        current_dir: PathBuf,
        subdirs: Vec<PathBuf>,
        selected: usize,
    },
    ProjectManager {
        selected: usize,
    },
    Collab {
        tab: CollabModalTab,
        focused_field: CollabModalField,
        join_url: String,
        passcode_input: String,
        relay_url_input: String,
        display_name_input: String,
        feedback: Option<String>,
    },
}

/// Active `/` Slash Command menu state in Live Markdown Mode.
#[derive(Clone, Debug)]
pub struct SlashMenuState {
    pub slash_byte_offset: usize,
    pub query: String,
    pub selected: usize,
}

#[derive(Serialize, Deserialize)]
struct HotExitTab {
    file_path: Option<PathBuf>,
    title: String,
    dirty: bool,
    unsaved_content: Option<String>,
    cursor_offset: usize,
}

#[derive(Serialize, Deserialize)]
struct WorkspacePersistedState {
    #[serde(default = "default_state_version")]
    version: u32,
    #[serde(default)]
    projects: Vec<PathBuf>,
    #[serde(default)]
    recent_projects: Vec<PathBuf>,
    #[serde(default)]
    expanded_dirs: Vec<PathBuf>,
    #[serde(default)]
    selected_path: Option<PathBuf>,
    #[serde(default = "default_true")]
    sidebar_visible: bool,
    #[serde(default = "default_true")]
    soft_wrap: bool,
    #[serde(default)]
    docks: WorkbenchDockState,
    #[serde(default)]
    active_tab_idx: usize,
    #[serde(default)]
    tabs: Vec<HotExitTab>,
}

const fn default_state_version() -> u32 {
    2
}

const fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct LegacyHotExitSession {
    workspace_root: Option<PathBuf>,
    sidebar_visible: bool,
    active_tab_idx: usize,
    tabs: Vec<HotExitTab>,
}

/// Top-level application workspace state.
pub struct Workspace {
    pub file_tree: FileTree,
    pub extensions: ExtensionRegistry,
    pub docks: WorkbenchDockState,
    pub terminal: TerminalPluginHost,
    pub maven: MavenExplorerState,
    pub project_search: ProjectSearchState,
    pub collab: WorkspaceCollabHub,
    pub sidebar_visible: bool,
    pub sidebar_width_px: f32,
    pub left_panel_scroll_y_px: f32,
    pub soft_wrap: bool,

    documents: Vec<Document>,
    next_doc_seq: usize,
    pub tabs: Vec<DocId>,

    pub panes: Vec<EditorPane>,
    pub active_pane: usize,
    /// True when the extra split pane was auto-opened specifically by `MarkdownViewMode::SplitSync`.
    auto_md_split_active: bool,

    pub clipboard: ClipboardHub,
    pub modal: WorkspaceModal,
    pub slash_menu: Option<SlashMenuState>,
    pub status_notice: Option<String>,
    pub config_dir: Option<PathBuf>,
}

impl Workspace {
    /// Bootstraps the workspace from an optional CLI file/folder path and persistent config directory.
    pub fn bootstrap(cli_target: Option<&Path>, config_dir: Option<&Path>) -> Self {
        let mut ws = Self {
            file_tree: FileTree::new(None),
            extensions: ExtensionRegistry::new(config_dir),
            docks: WorkbenchDockState::default(),
            terminal: TerminalPluginHost::new(),
            maven: MavenExplorerState::new(),
            project_search: ProjectSearchState::new(),
            collab: WorkspaceCollabHub::new(config_dir),
            sidebar_visible: true,
            sidebar_width_px: 260.0,
            left_panel_scroll_y_px: 0.0,
            soft_wrap: true,
            documents: Vec::new(),
            next_doc_seq: 1,
            tabs: Vec::new(),
            panes: Vec::new(),
            active_pane: 0,
            auto_md_split_active: false,
            clipboard: ClipboardHub::new(),
            modal: WorkspaceModal::None,
            slash_menu: None,
            status_notice: None,
            config_dir: config_dir.map(Path::to_path_buf),
        };

        let restored = if let Some(cdir) = config_dir {
            ws.try_restore_state(cdir)
        } else {
            false
        };
        ws.sanitize_dock_active_panels();

        if let Some(target) = cli_target {
            if let Some(proj_root) = FileTree::resolve_initial_root(Some(target)) {
                let _ = ws.file_tree.add_project(proj_root);
            }
            if !target.is_dir() {
                let _ = ws.open_or_focus_file(target.to_path_buf());
            }
        } else if !restored
            && let Some(initial_root) = FileTree::resolve_initial_root(None)
        {
            let _ = ws.file_tree.add_project(initial_root);
        }

        if ws.tabs.is_empty() {
            ws.open_welcome_document();
        }

        ws.persist_now();
        ws
    }

    /// Mounts a project directory alongside existing open projects and immediately persists workspace state.
    pub fn add_project_dir(&mut self, dir: PathBuf) -> Option<PathBuf> {
        self.file_tree.add_project(dir).inspect(|added| {
            self.maven.refresh(self.file_tree.projects());
            self.sidebar_visible = true;
            self.docks.active_left_panel = "onetext.explorer".into();
            let name = added
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("项目")
                .to_string();
            self.status_notice = Some(format!("已打开项目: {name}"));
            self.persist_now();
        })
    }

    // ========================================================================
    // 4-Zone Extensible Dock & Plugin Switching
    // ========================================================================

    fn sanitize_dock_active_panels(&mut self) {
        if self
            .extensions
            .panel_by_id(&self.docks.active_left_panel)
            .is_none_or(|p| p.slot != DockSlot::LeftPrimary)
        {
            self.docks.active_left_panel = "onetext.explorer".into();
        }
        if !self.extensions.has_panels_in_slot(DockSlot::BottomPanel) {
            self.docks.bottom_visible = false;
            self.docks.active_bottom_panel.clear();
        } else if self
            .extensions
            .panel_by_id(&self.docks.active_bottom_panel)
            .is_none_or(|p| p.slot != DockSlot::BottomPanel)
            && let Some(first) = self
                .extensions
                .panels_for_slot(DockSlot::BottomPanel)
                .first()
        {
            self.docks.active_bottom_panel = first.id.clone();
        }
        if !self.extensions.has_panels_in_slot(DockSlot::RightAuxiliary) {
            self.docks.right_visible = false;
            self.docks.active_right_panel.clear();
        } else if self
            .extensions
            .panel_by_id(&self.docks.active_right_panel)
            .is_none_or(|p| p.slot != DockSlot::RightAuxiliary)
            && let Some(first) = self
                .extensions
                .panels_for_slot(DockSlot::RightAuxiliary)
                .first()
        {
            self.docks.active_right_panel = first.id.clone();
        }
    }

    /// VS Code-style Activity Bar tab click:
    /// - Clicking the already-active panel while the left dock is open collapses the left dock.
    /// - Clicking any other panel activates it and expands the left dock.
    pub fn select_left_activity(&mut self, panel_id: &str) {
        self.terminal.input_focused = false;
        if self.sidebar_visible && self.docks.active_left_panel == panel_id {
            self.sidebar_visible = false;
        } else {
            if self.docks.active_left_panel != panel_id {
                self.left_panel_scroll_y_px = 0.0;
            }
            self.docks.active_left_panel = panel_id.to_string();
            self.sidebar_visible = true;
        }
        self.sanitize_dock_active_panels();
        self.persist_now();
    }

    pub fn ensure_terminal_started(&mut self) {
        let dir = self.active_working_dir();
        self.terminal.ensure_started(&dir);
    }

    pub fn toggle_bottom_dock(&mut self) {
        if !self.extensions.has_panels_in_slot(DockSlot::BottomPanel) {
            return;
        }
        self.docks.bottom_visible = !self.docks.bottom_visible;
        if !self.docks.bottom_visible {
            self.terminal.input_focused = false;
        } else if self.docks.active_bottom_panel == "onetext.terminal" {
            self.ensure_terminal_started();
            self.terminal.input_focused = true;
        }
        self.sanitize_dock_active_panels();
        self.persist_now();
    }

    pub fn select_bottom_panel(&mut self, panel_id: &str) {
        self.docks.active_bottom_panel = panel_id.to_string();
        self.docks.bottom_visible = true;
        if panel_id == "onetext.terminal" {
            self.ensure_terminal_started();
            self.terminal.input_focused = true;
        } else {
            self.terminal.input_focused = false;
        }
        self.sanitize_dock_active_panels();
        self.persist_now();
    }

    pub fn toggle_right_dock(&mut self) {
        if !self.extensions.has_panels_in_slot(DockSlot::RightAuxiliary) {
            return;
        }
        self.docks.right_visible = !self.docks.right_visible;
        self.sanitize_dock_active_panels();
        self.persist_now();
    }

    pub fn select_right_panel(&mut self, panel_id: &str) {
        self.docks.active_right_panel = panel_id.to_string();
        self.docks.right_visible = true;
        self.sanitize_dock_active_panels();
        self.persist_now();
    }

    /// Rescans `<config_dir>/plugins/*/plugin.toml` for external extensions at runtime.
    pub fn reload_plugins(&mut self) {
        self.extensions.rebuild_all();
        self.sanitize_dock_active_panels();
        let installed_n = self
            .extensions
            .marketplace_plugins()
            .iter()
            .filter(|p| p.installed)
            .count();
        self.status_notice = Some(format!("扩展列表已刷新（已启用 {installed_n} 个插件）"));
    }

    /// Resolves the best active directory for launching OS Terminal or running Maven commands.
    pub fn active_working_dir(&self) -> PathBuf {
        self.file_tree
            .active_project_root()
            .map(Path::to_path_buf)
            .or_else(|| {
                self.active_doc()
                    .and_then(|d| d.file_path.as_ref())
                    .and_then(|p| p.parent().map(Path::to_path_buf))
            })
            .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(std::env::temp_dir)
    }

    /// Opens (or focuses) the VS Code-style Extension Detail Tab in the center editor area.
    pub fn open_plugin_detail_tab(&mut self, plugin_id: &str) {
        self.terminal.input_focused = false;
        self.extensions.selected_marketplace_id = Some(plugin_id.to_string());
        if let Some(existing_id) = self.documents.iter().find_map(|d| match &d.view_kind {
            DocumentViewKind::PluginDetail { plugin_id: pid } if pid == plugin_id => Some(d.id),
            _ => None,
        }) {
            self.focus_doc(existing_id);
            return;
        }
        let name = self
            .extensions
            .marketplace_by_id(plugin_id)
            .map_or_else(|| plugin_id.to_string(), |p| p.name.clone());
        let id = self.alloc_doc_id();
        let doc = Document::new_plugin_detail(id, plugin_id.to_string(), format!("扩展: {name}"));
        self.register_and_focus_doc(doc);
    }

    pub fn install_marketplace_plugin(&mut self, plugin_id: &str) {
        match self.extensions.install_plugin(plugin_id) {
            Ok((_panel_id, slot)) => {
                self.sanitize_dock_active_panels();
                self.persist_now();
                let name = self
                    .extensions
                    .marketplace_by_id(plugin_id)
                    .map_or(plugin_id, |p| p.name.as_str());
                self.status_notice = Some(format!(
                    "已安装 {name} — 已按插件配置添加至{}",
                    slot.display_label()
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("安装插件失败: {e}"));
            }
        }
    }

    pub fn uninstall_marketplace_plugin(&mut self, plugin_id: &str) {
        match self.extensions.uninstall_plugin(plugin_id) {
            Ok(name) => {
                self.sanitize_dock_active_panels();
                self.persist_now();
                self.status_notice = Some(format!("已卸载插件: {name}"));
            }
            Err(e) => {
                self.status_notice = Some(format!("卸载插件失败: {e}"));
            }
        }
    }

    /// Opens the dock slot (`left`, `bottom`, or `right`) where `plugin_id` declared itself.
    pub fn activate_plugin_panel(&mut self, plugin_id: &str) {
        let Some((panel_id, slot, installed)) = self
            .extensions
            .marketplace_by_id(plugin_id)
            .map(|p| (p.panel_id.clone(), p.slot, p.installed))
        else {
            return;
        };
        if !installed {
            self.install_marketplace_plugin(plugin_id);
        }
        match slot {
            DockSlot::LeftPrimary => {
                self.docks.active_left_panel = panel_id;
                self.sidebar_visible = true;
            }
            DockSlot::BottomPanel => {
                self.docks.active_bottom_panel = panel_id;
                self.docks.bottom_visible = true;
            }
            DockSlot::RightAuxiliary => {
                self.docks.active_right_panel = panel_id;
                self.docks.right_visible = true;
            }
        }
        self.sanitize_dock_active_panels();
        self.persist_now();
    }

    /// Spawns the OS-detected native terminal window (`spinel-terminal` / `Terminal.app` / `wt.exe` / `PowerShell`) at `dir`.
    pub fn launch_native_terminal(&mut self, custom_dir: Option<PathBuf>) {
        let dir = custom_dir.unwrap_or_else(|| self.active_working_dir());
        match self.terminal.launch_native_os_terminal(&dir) {
            Ok(msg) => self.status_notice = Some(msg),
            Err(e) => self.status_notice = Some(e),
        }
    }

    /// Opens the Bottom `Terminal` interactive PTY shell and runs `cmd` inside `dir`.
    pub fn run_terminal_command(&mut self, cmd: &str, custom_dir: Option<PathBuf>) {
        let dir = custom_dir.unwrap_or_else(|| self.active_working_dir());
        self.docks.active_bottom_panel = "onetext.terminal".into();
        self.docks.bottom_visible = true;
        self.terminal.input_focused = true;
        self.terminal.run_command_in_shell(cmd, &dir);
        self.persist_now();
    }

    /// Detaches a mounted project from the sidebar (without deleting files on disk) and persists immediately.
    pub fn remove_project_dir(&mut self, project_path: &Path) -> bool {
        let name = project_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("项目")
            .to_string();
        let removed = self.file_tree.remove_project(project_path);
        if removed {
            self.maven.refresh(self.file_tree.projects());
            self.status_notice = Some(format!("已从工作台移除项目: {name}（历史记录已保留）"));
            self.persist_now();
        }
        removed
    }

    /// Removes a path from historical `recent_projects` and persists immediately.
    pub fn forget_recent_project(&mut self, project_path: &Path) {
        self.file_tree.forget_recent_project(project_path);
        self.persist_now();
    }

    /// Persists workspace state immediately if `self.config_dir` is configured.
    pub fn persist_now(&self) {
        if let Some(ref cdir) = self.config_dir {
            self.save_state(cdir);
        }
    }

    fn alloc_doc_id(&mut self) -> DocId {
        let id = DocId(self.next_doc_seq);
        self.next_doc_seq += 1;
        id
    }

    pub fn open_welcome_document(&mut self) -> DocId {
        let welcome_md = concat!(
            "# OneText (M1 + M2) — 极速代码与飞书级 Markdown 统一工作台\n",
            "\n",
            "> [!TIP] 核心快捷键速览\n",
            "> `Ctrl+B` 侧边栏 / Markdown 加粗 · `Ctrl+P` 模糊搜文件 · `Ctrl+F` 页内搜索 · `Ctrl+\\` 分屏 · `Ctrl+Shift+M` 切换 融合块/纯源码/双栏对照\n",
            "\n",
            "## 1. 交互式待办与 `/` 斜杠命令\n",
            "\n",
            "- [x] 系统剪贴板 `Ctrl+C / Ctrl+X / Ctrl+V`（无选区时自动剪切/复制整行）与 `O(1)` 撤销 `Ctrl+Z`\n",
            "- [x] 左侧文件夹管理器（点击打开、展开折叠、`+File` 新建文件、`+Dir` 新建目录、`Ren` 重命名、`Del` 删除）\n",
            "- [ ] 试着直接点击左侧复选框，或在下方空行输入 `/` 呼出斜杠块菜单！\n",
            "\n",
            "## 2. 嵌入式满血代码块（Tree-sitter 实时高亮）\n",
            "\n",
            "```rust\n",
            "pub fn render_frame(rope: &Rope, anchors: &[Anchor]) -> Result<u64, &'static str> {\n",
            "    // 支持 Ctrl+D 多光标选词、Ctrl+/ 注释切换与 120Hz 极速滚动\n",
            "    Ok(rope.len() as u64)\n",
            "}\n",
            "```\n",
            "\n",
            "## 3. 原生 GPU 可视表格（点击单元格编辑，`Tab` 跳格/自动增行）\n",
            "\n",
            "| 模块 | 核心能力 | 实测帧耗时 |\n",
            "| :--- | :--- | ---: |\n",
            "| onetext-rope | SumTree + Anchor + 100MB mmap | 15 us |\n",
            "| onetext-markdown | 纯 GFM 所见即所得 + / 命令 | 135 us |\n",
        );

        let id = self.alloc_doc_id();
        let doc = Document::new_untitled(id, "WELCOME.md", welcome_md, LanguageId::Markdown);
        self.register_and_focus_doc(doc);
        id
    }

    fn register_and_focus_doc(&mut self, doc: Document) {
        let id = doc.id;
        let rows = doc.buffer.line_count();
        let ver = doc.buffer.version();
        self.documents.push(doc);
        if !self.tabs.contains(&id) {
            self.tabs.push(id);
        }
        if self.panes.is_empty() {
            self.panes.push(EditorPane::new(id, 22.0, rows, ver));
            self.active_pane = 0;
        } else {
            let p_idx = self.active_pane.min(self.panes.len() - 1);
            self.panes[p_idx].doc_id = id;
            self.panes[p_idx].scroll_y_px = 0.0;
            self.panes[p_idx].scroll_x_px = 0.0;
            self.panes[p_idx].md_mode_override = None;
        }
        self.sync_markdown_split_panes();
    }

    /// Force-reopens a currently blocked document tab as editable text (up to 16 MiB).
    pub fn force_open_doc_as_text(&mut self, doc_id: DocId) -> Result<(), String> {
        let Some(path) = self
            .documents
            .iter()
            .find(|d| d.id == doc_id)
            .and_then(|d| d.file_path.clone())
        else {
            return Err("未找到对应的文件路径".into());
        };
        let replacement = Document::force_open_as_text(doc_id, path.clone())
            .map_err(|e| format!("无法以文本打开 {}: {e}", path.display()))?;
        if let Some(slot) = self.documents.iter_mut().find(|d| d.id == doc_id) {
            *slot = replacement;
        }
        self.focus_doc(doc_id);
        self.status_notice = Some("已强制以文本模式打开文件".into());
        Ok(())
    }

    /// Opens `path` from disk (or focuses its existing tab if already open!).
    pub fn open_or_focus_file(&mut self, path: PathBuf) -> Result<DocId, String> {
        let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if let Some(existing) = self.documents.iter().find(|d| {
            d.file_path
                .as_ref()
                .is_some_and(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == canonical)
        }) {
            let id = existing.id;
            self.focus_doc(id);
            self.file_tree.reveal_path(&canonical);
            return Ok(id);
        }

        let id = self.alloc_doc_id();
        let doc = Document::open_file(id, canonical.clone())
            .map_err(|e| format!("无法打开 {}: {e}", canonical.display()))?;
        self.register_and_focus_doc(doc);
        self.file_tree.reveal_path(&canonical);
        self.persist_now();
        Ok(id)
    }

    pub fn create_untitled_tab(&mut self) -> DocId {
        let id = self.alloc_doc_id();
        let title = format!("untitled-{}.md", id.0);
        let doc = Document::new_untitled(id, title, "", LanguageId::Markdown);
        self.register_and_focus_doc(doc);
        id
    }

    pub fn focus_doc(&mut self, id: DocId) {
        if !self.documents.iter().any(|d| d.id == id) {
            return;
        }
        if !self.tabs.contains(&id) {
            self.tabs.push(id);
        }
        if self.panes.is_empty() {
            self.panes.push(EditorPane::new(id, 22.0, 1, 0));
            self.active_pane = 0;
        } else {
            let idx = self.active_pane.min(self.panes.len() - 1);
            self.panes[idx].doc_id = id;
            self.panes[idx].md_mode_override = None;
        }
        self.slash_menu = None;
        self.sync_markdown_split_panes();
    }

    pub fn close_tab(&mut self, id: DocId) {
        let Some(tab_pos) = self.tabs.iter().position(|&t| t == id) else {
            return;
        };
        self.tabs.remove(tab_pos);
        self.documents.retain(|d| d.id != id);

        if self.tabs.is_empty() {
            self.panes.clear();
            self.auto_md_split_active = false;
            self.open_welcome_document();
            self.persist_now();
            return;
        }

        let fallback = self.tabs[tab_pos.min(self.tabs.len() - 1)];
        for pane in &mut self.panes {
            if pane.doc_id == id {
                pane.doc_id = fallback;
                pane.scroll_y_px = 0.0;
                pane.scroll_x_px = 0.0;
                pane.md_mode_override = None;
            }
        }
        self.sync_markdown_split_panes();
        self.persist_now();
    }

    pub fn cycle_tab(&mut self, forward: bool) {
        if self.tabs.len() <= 1 {
            return;
        }
        let cur_id = self.active_doc_id();
        let pos = self.tabs.iter().position(|&t| t == cur_id).unwrap_or(0);
        let next = if forward {
            (pos + 1) % self.tabs.len()
        } else {
            (pos + self.tabs.len() - 1) % self.tabs.len()
        };
        self.focus_doc(self.tabs[next]);
    }

    /// `Ctrl + \`: Toggles side-by-side Split Pane editing!
    pub fn toggle_split_pane(&mut self) {
        self.auto_md_split_active = false;
        if self.panes.len() > 1 {
            let keep = self.active_pane.min(self.panes.len() - 1);
            let mut kept_pane = self.panes.swap_remove(keep);
            kept_pane.md_mode_override = None;
            self.panes.clear();
            self.panes.push(kept_pane);
            self.active_pane = 0;
            if let Some(doc) = self.active_doc_mut()
                && doc.md_view_mode == MarkdownViewMode::SplitSync
            {
                doc.md_view_mode = MarkdownViewMode::LiveBlock;
            }
        } else if let Some(first) = self.panes.first() {
            let clone_pane = EditorPane {
                doc_id: first.doc_id,
                display_map: first.display_map.clone(),
                md_mode_override: None,
                scroll_y_px: first.scroll_y_px,
                scroll_x_px: first.scroll_x_px,
            };
            self.panes.push(clone_pane);
            self.active_pane = 1;
        }
    }

    /// `Ctrl + Shift + M`: Zero-overhead `0ms` cycle between Markdown `LiveBlock` -> `RawSource` -> `SplitSync`!
    pub fn cycle_markdown_view_mode(&mut self) {
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        if !doc.is_markdown() {
            return;
        }
        doc.md_view_mode = doc.md_view_mode.cycle_next();
        self.slash_menu = None;
        self.sync_markdown_split_panes();
    }

    /// Automatically manages dual-pane zero-copy projection when `MarkdownViewMode::SplitSync` is selected.
    pub fn sync_markdown_split_panes(&mut self) {
        let active_id = self.active_doc_id();
        let mode = self
            .doc(active_id)
            .filter(|d| d.is_markdown())
            .map(|d| d.md_view_mode);

        if mode == Some(MarkdownViewMode::SplitSync) {
            if self.panes.len() == 1 {
                self.panes[0].md_mode_override = Some(MarkdownViewMode::RawSource);
                let live_pane = EditorPane {
                    doc_id: active_id,
                    display_map: self.panes[0].display_map.clone(),
                    md_mode_override: Some(MarkdownViewMode::LiveBlock),
                    scroll_y_px: self.panes[0].scroll_y_px,
                    scroll_x_px: 0.0,
                };
                self.panes.push(live_pane);
                self.auto_md_split_active = true;
            } else if self.panes.len() >= 2 && self.auto_md_split_active {
                self.panes[0].doc_id = active_id;
                self.panes[0].md_mode_override = Some(MarkdownViewMode::RawSource);
                self.panes[1].doc_id = active_id;
                self.panes[1].md_mode_override = Some(MarkdownViewMode::LiveBlock);
            }
        } else if self.auto_md_split_active {
            self.auto_md_split_active = false;
            if !self.panes.is_empty() {
                self.panes.truncate(1);
                self.panes[0].md_mode_override = None;
                self.active_pane = 0;
            }
        } else {
            for p in &mut self.panes {
                p.md_mode_override = None;
            }
        }
    }

    /// Effective Markdown view mode for `pane_idx`.
    pub fn pane_markdown_mode(&self, pane_idx: usize) -> MarkdownViewMode {
        let Some(pane) = self.panes.get(pane_idx) else {
            return MarkdownViewMode::RawSource;
        };
        if let Some(ov) = pane.md_mode_override {
            return ov;
        }
        match self.doc(pane.doc_id) {
            Some(d) if d.is_markdown() => match d.md_view_mode {
                MarkdownViewMode::SplitSync => MarkdownViewMode::LiveBlock,
                other => other,
            },
            _ => MarkdownViewMode::RawSource,
        }
    }

    #[inline]
    pub fn active_doc_id(&self) -> DocId {
        self.panes
            .get(self.active_pane.min(self.panes.len().saturating_sub(1)))
            .map(|p| p.doc_id)
            .or_else(|| self.tabs.first().copied())
            .unwrap_or(DocId(0))
    }

    #[inline]
    pub fn doc(&self, id: DocId) -> Option<&Document> {
        self.documents.iter().find(|d| d.id == id)
    }

    #[inline]
    pub fn doc_mut(&mut self, id: DocId) -> Option<&mut Document> {
        self.documents.iter_mut().find(|d| d.id == id)
    }

    #[inline]
    pub fn active_doc(&self) -> Option<&Document> {
        self.doc(self.active_doc_id())
    }

    #[inline]
    pub fn active_doc_mut(&mut self) -> Option<&mut Document> {
        self.doc_mut(self.active_doc_id())
    }

    #[inline]
    pub fn documents(&self) -> &[Document] {
        &self.documents
    }

    /// Updates `/` Slash Command Menu state after typing/deleting in Markdown Live Mode.
    pub fn refresh_slash_menu_trigger(&mut self) {
        let pane_idx = self.active_pane.min(self.panes.len().saturating_sub(1));
        if self.pane_markdown_mode(pane_idx) != MarkdownViewMode::LiveBlock {
            self.slash_menu = None;
            return;
        }
        let Some(doc) = self.active_doc() else {
            self.slash_menu = None;
            return;
        };
        if !doc.is_markdown() || doc.selections.len() != 1 {
            self.slash_menu = None;
            return;
        }
        let snap = doc.snapshot();
        if !doc.primary().is_empty(&snap) {
            self.slash_menu = None;
            return;
        }

        let head = doc.primary_head_offset();
        let pt = snap.offset_to_point(head);
        let lr = snap.line_range(pt.row);
        let prefix = snap.slice_to_string(lr.start..head.min(lr.end));
        let trimmed = prefix.trim_start_matches([' ', '\t']);

        if let Some(query) = trimmed.strip_prefix('/')
            && !query.contains(char::is_whitespace)
            && query.len() <= 24
        {
            let ws_len = prefix.len() - trimmed.len();
            let slash_off = lr.start + ws_len;
            let matches = filter_slash_commands(query);
            if !matches.is_empty() {
                let prev_sel = self
                    .slash_menu
                    .as_ref()
                    .filter(|s| s.slash_byte_offset == slash_off)
                    .map_or(0, |s| s.selected);
                self.slash_menu = Some(SlashMenuState {
                    slash_byte_offset: slash_off,
                    query: query.to_string(),
                    selected: prev_sel.min(matches.len() - 1),
                });
                return;
            }
        }
        self.slash_menu = None;
    }

    pub fn current_slash_candidates(&self) -> Vec<&'static SlashCommand> {
        match &self.slash_menu {
            Some(state) => filter_slash_commands(&state.query),
            None => Vec::new(),
        }
    }

    // ========================================================================
    // Folder Explorer Modal Triggers & Execution
    // ========================================================================

    pub fn prompt_new_file(&mut self) {
        if let Some(base_dir) = self.file_tree.active_target_dir() {
            self.prompt_new_file_in(base_dir);
        } else {
            self.status_notice = Some("请先打开或添加一个项目目录".into());
        }
    }

    /// Computes `(default_directory, suggested_filename)` when saving `doc_id` for the first time or via Save As.
    pub fn default_save_target_for_doc(&self, doc_id: DocId) -> (PathBuf, String) {
        if let Some(doc) = self.doc(doc_id) {
            if let Some(ref fp) = doc.file_path {
                let dir = fp
                    .parent()
                    .map(Path::to_path_buf)
                    .or_else(|| self.file_tree.active_target_dir())
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_else(std::env::temp_dir);
                let name = fp
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&doc.title)
                    .to_string();
                return (dir, name);
            }
            let dir = self
                .file_tree
                .active_target_dir()
                .or_else(|| std::env::current_dir().ok())
                .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
                .unwrap_or_else(std::env::temp_dir);
            return (dir, doc.title.clone());
        }
        let fallback_dir = self
            .file_tree
            .active_target_dir()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(std::env::temp_dir);
        (fallback_dir, "untitled.md".into())
    }

    /// Opens the in-app Save-As prompt pre-filled with `doc_id`'s title (preserves 100% of buffer content!).
    pub fn prompt_save_as(&mut self, doc_id: DocId) {
        if !self.doc(doc_id).is_some_and(Document::is_text_editable) {
            return;
        }
        let (base_dir, suggested_name) = self.default_save_target_for_doc(doc_id);
        self.modal = WorkspaceModal::SaveAs {
            doc_id,
            base_dir,
            input: suggested_name,
        };
    }

    /// Saves `doc_id`'s existing text buffer to `dst_path`, binds the tab in-place to `dst_path`,
    /// refreshes any mounted project tree, and deduplicates tabs if `dst_path` was already open elsewhere.
    pub fn save_doc_as(&mut self, doc_id: DocId, dst_path: PathBuf) -> Result<PathBuf, String> {
        let saved_path = {
            let Some(doc) = self.doc_mut(doc_id) else {
                return Err("目标标签页不存在".into());
            };
            if !doc.is_text_editable() {
                return Err("当前视图不是可保存的文本文档".into());
            }
            doc.save_as(dst_path)
                .map_err(|e| format!("无法写入文件: {e}"))?
        };

        // If another tab was already open for `saved_path`, merge panes onto `doc_id` so no duplicate tab remains
        let duplicate_ids: Vec<DocId> = self
            .documents
            .iter()
            .filter(|d| {
                d.id != doc_id
                    && d.file_path.as_ref().is_some_and(|p| {
                        fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == saved_path
                    })
            })
            .map(|d| d.id)
            .collect();
        for dup_id in duplicate_ids {
            for pane in &mut self.panes {
                if pane.doc_id == dup_id {
                    pane.doc_id = doc_id;
                }
            }
            self.tabs.retain(|&t| t != dup_id);
            self.documents.retain(|d| d.id != dup_id);
        }

        self.file_tree.notify_external_write(&saved_path);
        if saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("pom.xml"))
        {
            self.maven.refresh(self.file_tree.projects());
        }
        self.sync_markdown_split_panes();
        self.persist_now();

        let file_label = saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("文件");
        self.status_notice = Some(format!("已保存: {file_label}"));
        Ok(saved_path)
    }

    pub fn prompt_new_file_in(&mut self, base_dir: PathBuf) {
        self.sidebar_visible = true;
        self.docks.active_left_panel = "onetext.explorer".into();
        self.file_tree.selected_path = Some(base_dir.clone());
        self.modal = WorkspaceModal::NewFile {
            base_dir,
            input: String::new(),
        };
    }

    pub fn prompt_new_folder(&mut self) {
        if let Some(base_dir) = self.file_tree.active_target_dir() {
            self.prompt_new_folder_in(base_dir);
        } else {
            self.status_notice = Some("请先打开或添加一个项目目录".into());
        }
    }

    pub fn prompt_new_folder_in(&mut self, base_dir: PathBuf) {
        self.sidebar_visible = true;
        self.docks.active_left_panel = "onetext.explorer".into();
        self.file_tree.selected_path = Some(base_dir.clone());
        self.modal = WorkspaceModal::NewFolder {
            base_dir,
            input: String::new(),
        };
    }

    pub fn prompt_rename_selected(&mut self) {
        if let Some(target) = self.file_tree.selected_path.clone() {
            self.prompt_rename_path(target);
        }
    }

    pub fn prompt_rename_path(&mut self, target: PathBuf) {
        self.file_tree.selected_path = Some(target.clone());
        if self.file_tree.is_mounted_project_root(&target) {
            self.status_notice = Some("提示：不能直接重命名项目根目录".into());
            return;
        }
        let initial = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        self.modal = WorkspaceModal::RenameEntry {
            target,
            input: initial,
        };
    }

    pub fn prompt_delete_selected(&mut self) {
        if let Some(target) = self.file_tree.selected_path.clone() {
            self.prompt_delete_path(target);
        }
    }

    pub fn prompt_delete_path(&mut self, target: PathBuf) {
        self.file_tree.selected_path = Some(target.clone());
        if self.file_tree.is_mounted_project_root(&target) {
            self.status_notice =
                Some("提示：使用右键「从工作台移除项目」或点击右侧 × 可卸载项目（不删磁盘文件）".into());
            return;
        }
        self.modal = WorkspaceModal::ConfirmDelete { target };
    }

    pub fn open_file_in_split(&mut self, path: PathBuf) -> Result<DocId, String> {
        if self.panes.len() == 1 {
            self.toggle_split_pane();
        } else {
            self.active_pane = (self.active_pane + 1) % self.panes.len();
        }
        self.open_or_focus_file(path)
    }

    pub fn prompt_project_manager(&mut self) {
        self.modal = WorkspaceModal::ProjectManager { selected: 0 };
    }

    /// Ordered `(project_path, is_currently_mounted)` rows shown in [`WorkspaceModal::ProjectManager`].
    pub fn project_manager_items(&self) -> Vec<(PathBuf, bool)> {
        let mut items: Vec<(PathBuf, bool)> = self
            .file_tree
            .projects()
            .iter()
            .map(|p| (p.path.clone(), true))
            .collect();
        for rp in self.file_tree.recent_projects() {
            if !self.file_tree.is_mounted_project_root(rp) {
                items.push((rp.clone(), false));
            }
        }
        items
    }

    pub fn prompt_open_folder(&mut self) {
        let dir = self
            .file_tree
            .root()
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"));
        let subdirs = FileTree::list_subdirs(&dir);
        self.modal = WorkspaceModal::OpenFolder {
            current_dir: dir,
            subdirs,
            selected: 0,
        };
    }

    pub fn browse_open_folder_into(&mut self, next_dir: PathBuf) {
        if next_dir.is_dir() {
            let canonical = fs::canonicalize(&next_dir).unwrap_or(next_dir);
            let subdirs = FileTree::list_subdirs(&canonical);
            self.modal = WorkspaceModal::OpenFolder {
                current_dir: canonical,
                subdirs,
                selected: 0,
            };
        }
    }

    /// Commits the active [`WorkspaceModal`] on `Enter`.
    pub fn submit_active_modal(&mut self) {
        let modal = std::mem::take(&mut self.modal);
        match modal {
            WorkspaceModal::None => {}
            WorkspaceModal::FuzzyFinder { query, selected } => {
                let project_count = self.file_tree.projects().len();
                let files = self.file_tree.multi_project_files().to_vec();
                let matches = fuzzy_match_multi_projects(project_count, &files, &query, 12);
                if let Some(chosen) = matches.get(selected.min(matches.len().saturating_sub(1))) {
                    let _ = self.open_or_focus_file(chosen.path.clone());
                }
            }
            WorkspaceModal::InFileSearch { query } => {
                if !query.is_empty() {
                    self.find_next_in_active_doc(&query, true);
                    self.modal = WorkspaceModal::InFileSearch { query };
                }
            }
            WorkspaceModal::NewFile { base_dir, input } => {
                match self.file_tree.create_file(&base_dir, &input) {
                    Ok(created) => {
                        let _ = self.open_or_focus_file(created);
                        self.status_notice = Some("已创建文件".into());
                        self.persist_now();
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("新建文件失败: {e}"));
                    }
                }
            }
            WorkspaceModal::SaveAs {
                doc_id,
                base_dir,
                input,
            } => {
                let trimmed = input.trim();
                if trimmed.is_empty() {
                    self.status_notice = Some("保存失败: 文件名不能为空".into());
                } else {
                    let dst = if Path::new(trimmed).is_absolute() {
                        PathBuf::from(trimmed)
                    } else {
                        base_dir.join(trimmed)
                    };
                    if let Err(e) = self.save_doc_as(doc_id, dst) {
                        self.status_notice = Some(format!("保存失败: {e}"));
                    }
                }
            }
            WorkspaceModal::NewFolder { base_dir, input } => {
                match self.file_tree.create_folder(&base_dir, &input) {
                    Ok(_) => {
                        self.status_notice = Some("已创建文件夹".into());
                        self.persist_now();
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("新建文件夹失败: {e}"));
                    }
                }
            }
            WorkspaceModal::RenameEntry { target, input } => {
                match self.file_tree.rename_entry(&target, &input) {
                    Ok(new_path) => {
                        // Update any open tab paths matching `target` or inside `target`
                        for doc in &mut self.documents {
                            if let Some(ref p) = doc.file_path
                                && let Ok(rel) = p.strip_prefix(&target)
                            {
                                let updated = if rel.as_os_str().is_empty() {
                                    new_path.clone()
                                } else {
                                    new_path.join(rel)
                                };
                                doc.title = updated
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("document")
                                    .to_string();
                                doc.file_path = Some(updated);
                            }
                        }
                        self.status_notice = Some("重命名完成".into());
                        self.persist_now();
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("重命名失败: {e}"));
                    }
                }
            }
            WorkspaceModal::ConfirmDelete { target } => {
                match self.file_tree.delete_entry(&target) {
                    Ok(()) => {
                        let removed_ids: Vec<DocId> = self
                            .documents
                            .iter()
                            .filter(|d| {
                                d.file_path
                                    .as_ref()
                                    .is_some_and(|p| p.starts_with(&target))
                            })
                            .map(|d| d.id)
                            .collect();
                        for id in removed_ids {
                            self.close_tab(id);
                        }
                        self.status_notice = Some("已删除".into());
                        self.persist_now();
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("删除失败: {e}"));
                    }
                }
            }
            WorkspaceModal::OpenFolder { current_dir, .. } => {
                if current_dir.is_dir() {
                    let _ = self.add_project_dir(current_dir);
                } else {
                    self.status_notice = Some("目录不存在".into());
                }
            }
            WorkspaceModal::ProjectManager { selected } => {
                let items = self.project_manager_items();
                if let Some((path, is_mounted)) =
                    items.get(selected.min(items.len().saturating_sub(1)))
                {
                    if *is_mounted {
                        self.file_tree.selected_path = Some(path.clone());
                        self.sidebar_visible = true;
                        self.docks.active_left_panel = "onetext.explorer".into();
                        self.persist_now();
                    } else {
                        let _ = self.add_project_dir(path.clone());
                    }
                }
            }
            WorkspaceModal::Collab {
                tab,
                join_url,
                passcode_input,
                relay_url_input,
                display_name_input,
                ..
            } => {
                self.collab.config.display_name = if display_name_input.trim().is_empty() {
                    "OneText 用户".into()
                } else {
                    display_name_input.trim().to_string()
                };
                self.collab.config.passcode = passcode_input.trim().to_string();
                self.collab.config.default_relay_url = relay_url_input.trim().to_string();
                self.collab.save_config();

                let res = match tab {
                    CollabModalTab::Join => {
                        let pass = (!passcode_input.trim().is_empty())
                            .then(|| passcode_input.trim().to_string());
                        self.join_collab_url(&join_url, pass, None).map(|_| ())
                    }
                    CollabModalTab::Share => {
                        if !relay_url_input.trim().is_empty() {
                            self.start_relay_collab_host(&relay_url_input).map(|_| ())
                        } else {
                            self.start_local_collab_host().map(|_| ())
                        }
                    }
                };
                match res {
                    Ok(()) => {
                        self.collab.stop_lan_scan();
                    }
                    Err(msg) => {
                        self.modal = WorkspaceModal::Collab {
                            tab,
                            focused_field: match tab {
                                CollabModalTab::Join => CollabModalField::JoinUrl,
                                CollabModalTab::Share => CollabModalField::DisplayName,
                            },
                            join_url,
                            passcode_input,
                            relay_url_input,
                            display_name_input,
                            feedback: Some(msg),
                        };
                    }
                }
            }
        }
    }

    pub fn find_next_in_active_doc(&mut self, query: &str, forward: bool) {
        if query.is_empty() {
            return;
        }
        let Some(doc) = self.active_doc_mut() else {
            return;
        };
        let snap = doc.snapshot();
        let cur_range = doc.primary().byte_range(&snap);
        if forward {
            let start = cur_range.end.min(snap.len());
            if let Some(hit) = snap.find_next(query, start, true) {
                doc.set_single_selection(hit.start, hit.end);
            }
        } else {
            let all = snap.find_all_in_range(query, 0..snap.len(), 4096);
            if let Some(hit) = all
                .iter()
                .rev()
                .find(|r| r.end <= cur_range.start)
                .or_else(|| all.last())
            {
                doc.set_single_selection(hit.start, hit.end);
            }
        }
    }

    // ========================================================================
    // Multi-Project Full-Text Search & Replace (`Ctrl+Shift+F`) + Soft Wrap
    // ========================================================================

    pub fn toggle_soft_wrap(&mut self) {
        self.soft_wrap = !self.soft_wrap;
        self.status_notice = Some(if self.soft_wrap {
            "自动软换行: 已开启 (Alt+Z)".into()
        } else {
            "自动软换行: 已关闭 (Alt+Z)".into()
        });
        self.persist_now();
    }

    pub fn collect_in_memory_overlays(&self) -> Vec<InMemoryDocOverlay> {
        let mut out = Vec::new();
        for doc in &self.documents {
            if doc.is_text_editable()
                && let Some(ref p) = doc.file_path
            {
                out.push(InMemoryDocOverlay {
                    path: p.clone(),
                    text: doc.buffer.to_string(),
                });
            }
        }
        out
    }

    /// Opens the Left `搜索` (`onetext.search`) panel, focuses the search query input,
    /// pre-fills from a single-line editor selection if present, and launches async search.
    pub fn open_workspace_search(&mut self) {
        let prefill = self.active_doc().and_then(|d| {
            if !d.is_text_editable() {
                return None;
            }
            let snap = d.snapshot();
            let r = d.primary().byte_range(&snap);
            if r.is_empty() || r.len() > 160 {
                return None;
            }
            let sel_txt = snap.slice_to_string(r);
            (!sel_txt.contains('\n') && !sel_txt.contains('\r')).then_some(sel_txt)
        });

        self.sidebar_visible = true;
        self.docks.active_left_panel = "onetext.search".into();
        self.terminal.input_focused = false;
        self.project_search.active_field = SearchInputField::Query;
        if let Some(q) = prefill
            && q != self.project_search.query
        {
            self.project_search.query = q;
        }
        self.trigger_workspace_search();
        self.persist_now();
    }

    pub fn trigger_workspace_search(&mut self) {
        let proj_count = self.file_tree.projects().len();
        let files = self.file_tree.multi_project_files().to_vec();
        let overlays = self.collect_in_memory_overlays();
        self.project_search
            .trigger_async_search(proj_count, files, overlays);
    }

    pub fn run_workspace_search_sync(&mut self) {
        let proj_count = self.file_tree.projects().len();
        let files = self.file_tree.multi_project_files().to_vec();
        let overlays = self.collect_in_memory_overlays();
        self.project_search
            .run_search_sync(proj_count, &files, &overlays);
    }

    pub fn jump_to_search_hit(
        &mut self,
        file_path: PathBuf,
        row: u32,
        file_byte_range: Range<usize>,
    ) {
        if let Err(e) = self.open_or_focus_file(file_path) {
            self.status_notice = Some(e);
            return;
        }
        if let Some(doc) = self.active_doc_mut()
            && doc.is_text_editable()
        {
            let snap = doc.snapshot();
            let len = snap.len();
            let mut s = file_byte_range.start.min(len);
            let mut e = file_byte_range.end.min(len).max(s);
            let text_check = doc.buffer.to_string();
            while s > 0 && !text_check.is_char_boundary(s) {
                s -= 1;
            }
            while e < text_check.len() && !text_check.is_char_boundary(e) {
                e += 1;
            }
            if s < e {
                doc.set_single_selection(s, e);
            } else {
                let lr = snap.line_range(row.min(snap.line_count().saturating_sub(1)));
                doc.set_single_cursor(lr.start);
            }
        }
    }

    /// Replaces all matches of `project_search.query` with `project_search.replace_text`
    /// across open buffers (preserving `Ctrl+Z` Undo!) and workspace files on disk.
    pub fn replace_all_across_workspace(&mut self) -> usize {
        let query = self.project_search.query.clone();
        if query.is_empty() {
            return 0;
        }
        let replacement = self.project_search.replace_text.clone();
        let case_sensitive = self.project_search.case_sensitive;

        let mut total_replaced = 0usize;
        let mut files_changed = 0usize;
        let mut handled_paths = std::collections::HashSet::new();

        // 1. Replace inside open editable documents via Undo-able Rope edit!
        for doc in &mut self.documents {
            if !doc.is_text_editable() {
                continue;
            }
            let old_text = doc.buffer.to_string();
            let (new_text, count) =
                replace_all_in_text(&old_text, &query, &replacement, case_sensitive);
            if count > 0 {
                let was_clean_disk_file = !doc.dirty && doc.file_path.is_some();
                doc.select_all();
                doc.insert_text(&new_text);
                doc.set_single_cursor(0);
                if was_clean_disk_file {
                    let _ = doc.save_to_disk();
                }
                total_replaced += count;
                files_changed += 1;
            }
            if let Some(ref p) = doc.file_path {
                handled_paths.insert(p.clone());
            }
        }

        // 2. Replace across remaining workspace files on disk atomically
        let files = self.file_tree.multi_project_files().to_vec();
        for (_, _, path) in files {
            if handled_paths.contains(&path) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_DIRECT_OPEN_BYTES {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            if bytes[..bytes.len().min(4096)].contains(&0) {
                continue;
            }
            let Ok(old_text) = String::from_utf8(bytes) else {
                continue;
            };
            let (new_text, count) =
                replace_all_in_text(&old_text, &query, &replacement, case_sensitive);
            if count > 0 {
                let tmp = path.with_extension("onetext_rep_tmp");
                if fs::write(&tmp, new_text.as_bytes()).is_ok() {
                    if fs::rename(&tmp, &path).is_err() {
                        let _ = fs::write(&path, new_text.as_bytes());
                        let _ = fs::remove_file(&tmp);
                    }
                    total_replaced += count;
                    files_changed += 1;
                }
            }
        }

        self.run_workspace_search_sync();
        self.status_notice = Some(if total_replaced > 0 {
            format!("已在 {files_changed} 个文件中替换 {total_replaced} 处")
        } else {
            "未找到可替换的匹配项".into()
        });
        self.persist_now();
        total_replaced
    }

    // ========================================================================
    // Multi-Project & Hot-Exit Session Persistence (Atomic Disk Cache)
    // ========================================================================

    pub fn save_state(&self, config_dir: &Path) {
        let _ = fs::create_dir_all(config_dir);
        let active_id = self.active_doc_id();
        let active_tab_idx = self.tabs.iter().position(|&t| t == active_id).unwrap_or(0);

        let mut tabs = Vec::with_capacity(self.tabs.len());
        for &tab_id in &self.tabs {
            let Some(doc) = self.doc(tab_id) else {
                continue;
            };
            // Skip unmodified welcome tab and transient Plugin Detail tabs
            if (doc.file_path.is_none() && !doc.dirty && doc.title == "WELCOME.md")
                || matches!(doc.view_kind, DocumentViewKind::PluginDetail { .. })
            {
                continue;
            }
            let unsaved_content = if doc.dirty && doc.buffer.len() <= 8 * 1024 * 1024 {
                Some(doc.buffer.to_string())
            } else {
                None
            };
            tabs.push(HotExitTab {
                file_path: doc.file_path.clone(),
                title: doc.title.clone(),
                dirty: doc.dirty,
                unsaved_content,
                cursor_offset: doc.primary_head_offset(),
            });
        }

        let state = WorkspacePersistedState {
            version: 2,
            projects: self
                .file_tree
                .projects()
                .iter()
                .map(|p| p.path.clone())
                .collect(),
            recent_projects: self.file_tree.recent_projects().to_vec(),
            expanded_dirs: self.file_tree.expanded_dirs_list(),
            selected_path: self.file_tree.selected_path.clone(),
            sidebar_visible: self.sidebar_visible,
            soft_wrap: self.soft_wrap,
            docks: self.docks.clone(),
            active_tab_idx,
            tabs,
        };

        if let Ok(json) = serde_json::to_vec_pretty(&state) {
            let dst = config_dir.join("workspace_state_v2.json");
            let tmp = config_dir.join("workspace_state_v2.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, &dst);
            }
        }
    }

    #[inline]
    pub fn save_hot_exit(&self, config_dir: &Path) {
        self.save_state(config_dir);
    }

    fn try_restore_state(&mut self, config_dir: &Path) -> bool {
        let v2_path = config_dir.join("workspace_state_v2.json");
        if let Ok(bytes) = fs::read(&v2_path)
            && let Ok(state) = serde_json::from_slice::<WorkspacePersistedState>(&bytes)
        {
            let _ = state.version;
            self.sidebar_visible = state.sidebar_visible;
            self.soft_wrap = state.soft_wrap;
            self.docks = state.docks;
            self.file_tree.restore_cached_state(
                state.projects,
                state.recent_projects,
                state.expanded_dirs,
                state.selected_path,
            );
            self.restore_saved_tabs(state.tabs, state.active_tab_idx);
            return true;
        }

        // Legacy v1 migration fallback
        let v1_path = config_dir.join("hot_exit_v1.json");
        if let Ok(bytes) = fs::read(&v1_path)
            && let Ok(legacy) = serde_json::from_slice::<LegacyHotExitSession>(&bytes)
        {
            self.sidebar_visible = legacy.sidebar_visible;
            let projects: Vec<PathBuf> = legacy.workspace_root.into_iter().collect();
            self.file_tree
                .restore_cached_state(projects.clone(), projects, Vec::new(), None);
            self.restore_saved_tabs(legacy.tabs, legacy.active_tab_idx);
            return true;
        }

        false
    }

    fn restore_saved_tabs(&mut self, saved_tabs: Vec<HotExitTab>, active_tab_idx: usize) {
        for saved in saved_tabs {
            let id = self.alloc_doc_id();
            let mut doc = if let Some(unsaved) = saved.unsaved_content {
                let lang = saved
                    .file_path
                    .as_deref()
                    .map_or(LanguageId::Markdown, LanguageId::from_path);
                let mut d = Document::new_untitled(id, &saved.title, &unsaved, lang);
                d.file_path = saved.file_path;
                d.dirty = saved.dirty;
                d
            } else if let Some(fp) = saved.file_path {
                if !fp.exists() {
                    continue;
                }
                match Document::open_file(id, fp) {
                    Ok(d) => d,
                    Err(_) => continue,
                }
            } else {
                continue;
            };
            doc.set_single_cursor(saved.cursor_offset.min(doc.buffer.len()));
            self.register_and_focus_doc(doc);
        }

        if !self.tabs.is_empty() {
            let focus_id = self.tabs[active_tab_idx.min(self.tabs.len() - 1)];
            self.focus_doc(focus_id);
        }
    }

    // ========================================================================
    // M3 Real-Time Collaboration Orchestration
    // ========================================================================

    /// Opens the Collaboration modal and starts on-demand LAN beacon discovery.
    pub fn open_collab_modal(&mut self, initial_tab: CollabModalTab) {
        self.collab.start_lan_scan();
        let cfg = self.collab.config.clone();
        self.modal = WorkspaceModal::Collab {
            tab: initial_tab,
            focused_field: match initial_tab {
                CollabModalTab::Share => CollabModalField::DisplayName,
                CollabModalTab::Join => CollabModalField::JoinUrl,
            },
            join_url: String::new(),
            passcode_input: cfg.passcode,
            relay_url_input: cfg.default_relay_url,
            display_name_input: cfg.display_name,
            feedback: None,
        };
    }

    /// Closes the Collaboration modal and stops the LAN scanner so idle CPU stays strictly at 0%.
    pub fn close_collab_modal_if_open(&mut self) {
        if matches!(self.modal, WorkspaceModal::Collab { .. }) {
            self.collab.stop_lan_scan();
            self.modal = WorkspaceModal::None;
        }
    }

    /// Starts one-click embedded local hosting for the currently active text document.
    pub fn start_local_collab_host(&mut self) -> Result<String, String> {
        let doc_id = self.active_doc_id();
        let (title, initial_text, editable, already_collab) = match self.doc(doc_id) {
            Some(d) => (
                d.title.clone(),
                d.snapshot().to_string(),
                d.is_text_editable(),
                d.collab.is_some(),
            ),
            None => return Err("当前文档不可用".into()),
        };
        if !editable {
            return Err("仅文本 / Markdown 文档支持实时协作".into());
        }
        if already_collab {
            return Err("当前文档已在协作中".into());
        }
        let cfg = self.collab.config.clone();
        let wal_dir = self.collab.wal_dir();
        let wakeup = self.collab.wakeup_cb();
        let session = DocCollabSession::start_local_host(title, &initial_text, &cfg, wal_dir, wakeup)
            .map_err(|e| format!("启动本机协作服务失败：{e}"))?;
        let addr = session.share_host_port.clone();
        if let Some(doc) = self.doc_mut(doc_id) {
            doc.collab = Some(session);
        }
        self.status_notice = Some(format!("已在本机 ({addr}) 开启协作房间"));
        Ok(addr)
    }

    /// Starts hosting the active text document on an external standalone `onetext-relay` server.
    pub fn start_relay_collab_host(&mut self, relay_url: &str) -> Result<String, String> {
        let doc_id = self.active_doc_id();
        let (title, initial_text, editable, already_collab) = match self.doc(doc_id) {
            Some(d) => (
                d.title.clone(),
                d.snapshot().to_string(),
                d.is_text_editable(),
                d.collab.is_some(),
            ),
            None => return Err("当前文档不可用".into()),
        };
        if !editable {
            return Err("仅文本 / Markdown 文档支持实时协作".into());
        }
        if already_collab {
            return Err("当前文档已在协作中".into());
        }
        self.collab.config.default_relay_url = relay_url.trim().to_string();
        self.collab.save_config();

        let cfg = self.collab.config.clone();
        let wal_dir = self.collab.wal_dir();
        let wakeup = self.collab.wakeup_cb();
        let session =
            DocCollabSession::start_relay_host(relay_url, title, &initial_text, &cfg, wal_dir, wakeup)?;
        let addr = session.share_host_port.clone();
        if let Some(doc) = self.doc_mut(doc_id) {
            doc.collab = Some(session);
        }
        self.status_notice = Some(format!("正在连接中继服务器 {addr}..."));
        Ok(addr)
    }

    /// Joins a remote collaboration room from a `onetext://...` URL (or LAN knock).
    /// Creates an isolated guest tab (`file_path: None`) so local files are never overwritten.
    pub fn join_collab_url(
        &mut self,
        raw_url: &str,
        passcode: Option<String>,
        fallback_title: Option<String>,
    ) -> Result<DocId, String> {
        let link = RoomLink::parse(raw_url)
            .ok_or_else(|| "链接格式无效，应为 onetext://host:port/r/<room>?t=<token>#k=<key>".to_string())?;
        let title = fallback_title.unwrap_or_else(|| format!("协作-{}", &link.room_id[..link.room_id.len().min(6)]));
        let cfg = self.collab.config.clone();
        let wal_dir = self.collab.wal_dir();
        let wakeup = self.collab.wakeup_cb();
        let session = DocCollabSession::join_room(link, passcode, title.clone(), &cfg, wal_dir, wakeup);
        let id = DocId(self.next_doc_seq);
        self.next_doc_seq += 1;
        let doc = Document::new_collab_guest(id, title, session);
        self.register_and_focus_doc(doc);
        self.status_notice = Some("正在加入协作房间...".into());
        Ok(id)
    }

    /// Leaves or closes the active document's collaboration session (keeps local text content intact!).
    pub fn leave_active_collab(&mut self) {
        if let Some(doc) = self.active_doc_mut()
            && let Some(mut session) = doc.collab.take()
        {
            let was_owner = session.is_owner();
            session.shutdown();
            self.status_notice = Some(if was_owner {
                "已关闭协作房间（文档内容已保留）".into()
            } else {
                "已退出协作房间（可按 Ctrl+S 另存为本地副本）".into()
            });
        }
    }

    /// Polls all collaborative documents and LAN beacons without blocking the UI thread.
    /// Returns `(any_changed, follow_target_row_for_active_doc)`.
    pub fn poll_collab(&mut self) -> (bool, Option<u32>) {
        let mut changed = self.collab.poll_lan_rooms();
        let active_id = self.active_doc_id();
        let mut follow_row = None;
        let mut latest_notice = None;

        for doc in &mut self.documents {
            if doc.collab.is_some() {
                let res = doc.poll_collab();
                if res.changed {
                    changed = true;
                }
                if doc.id == active_id && res.follow_target_row.is_some() {
                    follow_row = res.follow_target_row;
                }
                if let Some(n) = res.notice {
                    latest_notice = Some(n);
                }
            }
        }
        if let Some(n) = latest_notice {
            self.status_notice = Some(n);
        }
        (changed, follow_row)
    }

    /// Cleanly shuts down all active collaboration sessions and LAN scanner (called on exit).
    pub fn shutdown_all_collab(&mut self) {
        self.collab.stop_lan_scan();
        for doc in &mut self.documents {
            if let Some(mut session) = doc.collab.take() {
                session.shutdown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_x_unselected_line_cut_and_select_all_delete_undo() {
        let mut cb = ClipboardHub::new();
        let mut doc = Document::new_untitled(
            DocId(1),
            "test.rs",
            "line one\nline two\nline three",
            LanguageId::Rust,
        );

        // Place cursor on `line two` without selection -> `Ctrl + X` cuts entire `line two\n`!
        doc.set_single_cursor(10);
        doc.cut_to_clipboard(&mut cb);
        assert_eq!(doc.buffer.to_string(), "line one\nline three");
        assert_eq!(cb.get_text().0, "line two\n");

        // Paste line-wise -> inserts cleanly above `line three`
        doc.paste_from_clipboard(&mut cb);
        assert_eq!(doc.buffer.to_string(), "line one\nline two\nline three");

        // Select All + Cut (`Ctrl+A` -> `Ctrl+X`) + `O(1)` Undo (`Ctrl+Z`) + Redo (`Ctrl+Y`)
        doc.select_all();
        doc.cut_to_clipboard(&mut cb);
        assert_eq!(doc.buffer.to_string(), "");
        assert!(doc.undo());
        assert_eq!(doc.buffer.to_string(), "line one\nline two\nline three");
        assert!(doc.redo());
        assert_eq!(doc.buffer.to_string(), "");
    }

    #[test]
    fn multi_cursor_ctrl_d_batch_edit_and_undo() {
        let mut doc = Document::new_untitled(
            DocId(1),
            "multi.rs",
            "let foo = 1;\nlet bar = foo + foo;\n",
            LanguageId::Rust,
        );
        doc.set_single_cursor(5); // inside first `foo`
        doc.select_word_or_next_occurrence(); // selects first `foo`
        doc.select_word_or_next_occurrence(); // adds 2nd `foo`
        doc.select_word_or_next_occurrence(); // adds 3rd `foo`
        assert_eq!(doc.selections.len(), 3);

        doc.insert_text("count");
        assert_eq!(
            doc.buffer.to_string(),
            "let count = 1;\nlet bar = count + count;\n"
        );

        // Single Ctrl+Z restores all 3 original `foo` occurrences!
        assert!(doc.undo());
        assert_eq!(
            doc.buffer.to_string(),
            "let foo = 1;\nlet bar = foo + foo;\n"
        );
    }

    #[test]
    fn folder_explorer_crud_and_fuzzy_finder() {
        let tmp_root = std::env::temp_dir().join(format!(
            "onetext_ws_tree_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        fs::create_dir_all(&tmp_root).unwrap();

        let mut tree = FileTree::new(Some(tmp_root.clone()));
        let dir_a = tree.create_folder(&tmp_root, "src").unwrap();
        let file_a = tree.create_file(&dir_a, "engine.rs").unwrap();
        let _file_b = tree.create_file(&tmp_root, "README.md").unwrap();

        assert!(file_a.exists());
        assert!(tree.entries().iter().any(|e| e.is_project_root && e.depth == 0));
        assert!(tree.entries().iter().any(|e| e.name == "src" && e.is_dir && e.depth == 1));
        assert!(tree.entries().iter().any(|e| e.name == "engine.rs" && e.depth == 2));

        // Fuzzy finder locates `engine.rs` by `"eng"`
        let files = tree.multi_project_files().to_vec();
        let hits = fuzzy_match_multi_projects(1, &files, "eng", 5);
        assert_eq!(hits[0].path, file_a);

        // Rename & Delete
        let renamed = tree.rename_entry(&file_a, "core.rs").unwrap();
        assert!(renamed.exists() && !file_a.exists());
        tree.delete_entry(&dir_a).unwrap();
        assert!(!dir_a.exists());

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn multi_project_mount_detach_and_persistent_cache_across_restarts() {
        let base = std::env::temp_dir().join(format!(
            "onetext_multi_proj_cache_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let proj_alpha = base.join("alpha-service");
        let proj_beta = base.join("beta-docs");
        let cfg_dir = base.join("config");
        fs::create_dir_all(&proj_alpha).unwrap();
        fs::create_dir_all(&proj_beta).unwrap();

        let alpha_file = fs::canonicalize(&proj_alpha)
            .unwrap()
            .join("router.rs");
        let beta_file = fs::canonicalize(&proj_beta)
            .unwrap()
            .join("guide.md");
        fs::write(&alpha_file, "pub fn route() {}\n").unwrap();
        fs::write(&beta_file, "# Guide\n").unwrap();

        // Session 1: Mount two projects WITHOUT opening any file tabs (only WELCOME.md open!)
        {
            let mut ws = Workspace::bootstrap(Some(&proj_alpha), Some(&cfg_dir));
            ws.add_project_dir(proj_beta.clone()).unwrap();
            assert_eq!(ws.file_tree.projects().len(), 2);

            // Cross-project Ctrl+P fuzzy search finds files from BOTH alpha-service and beta-docs!
            let entries = ws.file_tree.multi_project_files().to_vec();
            let hit_a = fuzzy_match_multi_projects(2, &entries, "router", 5);
            let hit_b = fuzzy_match_multi_projects(2, &entries, "guide", 5);
            assert_eq!(hit_a[0].path, alpha_file);
            assert!(hit_a[0].display_rel.contains("alpha-service / router.rs"));
            assert_eq!(hit_b[0].path, beta_file);
            assert!(hit_b[0].display_rel.contains("beta-docs / guide.md"));
        }

        // Session 2: Fresh cold-start with NO CLI arguments -> MUST restore BOTH projects from cache!
        {
            let mut ws2 = Workspace::bootstrap(None, Some(&cfg_dir));
            assert_eq!(ws2.file_tree.projects().len(), 2);
            assert_eq!(ws2.file_tree.projects()[0].name, "alpha-service");
            assert_eq!(ws2.file_tree.projects()[1].name, "beta-docs");

            // Detach `alpha-service` from active sidebar (without deleting disk files!)
            let alpha_canon = ws2.file_tree.projects()[0].path.clone();
            assert!(ws2.remove_project_dir(&alpha_canon));
            assert!(alpha_file.exists());
            assert_eq!(ws2.file_tree.projects().len(), 1);
            assert!(ws2.file_tree.recent_projects().contains(&alpha_canon));
        }

        // Session 3: Fresh restart -> `beta-docs` stays mounted AND `alpha-service` stays in recent_projects!
        {
            let ws3 = Workspace::bootstrap(None, Some(&cfg_dir));
            assert_eq!(ws3.file_tree.projects().len(), 1);
            assert_eq!(ws3.file_tree.projects()[0].name, "beta-docs");
            assert_eq!(ws3.file_tree.recent_projects().len(), 2);
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn markdown_checkbox_slash_table_and_block_drag() {
        let mut doc = Document::new_untitled(
            DocId(1),
            "notes.md",
            "# Title\n- [ ] Task A\n| Col1 | Col2 |\n| --- | --- |\n| a | b |\n",
            LanguageId::Markdown,
        );

        // Toggle checkbox on row 1
        assert!(doc.toggle_markdown_checkbox(1));
        assert!(doc.buffer.to_string().contains("- [x] Task A"));

        // Table Tab navigation & auto-append row at table end
        let cell_b_pos = doc.buffer.to_string().find("| b |").unwrap() + 2;
        doc.set_single_cursor(cell_b_pos);
        assert!(doc.navigate_markdown_table_cell(true)); // last cell + Tab -> adds new row!
        assert_eq!(doc.buffer.line_count(), 7);
    }

    #[test]
    fn welcome_doc_full_navigation_delete_and_word_walk_never_panics() {
        let mut ws = Workspace::bootstrap(None, None);
        // Walk forward character-by-character and word-by-word across the entire mixed CJK/ASCII WELCOME.md
        if let Some(doc) = ws.active_doc_mut() {
            doc.set_single_cursor(0);
            for _ in 0..800 {
                doc.move_cursors_horizontal(true, false, false);
            }
            for _ in 0..200 {
                doc.move_cursors_horizontal(false, true, true);
            }
            doc.set_single_cursor(0);
            for _ in 0..60 {
                doc.delete_forward(false);
            }
            doc.delete_forward(true);
            doc.backspace(true);
            assert!(doc.undo());
        }
    }

    #[test]
    fn image_preview_and_binary_file_guard_protection() {
        let tmp = std::env::temp_dir().join(format!(
            "onetext_file_inspect_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let png_path = tmp.join("diagram.png");
        let elf_path = tmp.join("server_bin");
        let rlib_path = tmp.join("libcore.rlib");
        let rust_path = tmp.join("lib.rs");

        fs::write(&png_path, b"\x89PNG\r\n\x1a\nfake_png_header").unwrap();
        fs::write(&elf_path, b"\x7FELF\x02\x01\x01\x00binary_payload\x00").unwrap();
        fs::write(&rlib_path, b"!<arch>\n\x00\x01\x02").unwrap();
        fs::write(&rust_path, "pub fn hello() -> &'static str { \"ok\" }\n").unwrap();

        assert_eq!(classify_file_icon(&png_path), FileIconKind::Image);
        assert_eq!(classify_file_icon(&rlib_path), FileIconKind::Binary);
        assert_eq!(classify_file_icon(&rust_path), FileIconKind::Rust);

        // 1. PNG opens as ImagePreview without dumping binary into Rope
        let img_doc = Document::open_file(DocId(1), png_path).unwrap();
        assert!(!img_doc.is_text_editable());
        assert!(matches!(
            img_doc.view_kind,
            DocumentViewKind::ImagePreview { format_label: "PNG 图像", .. }
        ));
        assert_eq!(img_doc.buffer.len(), 0);

        // 2. Extensionless ELF binary is caught by 8 KiB magic/NUL sniff -> UnsupportedFile notice!
        let elf_doc = Document::open_file(DocId(2), elf_path).unwrap();
        assert!(!elf_doc.is_text_editable());
        assert!(matches!(
            elf_doc.view_kind,
            DocumentViewKind::UnsupportedFile { .. }
        ));
        assert_eq!(elf_doc.buffer.len(), 0);

        // 3. `.rlib` compiled binary is blocked immediately in O(1) -> UnsupportedFile notice!
        let rlib_doc = Document::open_file(DocId(3), rlib_path).unwrap();
        assert!(matches!(
            rlib_doc.view_kind,
            DocumentViewKind::UnsupportedFile { .. }
        ));

        // 4. Normal `.rs` source file opens as editable Rust TextEditor!
        let rs_doc = Document::open_file(DocId(4), rust_path).unwrap();
        assert!(rs_doc.is_text_editable());
        assert_eq!(rs_doc.syntax.language(), LanguageId::Rust);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn marketplace_install_maven_left_and_builtin_terminal_bottom_and_custom_right_slot() {
        let tmp = std::env::temp_dir().join(format!(
            "onetext_plugin_dock_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // 1. Out of the box: ONLY `Terminal` (built-in, bottom) and `Maven` (installable, left) exist in Marketplace!
        //    No Browser or Git placeholders!
        {
            let mut ws = Workspace::bootstrap(None, Some(&tmp));
            let catalog = ws.extensions.marketplace_plugins();
            assert_eq!(catalog.len(), 2);
            assert_eq!(catalog[0].name, "Terminal");
            assert!(catalog[0].builtin && catalog[0].installed);
            assert_eq!(catalog[0].slot, DockSlot::BottomPanel);

            assert_eq!(catalog[1].name, "Maven");
            assert!(!catalog[1].builtin && !catalog[1].installed);
            assert_eq!(catalog[1].slot, DockSlot::LeftPrimary);

            // Auto-detected OS Terminal environment is non-empty!
            assert!(!ws.terminal.env.os_label.is_empty());
            assert!(!ws.terminal.env.native_terminal_label.is_empty());

            // Left Activity Bar initially has only core Explorer, Search, Extensions (no Maven until installed!)
            assert!(
                !ws.extensions
                    .panels_for_slot(DockSlot::LeftPrimary)
                    .iter()
                    .any(|p| p.id == "onetext.maven")
            );
            assert!(!ws.extensions.has_panels_in_slot(DockSlot::RightAuxiliary));

            // Click [安装] on Maven -> dynamically mounts onto Left Activity Bar and writes `plugin.toml`!
            ws.install_marketplace_plugin("onetext.maven");
            let left_panels = ws.extensions.panels_for_slot(DockSlot::LeftPrimary);
            assert!(left_panels.iter().any(|p| p.id == "onetext.maven"));
            assert_eq!(left_panels.last().unwrap().id, "onetext.extensions");

            ws.activate_plugin_panel("onetext.maven");
            assert_eq!(ws.docks.active_left_panel, "onetext.maven");
            ws.activate_plugin_panel("onetext.terminal");
            assert!(ws.docks.bottom_visible);
            assert_eq!(ws.docks.active_bottom_panel, "onetext.terminal");
        }

        // 2. Restart workspace -> installed Maven (`slot = "left"`) and bottom Terminal state persist!
        {
            let mut ws2 = Workspace::bootstrap(None, Some(&tmp));
            assert!(
                ws2.extensions
                    .marketplace_by_id("onetext.maven")
                    .unwrap()
                    .installed
            );
            assert_eq!(ws2.docks.active_left_panel, "onetext.maven");
            assert!(ws2.docks.bottom_visible);

            // Uninstall Maven -> immediately unmounts from Left Activity Bar and falls back to Explorer!
            ws2.uninstall_marketplace_plugin("onetext.maven");
            assert!(
                !ws2.extensions
                    .panels_for_slot(DockSlot::LeftPrimary)
                    .iter()
                    .any(|p| p.id == "onetext.maven")
            );
            assert_eq!(ws2.docks.active_left_panel, "onetext.explorer");
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn untitled_tab_ctrl_s_save_as_preserves_typed_content_and_updates_tab_in_place() {
        let tmp = std::env::temp_dir().join(format!(
            "onetext_untitled_save_as_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let proj = tmp.join("notes-proj");
        let cfg = tmp.join("cfg");
        fs::create_dir_all(&proj).unwrap();

        let mut ws = Workspace::bootstrap(Some(&proj), Some(&cfg));
        assert_eq!(ws.tabs.len(), 1); // WELCOME.md

        // 1. User clicks `+` (or presses `Ctrl+N`) -> new untitled tab `untitled-2.md`
        let untitled_id = ws.create_untitled_tab();
        assert_eq!(ws.tabs.len(), 2);
        assert_eq!(ws.active_doc_id(), untitled_id);

        let typed_text = "# 新建未命名笔记\n\n这是点击 + 号新建后输入的内容，按 Ctrl+S 保存绝不能变空！\n";
        ws.active_doc_mut().unwrap().insert_text(typed_text);
        assert!(ws.active_doc().unwrap().dirty);
        assert!(ws.active_doc().unwrap().file_path.is_none());

        // 2. User presses `Ctrl+S` -> SaveAs flow writes `typed_text` to `meeting.md` and binds the SAME tab!
        ws.prompt_save_as(untitled_id);
        if let WorkspaceModal::SaveAs { ref mut input, .. } = ws.modal {
            assert!(input.starts_with("untitled-"));
            *input = "meeting.md".into();
        } else {
            panic!("Expected WorkspaceModal::SaveAs");
        }
        ws.submit_active_modal();

        // 3. Verify: NO extra empty tab was created, file on disk has FULL typed text, and tab updated in-place!
        assert_eq!(ws.tabs.len(), 2);
        assert_eq!(ws.active_doc_id(), untitled_id);
        let active = ws.active_doc().unwrap();
        assert_eq!(active.title, "meeting.md");
        assert!(!active.dirty);
        let saved_path = active.file_path.clone().expect("file_path bound");
        assert_eq!(fs::read_to_string(&saved_path).unwrap(), typed_text);
        assert!(ws.file_tree.entries().iter().any(|e| e.name == "meeting.md"));

        // 4. Subsequent edit + `save_to_disk()` (`Ctrl+S` on named file) saves directly!
        ws.active_doc_mut().unwrap().insert_text("追加第二段\n");
        assert!(ws.active_doc_mut().unwrap().save_to_disk().unwrap());
        assert!(fs::read_to_string(&saved_path).unwrap().contains("追加第二段"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn terminal_pty_interactive_shell_and_maven_explorer_parsing() {
        let tmp = std::env::temp_dir().join(format!(
            "onetext_term_mvnw_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let sub = tmp.join("order-service");
        fs::create_dir_all(&sub).unwrap();
        let root_pom = tmp.join("pom.xml");
        fs::write(
            &root_pom,
            r#"<project>
                <!-- root aggregator -->
                <groupId>dev.onetext</groupId>
                <artifactId>shop-parent</artifactId>
                <version>1.0.0</version>
                <packaging>pom</packaging>
                <modules>
                    <module>order-service</module>
                </modules>
                <profiles>
                    <profile><id>dev</id></profile>
                    <profile><id>prod</id></profile>
                </profiles>
            </project>"#,
        )
        .unwrap();
        let sub_pom = sub.join("pom.xml");
        fs::write(
            &sub_pom,
            r#"<project>
                <parent><groupId>dev.onetext</groupId><artifactId>shop-parent</artifactId><version>1.0.0</version></parent>
                <artifactId>order-api</artifactId>
                <dependencies>
                    <dependency>
                        <groupId>org.springframework.boot</groupId>
                        <artifactId>spring-boot-starter-web</artifactId>
                        <version>3.3.0</version>
                        <scope>compile</scope>
                    </dependency>
                </dependencies>
                <build>
                    <plugins>
                        <plugin>
                            <groupId>org.springframework.boot</groupId>
                            <artifactId>spring-boot-maven-plugin</artifactId>
                        </plugin>
                    </plugins>
                </build>
            </project>"#,
        )
        .unwrap();
        #[cfg(not(target_os = "windows"))]
        fs::write(tmp.join("mvnw"), "#!/bin/sh\n").unwrap();

        // 1. Rich recursive Maven Explorer parsing + wrapper & flags
        let mut explorer = MavenExplorerState::new();
        explorer.refresh(&[ProjectRoot::from_dir(tmp.clone())]);
        assert_eq!(explorer.projects.len(), 1);
        let root = &explorer.projects[0];
        assert_eq!(root.artifact_id, "shop-parent");
        assert_eq!(root.packaging, "pom");
        assert_eq!(root.profiles, vec!["dev".to_string(), "prod".to_string()]);
        assert_eq!(root.modules.len(), 1);
        let child = &root.modules[0];
        assert_eq!(child.artifact_id, "order-api");
        assert_eq!(child.group_id, "dev.onetext");
        assert_eq!(child.dependencies.len(), 1);
        assert_eq!(child.dependencies[0].artifact_id, "spring-boot-starter-web");
        assert!(
            child
                .plugins
                .iter()
                .any(|p| p.goals.contains(&"spring-boot:run".to_string()))
        );

        explorer.skip_tests = true;
        explorer.offline = true;
        explorer.toggle_profile("prod");
        let (cmd, work_dir) = explorer.build_command(&sub_pom, &sub, "package");
        #[cfg(not(target_os = "windows"))]
        {
            assert!(cmd.starts_with("./mvnw -f "), "unexpected cmd: {cmd}");
            assert!(cmd.contains("package -DskipTests -o -Pprod"), "unexpected cmd: {cmd}");
            assert_eq!(work_dir, tmp);
            assert_eq!(resolve_maven_invocation(&sub, "package"), "../mvnw package");
        }
        #[cfg(target_os = "windows")]
        {
            assert!(cmd.contains("package -DskipTests -o -Pprod"), "unexpected cmd: {cmd}");
            let _ = work_dir;
        }

        // 2. Real interactive PTY shell runs commands and captures screen output
        let mut host = TerminalPluginHost::new();
        host.ensure_started(&tmp);
        assert!(host.is_alive(), "PTY shell should start cleanly");
        host.write_input(b"echo ONETEXT_PTY_OK\r");
        let mut saw_output = false;
        for _ in 0..100 {
            let _ = host.poll_output();
            if host.visible_text().contains("ONETEXT_PTY_OK") {
                saw_output = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(saw_output, "expected PTY output, got:\n{}", host.visible_text());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn workspace_fulltext_search_replace_outline_and_soft_wrap_persistence() {
        let tmp = std::env::temp_dir().join(format!(
            "onetext_stage_a_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let proj = tmp.join("demo-proj");
        let cfg = tmp.join("cfg");
        fs::create_dir_all(&proj).unwrap();

        let md_path = proj.join("guide.md");
        let rs_path = proj.join("engine.rs");
        fs::write(
            &md_path,
            "# 架构总览\nOneText Token alpha\n```rust\n# 伪标题不应进入大纲\npub fn inner() {}\n```\n## 核心模块\nOneText TOKEN beta\n",
        )
        .unwrap();
        fs::write(
            &rs_path,
            "pub struct Engine {\n    id: usize,\n}\n\nimpl Engine {\n    pub fn run_token(&self) {}\n}\n",
        )
        .unwrap();

        let mut ws = Workspace::bootstrap(Some(&proj), Some(&cfg));
        assert!(ws.soft_wrap);
        ws.toggle_soft_wrap();
        assert!(!ws.soft_wrap);

        // 1. Markdown & Code Outline extraction
        ws.open_or_focus_file(md_path.clone()).unwrap();
        let md_outline = extract_document_outline(ws.active_doc().unwrap());
        assert_eq!(md_outline.len(), 2);
        assert_eq!(md_outline[0].badge, "H1");
        assert_eq!(md_outline[0].title, "架构总览");
        assert_eq!(md_outline[1].badge, "H2");
        assert_eq!(md_outline[1].title, "核心模块");
        assert_eq!(active_outline_index(&md_outline, 7), Some(1));

        ws.open_or_focus_file(rs_path.clone()).unwrap();
        let rs_outline = extract_document_outline(ws.active_doc().unwrap());
        assert!(rs_outline.iter().any(|i| i.badge == "struct" && i.title == "Engine"));
        assert!(rs_outline.iter().any(|i| i.badge == "fn" && i.title == "run_token"));

        // 2. Unsaved in-memory buffer edit is immediately searchable via overlay!
        ws.active_doc_mut().unwrap().insert_text("// unsaved TOKEN_GAMMA\n");
        ws.project_search.query = "token".into();
        ws.project_search.case_sensitive = false;
        ws.run_workspace_search_sync();
        assert_eq!(ws.project_search.files_matched, 2);
        assert_eq!(ws.project_search.total_matches, 4);

        // 3. Replace All updates both open buffer (with Undo!) and disk files
        ws.project_search.replace_text = "MARKER".into();
        let replaced = ws.replace_all_across_workspace();
        assert_eq!(replaced, 4);
        assert!(fs::read_to_string(&md_path).unwrap().contains("OneText MARKER beta"));
        assert!(ws.active_doc().unwrap().buffer.to_string().contains("MARKER_GAMMA"));

        // Open document supports `Ctrl+Z` undo of workspace replace!
        ws.active_doc_mut().unwrap().undo();
        assert!(ws.active_doc().unwrap().buffer.to_string().contains("TOKEN_GAMMA"));

        // 4. `soft_wrap` setting persists across restart
        let ws2 = Workspace::bootstrap(None, Some(&cfg));
        assert!(!ws2.soft_wrap);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn collapsed_local_cursor_stays_collapsed_on_remote_insert() {
        let mut ws = Workspace::bootstrap(None, None);
        let cfg = CollabConfig::default();
        let host_id = ws.create_untitled_tab();
        ws.doc_mut(host_id).unwrap().insert_text("abcd");
        ws.doc_mut(host_id).unwrap().set_single_cursor(2); // between 'b' and 'c'

        let host_session = DocCollabSession::start_local_host(
            "test.md".into(),
            "abcd",
            &cfg,
            None,
            None,
        )
        .unwrap();
        let addr = host_session.share_host_port.clone();
        ws.doc_mut(host_id).unwrap().collab = Some(host_session);

        // Wait for RoomCreated and get edit link.
        let edit_link = {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                let _ = ws.poll_collab();
                if let Some(link) = ws
                    .active_doc()
                    .and_then(|d| d.collab.as_ref())
                    .and_then(|c| c.share_info.as_ref())
                    .filter(|i| !i.edit_token.is_empty())
                    .map(|i| {
                        RoomLink {
                            host_port: format!(
                                "127.0.0.1:{}",
                                addr.rsplit(':').next().unwrap_or("18765")
                            ),
                            room_id: i.room_id.clone(),
                            token: i.edit_token.clone(),
                            requires_passcode: false,
                            e2ee_key_b64: i.e2ee_key_b64.clone(),
                        }
                        .format()
                    })
                {
                    break link;
                }
                assert!(std::time::Instant::now() < deadline, "host room timeout");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };

        // Second peer inserts "XYZ" right at byte offset 2 (our collapsed caret!).
        let guest_id = ws.join_collab_url(&edit_link, None, Some("guest.md".into())).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let _ = ws.poll_collab();
            if ws.doc(guest_id).unwrap().buffer.to_string() == "abcd" {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "guest sync timeout");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ws.doc_mut(guest_id).unwrap().set_single_cursor(2);
        ws.doc_mut(guest_id).unwrap().insert_text("XYZ");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let _ = ws.poll_collab();
            if ws.doc(host_id).unwrap().buffer.to_string() == "abXYZcd" {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "host receive timeout");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let host_doc = ws.doc(host_id).unwrap();
        let snap = host_doc.snapshot();
        assert!(
            host_doc.primary().is_empty(&snap),
            "collapsed caret expanded into selection: {:?}",
            host_doc.primary().byte_range(&snap)
        );
        ws.shutdown_all_collab();
    }
}
