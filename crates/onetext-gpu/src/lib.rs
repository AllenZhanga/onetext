//! Minimal 3-pipeline `wgpu` rendering engine, hardware scissor layer compositor,
//! disk `PipelineCache` manager, `mmap` font index, image cache, and dual-path glyph atlas.

mod atlas;
mod font;
mod pipeline_cache;
mod primitives;
mod renderer;

pub use atlas::{COLOR_ATLAS_DIM, CachedGlyph, MONO_ATLAS_DIM, TextShaper, TextStyle};
pub use font::{FontFamily, FontMetrics, FontSet};
pub use pipeline_cache::default_cache_dir;
pub use primitives::{
    GlyphInstance, ImageDraw, ImageInstance, QuadInstance, RenderLayer, Rgba, SceneBatch,
};
pub use renderer::{GpuImageHandle, GpuInitInfo, GpuRenderer, PrewarmedGpu};
pub use wgpu;
