<div align="center">

<img src="assets/icons/onetext-128.png" alt="OneText Logo" width="96" height="96" />

# OneText

**专为 AI Coding 时代打造的极速纯文本记录、现代 Markdown 工作台与端到端加密实时协作编辑器**

*基于 Rust + 原生 GPU 渲染（`wgpu`），零 Electron / 零 WebView，自研轻量 Tree-Fugue CRDT 协同内核*

<p>
  <img src="https://img.shields.io/badge/Rust-2024%20Edition-DEA584?logo=rust&logoColor=white" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/GPU-wgpu%2024-58A6FF" alt="wgpu" />
  <img src="https://img.shields.io/badge/Platform-Linux%20%7C%20macOS%20%7C%20Windows-34D399" alt="Cross-Platform" />
  <img src="https://img.shields.io/badge/Collab-CRDT%20%2B%20E2EE-A78BFA" alt="CRDT + E2EE" />
  <img src="https://img.shields.io/badge/License-MIT-64748B" alt="License: MIT" />
</p>

</div>

---

## 为什么做 OneText？

在 AI Coding 成为日常的今天，我们打开编辑器往往不是为了搭一套沉重的全家桶 IDE，而是为了：
- **秒开即记**：随手记笔记、看/改 AI 生成的长篇 Markdown 与 Mermaid 图表、翻阅大文件与配置；
- **随时协作**：把当前一篇文档一秒分享给同事/朋友实时同编，零账号登录、不依赖云端托管；
- **干净无污染**：100% 标准纯文本与 GFM Markdown 文件，天然适配 Git 与任意工具。

OneText 用 **「底层持久化 `SumTree` Rope + 自研 Tree-Fugue CRDT，上层 GPU 多级投影视图（`DisplayMap`）」** 打破代码编辑器与现代块文档之间的割裂。

---

## 核心亮点

### 1. 原生 GPU 渲染与极致轻量
- **零 WebView / 零 Electron**：全界面由 `wgpu` 批处理管线直接绘制（`QuadPipeline` / `GlyphPipeline` / `ImagePipeline`），UI 图标升级为单张 GPU Sprite Atlas（`assets/icons/ui-atlas.png`）合批渲染。
- **冷启动与功耗友好**：磁盘 `PipelineCache` 二进制缓存、字体索引 `mmap` 加载、并行启动流水线；无输入且光标未闪烁间隔内 **0 次重绘（0% 空闲 CPU/GPU）**。
- **4 级渲染回退**：原生硬件 GPU → 虚拟化 GPU → CPU Vulkan 软渲染，兼容无独立显卡环境与虚拟机。
- **大文件内核**：基于 B-Tree `SumTree` 的不可变持久化 Rope，支持 `O(1)` 快照克隆与 `mmap` 惰性加载，任意字节/行列/UTF-16 转换严格 `O(log N)`。

### 2. 飞书 / Notion 级纯标准 Markdown
- **三模式零开销切换**：**融合块 Live**（默认所见即所得）/ **纯源码 Raw** / **双栏对照 Split** 共享同一底层 `Buffer`，瞬时切换不复制内存。
- **丰富原生块渲染**：H1–H6 变高标题缩放、Callout 提示框（`> [!NOTE]` 等）、可点击待办复选框（`- [ ]` ↔ `- [x]`）、GFM 管道可视表格（支持单元格换行、增删行列与保存自动对齐）、**原生 Mermaid 流程图/时序图渲染**、嵌套行内语法高亮与 LaTeX 数学公式高亮。
- **流畅块级交互**：`/` 斜杠命令菜单、`⋮⋮` 块拖拽排序、行内快捷格式（`Ctrl+B/I/K/E`）、粘贴 URL 自动生成 `[文本](url)`，同时**绝不写入私有注释或隐藏 Block ID**。

### 3. 自研 CRDT + E2EE 实时多人协作（零重依赖）
- **纯自研压缩 Tree-Fugue CRDT（`onetext-crdt`）**：100% 迭代式遍历（防栈溢出）、不可变跨端 `CrdtAnchor`、非交错并发合并、`VersionVector` 差量同步，已通过 **10 万次随机并发 / 乱序 / 重复 / 断网重连 Fuzz 测试**（152,221 条操作全副本 100% 收敛）。
- **端到端加密（E2EE）**：内置纯 Rust RFC 8439 **ChaCha20-Poly1305 AEAD**；房间密钥仅存在分享链接的 `#k=` 片段中，**绝不发送给中继服务器**，服务端全程只转发密文。
- **双模式开房，开箱即用**：
  - **一键本机共享**：客户端内嵌轻量 WebSocket 服务，同局域网通过 **UDP 18766 自动发现**（仅广播房间标题/昵称，不广播密钥与正文；仅在打开协作弹窗时运行，关闭即停 0% 空闲占用）。
  - **自托管独立中继（`onetext-relay`）**：单个仅 **704 KB** 的零重依赖二进制，随时部署到内网或公网 VPS。
