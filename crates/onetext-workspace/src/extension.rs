//! Extensible Workbench Plugin Registry (`ExtensionRegistry`), Marketplace Catalog,
//! and Self-Declared 3-Slot Dock Placement (`left` / `bottom` / `right`).
//!
//! - Core navigation panels (`项目`, `搜索`, `扩展`) live on the Left Activity Bar without cluttering the Marketplace.
//! - Plugins themselves declare where they display (`DockSlot::LeftPrimary`, `DockSlot::BottomPanel`, `DockSlot::RightAuxiliary`):
//!   - `Terminal` (`onetext.terminal`): Built-in plugin (`slot = "bottom"`), auto-detects Linux / Windows / macOS native terminal.
//!   - `Maven` (`onetext.maven`): Installable Marketplace plugin (`slot = "left"`), persisted via `<config_dir>/plugins/onetext.maven/plugin.toml`.
//!   - Any external `<config_dir>/plugins/*/plugin.toml` is also discovered and mounted into its self-declared `slot`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Target dock zone declared by a plugin (`slot = "left" | "bottom" | "right"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DockSlot {
    /// Left Activity Bar + Primary Side Panel (`slot = "left"`).
    LeftPrimary,
    /// Bottom horizontal dock below editor grid (`slot = "bottom"`).
    BottomPanel,
    /// Right auxiliary vertical dock (`slot = "right"`).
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

    pub const fn manifest_str(self) -> &'static str {
        match self {
            Self::LeftPrimary => "left",
            Self::BottomPanel => "bottom",
            Self::RightAuxiliary => "right",
        }
    }

    pub const fn display_label(self) -> &'static str {
        match self {
            Self::LeftPrimary => "左侧边栏 (Left)",
            Self::BottomPanel => "底部面板 (Bottom)",
            Self::RightAuxiliary => "右侧边栏 (Right)",
        }
    }
}

/// Semantic vector icon identifier available to workbench views and plugins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActivityIconId {
    Explorer,
    Search,
    Maven,
    Layers,
    Terminal,
    Extensions,
}

impl ActivityIconId {
    pub fn from_manifest_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "explorer" | "folder" | "files" => Self::Explorer,
            "search" | "find" => Self::Search,
            "maven" | "mvn" | "java" => Self::Maven,
            "terminal" | "console" | "shell" => Self::Terminal,
            "extensions" | "plugin" | "puzzle" => Self::Extensions,
            _ => Self::Layers,
        }
    }
}

/// A view / panel mounted into one of the Workbench dock zones.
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

/// Clean VS Code-style Marketplace & Installed Plugin entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketplacePlugin {
    pub id: String,
    /// Short, clean plugin name (e.g. `"Terminal"`, `"Maven"`).
    pub name: String,
    pub version: String,
    pub author: String,
    /// Concise single-line description shown in the left Marketplace list.
    pub summary: String,
    /// Detailed introduction bullets shown on the Plugin Detail Page when clicked.
    pub detail_intro: Vec<String>,
    /// Self-declared dock location (`left`, `bottom`, or `right`).
    pub slot: DockSlot,
    pub panel_id: String,
    pub icon: ActivityIconId,
    /// Brand accent color (`0xRRGGBB`) for the plugin's Logo badge.
    pub accent_hex: u32,
    pub builtin: bool,
    pub installed: bool,
    pub manifest_path: Option<PathBuf>,
}

/// Persistent layout state for the extensible multi-dock shell.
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
            bottom_height_px: 260.0,
            active_bottom_panel: "onetext.terminal".into(),
            right_visible: false,
            right_width_px: 290.0,
            active_right_panel: String::new(),
        }
    }
}

