//! Embedded GPU Sprite Atlas Icon Library (`docs/ICON_SPEC.md`).
//!
//! All UI and file-type icons are rasterized from `24×24` SVG masters (`assets/icons/ui/*.svg`)
//! into a single `512×256` RGBA sprite atlas (`assets/icons/ui-atlas.png`, `8×4` grid, `64×64` px cells).
//! Monochrome icons are tinted in linear space by the GPU `ImagePipeline`, while semantic file-type
//! and folder icons preserve their authored colors. All icons in a layer batch into 1 GPU draw call.

use std::sync::atomic::{AtomicU32, Ordering};

use onetext_gpu::{GpuRenderer, ImageDraw, ImageInstance, RenderLayer, Rgba};
use onetext_workspace::{ActivityIconId, FileIconKind};

const UI_ATLAS_PNG: &[u8] = include_bytes!("../../../assets/icons/ui-atlas.png");
const ATLAS_VIRTUAL_KEY: &str = "::embedded::onetext_ui_atlas";
const ATLAS_W: f32 = 512.0;
const ATLAS_H: f32 = 256.0;
const CELL_PX: f32 = 64.0;
const HALF_TEXEL_U: f32 = 0.5 / ATLAS_W;
const HALF_TEXEL_V: f32 = 0.5 / ATLAS_H;
const UNLOADED_TEX_ID: u32 = u32::MAX;

static ATLAS_TEX_ID: AtomicU32 = AtomicU32::new(UNLOADED_TEX_ID);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorIcon {
    ChevronDown,
    ChevronRight,
    SidebarPanel,
    RightDockPanel,
    ExplorerFiles,
    Search,
    Maven,
    Layers,
    Terminal,
    Extensions,
    Plus,
    NewFile,
    FolderPlus,
    Sliders,
    SplitColumns,
    ProjectFolder,
    FolderOpen,
    FolderClosed,
    FileType(FileIconKind),
    Close,
    MoreDots,
    Edit,
    Trash,
    Copy,
    Warning,
}

impl VectorIcon {
    #[inline]
    pub const fn from_activity(id: ActivityIconId) -> Self {
        match id {
            ActivityIconId::Explorer => Self::ExplorerFiles,
            ActivityIconId::Search => Self::Search,
            ActivityIconId::Maven => Self::Maven,
            ActivityIconId::Layers => Self::Layers,
            ActivityIconId::Terminal => Self::Terminal,
            ActivityIconId::Extensions => Self::Extensions,
        }
    }
}

/// Ensures the embedded UI icon atlas texture is uploaded to `renderer` and caches its handle ID.
pub fn ensure_atlas_loaded(renderer: &mut GpuRenderer) {
    if let Some(handle) = renderer.ensure_embedded_png_loaded(ATLAS_VIRTUAL_KEY, UI_ATLAS_PNG) {
        ATLAS_TEX_ID.store(handle.texture_id, Ordering::Relaxed);
    }
}

/// Maps each icon variant to `(col, row, is_colored)` in `assets/icons/ui-atlas.png`.
#[inline]
const fn icon_slot(icon: VectorIcon) -> (u32, u32, bool) {
    match icon {
        // Row 0: monochrome navigation & activity icons
        VectorIcon::ChevronDown => (0, 0, false),
        VectorIcon::ChevronRight => (1, 0, false),
        VectorIcon::SidebarPanel => (2, 0, false),
        VectorIcon::RightDockPanel => (3, 0, false),
        VectorIcon::ExplorerFiles => (4, 0, false),
        VectorIcon::Search => (5, 0, false),
        VectorIcon::Maven => (6, 0, false),
        VectorIcon::Layers => (7, 0, false),
        // Row 1: monochrome toolbar & action icons
        VectorIcon::Terminal => (0, 1, false),
        VectorIcon::Extensions => (1, 1, false),
        VectorIcon::Plus => (2, 1, false),
        VectorIcon::NewFile => (3, 1, false),
        VectorIcon::FolderPlus => (4, 1, false),
        VectorIcon::Sliders => (5, 1, false),
        VectorIcon::SplitColumns => (6, 1, false),
        VectorIcon::Close => (7, 1, false),
        // Row 2: monochrome utility icons (0..=4) + colored folders (5..=7)
        VectorIcon::MoreDots => (0, 2, false),
        VectorIcon::Edit => (1, 2, false),
        VectorIcon::Trash => (2, 2, false),
        VectorIcon::Copy => (3, 2, false),
        VectorIcon::Warning => (4, 2, false),
        VectorIcon::ProjectFolder => (5, 2, true),
        VectorIcon::FolderOpen => (6, 2, true),
        VectorIcon::FolderClosed => (7, 2, true),
        // Row 3: colored file-type icons
        VectorIcon::FileType(FileIconKind::Markdown) => (0, 3, true),
        VectorIcon::FileType(FileIconKind::Rust) => (1, 3, true),
        VectorIcon::FileType(FileIconKind::Code) => (2, 3, true),
        VectorIcon::FileType(FileIconKind::Config) => (3, 3, true),
        VectorIcon::FileType(FileIconKind::Image) => (4, 3, true),
        VectorIcon::FileType(FileIconKind::Binary) => (5, 3, true),
        VectorIcon::FileType(FileIconKind::PlainText) => (6, 3, true),
    }
}

/// Renders a crisp anti-aliased atlas icon inside `(x, y, size, size)`.
pub fn draw_icon(
    layer: &mut RenderLayer,
    icon: VectorIcon,
    x: f32,
    y: f32,
    size: f32,
    color: Rgba,
) {
    let tex_id = ATLAS_TEX_ID.load(Ordering::Relaxed);
    if tex_id == UNLOADED_TEX_ID {
        return;
    }

    let (col, row, is_colored) = icon_slot(icon);
    let u0 = (col as f32 * CELL_PX) / ATLAS_W + HALF_TEXEL_U;
    let v0 = (row as f32 * CELL_PX) / ATLAS_H + HALF_TEXEL_V;
    let u1 = ((col + 1) as f32 * CELL_PX) / ATLAS_W - HALF_TEXEL_U;
    let v1 = ((row + 1) as f32 * CELL_PX) / ATLAS_H - HALF_TEXEL_V;

    let s = size.max(10.0);
    let px = x.round();
    let py = y.round();
    let tint = if is_colored { Rgba::WHITE } else { color };

    layer.fg_images.push(ImageDraw {
        texture_id: tex_id,
        instance: ImageInstance::tinted([px, py, s, s], [u0, v0, u1, v1], 0.0, 1.0, tint),
    });
}
