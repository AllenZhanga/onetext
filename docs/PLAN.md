# OneText (`onetext`)：产品规划与模块架构说明书

## 1. 产品愿景与核心定位

打造一款基于 **Rust + 原生 GPU 渲染（`wgpu`）** 的新一代高性能跨平台桌面编辑器，将 **Zed / Sublime Text 级别的极速代码编辑体验**、**飞书文档 / Notion 级别的现代化 Markdown 块级渲染与输入体验**，以及 **原生 CRDT 实时多人协同能力** 融合在同一个轻量级纯文本内核中。

> [!IMPORTANT]
> **核心破局点**：市面上现有工具存在明显割裂——代码编辑器（VS Code、Sublime、Zed）对 Markdown 往往停留在纯源码或割裂的双栏 WebView 预览；而现代文档工具（飞书文档、Notion、Typora、Obsidian）大多基于浏览器 DOM / Electron，存在冷启动慢（500ms–3s）、内存高（300MB–1GB+）、大文件卡顿或破坏纯文本 Git 工作流的问题。OneText 通过 **「底层统一 UTF-8 纯文本 Rope + CRDT 引擎，上层 GPU 多级投影视图（DisplayMap）」** 实现两全其美。

### 1.1 竞品维度对比

| **维度** | **VS Code / Obsidian (Electron)** | **Zed (Rust + GPUI)** | **飞书文档 / Notion (Web 块文档)** | **OneText 目标定位** |
| :--- | :--- | :--- | :--- | :--- |
| **冷启动 (TTFF)** | `500ms – 2500ms` | `50ms – 120ms` | 依赖浏览器加载 (`1s+`) | **`< 50ms`（热管线缓存 `< 25ms`）** |
| **基础内存占用** | `300MB – 800MB+` | `60MB – 120MB` | 单页标签 `200MB – 500MB` | **`< 40MB`（空闲时 0% CPU/GPU）** |
| **输入延迟与帧率** | DOM 管线 (`10ms – 35ms`) | GPU 原生 (`120Hz+`) | DOM + 富文本框架 (`15ms – 50ms`) | **端到端 `< 1.5ms`，稳跑 `120Hz–240Hz`** |
| **代码编辑能力** | 极强 | 极强 | 仅基础代码块高亮 | **一等公民（Tree-sitter + 异步 LSP + 多光标）** |
| **Markdown 交互** | 源码或插件式模拟 | 源码 + 独立预览窗格 | 极佳（`/` 命令、块拖拽、表格） | **GPU 原生所见即所得 + `/` 命令 + 满血内嵌代码块** |
| **纯文本 / Git 兼容** | 原生文件兼容 | 原生文件兼容 | 私有 JSON 块结构（导出有损） | **100% 原生 `.md` / 代码文件无损读写** |
| **实时协同 (CRDT)** | 插件支持 | 内置（强绑定云端服务） | 内置块级协同 | **内置轻量 CRDT（支持自托管 / P2P / 离线合并）** |

### 1.2 北极星性能指标（Performance SLOs）

* **冷启动至首帧上屏（TTFF）**：`< 50ms`（主窗口可交互、首屏文本完成排版与绘制）。
* **按键到视图列表生成（Keystroke-to-Scene）**：纯文本编辑 `< 0.2ms`，含增量高亮与 GPU 提交整帧 `< 1.5ms`（在 120Hz 屏幕 `8.33ms` 帧预算内留有 80% 以上余量）。
* **内存与功耗预算**：冷启动单文件常驻物理内存（RSS）`< 40MB`；无输入且光标未闪烁间隔内 **0 次重绘（0% GPU / CPU 空转）**。
* **大文件吞吐**：`100MB+` 代码或日志文件秒级打开，任意位置插入/删除复杂度严格控制在 `O(log N)`。
* **协同体验**：协同编辑本地输入 **0 等待（乐观更新）**；网络增量包大小百字节级，断网离线编辑后重连 `100%` 自动收敛无冲突。