- **完善权限与安全隔离**：服务端协议层强校验 `Owner` / `Editor` / `Viewer`（拒绝只读写入），支持 **6 位房间口令**、**敲门审批入房**、一键踢人、权限切换与链接重置；协作者**仅能接触当前共享的内存 Buffer**，无法访问本地目录、文件或终端。
- **离线无感编辑 + 独立撤销**：断网期间继续本地编辑并实时落盘 WAL，重连后指数退避差量自动合并（零 `<<<<<<<` 冲突块）；`Ctrl+Z` 仅撤销本人改动，保留他人并发内容。
- **GPU 远端感知**：代码与 Markdown 融合块模式均实时绘制远端多色光标、半透明选区、悬浮姓名胶囊（空闲 > 3s 自动收起为 6px 色点）及 **Follow Mode 视角跟随**。

### 4. 高效编辑与可扩展 4 向工作台
- 多光标编辑（`Alt+Click`、`Ctrl+D`）、多标签与自由分屏、多项目目录树（`notify` 实时监听）、`Ctrl+P` 模糊文件跳转、`Ctrl+Shift+F` 工作区全文搜索与替换、文档大纲、软换行、GPU 图片预览与二进制安全拦截。
- 4 向停靠插件架构（左侧活动栏 / 中央分屏 / 底部终端面板 / 右侧辅助栏），内置扩展中心与 `plugin.toml` 动态发现。

---

## 快速安装

### Linux / SpinelOS（本地打包产物 `dist/`）

先执行打包脚本生成最新安装包（同时包含 `onetext` 与 `onetext-relay`）：

```bash
chmod +x scripts/package-linux.sh
./scripts/package-linux.sh
```

- **SpinelOS / Arch Linux 系统级安装（`pacman`）**：

  ```bash
  sudo pacman -U dist/onetext-0.2.0-6-x86_64.pkg.tar.zst
  ```

- **通用 Linux 免 `sudo` 一键安装（`.run` 自解压包）**：

  ```bash
  ./dist/OneText-0.2.0-linux-x86_64.run
  ```

  > 安装至 `~/.local/bin/{onetext,onetext-relay}` 并自动注册桌面图标；如需卸载执行 `./dist/OneText-0.2.0-linux-x86_64.run --uninstall`。

- **便携压缩包**：解压 `dist/onetext-0.2.0-linux-x86_64.tar.gz` 即可直接运行。

### macOS & Windows

- **macOS**：`./scripts/package-macos.sh`（支持 `--universal` 构建 Apple Silicon + Intel 通用 `.dmg` / `.zip`）
- **Windows**：`powershell -ExecutionPolicy Bypass -File scripts/package-windows.ps1`（或在 Linux 上使用 `./scripts/package-windows-cross.sh` 交叉打包）

### 从源码构建与测试

```bash
# 构建 release 二进制（产出 target/release/onetext 与 target/release/onetext-relay）
cargo build --release --workspace

# 运行全工作区测试（含 CRDT 10 万次模糊测试与真实 TCP 协同 E2E 测试）
cargo test --workspace

# 静态检查
cargo clippy --workspace --all-targets
```

> Linux 构建依赖：`pkg-config libx11-dev libxcb1-dev libxkbcommon-dev libwayland-dev`（Arch/SpinelOS 对应 `pkgconf libx11 libxcb libxkbcommon wayland`）。

---

## 实时协作快速上手

### 模式 A：一键本机 / 局域网协作（零配置）
1. 在 OneText 打开任意文本或 `.md` 文档，点击右上角 **「协作」**（或左上角菜单 `文件 → 实时协作...`）。
2. 在 **「发起共享」** 标签页按需开启「局域网自动发现 / 需房主审批 / 端到端加密」，点击 **「一键本机共享当前文档」**。
3. 同一局域网下的其他 OneText 打开 **「加入房间 / 局域网」** 即可直接发现并申请加入；跨网段可复制分享链接（`onetext://host:port/r/<room>?t=<token>#k=<key>`）直接粘贴或通过命令行直连：