/// Central registry managing core workbench views, built-in plugins, and installable Marketplace/disk plugins.
pub struct ExtensionRegistry {
    marketplace: Vec<MarketplacePlugin>,
    panels: Vec<PanelDescriptor>,
    plugins_dir: Option<PathBuf>,
    /// Selected plugin ID currently highlighted in the left `扩展` list.
    pub selected_marketplace_id: Option<String>,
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
            marketplace: Vec::new(),
            panels: Vec::new(),
            plugins_dir,
            selected_marketplace_id: Some("onetext.terminal".into()),
        };
        reg.rebuild_all();
        reg
    }

    fn seed_core_and_official_catalog(&mut self) {
        self.panels.clear();
        self.marketplace.clear();

        // 1. Core Workbench Left Activity Bar Navigation (NOT shown as plugins in Marketplace!)
        self.panels.extend([
            PanelDescriptor {
                id: "onetext.explorer".into(),
                title: "项目".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::Explorer,
                plugin_id: "onetext.core".into(),
                builtin: true,
                description: "多项目目录管理与实时文件树".into(),
            },
            PanelDescriptor {
                id: "onetext.search".into(),
                title: "搜索".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::Search,
                plugin_id: "onetext.core".into(),
                builtin: true,
                description: "跨项目全文检索与批量替换 (Ctrl+Shift+F)".into(),
            },
            PanelDescriptor {
                id: "onetext.outline".into(),
                title: "大纲".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::Layers,
                plugin_id: "onetext.core".into(),
                builtin: true,
                description: "文档章节与代码符号结构大纲".into(),
            },
            PanelDescriptor {
                id: "onetext.extensions".into(),
                title: "扩展".into(),
                slot: DockSlot::LeftPrimary,
                icon: ActivityIconId::Extensions,
                plugin_id: "onetext.core".into(),
                builtin: true,
                description: "浏览、查看详情与安装扩展插件".into(),
            },
        ]);

        // 2. Official Plugin #1: Built-in `Terminal` (self-defines `slot = BottomPanel`)
        self.marketplace.push(MarketplacePlugin {
            id: "onetext.terminal".into(),
            name: "Terminal".into(),
            version: "0.2.0".into(),
            author: "OneText".into(),
            summary: "内置交互式 PTY 终端与系统终端".into(),
            detail_intro: vec![
                "内置跨平台交互式 PTY Shell 终端插件，由插件清单声明挂载于「底部面板 (Bottom)」。".into(),
                "• 直接在编辑器底部启动真实本机 Shell（macOS zsh/bash 登录环境、Linux $SHELL、Windows PowerShell/CMD ConPTY），支持 Tab 补全、上下历史、Ctrl+C/D/L/R 与完整 ANSI 颜色渲染。".into(),
                "• 自动探测本机系统终端（iTerm2 / Terminal.app、spinel-terminal / gnome-terminal / konsole / wezterm、Windows Terminal），一键在当前项目目录拉起外部终端。".into(),
                "• 阻塞读取线程按需唤醒 UI，空闲时 0% CPU 占用；打开面板时才懒启动 Shell。".into(),
            ],
            slot: DockSlot::BottomPanel,
            panel_id: "onetext.terminal".into(),
            icon: ActivityIconId::Terminal,
            accent_hex: 0x10B981,
            builtin: true,
            installed: true,
            manifest_path: None,
        });
        self.panels.push(PanelDescriptor {
            id: "onetext.terminal".into(),
            title: "Terminal".into(),
            slot: DockSlot::BottomPanel,
            icon: ActivityIconId::Terminal,
            plugin_id: "onetext.terminal".into(),
            builtin: true,
            description: "内置交互式 PTY 终端与系统终端".into(),
        });

        // 3. Official Plugin #2: Installable `Maven` (self-defines `slot = LeftPrimary`)
        self.marketplace.push(MarketplacePlugin {
            id: "onetext.maven".into(),
            name: "Maven".into(),
            version: "0.2.0".into(),
            author: "OneText".into(),
            summary: "VS Code 风格 Maven 项目资源管理器".into(),
            detail_intro: vec![
                "Java Maven 项目资源管理器插件，由插件清单声明挂载于「左侧边栏 (Left)」。".into(),
                "• 自动递归解析 pom.xml 构建多模块树（支持展开/折叠 Modules、Lifecycle 9 阶段、Plugins、Dependencies 与 Profiles）。".into(),
                "• 提供 -DskipTests、-o（离线模式）、-P<profile> 快捷开关、刷新与 pom.xml 一键打开。".into(),
                "• 点击任意 Lifecycle / Plugin Goal 自动优先使用项目 mvnw 并在底部交互式 PTY 终端中彩色执行。".into(),
            ],
            slot: DockSlot::LeftPrimary,
            panel_id: "onetext.maven".into(),
            icon: ActivityIconId::Maven,
            accent_hex: 0xF97316,
            builtin: false,
            installed: false,
            manifest_path: None,
        });
    }

    /// Rebuilds core panels, official catalog, and scans `<config_dir>/plugins/*/plugin.toml`.
    pub fn rebuild_all(&mut self) {
        self.seed_core_and_official_catalog();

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
                && let Some((parsed_plug, contributed_panels)) =
                    parse_plugin_manifest(&raw, &manifest_file)
            {
                // Update official catalog entry if matching ID (e.g. `onetext.maven`), or append third-party plugin!
                if let Some(existing) = self
                    .marketplace
                    .iter_mut()
                    .find(|m| m.id == parsed_plug.id)
                {
                    existing.installed = true;
                    existing.manifest_path = Some(manifest_file.clone());
                    if let Some(first_view) = contributed_panels.first() {
                        existing.slot = first_view.slot;
                        existing.panel_id = first_view.id.clone();
                        existing.icon = first_view.icon;
                    }
                } else {
                    self.marketplace.push(parsed_plug);
                }

                for panel in contributed_panels {
                    self.insert_panel_descriptor(panel);
                }
            }
        }
    }

    fn insert_panel_descriptor(&mut self, panel: PanelDescriptor) {
        if self.panels.iter().any(|existing| existing.id == panel.id) {
            return;
        }
        if panel.slot == DockSlot::LeftPrimary {
            // Insert before `onetext.extensions` so the Marketplace icon always stays pinned at the bottom!
            let ext_pos = self
                .panels
                .iter()
                .position(|p| p.id == "onetext.extensions")
                .unwrap_or(self.panels.len());
            self.panels.insert(ext_pos, panel);
        } else {
            self.panels.push(panel);
        }
    }

    /// Installs a Marketplace plugin (writing `<config_dir>/plugins/<id>/plugin.toml` when configured)
    /// and dynamically mounts its panel into the plugin's self-declared [`DockSlot`]!
    pub fn install_plugin(&mut self, plugin_id: &str) -> Result<(String, DockSlot), String> {
        let Some(idx) = self.marketplace.iter().position(|p| p.id == plugin_id) else {
            return Err(format!("未找到插件: {plugin_id}"));
        };
        if self.marketplace[idx].installed {
            return Ok((
                self.marketplace[idx].panel_id.clone(),
                self.marketplace[idx].slot,
            ));
        }

        let name = self.marketplace[idx].name.clone();
        let ver = self.marketplace[idx].version.clone();
        let summary = self.marketplace[idx].summary.clone();
        let slot = self.marketplace[idx].slot;
        let panel_id = self.marketplace[idx].panel_id.clone();
        let icon = self.marketplace[idx].icon;
        let icon_str = match icon {
            ActivityIconId::Maven => "maven",
            ActivityIconId::Terminal => "terminal",
            ActivityIconId::Explorer => "explorer",
            ActivityIconId::Search => "search",
            ActivityIconId::Extensions => "extensions",
            ActivityIconId::Layers => "layers",
        };

        if let Some(ref base_dir) = self.plugins_dir {
            let plug_folder = base_dir.join(plugin_id);
            fs::create_dir_all(&plug_folder)
                .map_err(|e| format!("创建插件目录失败: {e}"))?;
            let manifest_path = plug_folder.join("plugin.toml");
            let toml_content = format!(
                "[plugin]\n\
                 id = \"{plugin_id}\"\n\
                 name = \"{name}\"\n\
                 version = \"{ver}\"\n\
                 description = \"{summary}\"\n\n\
                 [[contributes.views]]\n\
                 id = \"{panel_id}\"\n\
                 title = \"{name}\"\n\
                 slot = \"{}\"\n\
                 icon = \"{icon_str}\"\n\
                 description = \"{summary}\"\n",
                slot.manifest_str()
            );
            fs::write(&manifest_path, toml_content)
                .map_err(|e| format!("写入 plugin.toml 失败: {e}"))?;
            self.marketplace[idx].manifest_path = Some(manifest_path);
        }

        self.marketplace[idx].installed = true;
        self.insert_panel_descriptor(PanelDescriptor {
            id: panel_id.clone(),
            title: name,
            slot,
            icon,
            plugin_id: plugin_id.to_string(),
            builtin: false,
            description: summary,
        });

        Ok((panel_id, slot))
    }

    /// Uninstalls a non-builtin plugin, removing its `plugin.toml` folder and unmounting its dock panel immediately.
    pub fn uninstall_plugin(&mut self, plugin_id: &str) -> Result<String, String> {
        let Some(idx) = self.marketplace.iter().position(|p| p.id == plugin_id) else {
            return Err(format!("未找到插件: {plugin_id}"));
        };
        if self.marketplace[idx].builtin {
            return Err("内置插件不可卸载".into());
        }
        let name = self.marketplace[idx].name.clone();
        if let Some(ref mf) = self.marketplace[idx].manifest_path
            && let Some(folder) = mf.parent()
        {
            let _ = fs::remove_dir_all(folder);
        } else if let Some(ref base_dir) = self.plugins_dir {
            let _ = fs::remove_dir_all(base_dir.join(plugin_id));
        }

        self.panels.retain(|p| p.plugin_id != plugin_id);
        if plugin_id == "onetext.maven" {
            self.marketplace[idx].installed = false;
            self.marketplace[idx].manifest_path = None;
        } else {
            self.marketplace.remove(idx);
        }
        Ok(name)
    }

    #[inline]
    pub fn marketplace_plugins(&self) -> &[MarketplacePlugin] {
        &self.marketplace
    }

    pub fn marketplace_by_id(&self, id: &str) -> Option<&MarketplacePlugin> {
        self.marketplace.iter().find(|p| p.id == id)
    }

    #[inline]
    pub fn panels(&self) -> &[PanelDescriptor] {
        &self.panels
    }

    pub fn panels_for_slot(&self, slot: DockSlot) -> Vec<&PanelDescriptor> {
        self.panels.iter().filter(|p| p.slot == slot).collect()
    }

    pub fn has_panels_in_slot(&self, slot: DockSlot) -> bool {
        self.panels.iter().any(|p| p.slot == slot)
    }

    pub fn panel_by_id(&self, id: &str) -> Option<&PanelDescriptor> {
        self.panels.iter().find(|p| p.id == id)
    }
}