---

## 2. 核心架构设计哲学

### 2.1 如何统一「代码编辑器」与「飞书/Notion 式 Markdown」？

为了同时满足程序员对纯文本/Git 的严苛要求，以及文档写作时对飞书/Notion 流畅块交互的诉求，系统采用 **「单一纯文本真相源 + GPU 多层投影管线（Projected View Architecture）」**：

1. **底层唯一真相源（Single Source of Truth）**：无论是 `.rs` / `.py` 代码文件，还是 `.md` 文档，底层统一存储为 **持久化不可变 B-Tree Rope（UTF-8 字节流）+ CRDT 逻辑操作日志**。磁盘上永远是干净、标准的纯文本文件。
2. **增量 AST 驱动的块与行内投影**：对 Markdown 文件，`tree-sitter-markdown` 实时维护「块级结构树（标题、段落、列表、复选框、Callout、表格、围栏代码块）」与「行内标记树（加粗、斜体、行内代码、链接、公式）」。
3. **无 WebView 的纯 GPU 富排版**：编辑器 **绝不引入 WebView / HTML DOM**。Markdown 的多级字号缩放、比例字体与等宽字体混排、Callout 圆角背景卡片、可点击复选框、可视编辑表格、`/` 斜杠浮层菜单，全部由编辑器的 `DisplayMap` 计算出几何布局后，交由同一个 `wgpu` 渲染器在单帧 1–3 个 Draw Call 内直接绘制。
4. **杀手级特性——嵌入式满血代码块**：Markdown 中的 ```` ```rust ```` 围栏区域不是静态富文本，而是直接在文档流中挂载代码引擎的语法注入（Language Injection）、自动缩进、括号匹配、多光标乃至可选的 LSP 智能提示；源码模式与所见即所得模式切换仅需开关投影层，耗时 `0ms`。

### 2.2 总体分层架构拓扑

```mermaid
flowchart TD
    subgraph Platform["平台宿主与渲染底座 (Platform & GPU Base)"]
        Winit["窗口与原生输入事件 (winit / Wayland / X11 / macOS / Win32)"]
        WGPU["极简 GPU 渲染引擎 (wgpu + PipelineCache + 动态字形图集)"]
        Shaper["混合文本塑形引擎 (等宽 ASCII 快速路径 + cosmic-text / swash)"]
    end

    subgraph UI["自研轻量 GPU UI 层 (Zero-DOM UI Framework)"]
        Layout["弹性与块级布局引擎 (taffy + 虚拟滚动视口裁剪)"]
        Widgets["工作区组件 (分屏网格 / 标签栏 / 文件树 / 命令面板 / 浮动工具栏)"]
    end

    subgraph Projection["统一视图投影管线 (Composable DisplayMap)"]
        Viewport["视口场景构建器 (仅计算可视行 ± 预留缓冲)"]
        WrapTab["软换行与制表符层 (WrapMap & TabMap)"]
        BlockProj["变高块级投影层 (BlockMap: 标题缩放 / Callout / 原生表格 / 图片)"]
        FoldHide["折叠与语法隐藏层 (FoldMap & MarkdownSyntaxHideMap)"]
        InlayProj["内联提示层 (InlayMap: LSP Hints / 远端协作者光标与选区)"]
    end

    subgraph Domain["业务交互与智能层 (Domain & Experience)"]
        CodeUX["代码编辑交互 (多光标 / 模态键位 / 括号匹配 / 代码折叠)"]
        MdUX["飞书/Notion 级 Markdown 交互 (/ 斜杠菜单 / 块拖拽手柄 / 表格编辑)"]
        LSP["异步 LSP 客户端 (补全 / 跳转 / 诊断 / 符号大纲)"]
        Presence["协同感知会话 (远端光标 / 视角跟随 Follow Mode / 在线状态)"]
    end

    subgraph Core["无头文档与协同内核 (Headless Editor Core)"]
        Buffer["持久化不可变文本内核 (SumTree Rope + O(1) 快照 + 逻辑 Anchor)"]
        CRDT["高性能协同引擎 (Eg-walker / Rope CRDT + 独立本地撤销栈)"]
        Syntax["增量语法引擎 (Tree-sitter 多语言按需加载 + Markdown 语言注入)"]
    end

    subgraph Infra["异步基础设施 (Async Runtime & IO)"]
        Pool["多线程任务调度 (UI 主线程零阻塞 / 后台计算池 / 文件 IO 池)"]
        FS["文件系统与毫秒级全文检索 (mmap / notify / SIMD grep)"]
        Net["协同网络传输层 (QUIC / WebSocket / WebRTC 增量帧同步)"]
    end

    Winit --> UI
    UI --> WGPU
    Projection --> Shaper
    Shaper --> WGPU
    UI --> Projection
    Domain --> Projection
    Domain --> Core
    Projection --> Core
    Core --> Infra
    Domain --> Infra
