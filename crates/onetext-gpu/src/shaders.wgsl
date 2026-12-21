struct ScreenUniforms {
    viewport_size: vec2<f32>,
    scale_factor: f32,
    _pad: f32,
};

@group(0) @binding(0)
var<uniform> screen: ScreenUniforms;

fn unit_quad_vertex(vertex_idx: u32) -> vec2<f32> {
    switch vertex_idx {
        case 0u: { return vec2<f32>(0.0, 0.0); }
        case 1u: { return vec2<f32>(1.0, 0.0); }
        case 2u: { return vec2<f32>(0.0, 1.0); }
        case 3u: { return vec2<f32>(0.0, 1.0); }
        case 4u: { return vec2<f32>(1.0, 0.0); }
        default: { return vec2<f32>(1.0, 1.0); }
    }
}

fn pixel_to_ndc(px: vec2<f32>) -> vec4<f32> {
    let ndc_x = (px.x / screen.viewport_size.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (px.y / screen.viewport_size.y) * 2.0;
    return vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
}

// ============================================================================
// Pipeline 1: QuadPipeline (Instanced SDF Rounded Rects + Borders + Shadows)
// ============================================================================

struct QuadIn {
    @location(0) bounds: vec4<f32>,
    @location(1) bg_color: vec4<f32>,
    @location(2) border_color: vec4<f32>,
    @location(3) params: vec4<f32>, // [radius, border_width, shadow_blur, _]
};

struct QuadOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) half_size: vec2<f32>,
    @location(2) bg_color: vec4<f32>,
    @location(3) border_color: vec4<f32>,
    @location(4) params: vec4<f32>,
};

@vertex
fn vs_quad(@builtin(vertex_index) v_idx: u32, inst: QuadIn) -> QuadOut {
    let uv = unit_quad_vertex(v_idx);
    let pad = inst.params.z * 2.0 + 1.0;
    let expanded_origin = inst.bounds.xy - vec2<f32>(pad, pad);
    let expanded_size = inst.bounds.zw + vec2<f32>(pad * 2.0, pad * 2.0);
    let px = expanded_origin + uv * expanded_size;
    let center = inst.bounds.xy + inst.bounds.zw * 0.5;

    var out: QuadOut;
    out.clip_pos = pixel_to_ndc(px);
    out.local_pos = px - center;
    out.half_size = inst.bounds.zw * 0.5;
    out.bg_color = inst.bg_color;
    out.border_color = inst.border_color;
    out.params = inst.params;
    return out;
}

fn sdf_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let clamped_r = min(r, min(b.x, b.y));
    let q = abs(p) - b + vec2<f32>(clamped_r, clamped_r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - clamped_r;
}

@fragment
fn fs_quad(in: QuadOut) -> @location(0) vec4<f32> {
    let radius = in.params.x;
    let border_w = in.params.y;
    let shadow_blur = in.params.z;

    let aa = 0.5 / max(screen.scale_factor, 1.0);
    let dist = sdf_rounded_box(in.local_pos, in.half_size, radius);
    let outer_alpha = 1.0 - smoothstep(-aa, aa, dist);

    var color = in.bg_color;
    if border_w > 0.0 {
        let inner_alpha = 1.0 - smoothstep(-aa, aa, dist + border_w);
        color = mix(in.border_color, in.bg_color, inner_alpha);
    }

    var final_rgba = vec4<f32>(color.rgb, color.a * outer_alpha);

    if shadow_blur > 0.0 && dist > 0.0 {
        let shadow_a = (1.0 - smoothstep(0.0, shadow_blur * 2.0, dist)) * 0.28;
        final_rgba = vec4<f32>(0.0, 0.0, 0.0, shadow_a);
    }

    if final_rgba.a <= 0.001 {
        discard;
    }
    return final_rgba;
}

// ============================================================================
// Pipeline 2: GlyphPipeline (Grayscale R8Unorm & Color RGBA8 Atlas Sampling)
// ============================================================================

@group(1) @binding(0)
var glyph_tex: texture_2d<f32>;
@group(1) @binding(1)
var glyph_sampler: sampler;

struct GlyphIn {
    @location(0) pos_size: vec4<f32>,
    @location(1) uv_rect: vec4<f32>,
    @location(2) color: vec4<f32>,
};

struct GlyphOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_glyph(@builtin(vertex_index) v_idx: u32, inst: GlyphIn) -> GlyphOut {
    let unit = unit_quad_vertex(v_idx);
    let px = inst.pos_size.xy + unit * inst.pos_size.zw;
    let uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, unit);

    var out: GlyphOut;
    out.clip_pos = pixel_to_ndc(px);
    out.uv = uv;
    out.color = inst.color;
    return out;
}

@fragment
fn fs_mono_glyph(in: GlyphOut) -> @location(0) vec4<f32> {
    let cov = textureSample(glyph_tex, glyph_sampler, in.uv).r;
    if cov <= 0.004 {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * cov);
}

@fragment
fn fs_color_glyph(in: GlyphOut) -> @location(0) vec4<f32> {
    let sample = textureSample(glyph_tex, glyph_sampler, in.uv);
    let a = sample.a * in.color.a;
    if a <= 0.004 {
        discard;
    }
    return vec4<f32>(sample.rgb, a);
}

// ============================================================================
// Pipeline 3: ImagePipeline (Rounded Clipped Bitmap Textures)
// ============================================================================

@group(1) @binding(0)
var image_tex: texture_2d<f32>;
@group(1) @binding(1)
var image_sampler: sampler;

struct ImageIn {
    @location(0) bounds: vec4<f32>,
    @location(1) uv_rect: vec4<f32>,
    @location(2) params: vec4<f32>, // [corner_radius, opacity, 0, 0]
    @location(3) tint: vec4<f32>,   // linear RGBA color tint
};

struct ImageOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    @location(2) half_size: vec2<f32>,
    @location(3) params: vec2<f32>,
    @location(4) tint: vec4<f32>,
};

@vertex
fn vs_image(@builtin(vertex_index) v_idx: u32, inst: ImageIn) -> ImageOut {
    let unit = unit_quad_vertex(v_idx);
    let px = inst.bounds.xy + unit * inst.bounds.zw;
    let center = inst.bounds.xy + inst.bounds.zw * 0.5;

    var out: ImageOut;
    out.clip_pos = pixel_to_ndc(px);
    out.uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, unit);
    out.local_pos = px - center;
    out.half_size = inst.bounds.zw * 0.5;
    out.params = inst.params.xy;
    out.tint = inst.tint;
    return out;
}

@fragment
fn fs_image(in: ImageOut) -> @location(0) vec4<f32> {
    let aa = 0.5 / max(screen.scale_factor, 1.0);
    let dist = sdf_rounded_box(in.local_pos, in.half_size, in.params.x);
    let mask = 1.0 - smoothstep(-aa, aa, dist);
    let sample = textureSample(image_tex, image_sampler, in.uv);
    let a = sample.a * in.tint.a * in.params.y * mask;
    if a <= 0.004 {
        discard;
    }
    return vec4<f32>(sample.rgb * in.tint.rgb, a);
}
