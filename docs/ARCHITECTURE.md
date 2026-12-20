# OneText 架构评估与多人 / 多 AI 协同开发质量规范（Architecture & Engineering Guide）

## 1. 架构师与高级工程师视角代码评估

### 1.1 现有架构的核心优势（值得长期保持）
1. **底层领域分层清晰（单向无环 DAG）**：
   - `onetext-rope`（持久化 B-Tree `SumTree` + `O(1)` `BufferSnapshot` + `Anchor`）不依赖任何 UI 或语法库，纯函数式可测性极强。
   - `onetext-syntax`（增量 Tree-sitter + 后台线程卸载）与 `onetext-markdown`（纯 GFM 块与行内解析）职责正交。
   - `onetext-display-map`（前缀和可变行高投影）实现了 `187ns` 零拷贝切换 `LiveBlock / RawSource / SplitSync`。
   - `onetext-gpu`（`Quad / Glyph / Image` 三管线实例批处理 + `PipelineCache`）将单帧 GPU 提交控制在 `< 1ms`。
2. **性能指标扎实**：`162ms` 原生窗口冷启动、`18 MiB` 私有堆内存、`100 MiB` `mmap` 秒开，底座数据结构具备工业级扩展潜力。

### 1.2 现有代码的核心短板（阻碍多人 / 多 AI 并行演进的技术债）
1. **前端表现层存在巨石文件（God Files）**：
   - 重构前 `crates/onetext/src/scene.rs` 高达 **3,375 行**，`crates/onetext/src/main.rs` 高达 **2,045 行**。
   - **风险**：当多名工程师或多个 AI Agent 并行开发（例如 Agent A 修改顶栏菜单、Agent B 修改侧边栏文件树、Agent C 优化 Markdown 表格渲染）时，所有改动全部集中在 `scene.rs` 与 `main.rs`，必然产生高频 Git 合并冲突与上下文污染（AI 单次读取 3,400 行文件极易漏看局部状态）。
2. **视觉样式与几何绘制缺乏抽象层**：
   - 此前大量 `Rgba::from_hex(...)` 散落在业务绘制循环中，缺少统一的 `Theme` 设计令牌（Design Tokens）与独立的 `icons` 矢量图标模块。
3. **文档模型单一文本假设**：
   - `Document` 早期仅面向纯文本 `Rope`，缺少对「图片预览视图」「二进制/超大文件拦截提示视图」等异构工作台标签页的一等公民建模（`DocumentContent` / `FilePreviewKind`）。

---

## 2. 模块化拆分架构（面向多人 / 多 AI 并行无冲突开发）

为支持多开发者与多 AI Agent 并行安全迭代，Workspace 与前端表现层严格按**职责边界（Bounded Context）**拆分为独立小模块：

```text
crates/
├── onetext-rope/          # [底座层] 纯文本持久化 B-Tree、快照、UTF-8/UTF-16 坐标、Anchor
├── onetext-syntax/        # [语言层] Tree-sitter 增量高亮 + 词法着色器
├── onetext-markdown/      # [文档层] GFM 块解析、行内隐藏语法、斜杠命令、表格格式化
├── onetext-display-map/   # [投影层] 均匀代码行 / 可变高度 Markdown 前缀和坐标双向映射
├── onetext-gpu/           # [渲染层] wgpu 三管线批处理、字形图集、本地图片纹理解码缓存
├── onetext-workspace/     # [状态与业务编排层 —— 纯逻辑、零 winit/wgpu 依赖、100% 可单测]
│   └── src/
│       ├── lib.rs         # Workspace 编排、分屏、持久化状态恢复 (workspace_state_v2.json)
│       ├── file_inspect.rs# 文件类型识别、图片探测、8KB 魔数/NUL 二进制检测与大文件体积守卫
│       ├── document.rs    # 多态标签页模型 (Text Editor / Image Viewer / Unsupported Notice)
│       ├── file_tree.rs   # 多项目目录树、最近项目历史、CRUD 与 notify 文件监控
│       ├── finder.rs      # 跨项目 Ctrl+P 模糊匹配打分器
│       └── clipboard.rs   # 系统剪贴板与进程内回退缓冲区
└── onetext/               # [原生窗口与 UI 表现层 —— 按视觉区域解耦]
    └── src/
        ├── main.rs        # 窗口生命周期、事件循环分发、跨平台桌面图标安装器
        ├── theme.rs       # 全局 UI_SPEC 色彩、间距、圆角语义 Token（唯一色板来源）
        ├── icons.rs       # 100% GPU SDF/几何矢量图标库（严禁特殊字体字符乱码）
        ├── ui_types.rs    # Rect、UiAction、右键菜单 ContextMenuState、顶栏 AppMenu 状态
        ├── chrome.rs      # 顶栏（品牌菜单按钮、工具图标、类型图标标签页）与底部状态栏
        ├── sidebar.rs     # 左侧多项目资源管理器（矢量文件图标、悬停操作、右键触发区）
        ├── menus.rs       # 左上角级联应用菜单、右键上下文菜单、命令/项目管理模态框
        ├── viewer.rs      # 原生 GPU 看图器视图 & 二进制/超大文件友好提示面板
        ├── scene.rs       # 核心代码与飞书级 Live Markdown 编辑器视口渲染
        └── telemetry.rs   # TTFF / 120Hz 帧耗时 / 内存监控与无头 GPU 基准测试
```

### 并行开发所有权矩阵（Ownership Isolation）
- **Agent / 开发者 A（主题与图标）**：仅修改 `theme.rs`、`icons.rs`。
- **Agent / 开发者 B（文件树、项目管理与菜单）**：仅修改 `sidebar.rs`、`menus.rs`、`file_tree.rs`。
- **Agent / 开发者 C（文件识别、看图器与新媒体预览）**：仅修改 `file_inspect.rs`、`viewer.rs`。
- **Agent / 开发者 D（Markdown 富文本与代码编辑视口）**：仅修改 `onetext-markdown`、`onetext-display-map`、`scene.rs`。

---

## 3. 持续质量控制门禁（Quality Gates）

后续任何人工或 AI 提交的功能迭代，合并前**必须**满足以下 5 条硬性工程约束：

1. **单文件复杂度红线**：
   - 新增 UI / 业务模块单文件目标控制在 **`≤ 800` 行**（上限 `1,200` 行）；一旦超过上限，必须按子视图或子命令拆分子模块，禁止继续向单一文件堆砌逻辑。
2. **零 Clippy 警告门禁**：
   - 每次改动必须通过：`cargo clippy --workspace --all-targets -- -D warnings`。
3. **跨字节 UTF-8 与二进制安全铁律**：
   - 任何字符串切片禁止假设固定字节偏移是合法字符边界；文件打开前必须经过 `file_inspect::inspect_file_path` 拦截二进制文件与超大非文本文件。
4. **零字体依赖图标铁律**：
   - 任何新增 UI 图标必须在 `icons.rs` 中以 GPU 几何图元实现，禁止直接写非 ASCII 特殊符号，确保四端 `0%` 豆腐块（`?`）风险。
5. **核心逻辑必须附带无头单元测试**：
   - 所有状态变更（如多项目缓存恢复、文件类型识别与二进制拦截、UTF-8 多光标编辑、Markdown 排版高度不变量）必须在 `onetext-workspace` / `onetext-rope` / `onetext-display-map` 中补齐无头 `cargo test --workspace` 用例，不依赖图形界面即可秒级回归。