/// Zero-dependency parser for `[plugin]` and `[[contributes.views]]` sections in `plugin.toml`.
fn parse_plugin_manifest(
    raw: &str,
    manifest_path: &Path,
) -> Option<(MarketplacePlugin, Vec<PanelDescriptor>)> {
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
    let mut plug_author = "Community".to_string();
    let mut plug_desc = String::new();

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
                "author" => plug_author = val,
                "description" => plug_desc = val,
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

    let panels: Vec<PanelDescriptor> = views
        .into_iter()
        .filter(|v| !v.id.is_empty())
        .map(|v| PanelDescriptor {
            title: if v.title.is_empty() {
                plug_name.clone()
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

    let first_slot = panels.first().map_or(DockSlot::LeftPrimary, |p| p.slot);
    let first_panel_id = panels
        .first()
        .map_or_else(|| plug_id.clone(), |p| p.id.clone());
    let first_icon = panels.first().map_or(ActivityIconId::Layers, |p| p.icon);

    let record = MarketplacePlugin {
        id: plug_id,
        name: plug_name,
        version: plug_ver,
        author: plug_author,
        summary: plug_desc.clone(),
        detail_intro: vec![if plug_desc.is_empty() {
            "通过 plugin.toml 加载的外部扩展插件。".into()
        } else {
            plug_desc
        }],
        slot: first_slot,
        panel_id: first_panel_id,
        icon: first_icon,
        accent_hex: 0x38BDF8,
        builtin: false,
        installed: true,
        manifest_path: Some(manifest_path.to_path_buf()),
    };

    Some((record, panels))
}