```

---

## 3. 八大核心模块拆解（Rust Workspace 规划）

采用高度解耦的 Rust Cargo Workspace 多 Crate 架构，确保内核可在无窗口环境下独立做微秒级基准压测（Benchmark）与模糊测试（Fuzzing）。

### 模块一：`onetext-rope` —— 文本缓冲区与逻辑锚点内核

* **核心数据结构**：基于 B-Tree 的 **`SumTree` 持久化 Rope**（叶子节点存放固定上限如 `512B–1KB` 的 UTF-8 文本块，内部节点由 `Arc` 引用支持写时复制 Copy-on-Write）。
* **单子聚合摘要（Monoid Summary）**：每个树节点维护 `TextSummary`（UTF-8 字节数、UTF-16 码元数、行数 `\n`、首尾行长度、最长行字符数）。
  * 任意 `ByteOffset ↔ Point(row, col) ↔ Utf16Point(LSP)` 转换均在 **`O(log N)`**（数百纳秒）内完成，无需线性扫描。
* **无锁并发快照（Lock-free Snapshot）**：克隆整篇文档快照仅需克隆根节点 `Arc`（**`O(1)`，约 `10ns`**）。后台语法解析、搜索、保存磁盘、协同编码均在不可变快照上运行，**UI 线程永远无需等待后台锁**。
* **逻辑锚点（`Anchor`）**：定义 `Anchor { replica_id, timestamp, offset, bias: Left | Right }`。全系统严禁使用裸字节偏移保存状态——光标、选区、折叠区、LSP 诊断、评论和 Markdown 块引用全部绑定 `Anchor`，他人协同插入或上方编辑时自动精准跟随。
* **超大文件策略**：超过阈值（如 `32MB`）的文件采用 `mmap` 分块惰性构建 `SumTree` 叶子节点，打开耗时与文件总大小解耦。

### 模块二：`onetext-crdt` —— 实时协同与独立撤销引擎

* **协同算法选型路线**：
  * **首选方案：基于 Eg-walker（Event Graph Walker，如 Rust 原生 `loro` 内核思想或定制轻量化实现）与 `onetext-rope` 深度整合**。
  * **核心优势**：传统 CRDT（如 Yjs / Automerge）在内存中长期驻留字符级结构与墓碑（Tombstones），内存开销通常是原文本的 `3x–10x`，拖慢大文件打开与冷启动；Eg-walker 在单人本地编辑时仅追加极紧凑的操作事件并直接作用于 `Rope`，**内存开销逼近纯文本**，仅在收到并发远端分支时动态回放局部事件图完成确定性合并。
* **双通道网络协议**：
  1. **可靠状态通道（Durable Ops Channel）**：传输压缩后的增量编辑事务（Vector Clock / Version Vector 握手差量同步），支持断网本地缓存、重连增量补齐。
  2. **低延迟瞬态通道（Ephemeral Presence Channel）**：高频（30–60Hz）广播远端协作者光标位置（基于 `Anchor`）、选区高亮色块、当前激活文件以及「跟随某人视角（Follow Mode）」。
* **协同级本地撤销/重做（Per-Replica Undo/Redo）**：基于事务反向操作（Transaction Inversion），按下 `Ctrl/Cmd + Z` 仅撤销当前用户自己的历史变更，绝不误删协作者在同一段落刚输入的内容。

### 模块三：`onetext-syntax` —— 增量语法解析与语言智能

* **Tree-sitter 增量流水线**：每次文本变更生成 `InputEdit` 描述符，后台线程基于上一版语法树增量重解析（单次击键重解析通常 `< 0.3ms`），通过增量树游标仅提取**当前可视视口范围**的高亮 Token。
* **按需语法加载（冷启动保护）**：内置高频核心语法（如 Markdown、Rust、JSON、TOML），其余几十种语言编译为动态按需映射模块（`mmap` 只读段），仅在打开对应后缀文件时微秒级挂载，避免启动加载拖慢 TTFF。
* **多语言嵌套注入（Language Injection）**：完整支持 `markdown` + `markdown_inline` 双层语法树，并在检测到围栏代码块（如 `rust`、`python`、`sql`、`mermaid`）时自动嵌套挂载子语言 Tree-sitter 语法树。
* **异步 LSP 引擎**：独立后台异步事件循环管理 Language Server 生命周期（在首帧渲染完成后延迟启动），内置请求去抖、过期响应丢弃、增量语义高亮与 `Anchor` 坐标自动前向映射。

### 模块四：`onetext-display-map` —— 统一视图投影与混排管线

这是连接纯文本内核与 GPU 富交互界面的中枢，由五层可组合变换串行构成：

```mermaid
flowchart LR
    A["BufferSnapshot (原始 UTF-8 Rope)"] --> B["InlayMap (LSP 内联提示 / AI 幽灵文本)"]
    B --> C["Fold & SyntaxHideMap (代码折叠 / Markdown 语法标记隐藏)"]
    C --> D["BlockMap (标题字号行高 / Callout 卡片 / 可视表格 / 图片占位)"]
    D --> E["Wrap & TabMap (代码等宽换行 / Markdown 比例字体自然段软换行)"]
    E --> F["ViewportScene (仅输出屏幕可见区域的 GPU 绘制图元)"]
