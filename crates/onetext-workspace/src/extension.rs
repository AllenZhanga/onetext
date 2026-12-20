//! Extensible Micro-Kernel Workbench Registry (`ExtensionRegistry`) & 4-Zone Dock Topology.
//!
//! Models Left Primary Activity Panels (Explorer, Search, Git/SCM, Maven, Extensions),
//! Bottom Panel Dock Slots (Terminal, Build/Task Output), Right Auxiliary Dock Slots (WebView Browser, Outline),
//! and dynamic external plugin discovery from `<config_dir>/plugins/*/plugin.toml`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Target dock zone in the 4-zone Workbench Shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DockSlot {
    /// Left Activity Bar + Primary Side Panel (Explorer, Search, Git, Maven, Extensions...).
    LeftPrimary,
    /// Bottom horizontal dock below editor grid (Terminal PTY, Build/Task Output, Diagnostics...).
    BottomPanel,
    /// Right auxiliary vertical dock (Embedded Browser, Document Outline, AI Copilot...).
    RightAuxiliary,
}

impl DockSlot {
    pub fn from_manifest_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "bottom" | "panel" => Self::BottomPanel,
            "right" | "auxiliary" => Self::RightAuxiliary,
            _ => Self::LeftPrimary,
        }
    }
}

/// Semantic vector icon identifier available to built-in and external plugin panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActivityIconId {
    Explorer,
    Search,
    SourceControl,
    Layers,
    Terminal,
    Globe,
    Extensions,
}

impl ActivityIconId {
    pub fn from_manifest_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "explorer" | "folder" | "files" => Self::Explorer,
            "search" | "find" => Self::Search,
            "git" | "scm" | "branch" => Self::SourceControl,
            "terminal" | "console" | "shell" => Self::Terminal,
            "globe" | "browser" | "web" => Self::Globe,
            "extensions" | "plugin" | "puzzle" => Self::Extensions,
            _ => Self::Layers,
        }
    }
}

/// A view / panel contributed to one of the Workbench dock zones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelDescriptor {
    pub id: String,
    pub title: String,
    pub slot: DockSlot,
    pub icon: ActivityIconId,
    pub plugin_id: String,
    pub builtin: bool,
    pub description: String,
}

/// Metadata record for a registered built-in module or discovered external plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub runtime: String,
    pub builtin: bool,
    pub enabled: bool,
    pub manifest_path: Option<PathBuf>,
}

/// Persistent layout state for the 4-zone extensible dock shell.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchDockState {
    pub active_left_panel: String,
    pub bottom_visible: bool,
    pub bottom_height_px: f32,
    pub active_bottom_panel: String,
    pub right_visible: bool,
    pub right_width_px: f32,
    pub active_right_panel: String,
}

impl Default for WorkbenchDockState {
    fn default() -> Self {
        Self {
            active_left_panel: "onetext.explorer".into(),
            bottom_visible: false,
            bottom_height_px: 208.0,
            active_bottom_panel: "onetext.terminal".into(),
            right_visible: false,
            right_width_px: 310.0,
            active_right_panel: "onetext.browser".into(),
        }
    }
}

/// Central registry of all built-in capabilities and user-installed plugins.
pub struct ExtensionRegistry {
    plugins: Vec<PluginRecord>,
    panels: Vec<PanelDescriptor>,
    plugins_dir: Option<PathBuf>,
}

impl Default for ExtensionRegistry {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ExtensionRegistry {
    pub fn new(config_dir: Option<&Path>) -> Self {
        let plugins_dir = config_dir.map(|c| c.join("plugins"));
        let mut reg = Self {
            plugins: Vec::new(),
            panels: Vec::new(),
            plugins_dir,
        };
        reg.register_builtin_contributions();
        reg.reload_external_plugins();
        reg
    }

