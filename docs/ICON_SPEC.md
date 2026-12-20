# OneText 图标设计规范（Icon Design Specification v1.0）

> **目标**：打造 **Linear / Zed / Raycast 级** 的精致、可识别、四端一致的界面内部图标体系——包含单色 UI 操作图标、彩色文件夹图标与文件类型图标。  
> **唯一真源**：所有 UI 与文件类型图标均以标准 SVG 母稿维护于 `assets/icons/ui/*.svg`，通过 `scripts/build-icons.py` 一键构建为嵌入式 GPU 纹理图集（`assets/icons/ui-atlas.png`）。

---

## 1. 品牌应用图标（Brand App Icon）

`assets/icons/onetext.svg`、`assets/icons/onetext-{16..512}.png`、`assets/icons/onetext.ico` 与 `assets/icons/onetext.icns` 为项目既有的 App 品牌图标资产，**不在本 UI 图标图集流水线的改动范围内**，`scripts/build-icons.py` 不会修改这些文件。

---

## 2. UI 与文件类型图标规范（SVG → GPU Sprite Atlas）

> **铁律**：严禁使用系统 Unicode 符号（`▸ ▾ ⋮ ◧ ⚙`）充当 UI 图标；严禁在业务代码中使用矩形块/阶梯点硬拼粗糙图标。

### 2.1 网格与描边标准（对标 Lucide / Linear）

- **母稿画布**：`24×24` `viewBox="0 0 24 24"`，保存于 `assets/icons/ui/*.svg`
- **内边距（Live Area）**：四周各留 `2px` 边距，实际图形集中在 `2..22`（`20×20` 核心区）
- **描边规范**：统一 `stroke-width="1.9"`（细密小箭头允许 `2.1`），`stroke-linecap="round"`，`stroke-linejoin="round"`，保证在 `12px–16px` 渲染下轮廓清晰不发虚
- **上色模式**：
  - **单色 UI 图标**：SVG 母稿固定输出纯白 `#FFFFFF`（alpha 抗锯齿覆盖率），由 GPU `ImagePipeline` 通过 **线性空间 `tint: [f32; 4]`** 按主题 Token 动态着色（默认、悬停、激活、禁用、警示等状态零重复贴图）
  - **彩色语义图标**（文件夹、文件类型）：SVG 母稿内置设计色，GPU 着色时传 `Rgba::WHITE` 保持原色输出

### 2.2 语义色板（Semantic Palette）

| 类别 | 图标 | 主色（Hex） | 辅助/高光色 | 视觉识别特征 |
| :--- | :--- | :--- | :--- | :--- |
| **项目根目录** | `project-folder` | `#38BDF8` | `#0EA5E9` / `#7DD3FC` | 饱满圆角文件夹 + 内部高光折耳 |
| **展开文件夹** | `folder-open` | `#60A5FA` | `#3B82F6` / `#93C5FD` | 开口前翻盖透视文件夹 |
| **折叠文件夹** | `folder-closed` | `#E5A93B` | `#D97706` / `#FCD34D` | 经典琥珀金文件夹 |
| **Markdown** | `file-markdown` | `#38BDF8` | `#0C4A6E` / `#E0F2FE` | 天青折角文档 + 清晰 `M` 与下箭头徽记 |
| **Rust** | `file-rust` | `#F97316` | `#C2410C` / `#FFEDD5` | 橙铜色精密齿轮（Gear） |
| **代码文件** | `file-code` | `#A78BFA` | `#7C3AED` | 紫罗兰 `</>` 尖括号与斜杠 |
| **配置文件** | `file-config` | `#F59E0B` | `#D97706` | 琥珀色 `{}` 花括号 |
| **图片文件** | `file-image` | `#34D399` | `#059669` | 翠绿相框 + 山峰 + 太阳圆点 |
| **二进制/归档** | `file-binary` | `#64748B` | `#94A3B8` | 石板灰等轴六棱芯片/立方体 |
| **纯文本** | `file-text` | `#94A3B8` | `#CBD5E1` | 冷灰折角纸张 + 3 条排版横线 |

---

## 3. 嵌入式图集布局（`assets/icons/ui-atlas.png`）

- **纹理尺寸**：`512×256` RGBA8（`8 列 × 4 行` = `32` 槽位，每格 `64×64 px`）
- **采样防渗色**：GPU 计算 UV 时向格内收缩半 texel（水平 `0.5 / 512.0`，垂直 `0.5 / 256.0`），杜绝双线性采样跨格串色
- **合批渲染**：`RenderLayer::fg_images` 在 `fg_quads` 之后、`fg_mono_glyphs` 之前绘制，并按连续 `texture_id` 自动合批——同层所有 UI 图标与文件类型图标仅消耗 **1 次 GPU Draw Call**

| 行 | Col 0 | Col 1 | Col 2 | Col 3 | Col 4 | Col 5 | Col 6 | Col 7 |
| :---: | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Row 0** *(mono)* | `chevron-down` | `chevron-right` | `sidebar-panel` | `right-dock-panel` | `explorer-files` | `search` | `maven` | `layers` |
| **Row 1** *(mono)* | `terminal` | `extensions` | `plus` | `new-file` | `folder-plus` | `sliders` | `split-columns` | `close` |
| **Row 2** *(0–4 mono, 5–7 color)* | `more-dots` | `edit` | `trash` | `copy` | `warning` | `project-folder` | `folder-open` | `folder-closed` |
| **Row 3** *(color)* | `file-markdown` | `file-rust` | `file-code` | `file-config` | `file-image` | `file-binary` | `file-text` | *(预留)* |

---

## 4. 新增或修改图标的流程

1. 在 `scripts/build-icons.py` 中编辑或新增对应的 `24×24` SVG 定义（脚本会同步写出 `assets/icons/ui/*.svg`）。
2. 运行：
   ```bash
   python3 scripts/build-icons.py
   ```
3. 使用图像查看工具检查生成的 `assets/icons/ui-atlas.png`，确认在深色背景与小尺寸下依然锐利、居中、高对比。
4. 若新增了图集槽位，在 `crates/onetext/src/icons.rs` 的 `icon_slot` 中补充 `(col, row, is_colored)` 映射，并重新编译（`include_bytes!` 会自动嵌入最新图集）。