```

* **混合字体与行高支持**：不同于传统终端/代码编辑器要求全局严格等高网格，`BlockMap` 原生支持**变高行（Variable Line Height）**：代码行走极速等高整数偏移计算路径（`O(1)` 乘法定位）；Markdown 文档行走 `SumTree` 像素高度前缀和索引路径（同样保持 **`O(log N)`** 像素滚动定位！）。
* **双速文本塑形（Dual-Path Text Shaping）**：
  * **极速路径**：纯 ASCII 代码行直接走定宽字符度量表查表，跳过复杂塑形，单屏排版 `< 50µs`。
  * **富排版路径**：中文、Emoji、连字（Ligatures）及 Markdown 比例字体段落走 `cosmic-text` / `swash` 塑形并带行级 LRU 缓存。

### 模块五：`onetext-markdown` —— 飞书文档 / Notion 级体验层

在 `DisplayMap` 与 `onetext-rope` 之上构建完整的现代化文档读写交互，同时保持底层 `100%` 纯 Markdown：

1. **三种零开销切换模式**：
   * **融合块模式（Live Block Mode，`.md` 默认）**：所见即所得排版与块级交互。
   * **纯源码模式（Raw Source Mode）**：一键回退至纯粹程序员等宽源码视图，支持正则替换与多光标批处理。
   * **双栏对照模式（Split Sync Mode）**：同一 `Buffer` 挂载左右两个不同配置的 `DisplayMap` 视图，零内存复制。
2. **飞书 / Notion 核心输入体验对标**：
   * **`/` 斜杠命令菜单**：在空行或行首输入 `/` 瞬时弹出 GPU 原生命令浮层（支持拼音/首字母模糊过滤），一键插入 H1–H6、待办事项、无序/有序列表、代码块、表格、Callout 提示框、引用、分割线、数学公式块。
   * **悬浮块手柄（Block Gutter Handles）**：鼠标悬停段落左侧浮现 `+`（快速插块）与 `⋮⋮`（拖拽排序 / 块类型转换 / 复制块引用），拖拽本质上是对底层 Rope 对应 AST 块区间执行一次原子事务移动。
   * **行内富文本交互**：选中文本浮现轻量快捷工具栏（加粗、斜体、删除线、行内代码、超链接、高亮色），支持 `Ctrl/Cmd + B / I / K / E` 直接包裹或剥离 Markdown 语法，支持粘贴 URL 到选中文本直接生成 `[文本](url)`。
   * **原生可视表格编辑器**：GFM 管道表格（`| A | B |`）在融合模式下渲染为带边框、可点击单元格编辑、可悬浮增删行列、支持列宽自适应的原生 GPU 表格组件，失焦或保存时自动格式化对齐底层纯文本表格。
   * **可交互组件**：直接点击勾选 `- [ ]` 状态并回写 `[x]`；`> [!NOTE]` 等语法渲染为带图标与主题底色的飞书风高亮块（Callout）；本地/相对路径图片异步解码纹理由 GPU 直接贴图渲染。

### 模块六：`onetext-gpu` & `onetext-ui` —— `< 50ms` 冷启动与 `120Hz+` 渲染底座

* **极简批处理 Shader 架构**：全界面仅需 **3 条 `wgpu` 渲染管线**：
  1. `QuadPipeline`（Instanced SDF 图元）：一次性批量绘制所有背景、分屏边框、圆角卡片、Callout 底色、光标、圆角选区高亮、表格网格线与柔和阴影。
  2. `GlyphPipeline`（动态纹理图集）：基于 Shelf-packing（`etagere`）动态维护灰度字形图集（R8）与彩色 Emoji/图标图集（RGBA8），单次 Draw Call 渲染整屏数千字符。
  3. `ImagePipeline`：用于渲染 Markdown 内嵌图片与位图资源。
* **攻克 `< 50ms` 冷启动的四项硬核工程措施**：
  1. **GPU 管线磁盘缓存（`wgpu::PipelineCache`）**：首次运行后将驱动编译好的 Vulkan / Metal / DX12 二进制管线缓存落盘，二次冷启动跳过驱动着色器编译，耗时从 `40–100ms` 降至 `< 3ms`。
  2. **系统字体预索引 `mmap` 缓存**：杜绝启动时遍历扫描 `/usr/share/fonts`；内置核心等宽/UI 字体度量或将系统字体映射表序列化为紧凑二进制缓存文件，启动时 `mmap` 零解析加载（`< 1ms`）。
  3. **并行启动流水线**：主线程创建原生窗口并立即用 `mmap` 读取目标文件首屏文本的同时，工作线程并行握手 GPU Adapter/Device；Surface 就绪瞬间直接提交第一帧顶点缓冲。
  4. **首帧后置惰性初始化**：LSP 进程拉起、Git 仓库状态扫描、工作区全文索引、CRDT 网络重连全部安排在 **首帧上屏（First Paint）之后** 异步挂载。

### 模块七：`onetext-workspace` —— 工作区与高效编辑交互

* **多光标与选区引擎**：支持任意数量并发光标（列选择、`Ctrl/Cmd + D` 选词追加、全局匹配拆分多光标），多光标编辑在单次 `Rope` 事务与单次 CRDT 批次中原子提交。
* **键位架构**：基于上下文条件（Context Keymap）的可定制键位树，支持标准现代快捷键体系与可选的 **Vim / Helix 模态编辑状态机**。
* **工作区管理**：任意二叉树/网格分屏（Split Panes）、异步非阻塞目录树（`notify` 监听变更）、毫秒级模糊文件跳转（Fuzzy Finder）与基于 SIMD 的工作区全文搜索。

### 模块八：`onetext-host` —— 存储、崩溃恢复与协同传输

* **热退出与防丢稿（Hot Exit）**：未保存修改实时异步追加至本地超轻量 WAL（Write-Ahead Log，基于 CRDT 操作日志天然实现），进程意外断电重启后 `< 50ms` 无感恢复所有未保存标签页与光标位置。
* **可插拔协同网络层**：抽象 `CollabTransport` Trait，既支持连接极简自托管 Rust Relay Server（几 MB 内存即可跑在任意私有服务器，通过房间链接共享文档/项目），也预留基于 `iroh`（QUIC P2P 打洞）的无中心端到端加密直连协同。

---

## 4. 核心执行链路与性能时序

### 4.1 `< 1.5ms` 极速击键上屏与后台异步协同链路

```mermaid
sequenceDiagram
    participant OS as "OS 输入事件 (120Hz+)"
    participant UI as "UI 主线程 (无锁)"
    participant Core as "OneTextRope + CRDT"
    participant DM as "DisplayMap 视口投影"
    participant GPU as "wgpu 批处理渲染"
    participant BG as "后台线程池 & 网络"

    OS->>UI: 按键 / IME 输入事件
    UI->>Core: 应用编辑事务 (< 20µs, O(log N))
    Core-->>UI: 生成新不可变 Snapshot (O(1), ~10ns) + 本地 CRDT Op
    Core--)BG: 异步派发 Snapshot (Tree-sitter 增量解析 / LSP / WAL 落盘 / CRDT 广播)
    UI->>DM: 增量更新可视行投影与文本塑形 (< 300µs)
    DM->>GPU: 生成 Instanced 图元缓冲并提交单帧 Draw Call (< 500µs)
    GPU-->>OS: VSync 上屏显示 (端到端 < 1.5ms)
    BG--)UI: 增量语法树 / 远端协作者 Op 就绪 (通过 Anchor 无闪烁合并触发下一按需帧)
