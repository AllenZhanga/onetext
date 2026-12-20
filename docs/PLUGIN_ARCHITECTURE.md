# OneText 可扩展工作台与插件架构设计（Extensible Workbench & Plugin Architecture v1.0）

> **设计目标**：将 OneText 从「单一代码/Markdown 编辑器」升级为像 **VS Code / Zed** 一样的**微内核可扩展工作台（Micro-Kernel Workbench Shell）**。  
> **核心原则**：
> 1. **项目管理只是内置插件之一**：文件资源管理器（Explorer）不再独占左侧栏，而是注册在 `DockSlot::LeftPrimary` 上的一个标准视图提供者（View Provider）。
> 2. **四向停靠插槽（4-Zone Dock Topology）**：原生布局引擎原生支持 **左侧活动栏 + 主侧栏（Git / Maven / 搜索 / 插件）**、**中央分屏编辑网格**、**底部停靠面板（终端 PTY / 构建输出 / 诊断）**、**右侧辅助停靠栏（内嵌浏览器 / 文档大纲 / AI 助手）**。
> 3. **主线程 120Hz 绝对隔离**：任何第三方插件不得阻塞或拖垮 `wgpu` 渲染主线程。

---

## 1. 四向工作台停靠拓扑（Workbench Dock Topology）

```mermaid
flowchart TB
    TopBar["Top Chrome Bar (App Menu · Toolbar · Typed Tabs · View Mode)"]
    subgraph MainShell["4-Zone Extensible Workbench Shell"]
        direction LR
        Rail["Activity Bar (38px)\n• Explorer (项目)\n• Search (搜索)\n• Git / SCM\n• Maven / Tasks\n• Extensions (插件)"]
        LeftDock["Left Primary Dock\n(Active Activity Panel)"]
        subgraph CenterAndBottom["Center & Bottom Stack"]
            direction TB
            CenterGrid["Center Split Editor Grid\n(Code · Live Markdown · GPU Image Viewer · Custom Editors)"]
            BottomDock["Bottom Panel Dock (Ctrl+J)\n(Terminal PTY · Build/Maven Output · Problems)"]
        end
        RightDock["Right Auxiliary Dock (Ctrl+Alt+B)\n(WebView Browser · Outline · AI Assistant)"]
    end
    StatusBar["Bottom Status Bar (Extension Status Items · Cursor · Telemetry)"]

    TopBar --> MainShell --> StatusBar
```

---

## 2. 统一扩展贡献点（Contribution Points）

所有内置能力与外部插件统一通过 `ExtensionRegistry` 注册以下 **6 类标准贡献点（Contribution Points）**，核心工作台不感知具体业务（如 Git 或 Maven 的内部细节）：

| 贡献点类型 | 注册目标槽位 | 典型扩展示例 |
| :--- | :--- | :--- |
| **`ViewContribution` (`LeftPrimary`)** | 左侧活动栏图标 + 主侧边栏面板 | 项目资源管理器 (`onetext.explorer`)、Git 源码管理 (`onetext.git`)、Maven/Cargo 构建树 (`onetext.maven`)、全局搜索 (`onetext.search`) |
| **`ViewContribution` (`BottomPanel`)** | 底部多标签停靠面板 (`Ctrl+J`) | 原生伪终端 (`onetext.terminal`)、任务与编译日志 (`onetext.output`)、LSP 错误诊断 (`onetext.problems`) |
| **`ViewContribution` (`RightAuxiliary`)** | 右侧辅助停靠栏 (`Ctrl+Alt+B`) | 内嵌实时预览浏览器 (`onetext.browser`)、Markdown 双链/目录大纲 (`onetext.outline`)、AI 协同面板 |
| **`CommandContribution`** | 命令总线 / `Ctrl+Shift+P` / 菜单项 | `git.commit`、`maven.package`、`terminal.new`、`browser.openPreview` |
| **`Language & LSP Contribution`** | `onetext-syntax` / 后台分析通道 | 新增语言 Tree-sitter `.wasm` 语法包、`rust-analyzer` / `jdtls` 语言服务桥接 |
| **`MarkdownSlashContribution`** | Markdown `/` 斜杠菜单与自定义渲染块 | Mermaid 图表块、数学公式块、飞书云文档同步块 |

