use bytemuck::{Pod, Zeroable};

/// Linear RGBA color suitable for `wgpu` sRGB render targets.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Rgba(pub [f32; 4]);

impl Rgba {
    pub const TRANSPARENT: Self = Self([0.0, 0.0, 0.0, 0.0]);
    pub const WHITE: Self = Self([1.0, 1.0, 1.0, 1.0]);

    /// Converts an 8-bit sRGB hex color (`0xRRGGBB`) and linear `alpha` (`0.0..=1.0`) to linear RGBA.
    #[inline]
    pub fn from_hex(rgb: u32, alpha: f32) -> Self {
        let r = ((rgb >> 16) & 0xFF) as u8;
        let g = ((rgb >> 8) & 0xFF) as u8;
        let b = (rgb & 0xFF) as u8;
        Self::from_srgb8(r, g, b, alpha)
    }

    #[inline]
    pub fn from_srgb8(r: u8, g: u8, b: u8, alpha: f32) -> Self {
        Self([
            srgb_to_linear(r as f32 / 255.0),
            srgb_to_linear(g as f32 / 255.0),
            srgb_to_linear(b as f32 / 255.0),
            alpha,
        ])
    }

    #[inline]
    pub const fn with_alpha(self, alpha: f32) -> Self {
        Self([self.0[0], self.0[1], self.0[2], alpha])
    }
}

#[inline]
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct ScreenUniforms {
    pub viewport_size: [f32; 2], // logical viewport dimensions
    pub scale_factor: f32,       // DPI scale factor (e.g. 2.0 on Retina)
    pub _pad: f32,
}

/// Instanced SDF rectangle primitive for `QuadPipeline` (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct QuadInstance {
    /// `[x, y, width, height]` in physical pixels.
    pub bounds: [f32; 4],
    /// Fill color in linear RGBA.
    pub bg_color: [f32; 4],
    /// Border stroke color in linear RGBA.
    pub border_color: [f32; 4],
    /// `[corner_radius_px, border_width_px, shadow_blur_px, _reserved]`.
    pub params: [f32; 4],
}