```

### 4.2 `< 50ms` 冷启动并行时间线

```mermaid
flowchart LR
    T0["0ms: 进程入口"] --> P1["主线程: 解析参数 + 创建原生窗口 (winit)"]
    T0 --> P2["线程 A: 初始化 wgpu Device + 加载磁盘 PipelineCache"]
    T0 --> P3["线程 B: mmap 字体索引缓存 + 读取目标文件构建首屏 Rope"]
    P1 --> Sync["~20-35ms: Surface 与首屏 Snapshot 汇合"]
    P2 --> Sync
    P3 --> Sync
    Sync --> Paint["~30-45ms: 首屏 DisplayMap 塑形 + GPU 提交首帧 (可交互!)"]
    Paint --> Lazy["首帧之后异步执行: Tree-sitter 全量高亮 / Git 状态 / LSP 启动 / CRDT 联网"]
```

---

## 5. 分阶段研发路线图（Milestones）

为了严控复杂度并在每一步守住性能红线，分为 5 个里程碑推进：

| 阶段 | 里程碑名称 | 核心交付内容 | 验收性能红线 |
| :--- | :--- | :--- | :--- |
| **M0** | **内核基座与 GPU 原型压测** | `onetext-rope`（`SumTree` + `Anchor`）+ `onetext-gpu`（`winit`/`wgpu` + 字形图集 + `PipelineCache`）+ 基础单窗口文本滚动与输入 + Criterion 基准压测套件 | 冷启动 `< 40ms`；内存 `< 35MB`；100MB 文件秒开；120Hz 滚动与打字帧耗时 `< 1ms` |
| **M1** | **核心代码编辑器 MVP** | 多光标、选区、剪贴板、撤销/重做、`Tree-sitter` 异步增量高亮、分屏与标签栏、文件树、模糊文件搜索、热退出持久化 | 连续高速输入零掉帧；空闲 CPU/GPU 严格为 `0%` |
| **M2** | **飞书 / Notion 级 Markdown 体验** | `DisplayMap` 变高块投影、语法标记智能隐藏、H1–H6/列表/待办复选框/Callout、` / ` 斜杠命令菜单、块拖拽手柄、浮动格式栏、可视表格编辑、代码块内嵌高亮 | `.md` 源码/所见即所得模式 `0ms` 瞬切；万行长图文 Markdown 滚动保持 `120Hz` |
| **M3** | **CRDT 实时协同引擎** | 接入 Eg-walker / Rope CRDT、逻辑 `Anchor` 全链路验证、协同本地独立撤销栈、远端多色光标与选区 Presence、视角跟随模式、轻量自托管 Relay 服务端 | 本地输入零阻塞；双端并发高频冲突编辑 fuzz 测试 10 万次 100% 一致收敛 |
| **M4** | **代码智能与生态扩展** | 异步 LSP 完整接入（补全、跳转、悬停、诊断、Inlay Hints）、Git Diff 行号侧边栏、可选 Vim/Helix 模态键位、自定义主题引擎与插件扩展接口 | LSP 高负载分析期间 UI 帧率不受任何抖动影响 |

---

## 6. 已确认架构约束与产品设计决策

1. **Markdown 文件的语法纯粹度边界（已确认：100% 纯标准 Markdown）**：
   * 采用 **`100%` 纯标准 Markdown（GFM + GitHub/Obsidian 风格 `> [!NOTE]` Callout）**，绝不向文件写入隐藏 HTML 注释或私有 Block ID，确保用任何编辑器打开或通过 Git Diff 查看都完全干净无污染。
2. **Markdown 融合模式下的语法暴露策略（已确认：默认类飞书 / Typora 纯净富文本流）**：
   * **默认交互**：编辑时默认全程隐藏 `**`、`##`、`[url]` 等原始语法标记符号，主要通过 `/` 斜杠命令、快捷键（`Ctrl/Cmd + B / I / K / E`）、Markdown 行首前缀触发（如输入 `# ` 自动转为标题块）和选中悬浮工具栏完成排版，同时提供 `0ms` 一键切回纯源码视图。
   * **可选配置**：`SyntaxHideMap` 架构层同时保留「光标所在处局部浮现原始标记（类 Obsidian Live Preview）」作为偏好设置开关，供习惯直接增删标记字符的用户按需开启。