    fn register_builtin_contributions(&mut self) {
        self.plugins.extend([
            PluginRecord {
                id: "onetext.explorer".into(),
                name: "Multi-Project Explorer".into(),
                version: "0.2.0".into(),
                description: "多项目目录挂载、实时文件树监控与历史项目缓存".into(),
                runtime: "builtin".into(),
                builtin: true,
                enabled: true,
                manifest_path: None,
            },
            PluginRecord {
                id: "onetext.git-slot".into(),
                name: "Git / SCM Extension Slot".into(),
                version: "0.2.0".into(),
                description: "源码版本控制左侧栏扩展槽（预留接入外部 Git RPC 插件）".into(),
                runtime: "slot-host".into(),
                builtin: true,
                enabled: true,
                manifest_path: None,
            },
            PluginRecord {
                id: "onetext.terminal-slot".into(),
                name: "Terminal & Build Dock Slot".into(),
                version: "0.2.0".into(),
                description: "底部停靠面板槽（预留接入 PTY 伪终端、Maven/Cargo 构建日志）".into(),
                runtime: "slot-host".into(),
                builtin: true,
                enabled: true,
                manifest_path: None,
            },
            PluginRecord {
                id: "onetext.browser-slot".into(),
                name: "Browser & Auxiliary Dock Slot".into(),
                version: "0.2.0".into(),
                description: "右侧辅助停靠栏槽（预留接入内嵌 WebView 浏览器、大纲、AI 助手）".into(),
                runtime: "slot-host".into(),
                builtin: true,
                enabled: true,
                manifest_path: None,
            },
        ]);

        // Left Activity Bar Contributions
        self.panels.extend([
            PanelDescriptor {
                id: "onetext.explorer".into(),
                title: "项目资源管理器".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::Explorer,
                plugin_id: "onetext.explorer".into(),
                builtin: true,
                description: "多项目文件树与历史缓存".into(),
            },
            PanelDescriptor {
                id: "onetext.search".into(),
                title: "全局搜索与导航".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::Search,
                plugin_id: "onetext.explorer".into(),
                builtin: true,
                description: "跨挂载项目快速检索文件与内容".into(),
            },
            PanelDescriptor {
                id: "onetext.git".into(),
                title: "源码管理 (Git 扩展槽)".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::SourceControl,
                plugin_id: "onetext.git-slot".into(),
                builtin: true,
                description: "预留 SCM 插件挂载点（支持通过 plugin.toml 或 RPC 扩展接管）".into(),
            },
            PanelDescriptor {
                id: "onetext.extensions".into(),
                title: "扩展与停靠槽管理".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::Extensions,
                plugin_id: "onetext.core".into(),
                builtin: true,
                description: "查看已安装插件、外部插件目录及测试底部/右侧扩展停靠槽".into(),
            },
            // Bottom Dock Contributions
            PanelDescriptor {
                id: "onetext.terminal".into(),
                title: "终端 (Terminal 扩展槽)".into(),
                slot: DockSlot::BottomPanel,
                icon: ActivityIconId::Terminal,
                plugin_id: "onetext.terminal-slot".into(),
                builtin: true,
                description: "底部面板预留槽位：后续由独立 PTY 终端插件进程挂载，不阻塞 120Hz 渲染主线程".into(),
            },
            PanelDescriptor {
                id: "onetext.output".into(),
                title: "构建输出 (Maven / Cargo / Tasks)".into(),
                slot: DockSlot::BottomPanel,
                icon: ActivityIconId::Layers,
                plugin_id: "onetext.terminal-slot".into(),
                builtin: true,
                description: "底部任务与编译日志流输出槽位，供 Maven / Cargo / LSP 插件写入".into(),
            },
            // Right Auxiliary Dock Contributions
            PanelDescriptor {
                id: "onetext.browser".into(),
                title: "内嵌浏览器 (WebView 扩展槽)".into(),
                slot: DockSlot::RightAuxiliary,
                icon: ActivityIconId::Globe,
                plugin_id: "onetext.browser-slot".into(),
                builtin: true,
                description: "右侧辅助栏预留槽位：后续可挂载 WebView 浏览器预览、文档大纲或 AI 助手插件".into(),
            },
        ]);
    }

    /// Scans `<config_dir>/plugins/*/plugin.toml` and registers all discovered external plugin panels!
    pub fn reload_external_plugins(&mut self) {
        self.plugins.retain(|p| p.builtin);
        self.panels.retain(|p| p.builtin);

        let Some(ref dir) = self.plugins_dir else {
            return;
        };
        let _ = fs::create_dir_all(dir);
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };

        let mut plugin_folders: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        plugin_folders.sort();

        for folder in plugin_folders {
            let manifest_file = folder.join("plugin.toml");
            if let Ok(raw) = fs::read_to_string(&manifest_file)
                && let Some((record, mut contributed_panels)) =
                    parse_plugin_manifest(&raw, &manifest_file)
            {
                // Insert external left-bar plugins right before `onetext.extensions` so Extensions icon stays at bottom!
                let ext_pos = self
                    .panels
                    .iter()
                    .position(|p| p.id == "onetext.extensions")
                    .unwrap_or(self.panels.len());
                for panel in contributed_panels.drain(..) {
                    if !self.panels.iter().any(|existing| existing.id == panel.id) {
                        if panel.slot == DockSlot::LeftPrimary {
                            self.panels.insert(ext_pos, panel);
                        } else {
                            self.panels.push(panel);
                        }
                    }
                }
                self.plugins.push(record);
            }
        }
    }

    #[inline]
    pub fn plugins(&self) -> &[PluginRecord] {
        &self.plugins
    }

    #[inline]
    pub fn panels(&self) -> &[PanelDescriptor] {
        &self.panels
    }

    #[inline]
    pub fn plugins_dir(&self) -> Option<&Path> {
        self.plugins_dir.as_deref()
    }

    pub fn panels_for_slot(&self, slot: DockSlot) -> Vec<&PanelDescriptor> {
        self.panels.iter().filter(|p| p.slot == slot).collect()
    }

    pub fn panel_by_id(&self, id: &str) -> Option<&PanelDescriptor> {
        self.panels.iter().find(|p| p.id == id)
    }
}

/// Zero-dependency parser for `[plugin]` and `[[contributes.views]]` sections in `plugin.toml`.
fn parse_plugin_manifest(
    raw: &str,
    manifest_path: &Path,
) -> Option<(PluginRecord, Vec<PanelDescriptor>)> {
    #[derive(Default)]
    struct ViewDraft {
        id: String,
        title: String,
        slot: String,
        icon: String,
        description: String,
    }

    let mut section = "";
    let mut plug_id = String::new();
    let mut plug_name = String::new();
    let mut plug_ver = "0.1.0".to_string();
    let mut plug_desc = String::new();
    let mut plug_runtime = "wasm-wasi".to_string();

    let mut views: Vec<ViewDraft> = Vec::new();

    for raw_line in raw.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == "[plugin]" {
            section = "plugin";
            continue;
        }
        if line == "[[contributes.views]]" {
            section = "view";
            views.push(ViewDraft::default());
            continue;
        }
        if line.starts_with('[') {
            section = "other";
            continue;
        }

        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().trim_matches('"').trim_matches('\'').to_string();

        match section {
            "plugin" => match key {
                "id" => plug_id = val,
                "name" => plug_name = val,
                "version" => plug_ver = val,
                "description" => plug_desc = val,
                "runtime" => plug_runtime = val,
                _ => {}
            },
            "view" => {
                if let Some(cur) = views.last_mut() {
                    match key {
                        "id" => cur.id = val,
                        "title" => cur.title = val,
                        "slot" => cur.slot = val,
                        "icon" => cur.icon = val,
                        "description" => cur.description = val,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if plug_id.is_empty() {
        return None;
    }
    if plug_name.is_empty() {
        plug_name = plug_id.clone();
    }

    let panels = views
        .into_iter()
        .filter(|v| !v.id.is_empty())
        .map(|v| PanelDescriptor {
            title: if v.title.is_empty() {
                v.id.clone()
            } else {
                v.title
            },
            id: v.id,
            slot: DockSlot::from_manifest_str(&v.slot),
            icon: ActivityIconId::from_manifest_str(&v.icon),
            plugin_id: plug_id.clone(),
            builtin: false,
            description: if v.description.is_empty() {
                plug_desc.clone()
            } else {
                v.description
            },
        })
        .collect();

    let record = PluginRecord {
        id: plug_id,
        name: plug_name,
        version: plug_ver,
        description: plug_desc,
        runtime: plug_runtime,
        builtin: false,
        enabled: true,
        manifest_path: Some(manifest_path.to_path_buf()),
    };

    Some((record, panels))
}