```bash
onetext "onetext://192.168.1.10:18765/r/<room_id>?t=<token>#k=<key>"
```

### 模式 B：自托管 `onetext-relay` 中继服务器（跨公网推荐）
```bash
# 纯内存 E2EE 转发模式（零落盘）
onetext-relay --listen 0.0.0.0:18765

# 持久化房间日志模式（服务端仅保存密文 JSONL）
onetext-relay --listen 0.0.0.0:18765 --data-dir ./relay-data
```
启动后，在 OneText 协作弹窗的「自定义中继服务器地址」填入 `ws://your-server:18765`，点击 **「通过中继服务器共享」** 即可。

---

## 常用快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl+N` / `Ctrl+S` / `Ctrl+Shift+S` | 新建标签 / 保存 / 另存为 |
| `Ctrl+P` | 模糊搜索并打开项目文件 |
| `Ctrl+F` / `Ctrl+Shift+F` | 页内搜索 / 工作区全局搜索与替换 |
| `Ctrl+Z` / `Ctrl+Y`（`Ctrl+Shift+Z`） | 撤销 / 重做（协作模式下仅撤销本人改动） |
| `Ctrl+D` / `Alt+Click` | 选词追加多光标 / 任意位置增删光标 |
| `Ctrl+/` | 切换行注释 |
| `Ctrl+B` / `Ctrl+I` / `Ctrl+K` | Markdown 加粗 / 斜体 / 插入链接 |
| `Ctrl+J` / `Ctrl+Alt+B` | 切换底部面板（终端） / 切换右侧辅助栏 |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 界面缩放 / 重置 |

---

## 架构总览（9 Crates Workspace）

```text
crates/
├── onetext-rope/         # 持久化 B-Tree SumTree Rope、O(1) 快照、逻辑 Anchor 与 mmap 加载
├── onetext-crdt/         # 纯 Rust 压缩 Tree-Fugue CRDT、CrdtAnchor、VersionVector 与独立撤销
├── onetext-relay/        # 纯 Rust ChaCha20-Poly1305、RFC 6455 WS、CollabTransport、WAL、局域网发现与中继服务 (lib + bin)
├── onetext-syntax/       # Tree-sitter 增量语法高亮（Rust/MD/JSON/TOML）+ 多语言词法高亮
├── onetext-display-map/  # 变高行投影层（O(log N) 像素定位、软换行与 Live/Raw/Split 瞬切）
├── onetext-markdown/     # 纯标准 GFM + Callout + Mermaid + 表格 + `/` 斜杠命令引擎
├── onetext-gpu/          # wgpu 批处理渲染器、PipelineCache、动态字形图集与 Sprite Atlas 管线
├── onetext-workspace/    # 多文档（document/ 子模块）、分屏、项目树、搜索、大纲、插件注册与协作编排
└── onetext/              # winit 原生窗口宿主（input_keyboard/input_mouse/action_dispatch/ui_layout/collab_modal）
```

### 设计文档导航
- [docs/PLAN.md](docs/PLAN.md) — 产品愿景、性能指标（SLOs）与总体架构规划
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — 模块分层与核心数据结构说明
- [docs/PLUGIN_ARCHITECTURE.md](docs/PLUGIN_ARCHITECTURE.md) — 4 向工作台与插件扩展规范
- [docs/UI_SPEC.md](docs/UI_SPEC.md) — 界面视觉与交互规范
- [docs/ICON_SPEC.md](docs/ICON_SPEC.md) — GPU Sprite Atlas 图标资产规范

---

## 路线图进度

- [x] **M0**：`SumTree` Rope 内核、`wgpu` 原型渲染与 `PipelineCache`
- [x] **M1**：核心代码编辑 MVP（多光标、分屏、多项目树、模糊搜索、全局替换、热退出）
- [x] **M2**：飞书 / Notion 级纯标准 Markdown（Live/Raw/Split、`/` 菜单、Mermaid、表格、Callout、块拖拽）
- [x] **M3**：自研 Tree-Fugue CRDT + E2EE 实时多人协作（局域网发现 + `onetext-relay` 双模式、RBAC、敲门审批、离线 WAL、独立撤销、远端光标与跟随）
- [x] **架构重构**：`CollabTransport` 可插拔传输层、`ui_layout` 即时模式布局原语、`document/` 与 `main.rs` 模块化拆分
- [ ] **M4+**：`wss://` TLS / QUIC P2P 传输实现、按需 LSP 与更多扩展运行时

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