3. **实时协同的首发网络形态（已确认：首发内置极简自托管 Relay Server）**：
   * **首发路线**：内置极简自托管同步服务端（单个几 MB 的 Rust 二进制 Relay Server，支持房间号/链接实时协同 + 断网离线重连增量合并），保证跨网段稳定性与架构清晰度。
   * **演进预留**：通过 `CollabTransport` Trait 抽象传输层，后续版本可平滑扩展基于 `iroh` / QUIC 打洞的免服务器 P2P 直连模式。
4. **默认键位与编辑心智（已确认：默认现代通用快捷键）**：
   * 默认采用 **现代通用快捷键体系（VS Code / Sublime Text 直觉）**，开箱即用零门槛；同时在 `onetext-workspace` 中内置可选开启的 **Vim / Helix 模态编辑状态机** 开关。
5. **全平台原生跨平台（已确认：三端 Day 1 一致）**：
   * 架构从 Day 1 严格保证 **Linux（Wayland/X11 + Vulkan）、macOS（Cocoa + Metal）、Windows（Win32 + DX12/Vulkan）** 三端一致跨平台：统一抽象操作系统窗口事件、高分屏 DPI 缩放、原生输入法（IME 光标跟随，对中文与 Markdown 输入至关重要）、系统字体回退链、快捷键修饰键（`Cmd` vs `Ctrl`）以及跨平台 CI 编译压测流水线。