impl QuadInstance {
    #[inline]
    pub fn solid(x: f32, y: f32, w: f32, h: f32, color: Rgba) -> Self {
        Self {
            bounds: [x, y, w, h],
            bg_color: color.0,
            border_color: [0.0; 4],
            params: [0.0; 4],
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn rounded(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        bg: Rgba,
        border_width: f32,
        border: Rgba,
    ) -> Self {
        Self {
            bounds: [x, y, w, h],
            bg_color: bg.0,
            border_color: border.0,
            params: [radius, border_width, 0.0, 0.0],
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn elevated(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        bg: Rgba,
        border_width: f32,
        border: Rgba,
        shadow_blur: f32,
    ) -> Self {
        Self {
            bounds: [x, y, w, h],
            bg_color: bg.0,
            border_color: border.0,
            params: [radius, border_width, shadow_blur, 0.0],
        }
    }
}

/// Instanced glyph quad primitive for `GlyphPipeline` (48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct GlyphInstance {
    /// `[x, y, width, height]` in physical pixels.
    pub pos_size: [f32; 4],
    /// `[u0, v0, u1, v1]` normalized texture atlas coordinates.
    pub uv_rect: [f32; 4],
    /// Linear RGBA color tint.
    pub color: [f32; 4],
}

/// Instanced bitmap quad primitive for `ImagePipeline` (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct ImageInstance {
    /// `[x, y, width, height]` in physical pixels.
    pub bounds: [f32; 4],
    /// `[u0, v0, u1, v1]` normalized texture coordinates.
    pub uv_rect: [f32; 4],
    /// `[corner_radius_px, opacity, 0.0, 0.0]`.
    pub params: [f32; 4],
    /// Linear RGBA color tint (`[1.0; 4]` preserves source colors).
    pub tint: [f32; 4],
}

impl ImageInstance {
    #[inline]
    pub const fn new(bounds: [f32; 4], uv_rect: [f32; 4], corner_radius: f32, opacity: f32) -> Self {
        Self {
            bounds,
            uv_rect,
            params: [corner_radius, opacity, 0.0, 0.0],
            tint: [1.0, 1.0, 1.0, 1.0],
        }
    }

    #[inline]
    pub const fn tinted(
        bounds: [f32; 4],
        uv_rect: [f32; 4],
        corner_radius: f32,
        opacity: f32,
        tint: Rgba,
    ) -> Self {
        Self {
            bounds,
            uv_rect,
            params: [corner_radius, opacity, 0.0, 0.0],
            tint: tint.0,
        }
    }
}

/// Tagged image draw command referencing a GPU texture handle registered in `GpuRenderer`.
#[derive(Clone, Copy, Debug)]
pub struct ImageDraw {
    pub texture_id: u32,
    pub instance: ImageInstance,
}

/// Scissor-clipped compositing layer within a single RenderPass.
///
/// Used to hardware-clip the File Explorer sidebar, independent Split Editor Panes,
/// and unclipped floating popups (`/` Slash Menu, `Ctrl+P` Fuzzy Finder, Format Toolbar).
#[derive(Default, Debug)]
pub struct RenderLayer {
    /// Optional `[x, y, width, height]` hardware scissor rect in physical pixels.
    pub scissor: Option<[u32; 4]>,
    pub bg_quads: Vec<QuadInstance>,
    pub images: Vec<ImageDraw>,
    pub mono_glyphs: Vec<GlyphInstance>,
    pub color_glyphs: Vec<GlyphInstance>,
    pub fg_quads: Vec<QuadInstance>,
    pub fg_images: Vec<ImageDraw>,
    pub fg_mono_glyphs: Vec<GlyphInstance>,
}

impl RenderLayer {
    pub fn with_capacity(glyph_cap: usize) -> Self {
        Self {
            scissor: None,
            bg_quads: Vec::with_capacity(64),
            images: Vec::new(),
            mono_glyphs: Vec::with_capacity(glyph_cap),
            color_glyphs: Vec::with_capacity(32),
            fg_quads: Vec::with_capacity(32),
            fg_images: Vec::new(),
            fg_mono_glyphs: Vec::with_capacity(128),
        }
    }

    pub fn clear(&mut self) {
        self.scissor = None;
        self.bg_quads.clear();
        self.images.clear();
        self.mono_glyphs.clear();
        self.color_glyphs.clear();
        self.fg_quads.clear();
        self.fg_images.clear();
        self.fg_mono_glyphs.clear();
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.bg_quads.is_empty()
            && self.images.is_empty()
            && self.mono_glyphs.is_empty()
            && self.color_glyphs.is_empty()
            && self.fg_quads.is_empty()
            && self.fg_images.is_empty()
            && self.fg_mono_glyphs.is_empty()
    }
}

/// Zero-allocation reusable multi-layer frame scene batch submitted to `GpuRenderer`.
#[derive(Default, Debug)]
pub struct SceneBatch {
    pub clear_color: Rgba,
    /// Ordered back-to-front compositing layers (reused across frames without reallocating `Vec`s).
    pub layers: Vec<RenderLayer>,
    active_layer_count: usize,
}

impl SceneBatch {
    pub fn with_capacity(glyph_cap: usize) -> Self {
        let mut layers = Vec::with_capacity(8);
        layers.push(RenderLayer::with_capacity(glyph_cap));
        Self {
            clear_color: Rgba::from_hex(0x0F1117, 1.0),
            layers,
            active_layer_count: 0,
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        for layer in &mut self.layers[..self.active_layer_count] {
            layer.clear();
        }
        self.active_layer_count = 0;
    }

    /// Allocates or reuses the next compositing layer in back-to-front order.
    pub fn push_layer(&mut self, scissor: Option<[u32; 4]>) -> &mut RenderLayer {
        let idx = self.active_layer_count;
        if idx >= self.layers.len() {
            self.layers.push(RenderLayer::with_capacity(1024));
        }
        self.active_layer_count += 1;
        let layer = &mut self.layers[idx];
        layer.clear();
        layer.scissor = scissor;
        layer
    }

    #[inline]
    pub fn active_layers(&self) -> &[RenderLayer] {
        &self.layers[..self.active_layer_count]
    }

    pub fn total_glyphs(&self) -> usize {
        self.active_layers()
            .iter()
            .map(|l| l.mono_glyphs.len() + l.color_glyphs.len() + l.fg_mono_glyphs.len())
            .sum()
    }

    pub fn total_quads(&self) -> usize {
        self.active_layers()
            .iter()
            .map(|l| l.bg_quads.len() + l.fg_quads.len())
            .sum()
    }
}