---

## 3. 插件清单规范（`plugin.toml` Declarative Manifest）

OneText 启动时自动扫描用户插件目录 `~/.config/onetext/plugins/<plugin-id>/plugin.toml`（macOS 为 `~/Library/Application Support/onetext/plugins/`，Windows 为 `%APPDATA%\onetext\plugins\`），按需懒加载（Activation Events），实现**零冷启动拖累**：

```toml
[plugin]
id = "community.maven-helper"
name = "Maven Project Manager"
version = "0.1.0"
author = "OneText Community"
description = "Lifecycle goals, dependency tree, and POM runner"
runtime = "process-rpc" # "builtin" | "wasm-wasi" | "process-rpc"
entrypoint = "bin/onetext-maven-plugin"
activation_events = ["onFileExists:pom.xml", "onView:maven.sidebar"]

[[contributes.views]]
id = "maven.sidebar"
title = "Maven"
slot = "left"        # "left" | "bottom" | "right"
icon = "layers"
shortcut = ""

[[contributes.views]]
id = "maven.output"
title = "Maven 构建输出"
slot = "bottom"
icon = "terminal"

[[contributes.commands]]
id = "maven.runPackage"
title = "Maven: Run package"
shortcut = "Ctrl+Shift+M"
```

---

## 4. 双层插件运行时隔离模型（Dual-Tier Runtime Architecture）

为了兼顾 `120Hz` 极致帧率与重型外部生态（终端 PTY、浏览器内核、Java Maven、LSP）：

1. **Tier 1 — 轻量 UI / 文本处理插件（WASI WebAssembly 沙箱）**：
   - 适用场景：自定义左侧树视图（如 Maven `pom.xml` 解析树、TODO 扫描器）、代码格式化、Markdown `/` 扩展块。
   - 机制：插件编译为 `.wasm` 组件，通过受控 Host API 读取只读 `BufferSnapshot` 或返回声明式 UI 树节点（`UiTreeNode`: TreeItem / List / Button / Badge / Input），由主进程 `wgpu` 统一合批渲染——插件既无任意系统破坏权限，又天然拥有原生 120Hz 渲染质感。
2. **Tier 2 — 重型系统级进程扩展（Out-of-Process JSON-RPC + Surface 桥接）**：
   - 适用场景：
     - **底部终端（Terminal）**：独立后台子进程管理 `portable-pty` + `vte` 终端网格状态，仅向主渲染器同步脏单元格快照。
     - **右侧浏览器（Browser）**：子窗口 / 原生合成子视图（WebView / CEF Texture Sharing）挂载在 `RightDock` 物理像素矩形（`Rect`）内，崩溃可独立重启，绝不影响主编辑器未保存文档。
     - **Git / LSP / Maven**：后台守护进程通过 `stdio` / Unix Domain Socket JSON-RPC 2.0 异步通信。

---

## 5. 当前已落地的代码级扩展底座

为确保后续开发任何扩展都无需再改动工作台主骨架，当前代码库已实装：
- `crates/onetext-workspace/src/extension.rs`：
  - `DockSlot`（`LeftPrimary` / `BottomPanel` / `RightAuxiliary`）
  - `PanelDescriptor` 与 `PluginManifest`
  - `ExtensionRegistry`：统一管理内置视图（项目 Explorer、全局搜索、Git 槽位、扩展中心、底部终端预留槽、右侧浏览器预留槽）与外部 `~/.config/onetext/plugins/*/plugin.toml` 动态发现。
  - `WorkbenchDockState`：维护左侧活动 Tab、底部面板开关与高度、右侧副栏开关与宽度，并纳入 `workspace_state_v2.json` 持久化。
- `crates/onetext/src/`：
  - 左侧 **`38px` Activity Bar（活动切换栏）**，支持一键切换左侧不同管理单元或折叠侧边栏。
  - **四向动态视口切分**：`scene.rs` 中央编辑区自动响应 `LeftDock`、`BottomDock`（`Ctrl+J` 切换）与 `RightDock`（`Ctrl+Alt+B` 切换）的停靠尺寸。
