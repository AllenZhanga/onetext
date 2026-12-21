use etagere::{Allocation, AtlasAllocator, size2};
use rustc_hash::FxHashMap;
use swash::{FontRef, NormalizedCoord};
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform};
use unicode_width::UnicodeWidthChar;

use crate::font::{FontFamily, FontMetrics, FontSet, compute_variation_coords};
use crate::primitives::{GlyphInstance, Rgba};

pub const MONO_ATLAS_DIM: u32 = 2048;
pub const COLOR_ATLAS_DIM: u32 = 512;

/// Rich typographic style for shaping code, UI widgets, and variable-height Markdown blocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub family: FontFamily,
    pub font_size_px: f32,
    pub bold: bool,
    pub italic: bool,
}

impl TextStyle {
    #[inline]
    pub const fn mono(font_size_px: f32) -> Self {
        Self {
            family: FontFamily::Mono,
            font_size_px,
            bold: false,
            italic: false,
        }
    }

    #[inline]
    pub const fn sans(font_size_px: f32, bold: bool, italic: bool) -> Self {
        Self {
            family: FontFamily::Sans,
            font_size_px,
            bold,
            italic,
        }
    }

    #[inline]
    fn size_tenths(self) -> u16 {
        (self.font_size_px.clamp(8.0, 96.0) * 10.0).round() as u16
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    ch: char,
    size_tenths: u16,
    family: FontFamily,
    bold: bool,
    italic: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct CachedGlyph {
    pub uv_rect: [f32; 4],
    pub offset_x: f32,
    pub offset_y: f32,
    pub width: f32,
    pub height: f32,
    /// Exact pixel advance (`cell_width * cells` for `Mono`, proportional glyph advance for `Sans`).
    pub advance_px: f32,
    pub advance_cells: u8,
    pub is_color: bool,
    pub has_ink: bool,
}

impl CachedGlyph {
    fn empty(advance_px: f32, advance_cells: u8) -> Self {
        Self {
            uv_rect: [0.0; 4],
            offset_x: 0.0,
            offset_y: 0.0,
            width: 0.0,
            height: 0.0,
            advance_px,
            advance_cells,
            is_color: false,
            has_ink: false,
        }
    }
}

pub(crate) struct PendingAtlasUpload {
    pub is_color: bool,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Dual-path text shaper & shelf-packed dynamic glyph atlas manager.
///
/// - **Fast Path**: Default monospace printable ASCII (`0x20..=0x7E`) resolves through a direct 128-slot
///   array lookup with zero hashing (`< 30µs` per screen).
/// - **Rich Path**: Multi-size proportional/monospace fonts, synthetic bold/italic, CJK, and Emoji
///   rasterize on demand via `swash` into `etagere` shelf atlases (`2048x2048` R8 + `512x512` RGBA8).
pub struct TextShaper {
    fonts: FontSet,
    scale_ctx: ScaleContext,
    metrics: FontMetrics,
    dpi_scale: f32,
    mono_alloc: AtlasAllocator,
    color_alloc: AtlasAllocator,
    ascii_table: [Option<CachedGlyph>; 128],
    glyph_cache: FxHashMap<GlyphKey, CachedGlyph>,
    metrics_cache: FxHashMap<(FontFamily, u16), FontMetrics>,
    pub(crate) pending_uploads: Vec<PendingAtlasUpload>,
    pub(crate) mono_needs_clear: bool,
    pub(crate) color_needs_clear: bool,
}

impl TextShaper {
    pub fn new(fonts: FontSet, font_size_px: f32) -> Self {
        let metrics = fonts.metrics(font_size_px);
        let mut shaper = Self {
            fonts,
            scale_ctx: ScaleContext::new(),
            metrics,
            dpi_scale: 1.0,
            mono_alloc: AtlasAllocator::new(size2(MONO_ATLAS_DIM as i32, MONO_ATLAS_DIM as i32)),
            color_alloc: AtlasAllocator::new(size2(
                COLOR_ATLAS_DIM as i32,
                COLOR_ATLAS_DIM as i32,
            )),
            ascii_table: [None; 128],
            glyph_cache: FxHashMap::default(),
            metrics_cache: FxHashMap::default(),
            pending_uploads: Vec::with_capacity(256),
            mono_needs_clear: false,
            color_needs_clear: false,
        };
        shaper.ascii_table[b' ' as usize] = Some(CachedGlyph::empty(metrics.cell_width_px, 1));
        shaper
    }

    #[inline]
    pub fn metrics(&self) -> FontMetrics {
        self.metrics
    }

    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.dpi_scale
    }

    /// Updates the display DPI scale factor, clearing cached glyph atlases so text
    /// re-rasterizes at native physical resolution while keeping all metrics logical.
    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        let clamped = scale_factor.clamp(0.5, 4.0);
        if (clamped - self.dpi_scale).abs() < 0.01 {
            return;
        }
        self.dpi_scale = clamped;
        self.metrics_cache.clear();
        self.reset_atlases();
    }

    #[inline]
    pub fn default_mono_style(&self) -> TextStyle {
        TextStyle::mono(self.metrics.font_size_px)
    }

    pub fn style_metrics(&mut self, style: TextStyle) -> FontMetrics {
        let key = (style.family, style.size_tenths());
        if let Some(&m) = self.metrics_cache.get(&key) {
            return m;
        }
        let m = self
            .fonts
            .family_metrics(style.family, key.1 as f32 / 10.0);
        self.metrics_cache.insert(key, m);
        m
    }

    /// Updates base monospace font size (e.g. on DPI scale change or zoom), resetting base ASCII table.
    pub fn set_font_size(&mut self, font_size_px: f32) {
        let clamped = font_size_px.clamp(8.0, 72.0);
        if (clamped - self.metrics.font_size_px).abs() < 0.05 {
            return;
        }
        self.metrics = self.fonts.metrics(clamped);
        self.ascii_table = [None; 128];
        self.ascii_table[b' ' as usize] = Some(CachedGlyph::empty(self.metrics.cell_width_px, 1));
    }

    fn reset_atlases(&mut self) {
        self.mono_alloc.clear();
        self.color_alloc.clear();
        self.ascii_table = [None; 128];
        self.ascii_table[b' ' as usize] = Some(CachedGlyph::empty(self.metrics.cell_width_px, 1));
        self.glyph_cache.clear();
        self.pending_uploads.clear();
        self.mono_needs_clear = true;
        self.color_needs_clear = true;
    }

    /// Pre-rasterizes printable ASCII (`0x21..=0x7E`) for the base monospace size.
    pub fn warm_ascii(&mut self) {
        for b in 0x21u8..=0x7Eu8 {
            let _ = self.resolve_base_ascii(b);
        }
    }

    #[inline]
    fn is_base_mono(&self, style: TextStyle) -> bool {
        style.family == FontFamily::Mono
            && !style.bold
            && !style.italic
            && (style.font_size_px - self.metrics.font_size_px).abs() < 0.1
    }

    #[inline]
    fn resolve_base_ascii(&mut self, b: u8) -> CachedGlyph {
        if let Some(g) = self.ascii_table[b as usize] {
            return g;
        }
        let style = self.default_mono_style();
        let g = self.rasterize_styled_char(b as char, style);
        self.ascii_table[b as usize] = Some(g);
        g
    }

    #[inline]
    fn resolve_styled_char(&mut self, ch: char, style: TextStyle) -> CachedGlyph {
        if (ch as u32) < 128 && self.is_base_mono(style) {
            return self.resolve_base_ascii(ch as u8);
        }
        let key = GlyphKey {
            ch,
            size_tenths: style.size_tenths(),
            family: style.family,
            bold: style.bold,
            italic: style.italic,
        };
        if let Some(&g) = self.glyph_cache.get(&key) {
            return g;
        }
        let g = self.rasterize_styled_char(ch, style);
        self.glyph_cache.insert(key, g);
        g
    }

    /// Fast base-monospace line shaper (`< 30µs` per screen for pure-ASCII code lines).
    #[allow(clippy::too_many_arguments)]
    pub fn shape_line(
        &mut self,
        line: &str,
        origin_x: f32,
        line_top_y: f32,
        clip_min_x: f32,
        clip_max_x: f32,
        tab_spaces: u32,
        color: Rgba,
        mono_out: &mut Vec<GlyphInstance>,
        color_out: &mut Vec<GlyphInstance>,
    ) -> f32 {
        let style = self.default_mono_style();
        let line_h = self.metrics.line_height_px;
        self.shape_styled(
            line,
            style,
            origin_x,
            line_top_y,
            line_h,
            clip_min_x,
            clip_max_x,
            tab_spaces,
            color,
            mono_out,
            color_out,
        )
    }

    /// Shapes a text span with arbitrary [`TextStyle`] (proportional or monospace, multi-size, bold/italic),
    /// vertically centered inside `box_height_px`, returning the ending `x` coordinate.
    #[allow(clippy::too_many_arguments)]
    pub fn shape_styled(
        &mut self,
        text: &str,
        style: TextStyle,
        origin_x: f32,
        box_top_y: f32,
        box_height_px: f32,
        clip_min_x: f32,
        clip_max_x: f32,
        tab_spaces: u32,
        color: Rgba,
        mono_out: &mut Vec<GlyphInstance>,
        color_out: &mut Vec<GlyphInstance>,
    ) -> f32 {
        if text.is_empty() || origin_x >= clip_max_x {
            return origin_x;
        }

        let sm = self.style_metrics(style);
        let scale = self.dpi_scale;
        let baseline_y =
            ((box_top_y + sm.ascent_px + (box_height_px - sm.ascent_px - sm.descent_px) * 0.5)
                * scale)
                .round()
                / scale;

        // Ultra-fast ASCII direct-index path for base monospace code lines
        if text.is_ascii() && self.is_base_mono(style) {
            let cell_w = self.metrics.cell_width_px;
            let mut col = 0u32;
            for &b in text.as_bytes() {
                if b == b'\t' {
                    col = ((col / tab_spaces.max(1)) + 1) * tab_spaces.max(1);
                    continue;
                }
                let pen_x = origin_x + (col as f32) * cell_w;
                if pen_x > clip_max_x {
                    return pen_x;
                }
                col += 1;
                if b <= b' ' || pen_x + cell_w < clip_min_x {
                    continue;
                }
                let glyph = match self.ascii_table[b as usize] {
                    Some(g) => g,
                    None => self.resolve_base_ascii(b),
                };
                if glyph.has_ink {
                    mono_out.push(GlyphInstance {
                        pos_size: [
                            ((pen_x + glyph.offset_x) * scale).round() / scale,
                            baseline_y + glyph.offset_y,
                            glyph.width,
                            glyph.height,
                        ],
                        uv_rect: glyph.uv_rect,
                        color: color.0,
                    });
                }
            }
            return origin_x + (col as f32) * cell_w;
        }

        // Rich proportional / multi-size / bold / italic / CJK / Emoji path
        let tab_px = sm.cell_width_px * (tab_spaces.max(1) as f32);
        let mut pen_x = origin_x;

        for ch in text.chars() {
            if ch == '\t' {
                let rel = (pen_x - origin_x).max(0.0);
                let next_stop = ((rel / tab_px).floor() + 1.0) * tab_px;
                pen_x = origin_x + next_stop;
                continue;
            }
            if ch.is_control() {
                continue;
            }
            if pen_x > clip_max_x {
                return pen_x;
            }
            let glyph = self.resolve_styled_char(ch, style);
            let cur_x = pen_x;
            pen_x += glyph.advance_px;

            if cur_x + glyph.advance_px < clip_min_x || !glyph.has_ink {
                continue;
            }
            let inst = GlyphInstance {
                pos_size: [
                    ((cur_x + glyph.offset_x) * scale).round() / scale,
                    baseline_y + glyph.offset_y,
                    glyph.width,
                    glyph.height,
                ],
                uv_rect: glyph.uv_rect,
                color: color.0,
            };
            if glyph.is_color {
                color_out.push(inst);
            } else {
                mono_out.push(inst);
            }
        }
        pen_x
    }

    /// Measures exact horizontal pixel advance of `text[..byte_offset]` under `style`.
    pub fn x_offset_for_styled_byte(
        &mut self,
        text: &str,
        style: TextStyle,
        byte_offset: usize,
        tab_spaces: u32,
    ) -> f32 {
        let mut clamped = byte_offset.min(text.len());
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        if clamped == 0 {
            return 0.0;
        }
        if self.is_base_mono(style) {
            return (Self::visual_column_at_byte(&text[..clamped], clamped, tab_spaces) as f32)
                * self.metrics.cell_width_px;
        }
        let sm = self.style_metrics(style);
        let tab_px = sm.cell_width_px * (tab_spaces.max(1) as f32);
        let mut x = 0.0f32;
        for ch in text[..clamped].chars() {
            if ch == '\t' {
                x = ((x / tab_px).floor() + 1.0) * tab_px;
            } else if !ch.is_control() {
                x += self.resolve_styled_char(ch, style).advance_px;
            }
        }
        x
    }

    /// Hit-tests a relative pixel `target_x_px` inside `text` under `style`, returning the nearest UTF-8 byte index.
    pub fn byte_at_styled_x(
        &mut self,
        text: &str,
        style: TextStyle,
        target_x_px: f32,
        tab_spaces: u32,
    ) -> usize {
        if target_x_px <= 0.0 || text.is_empty() {
            return 0;
        }
        if self.is_base_mono(style) {
            return Self::byte_at_visual_column(
                text,
                target_x_px / self.metrics.cell_width_px.max(1.0),
                tab_spaces,
            );
        }
        let sm = self.style_metrics(style);
        let tab_px = sm.cell_width_px * (tab_spaces.max(1) as f32);
        let mut x = 0.0f32;
        for (byte_idx, ch) in text.char_indices() {
            let adv = if ch == '\t' {
                ((x / tab_px).floor() + 1.0) * tab_px - x
            } else if ch.is_control() {
                0.0
            } else {
                self.resolve_styled_char(ch, style).advance_px
            };
            if x + adv * 0.5 > target_x_px {
                return byte_idx;
            }
            x += adv;
        }
        text.len()
    }

    /// Computes the monospace visual column index (`cell` count) from the start of `line` up to `byte_col`.
    pub fn visual_column_at_byte(line: &str, byte_col: usize, tab_spaces: u32) -> u32 {
        let clamped = byte_col.min(line.len());
        let tabs = tab_spaces.max(1);
        if line.is_ascii() {
            let mut col = 0u32;
            for &b in &line.as_bytes()[..clamped] {
                if b == b'\t' {
                    col = ((col / tabs) + 1) * tabs;
                } else {
                    col += 1;
                }
            }
            return col;
        }

        let mut end = clamped;
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        let mut col = 0u32;
        for ch in line[..end].chars() {
            if ch == '\t' {
                col = ((col / tabs) + 1) * tabs;
            } else {
                col += UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as u32;
            }
        }
        col
    }

    /// Maps a monospace visual cell column (`target_visual_col`) back to the nearest UTF-8 byte offset in `line`.
    pub fn byte_at_visual_column(line: &str, target_visual_col: f32, tab_spaces: u32) -> usize {
        if target_visual_col <= 0.0 || line.is_empty() {
            return 0;
        }
        let tabs = tab_spaces.max(1);
        let mut col = 0u32;
        for (byte_idx, ch) in line.char_indices() {
            let w = if ch == '\t' {
                ((col / tabs) + 1) * tabs - col
            } else {
                UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as u32
            };
            if (col as f32) + (w as f32) * 0.5 > target_visual_col {
                return byte_idx;
            }
            col += w;
        }
        line.len()
    }

    fn rasterize_styled_char(&mut self, ch: char, style: TextStyle) -> CachedGlyph {
        let cells = UnicodeWidthChar::width(ch).unwrap_or(1).clamp(1, 2) as u8;
        let logical_size = style.size_tenths() as f32 / 10.0;
        let raster_size = (logical_size * self.dpi_scale).clamp(8.0, 256.0);
        let sm = self.style_metrics(style);
        let mono_adv = sm.cell_width_px * (cells as f32);

        if ch == ' ' {
            let space_adv = match style.family {
                FontFamily::Mono => sm.cell_width_px,
                FontFamily::Sans => {
                    let (face, is_real_bold) = self.fonts.sans_for_weight(style.bold);
                    let (coords, len, _) =
                        compute_variation_coords(face, style.bold && !is_real_bold, logical_size);
                    let gid = face.charmap().map(' ');
                    if gid != 0 {
                        face.glyph_metrics(&coords[..len])
                            .scale(logical_size)
                            .advance_width(gid)
                    } else {
                        logical_size * 0.28
                    }
                }
            };
            return CachedGlyph::empty(space_adv, 1);
        }

        // 1. Primary face (`Mono` or `Sans`) with real bold companion or variable `wght` axis
        {
            let (face, is_real_bold) = match style.family {
                FontFamily::Mono => self.fonts.primary_for_weight(style.bold),
                FontFamily::Sans => self.fonts.sans_for_weight(style.bold),
            };
            let gid = face.charmap().map(ch);
            if gid != 0 {
                let (coords, len, has_var_wght) =
                    compute_variation_coords(face, style.bold && !is_real_bold, logical_size);
                let synthetic_bold = style.bold && !is_real_bold && !has_var_wght;
                let adv = match style.family {
                    FontFamily::Mono => mono_adv,
                    FontFamily::Sans => face
                        .glyph_metrics(&coords[..len])
                        .scale(logical_size)
                        .advance_width(gid)
                        .max(1.0)
                        + if synthetic_bold { 0.35 } else { 0.0 },
                };
                if let Some(img) = render_swash_glyph(
                    &mut self.scale_ctx,
                    face,
                    gid,
                    raster_size,
                    &coords[..len],
                    synthetic_bold,
                    style.italic,
                    self.dpi_scale,
                ) {
                    return self.pack_image(img, adv, cells);
                }
            }
        }

        // 2. Lazy-loaded CJK fallback with real bold companion (e.g. PingFang SC Semibold) or variable `wght`
        if let Some((cjk, is_real_bold)) = self.fonts.cjk_for_weight(style.bold) {
            let gid = cjk.charmap().map(ch);
            if gid != 0 {
                let (coords, len, has_var_wght) =
                    compute_variation_coords(cjk, style.bold && !is_real_bold, logical_size);
                let synthetic_bold = style.bold && !is_real_bold && !has_var_wght;
                let adv = match style.family {
                    FontFamily::Mono => mono_adv,
                    FontFamily::Sans => cjk
                        .glyph_metrics(&coords[..len])
                        .scale(logical_size)
                        .advance_width(gid)
                        .max(logical_size * 0.5),
                };
                if let Some(img) = render_swash_glyph(
                    &mut self.scale_ctx,
                    cjk,
                    gid,
                    raster_size,
                    &coords[..len],
                    synthetic_bold,
                    style.italic,
                    self.dpi_scale,
                ) {
                    return self.pack_image(img, adv, cells);
                }
            }
        }

        // 3. Lazy-loaded Emoji fallback
        if let Some(emoji) = self.fonts.emoji_ref() {
            let gid = emoji.charmap().map(ch);
            if gid != 0
                && let Some(img) = render_swash_glyph(
                    &mut self.scale_ctx,
                    emoji,
                    gid,
                    raster_size,
                    &[],
                    false,
                    false,
                    self.dpi_scale,
                )
            {
                let adv = match style.family {
                    FontFamily::Mono => sm.cell_width_px * 2.0,
                    FontFamily::Sans => logical_size * 1.15,
                };
                return self.pack_image(img, adv, cells.max(2));
            }
        }

        // 4. Fallback '?'
        let (primary, is_real_bold) = self.fonts.primary_for_weight(style.bold);
        let fallback_gid = primary.charmap().map('?');
        if fallback_gid != 0 {
            let (coords, len, has_var_wght) =
                compute_variation_coords(primary, style.bold && !is_real_bold, logical_size);
            let synthetic_bold = style.bold && !is_real_bold && !has_var_wght;
            if let Some(img) = render_swash_glyph(
                &mut self.scale_ctx,
                primary,
                fallback_gid,
                raster_size,
                &coords[..len],
                synthetic_bold,
                style.italic,
                self.dpi_scale,
            ) {
                return self.pack_image(img, mono_adv, cells);
            }
        }

        CachedGlyph::empty(mono_adv, cells)
    }

    fn pack_image(
        &mut self,
        img: swash::scale::image::Image,
        advance_px: f32,
        advance_cells: u8,
    ) -> CachedGlyph {
        let w = img.placement.width;
        let h = img.placement.height;
        if w == 0 || h == 0 || img.data.is_empty() {
            return CachedGlyph::empty(advance_px, advance_cells);
        }

        let is_color = matches!(img.content, Content::Color | Content::SubpixelMask);
        let padded_w = (w + 2) as i32;
        let padded_h = (h + 2) as i32;

        let (alloc, atlas_dim): (Option<Allocation>, f32) = if is_color {
            let a = self
                .color_alloc
                .allocate(size2(padded_w, padded_h))
                .or_else(|| {
                    self.color_alloc.clear();
                    self.color_needs_clear = true;
                    self.color_alloc.allocate(size2(padded_w, padded_h))
                });
            (a, COLOR_ATLAS_DIM as f32)
        } else {
            let a = self
                .mono_alloc
                .allocate(size2(padded_w, padded_h))
                .or_else(|| {
                    self.reset_atlases();
                    self.mono_alloc.allocate(size2(padded_w, padded_h))
                });
            (a, MONO_ATLAS_DIM as f32)
        };

        let Some(alloc) = alloc else {
            return CachedGlyph::empty(advance_px, advance_cells);
        };

        let dst_x = (alloc.rectangle.min.x + 1) as u32;
        let dst_y = (alloc.rectangle.min.y + 1) as u32;

        self.pending_uploads.push(PendingAtlasUpload {
            is_color,
            x: dst_x,
            y: dst_y,
            width: w,
            height: h,
            data: img.data,
        });

        let u0 = dst_x as f32 / atlas_dim;
        let v0 = dst_y as f32 / atlas_dim;
        let u1 = (dst_x + w) as f32 / atlas_dim;
        let v1 = (dst_y + h) as f32 / atlas_dim;

        let inv_scale = 1.0 / self.dpi_scale;
        CachedGlyph {
            uv_rect: [u0, v0, u1, v1],
            offset_x: img.placement.left as f32 * inv_scale,
            offset_y: -(img.placement.top as f32) * inv_scale,
            width: w as f32 * inv_scale,
            height: h as f32 * inv_scale,
            advance_px,
            advance_cells,
            is_color,
            has_ink: true,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_swash_glyph(
    ctx: &mut ScaleContext,
    font: FontRef<'_>,
    glyph_id: u16,
    size: f32,
    coords: &[NormalizedCoord],
    synthetic_bold: bool,
    italic: bool,
    dpi_scale: f32,
) -> Option<swash::scale::image::Image> {
    let use_hinting = !italic && !cfg!(target_os = "macos") && dpi_scale < 1.5;
    let mut builder = ctx.builder(font).size(size).hint(use_hinting);
    if !coords.is_empty() {
        builder = builder.normalized_coords(coords);
    }
    let mut scaler = builder.build();
    let mut render = Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ]);
    render.format(Format::Alpha);
    if synthetic_bold {
        render.embolden((size * 0.018).clamp(0.25, 1.15));
    }
    if italic {
        render.transform(Some(Transform::skew(
            Angle::from_degrees(11.0),
            Angle::ZERO,
        )));
    }
    render.render(&mut scaler, glyph_id)
}

#[cfg(test)]
mod tests {
    use super::TextShaper;
    use crate::font::FontSet;
    use crate::pipeline_cache::default_cache_dir;

    #[test]
    fn hidpi_scale_preserves_logical_metrics_and_doubles_bitmap() {
        let Ok(fonts_1x) = FontSet::load_cached(&default_cache_dir()) else {
            return;
        };
        let Ok(fonts_2x) = FontSet::load_cached(&default_cache_dir()) else {
            return;
        };

        let mut s1 = TextShaper::new(fonts_1x, 15.0);
        let g1 = s1.resolve_base_ascii(b'A');
        let u1 = s1
            .pending_uploads
            .last()
            .expect("1x glyph upload should exist");

        let mut s2 = TextShaper::new(fonts_2x, 15.0);
        s2.set_scale_factor(2.0);
        assert!(s2.mono_needs_clear);
        let g2 = s2.resolve_base_ascii(b'A');
        let u2 = s2
            .pending_uploads
            .last()
            .expect("2x glyph upload should exist");

        assert!((s1.metrics().font_size_px - s2.metrics().font_size_px).abs() < 0.01);
        assert!((s1.metrics().cell_width_px - s2.metrics().cell_width_px).abs() < 0.01);
        assert!((s1.metrics().line_height_px - s2.metrics().line_height_px).abs() < 0.01);
        assert!((g1.advance_px - g2.advance_px).abs() < 0.01);

        assert!(u2.width >= u1.width * 2 - 2 && u2.width <= u1.width * 2 + 2);
        assert!(u2.height >= u1.height * 2 - 2 && u2.height <= u1.height * 2 + 2);
        assert!((g2.width - g1.width).abs() <= 1.0);
        assert!((g2.height - g1.height).abs() <= 1.0);
    }
}
