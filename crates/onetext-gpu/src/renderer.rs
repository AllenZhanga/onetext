use std::mem;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::FxHashMap;
use winit::window::Window;

use crate::atlas::{COLOR_ATLAS_DIM, MONO_ATLAS_DIM, TextShaper};
use crate::pipeline_cache::{
    load_or_create_pipeline_cache, persist_pipeline_cache_async, pipeline_cache_file,
};
use crate::primitives::{
    GlyphInstance, ImageInstance, QuadInstance, SceneBatch, ScreenUniforms,
};

struct DynamicInstanceBuffer {
    buffer: wgpu::Buffer,
    capacity_bytes: usize,
    label: &'static str,
}

impl DynamicInstanceBuffer {
    fn new(device: &wgpu::Device, label: &'static str, initial_bytes: usize) -> Self {
        let cap = initial_bytes.max(1024).next_power_of_two();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: cap as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            capacity_bytes: cap,
            label,
        }
    }

    fn ensure_capacity(&mut self, device: &wgpu::Device, needed_bytes: usize) {
        if needed_bytes <= self.capacity_bytes {
            return;
        }
        let next_cap = needed_bytes.next_power_of_two();
        self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size: next_cap as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.capacity_bytes = next_cap;
    }
}

/// Diagnostic metadata from GPU / software-fallback initialization.
#[derive(Clone, Debug)]
pub struct GpuInitInfo {
    pub adapter_name: String,
    pub backend: wgpu::Backend,
    pub device_type: wgpu::DeviceType,
    pub is_software: bool,
    pub pipeline_cache_supported: bool,
    pub pipeline_cache_disk_hit: bool,
}

fn is_software_adapter_info(info: &wgpu::AdapterInfo) -> bool {
    if info.device_type == wgpu::DeviceType::Cpu {
        return true;
    }
    let lower = info.name.to_ascii_lowercase();
    lower.contains("llvmpipe")
        || lower.contains("lavapipe")
        || lower.contains("softpipe")
        || lower.contains("swiftshader")
        || lower.contains("basic render")
        || lower.contains("warp")
}

/// Cached GPU bitmap metadata for embedded Markdown images (`![alt](path)`).
#[derive(Clone, Copy, Debug)]
pub struct GpuImageHandle {
    pub texture_id: u32,
    pub width: u32,
    pub height: u32,
}

struct RegisteredTexture {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    handle: GpuImageHandle,
}

#[derive(Default)]
struct LayerSliceOffsets {
    scissor: Option<[u32; 4]>,
    bg_quads: Range<u32>,
    images: Range<u32>,
    mono_glyphs: Range<u32>,
    color_glyphs: Range<u32>,
    fg_quads: Range<u32>,
    fg_images: Range<u32>,
    fg_mono_glyphs: Range<u32>,
}

enum RenderTarget {
    Windowed {
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
    },
    Headless {
        _texture: wgpu::Texture,
        view: wgpu::TextureView,
        width: u32,
        height: u32,
    },
}

/// Pre-initialized GPU device bundle created on a background thread at `T = 0ms` during cold start.
pub struct PrewarmedGpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// Minimal 3-pipeline batch `wgpu` rendering engine (`QuadPipeline`, `GlyphPipeline`, `ImagePipeline`)
/// with hardware scissor compositing layers, Markdown image cache, and disk `PipelineCache`.
pub struct GpuRenderer {
    // IMPORTANT DROP ORDER: All pipelines, textures, buffers, and `target` (`wgpu::Surface`)
    // MUST be declared BEFORE `queue` and `device` so OpenGL/EGL & Wayland surfaces are destroyed
    // while the EGL context and device are still alive (prevents exit SIGSEGV on Mesa EGL/llvmpipe!).
    pipeline_cache: Option<wgpu::PipelineCache>,
    pipeline_cache_path: PathBuf,
    pipeline_cache_persisted: bool,

    screen_uniform_buf: wgpu::Buffer,
    screen_bind_group: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    linear_sampler: wgpu::Sampler,

    quad_pipeline: wgpu::RenderPipeline,
    mono_glyph_pipeline: wgpu::RenderPipeline,
    color_glyph_pipeline: wgpu::RenderPipeline,
    image_pipeline: wgpu::RenderPipeline,

    mono_atlas_tex: wgpu::Texture,
    mono_atlas_bg: wgpu::BindGroup,
    color_atlas_tex: wgpu::Texture,
    color_atlas_bg: wgpu::BindGroup,
    mono_atlas_populated: bool,
    color_atlas_populated: bool,

    textures: Vec<RegisteredTexture>,
    image_path_cache: FxHashMap<PathBuf, u32>,
    failed_image_paths: FxHashMap<PathBuf, u64>,

    quad_buf: DynamicInstanceBuffer,
    mono_glyph_buf: DynamicInstanceBuffer,
    color_glyph_buf: DynamicInstanceBuffer,
    image_buf: DynamicInstanceBuffer,

    scratch_quads: Vec<QuadInstance>,
    scratch_mono_glyphs: Vec<GlyphInstance>,
    scratch_color_glyphs: Vec<GlyphInstance>,
    scratch_images: Vec<(u32, ImageInstance)>,
    scratch_layer_slices: Vec<LayerSliceOffsets>,

    target: RenderTarget,
    init_info: GpuInitInfo,
    scale_factor: f32,
    queue: wgpu::Queue,
    device: wgpu::Device,
}

impl GpuRenderer {
    pub fn primary_backends() -> wgpu::Backends {
        #[cfg(target_os = "macos")]
        {
            wgpu::Backends::METAL
        }
        #[cfg(target_os = "windows")]
        {
            wgpu::Backends::DX12 | wgpu::Backends::VULKAN
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            wgpu::Backends::VULKAN
        }
    }

    /// Power preference defaults to `LowPower` so dual-GPU laptops (Intel/AMD iGPU + discrete GPU)
    /// stay cool and battery-friendly on the integrated GPU, while single-dGPU desktops still use
    /// their hardware discrete GPU (`DiscreteGpu` > `Cpu`). Override via `ONETEXT_GPU_POWER=high`.
    pub fn preferred_power_preference() -> wgpu::PowerPreference {
        match std::env::var("ONETEXT_GPU_POWER")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "high" | "discrete" | "dgpu" => wgpu::PowerPreference::HighPerformance,
            "none" | "default" => wgpu::PowerPreference::None,
            _ => wgpu::PowerPreference::LowPower,
        }
    }

    fn renderer_override() -> Option<String> {
        std::env::var("ONETEXT_RENDERER")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
    }

    pub fn create_instance(backends: wgpu::Backends) -> wgpu::Instance {
        let flags = if std::env::var_os("ONETEXT_GPU_VALIDATION").is_some() {
            wgpu::InstanceFlags::default()
        } else {
            wgpu::InstanceFlags::empty()
        };
        wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            flags,
            ..Default::default()
        })
    }

    pub fn prewarm_device() -> Option<PrewarmedGpu> {
        // Defer to `new_windowed` / `new_headless` when an explicit backend/software override is active
        if Self::renderer_override().is_some() {
            return None;
        }
        let instance = Self::create_instance(Self::primary_backends());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: Self::preferred_power_preference(),
            compatible_surface: None,
            force_fallback_adapter: false,
        }))?;
        // If primary backend without surface only found a CPU adapter (e.g. lavapipe while VirGL OpenGL exists),
        // let `new_windowed` check `Backends::all()` with the real window surface first!
        if is_software_adapter_info(&adapter.get_info()) {
            return None;
        }

        let mut required_features = wgpu::Features::empty();
        if adapter.features().contains(wgpu::Features::PIPELINE_CACHE) {
            required_features |= wgpu::Features::PIPELINE_CACHE;
        }

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("onetext_device"),
                required_features,
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .ok()?;

        Some(PrewarmedGpu {
            instance,
            adapter,
            device,
            queue,
        })
    }

    pub fn new_windowed(
        prewarmed: Option<PrewarmedGpu>,
        window: Arc<Window>,
        cache_dir: &Path,
        vsync: bool,
    ) -> Result<Self, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale_factor = (window.scale_factor() as f32).clamp(0.5, 4.0);

        let (surface, adapter, pre_dev) = if let Some(pw) = prewarmed
            && let Ok(surf) = pw.instance.create_surface(Arc::clone(&window))
            && !surf.get_capabilities(&pw.adapter).formats.is_empty()
        {
            (surf, pw.adapter, Some((pw.device, pw.queue)))
        } else {
            let (surf, ad) = Self::select_windowed_surface_and_adapter(window)?;
            (surf, ad, None)
        };

        let is_software = is_software_adapter_info(&adapter.get_info());
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "Surface reported zero supported texture formats".to_string())?;

        // On CPU software rasterizers (WARP / lavapipe / llvmpipe), strictly enforce VSync (`AutoVsync`)
        // and single-frame latency so idle/typing frames never spin CPU cores or bloat swapchain RAM!
        let present_mode = if is_software {
            wgpu::PresentMode::AutoVsync
        } else if !vsync
            && caps
                .present_modes
                .contains(&wgpu::PresentMode::Immediate)
        {
            wgpu::PresentMode::Immediate
        } else if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::AutoVsync
        };

        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode,
            desired_maximum_frame_latency: if is_software { 1 } else { 2 },
            alpha_mode,
            view_formats: vec![],
        };

        let renderer = Self::build_core(
            adapter,
            pre_dev,
            format,
            width,
            height,
            scale_factor,
            cache_dir,
            |device| {
                surface.configure(device, &config);
                RenderTarget::Windowed { surface, config }
            },
        )?;
        renderer.update_viewport_uniform(width, height);
        Ok(renderer)
    }

    pub fn new_headless(width: u32, height: u32, cache_dir: &Path) -> Result<Self, String> {
        let adapter = Self::select_headless_adapter()?;

        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let w = width.max(1);
        let h = height.max(1);

        let renderer =
            Self::build_core(adapter, None, format, w, h, 1.0, cache_dir, |device| {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("onetext_headless_target"),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                RenderTarget::Headless {
                    _texture: texture,
                    view,
                    width: w,
                    height: h,
                }
            })?;
        renderer.update_viewport_uniform(w, h);
        Ok(renderer)
    }

    /// 4-Tier Windowed Adapter Cascade:
    /// 1. Native Hardware (`Vulkan` / `DX12` / `Metal`) — Discrete or Integrated GPU
    /// 2. All Hardware/Virtual (`OpenGL / GLES`) — VMware SVGA3D, QEMU VirGL, VirtualBox, legacy iGPUs
    /// 3. Primary Software Fallback (`force_fallback_adapter: true`) — Windows WARP / Linux lavapipe
    /// 4. Universal Software Fallback (`Backends::all()` + enumerate CPU adapters) — Mesa llvmpipe / softpipe
    fn select_windowed_surface_and_adapter(
        window: Arc<Window>,
    ) -> Result<(wgpu::Surface<'static>, wgpu::Adapter), String> {
        let power = Self::preferred_power_preference();
        let override_mode = Self::renderer_override();

        if matches!(override_mode.as_deref(), Some("software" | "cpu" | "sw")) {
            for backends in [Self::primary_backends(), wgpu::Backends::all(), wgpu::Backends::GL] {
                let inst = Self::create_instance(backends);
                if let Ok(surf) = inst.create_surface(Arc::clone(&window)) {
                    for cand in inst.enumerate_adapters(backends) {
                        if is_software_adapter_info(&cand.get_info())
                            && !surf.get_capabilities(&cand).formats.is_empty()
                        {
                            return Ok((surf, cand));
                        }
                    }
                    if let Some(ad) = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::LowPower,
                        compatible_surface: Some(&surf),
                        force_fallback_adapter: true,
                    })) && !surf.get_capabilities(&ad).formats.is_empty()
                    {
                        return Ok((surf, ad));
                    }
                }
            }
        }

        let explicit_backends = match override_mode.as_deref() {
            Some("gl" | "opengl" | "gles") => Some(wgpu::Backends::GL),
            Some("vulkan" | "vk") => Some(wgpu::Backends::VULKAN),
            Some("dx12" | "d3d12") => Some(wgpu::Backends::DX12),
            Some("metal" | "mtl") => Some(wgpu::Backends::METAL),
            _ => None,
        };

        let tiers: &[(wgpu::Backends, bool)] = if let Some(b) = explicit_backends {
            // Try hardware on requested backend, then software fallback on requested backend, then universal fallback
            &[
                (b, false),
                (b, true),
                (wgpu::Backends::all(), false),
                (wgpu::Backends::all(), true),
            ]
        } else {
            &[
                (Self::primary_backends(), false),
                (wgpu::Backends::all(), false),
                (Self::primary_backends(), true),
                (wgpu::Backends::all(), true),
            ]
        };

        let mut deferred_cpu_pair: Option<(wgpu::Surface<'static>, wgpu::Adapter)> = None;
        for &(backends, fallback) in tiers {
            let inst = Self::create_instance(backends);
            if let Ok((surf, ad)) = Self::try_surface_and_adapter(&inst, Arc::clone(&window), power, fallback) {
                // If Tier 1 (Vulkan) only yielded a CPU adapter (e.g. lavapipe) before Tier 2 (OpenGL VirGL) ran,
                // stash it and check Tier 2 for a real/virtual GPU first!
                if !fallback && backends == Self::primary_backends() && is_software_adapter_info(&ad.get_info()) {
                    if deferred_cpu_pair.is_none() {
                        deferred_cpu_pair = Some((surf, ad));
                    }
                    continue;
                }
                return Ok((surf, ad));
            }
        }
        if let Some(pair) = deferred_cpu_pair {
            return Ok(pair);
        }

        // Final exhaustive adapter enumeration across all compiled backends (catches Mesa llvmpipe GLX/EGL)
        let inst = Self::create_instance(wgpu::Backends::all());
        if let Ok(surf) = inst.create_surface(window) {
            for cand in inst.enumerate_adapters(wgpu::Backends::all()) {
                if !surf.get_capabilities(&cand).formats.is_empty() {
                    return Ok((surf, cand));
                }
            }
        }

        Err(
            "未检测到可用的 GPU 或软件光栅化驱动 (Vulkan / DX12 / Metal / OpenGL llvmpipe / WARP)"
                .to_string(),
        )
    }

    fn select_headless_adapter() -> Result<wgpu::Adapter, String> {
        let power = Self::preferred_power_preference();
        let override_mode = Self::renderer_override();

        if matches!(override_mode.as_deref(), Some("software" | "cpu" | "sw")) {
            for backends in [Self::primary_backends(), wgpu::Backends::all(), wgpu::Backends::GL] {
                let inst = Self::create_instance(backends);
                for cand in inst.enumerate_adapters(backends) {
                    if is_software_adapter_info(&cand.get_info()) {
                        return Ok(cand);
                    }
                }
                if let Some(ad) = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: true,
                })) {
                    return Ok(ad);
                }
            }
        }

        let tiers = [
            (Self::primary_backends(), false),
            (wgpu::Backends::all(), false),
            (Self::primary_backends(), true),
            (wgpu::Backends::all(), true),
        ];
        for (backends, fallback) in tiers {
            let inst = Self::create_instance(backends);
            if let Some(ad) = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: power,
                compatible_surface: None,
                force_fallback_adapter: fallback,
            })) {
                return Ok(ad);
            }
        }

        let inst = Self::create_instance(wgpu::Backends::all());
        if let Some(ad) = inst.enumerate_adapters(wgpu::Backends::all()).into_iter().next() {
            return Ok(ad);
        }

        Err("No headless GPU or CPU software fallback adapter available".to_string())
    }

    fn try_surface_and_adapter(
        instance: &wgpu::Instance,
        window: Arc<Window>,
        power_preference: wgpu::PowerPreference,
        force_fallback_adapter: bool,
    ) -> Result<(wgpu::Surface<'static>, wgpu::Adapter), String> {
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("create_surface failed: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference,
            compatible_surface: Some(&surface),
            force_fallback_adapter,
        }))
        .ok_or_else(|| "No compatible GPU adapter found".to_string())?;
        if surface.get_capabilities(&adapter).formats.is_empty() {
            return Err("Surface reported empty formats for adapter".to_string());
        }
        Ok((surface, adapter))
    }

    #[allow(clippy::too_many_arguments)]
    fn build_core<F>(
        adapter: wgpu::Adapter,
        pre_device: Option<(wgpu::Device, wgpu::Queue)>,
        target_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        scale_factor: f32,
        cache_dir: &Path,
        make_target: F,
    ) -> Result<Self, String>
    where
        F: FnOnce(&wgpu::Device) -> RenderTarget,
    {
        let info = adapter.get_info();
        let (device, queue) = match pre_device {
            Some(pair) => pair,
            None => {
                let mut required_features = wgpu::Features::empty();
                if adapter.features().contains(wgpu::Features::PIPELINE_CACHE) {
                    required_features |= wgpu::Features::PIPELINE_CACHE;
                }
                pollster::block_on(adapter.request_device(
                    &wgpu::DeviceDescriptor {
                        label: Some("onetext_device"),
                        required_features,
                        required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                            .using_resolution(adapter.limits()),
                        memory_hints: wgpu::MemoryHints::MemoryUsage,
                    },
                    None,
                ))
                .map_err(|e| format!("request_device failed: {e}"))?
            }
        };

        let cache_path = pipeline_cache_file(cache_dir, &info);
        let (pipeline_cache, disk_hit) = load_or_create_pipeline_cache(&device, &cache_path);
        let target = make_target(&device);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("onetext_uber_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });

        let screen_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("onetext_screen_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let screen_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("onetext_screen_uniform"),
            size: mem::size_of::<ScreenUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let screen_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("onetext_screen_bg"),
            layout: &screen_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: screen_uniform_buf.as_entire_binding(),
            }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("onetext_tex_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("onetext_linear_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("onetext_quad_pl"),
            bind_group_layouts: &[&screen_bgl],
            push_constant_ranges: &[],
        });

        let textured_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("onetext_textured_pl"),
            bind_group_layouts: &[&screen_bgl, &tex_bgl],
            push_constant_ranges: &[],
        });

        let alpha_blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        let color_targets = &[Some(wgpu::ColorTargetState {
            format: target_format,
            blend: alpha_blend,
            write_mask: wgpu::ColorWrites::ALL,
        })];

        let quad_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("onetext_quad_pipeline"),
            layout: Some(&quad_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_quad"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: mem::size_of::<QuadInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4,
                        1 => Float32x4,
                        2 => Float32x4,
                        3 => Float32x4
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_quad"),
                compilation_options: Default::default(),
                targets: color_targets,
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: pipeline_cache.as_ref(),
        });

        let glyph_vbuf_layout = wgpu::VertexBufferLayout {
            array_stride: mem::size_of::<GlyphInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x4,
                1 => Float32x4,
                2 => Float32x4
            ],
        };

        let mono_glyph_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("onetext_mono_glyph_pipeline"),
            layout: Some(&textured_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_glyph"),
                compilation_options: Default::default(),
                buffers: std::slice::from_ref(&glyph_vbuf_layout),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_mono_glyph"),
                compilation_options: Default::default(),
                targets: color_targets,
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: pipeline_cache.as_ref(),
        });

        let color_glyph_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("onetext_color_glyph_pipeline"),
                layout: Some(&textured_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_glyph"),
                    compilation_options: Default::default(),
                    buffers: &[glyph_vbuf_layout],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_color_glyph"),
                    compilation_options: Default::default(),
                    targets: color_targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: pipeline_cache.as_ref(),
            });

        let image_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("onetext_image_pipeline"),
            layout: Some(&textured_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_image"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: mem::size_of::<ImageInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4,
                        1 => Float32x4,
                        2 => Float32x4,
                        3 => Float32x4
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_image"),
                compilation_options: Default::default(),
                targets: color_targets,
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: pipeline_cache.as_ref(),
        });

        let (mono_atlas_tex, mono_atlas_bg) = create_texture_with_bg(
            &device,
            &tex_bgl,
            &linear_sampler,
            "onetext_mono_atlas",
            MONO_ATLAS_DIM,
            MONO_ATLAS_DIM,
            wgpu::TextureFormat::R8Unorm,
        );
        let (color_atlas_tex, color_atlas_bg) = create_texture_with_bg(
            &device,
            &tex_bgl,
            &linear_sampler,
            "onetext_color_atlas",
            COLOR_ATLAS_DIM,
            COLOR_ATLAS_DIM,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let (default_img_tex, default_image_bg) = create_texture_with_bg(
            &device,
            &tex_bgl,
            &linear_sampler,
            "onetext_default_img",
            2,
            2,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &default_img_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8; 16],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(2),
            },
            wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
        );

        let textures = vec![RegisteredTexture {
            _texture: default_img_tex,
            bind_group: default_image_bg,
            handle: GpuImageHandle {
                texture_id: 0,
                width: 2,
                height: 2,
            },
        }];

        let quad_buf = DynamicInstanceBuffer::new(&device, "onetext_quad_vbo", 32 * 1024);
        let mono_glyph_buf =
            DynamicInstanceBuffer::new(&device, "onetext_mono_glyph_vbo", 256 * 1024);
        let color_glyph_buf =
            DynamicInstanceBuffer::new(&device, "onetext_color_glyph_vbo", 8 * 1024);
        let image_buf = DynamicInstanceBuffer::new(&device, "onetext_image_vbo", 4 * 1024);

        let is_software = is_software_adapter_info(&info);
        let init_info = GpuInitInfo {
            adapter_name: info.name,
            backend: info.backend,
            device_type: info.device_type,
            is_software,
            pipeline_cache_supported: pipeline_cache.is_some(),
            pipeline_cache_disk_hit: disk_hit,
        };
        let _ = (width, height);

        Ok(Self {
            device,
            queue,
            target,
            init_info,
            scale_factor,
            pipeline_cache,
            pipeline_cache_path: cache_path,
            pipeline_cache_persisted: false,
            screen_uniform_buf,
            screen_bind_group,
            tex_bgl,
            linear_sampler,
            quad_pipeline,
            mono_glyph_pipeline,
            color_glyph_pipeline,
            image_pipeline,
            mono_atlas_tex,
            mono_atlas_bg,
            color_atlas_tex,
            color_atlas_bg,
            mono_atlas_populated: false,
            color_atlas_populated: false,
            textures,
            image_path_cache: FxHashMap::default(),
            failed_image_paths: FxHashMap::default(),
            quad_buf,
            mono_glyph_buf,
            color_glyph_buf,
            image_buf,
            scratch_quads: Vec::with_capacity(512),
            scratch_mono_glyphs: Vec::with_capacity(8192),
            scratch_color_glyphs: Vec::with_capacity(128),
            scratch_images: Vec::with_capacity(16),
            scratch_layer_slices: Vec::with_capacity(8),
        })
    }

    #[inline]
    pub fn init_info(&self) -> &GpuInitInfo {
        &self.init_info
    }

    #[inline]
    pub fn viewport_size(&self) -> (u32, u32) {
        match &self.target {
            RenderTarget::Windowed { config, .. } => (config.width, config.height),
            RenderTarget::Headless { width, height, .. } => (*width, *height),
        }
    }

    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        self.scale_factor = scale_factor.clamp(0.5, 4.0);
        let (w, h) = self.viewport_size();
        self.update_viewport_uniform(w, h);
    }

    #[inline]
    pub fn logical_viewport_size(&self) -> (u32, u32) {
        let (w, h) = self.viewport_size();
        let s = self.scale_factor.max(0.5);
        (
            (w as f32 / s).round().max(1.0) as u32,
            (h as f32 / s).round().max(1.0) as u32,
        )
    }

    /// Force-reconfigures the windowed swapchain surface (used on `SurfaceError::Lost | Outdated`
    /// after VM/RDP reconnect, display sleep wake-up, or Wayland compositor reconfigure).
    pub fn reconfigure_surface(&mut self) {
        if let RenderTarget::Windowed { surface, config } = &self.target {
            surface.configure(&self.device, config);
            self.update_viewport_uniform(config.width, config.height);
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        match &mut self.target {
            RenderTarget::Windowed { surface, config } => {
                if config.width == w && config.height == h {
                    return;
                }
                config.width = w;
                config.height = h;
                surface.configure(&self.device, config);
            }
            RenderTarget::Headless {
                width: tw,
                height: th,
                ..
            } => {
                *tw = w;
                *th = h;
            }
        }
        self.update_viewport_uniform(w, h);
    }

    fn update_viewport_uniform(&self, width: u32, height: u32) {
        let scale = self.scale_factor.max(0.5);
        let u = ScreenUniforms {
            viewport_size: [width as f32 / scale, height as f32 / scale],
            scale_factor: scale,
            _pad: 0.0,
        };
        self.queue
            .write_buffer(&self.screen_uniform_buf, 0, bytemuck::bytes_of(&u));
    }

    /// Loads & caches a local image (`PNG` / `JPEG` / `WebP`) into a GPU texture for Markdown `![alt](path)`.
    pub fn ensure_image_loaded(&mut self, path: &Path) -> Option<GpuImageHandle> {
        if let Some(&id) = self.image_path_cache.get(path) {
            return self.textures.get(id as usize).map(|t| t.handle);
        }
        let cur_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if self.failed_image_paths.get(path).copied() == Some(cur_len) {
            return None;
        }

        let decoded = match image::open(path) {
            Ok(img) => {
                self.failed_image_paths.remove(path);
                img
            }
            Err(_) => {
                self.failed_image_paths.insert(path.to_path_buf(), cur_len);
                return None;
            }
        };

        let max_dim = self.device.limits().max_texture_dimension_2d.clamp(256, 2048);
        let capped = if decoded.width() > max_dim || decoded.height() > max_dim {
            decoded.thumbnail(max_dim, max_dim)
        } else {
            decoded
        };
        let rgba = capped.to_rgba8();
        let (w, h) = rgba.dimensions();
        if w == 0 || h == 0 {
            self.failed_image_paths.insert(path.to_path_buf(), cur_len);
            return None;
        }

        let (tex, bg) = create_texture_with_bg(
            &self.device,
            &self.tex_bgl,
            &self.linear_sampler,
            "onetext_md_image",
            w,
            h,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        let texture_id = self.textures.len() as u32;
        let handle = GpuImageHandle {
            texture_id,
            width: w,
            height: h,
        };
        self.textures.push(RegisteredTexture {
            _texture: tex,
            bind_group: bg,
            handle,
        });
        self.image_path_cache.insert(path.to_path_buf(), texture_id);
        Some(handle)
    }

    /// Uploads an embedded PNG byte slice once and caches its [`GpuImageHandle`] under `virtual_key`.
    pub fn ensure_embedded_png_loaded(
        &mut self,
        virtual_key: &str,
        png_bytes: &[u8],
    ) -> Option<GpuImageHandle> {
        let key_path = Path::new(virtual_key);
        if let Some(&id) = self.image_path_cache.get(key_path) {
            return self.textures.get(id as usize).map(|t| t.handle);
        }
        let rgba = image::load_from_memory(png_bytes).ok()?.to_rgba8();
        let (w, h) = rgba.dimensions();
        if w == 0 || h == 0 {
            return None;
        }
        let (tex, bg) = create_texture_with_bg(
            &self.device,
            &self.tex_bgl,
            &self.linear_sampler,
            "onetext_embedded_icon",
            w,
            h,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        let texture_id = self.textures.len() as u32;
        let handle = GpuImageHandle {
            texture_id,
            width: w,
            height: h,
        };
        self.textures.push(RegisteredTexture {
            _texture: tex,
            bind_group: bg,
            handle,
        });
        self.image_path_cache.insert(key_path.to_path_buf(), texture_id);
        Some(handle)
    }

    pub fn sync_atlas(&mut self, shaper: &mut TextShaper) {
        if shaper.mono_needs_clear {
            if self.mono_atlas_populated {
                let zeros = vec![0u8; (MONO_ATLAS_DIM * MONO_ATLAS_DIM) as usize];
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.mono_atlas_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &zeros,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(MONO_ATLAS_DIM),
                        rows_per_image: Some(MONO_ATLAS_DIM),
                    },
                    wgpu::Extent3d {
                        width: MONO_ATLAS_DIM,
                        height: MONO_ATLAS_DIM,
                        depth_or_array_layers: 1,
                    },
                );
                self.mono_atlas_populated = false;
            }
            shaper.mono_needs_clear = false;
        }
        if shaper.color_needs_clear {
            if self.color_atlas_populated {
                let zeros = vec![0u8; (COLOR_ATLAS_DIM * COLOR_ATLAS_DIM * 4) as usize];
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.color_atlas_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &zeros,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(COLOR_ATLAS_DIM * 4),
                        rows_per_image: Some(COLOR_ATLAS_DIM),
                    },
                    wgpu::Extent3d {
                        width: COLOR_ATLAS_DIM,
                        height: COLOR_ATLAS_DIM,
                        depth_or_array_layers: 1,
                    },
                );
                self.color_atlas_populated = false;
            }
            shaper.color_needs_clear = false;
        }

        for upload in shaper.pending_uploads.drain(..) {
            let (tex, bpp) = if upload.is_color {
                self.color_atlas_populated = true;
                (&self.color_atlas_tex, 4u32)
            } else {
                self.mono_atlas_populated = true;
                (&self.mono_atlas_tex, 1u32)
            };
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: upload.x,
                        y: upload.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.width * bpp),
                    rows_per_image: Some(upload.height),
                },
                wgpu::Extent3d {
                    width: upload.width,
                    height: upload.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Renders all scissor-clipped layers of `scene` inside a single GPU RenderPass.
    pub fn render_frame(
        &mut self,
        shaper: &mut TextShaper,
        scene: &SceneBatch,
        wait_gpu: bool,
    ) -> Result<(), wgpu::SurfaceError> {
        self.sync_atlas(shaper);

        let (vp_w, vp_h) = self.viewport_size();
        self.scratch_quads.clear();
        self.scratch_mono_glyphs.clear();
        self.scratch_color_glyphs.clear();
        self.scratch_images.clear();
        self.scratch_layer_slices.clear();

        for layer in scene.active_layers() {
            if layer.is_empty() {
                continue;
            }
            let bg_q_start = self.scratch_quads.len() as u32;
            self.scratch_quads.extend_from_slice(&layer.bg_quads);
            let bg_q_end = self.scratch_quads.len() as u32;

            let fg_q_start = bg_q_end;
            self.scratch_quads.extend_from_slice(&layer.fg_quads);
            let fg_q_end = self.scratch_quads.len() as u32;

            let m_start = self.scratch_mono_glyphs.len() as u32;
            self.scratch_mono_glyphs
                .extend_from_slice(&layer.mono_glyphs);
            let m_end = self.scratch_mono_glyphs.len() as u32;

            let fm_start = m_end;
            self.scratch_mono_glyphs
                .extend_from_slice(&layer.fg_mono_glyphs);
            let fm_end = self.scratch_mono_glyphs.len() as u32;

            let c_start = self.scratch_color_glyphs.len() as u32;
            self.scratch_color_glyphs
                .extend_from_slice(&layer.color_glyphs);
            let c_end = self.scratch_color_glyphs.len() as u32;

            let img_start = self.scratch_images.len() as u32;
            for img in &layer.images {
                self.scratch_images.push((img.texture_id, img.instance));
            }
            let img_end = self.scratch_images.len() as u32;

            let fg_img_start = img_end;
            for img in &layer.fg_images {
                self.scratch_images.push((img.texture_id, img.instance));
            }
            let fg_img_end = self.scratch_images.len() as u32;

            self.scratch_layer_slices.push(LayerSliceOffsets {
                scissor: layer.scissor,
                bg_quads: bg_q_start..bg_q_end,
                images: img_start..img_end,
                mono_glyphs: m_start..m_end,
                color_glyphs: c_start..c_end,
                fg_quads: fg_q_start..fg_q_end,
                fg_images: fg_img_start..fg_img_end,
                fg_mono_glyphs: fm_start..fm_end,
            });
        }

        if !self.scratch_quads.is_empty() {
            let bytes = bytemuck::cast_slice(&self.scratch_quads);
            self.quad_buf.ensure_capacity(&self.device, bytes.len());
            self.queue.write_buffer(&self.quad_buf.buffer, 0, bytes);
        }

        if !self.scratch_mono_glyphs.is_empty() {
            let bytes = bytemuck::cast_slice(&self.scratch_mono_glyphs);
            self.mono_glyph_buf
                .ensure_capacity(&self.device, bytes.len());
            self.queue
                .write_buffer(&self.mono_glyph_buf.buffer, 0, bytes);
        }

        if !self.scratch_color_glyphs.is_empty() {
            let bytes = bytemuck::cast_slice(&self.scratch_color_glyphs);
            self.color_glyph_buf
                .ensure_capacity(&self.device, bytes.len());
            self.queue
                .write_buffer(&self.color_glyph_buf.buffer, 0, bytes);
        }

        if !self.scratch_images.is_empty() {
            let instances: Vec<ImageInstance> =
                self.scratch_images.iter().map(|(_, inst)| *inst).collect();
            let bytes = bytemuck::cast_slice(&instances);
            self.image_buf.ensure_capacity(&self.device, bytes.len());
            self.queue.write_buffer(&self.image_buf.buffer, 0, bytes);
        }

        let mut surface_frame = None;
        let frame_view = match &self.target {
            RenderTarget::Windowed { surface, .. } => {
                let frame = surface.get_current_texture()?;
                let view = frame
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());
                surface_frame = Some(frame);
                view
            }
            RenderTarget::Headless { view, .. } => view.clone(),
        };

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("onetext_frame_encoder"),
            });

        {
            let clear = scene.clear_color.0;
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("onetext_main_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear[0] as f64,
                            g: clear[1] as f64,
                            b: clear[2] as f64,
                            a: clear[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            rpass.set_bind_group(0, &self.screen_bind_group, &[]);

            for slice in &self.scratch_layer_slices {
                let Some((sx, sy, sw, sh)) =
                    clamp_scissor(slice.scissor, vp_w, vp_h, self.scale_factor)
                else {
                    continue;
                };
                rpass.set_scissor_rect(sx, sy, sw, sh);

                if !slice.bg_quads.is_empty() {
                    rpass.set_pipeline(&self.quad_pipeline);
                    rpass.set_vertex_buffer(0, self.quad_buf.buffer.slice(..));
                    rpass.draw(0..6, slice.bg_quads.clone());
                }

                if !slice.images.is_empty() {
                    rpass.set_pipeline(&self.image_pipeline);
                    rpass.set_vertex_buffer(0, self.image_buf.buffer.slice(..));
                    draw_image_runs(&mut rpass, &self.scratch_images, &self.textures, slice.images.clone());
                }

                if !slice.mono_glyphs.is_empty() {
                    rpass.set_pipeline(&self.mono_glyph_pipeline);
                    rpass.set_bind_group(1, &self.mono_atlas_bg, &[]);
                    rpass.set_vertex_buffer(0, self.mono_glyph_buf.buffer.slice(..));
                    rpass.draw(0..6, slice.mono_glyphs.clone());
                }

                if !slice.color_glyphs.is_empty() {
                    rpass.set_pipeline(&self.color_glyph_pipeline);
                    rpass.set_bind_group(1, &self.color_atlas_bg, &[]);
                    rpass.set_vertex_buffer(0, self.color_glyph_buf.buffer.slice(..));
                    rpass.draw(0..6, slice.color_glyphs.clone());
                }

                if !slice.fg_quads.is_empty() {
                    rpass.set_pipeline(&self.quad_pipeline);
                    rpass.set_vertex_buffer(0, self.quad_buf.buffer.slice(..));
                    rpass.draw(0..6, slice.fg_quads.clone());
                }

                if !slice.fg_images.is_empty() {
                    rpass.set_pipeline(&self.image_pipeline);
                    rpass.set_vertex_buffer(0, self.image_buf.buffer.slice(..));
                    draw_image_runs(&mut rpass, &self.scratch_images, &self.textures, slice.fg_images.clone());
                }

                if !slice.fg_mono_glyphs.is_empty() {
                    rpass.set_pipeline(&self.mono_glyph_pipeline);
                    rpass.set_bind_group(1, &self.mono_atlas_bg, &[]);
                    rpass.set_vertex_buffer(0, self.mono_glyph_buf.buffer.slice(..));
                    rpass.draw(0..6, slice.fg_mono_glyphs.clone());
                }
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        if let Some(frame) = surface_frame {
            frame.present();
        }
        if wait_gpu {
            self.device.poll(wgpu::Maintain::Wait);
        }

        // Bound GPU VRAM consumption when browsing large image folders (evict after GPU submission)
        const MAX_CACHED_TEXTURES: usize = 50;
        if self.textures.len() > MAX_CACHED_TEXTURES {
            self.evict_user_file_textures();
        }

        Ok(())
    }

    fn evict_user_file_textures(&mut self) {
        let mut embedded_entries: Vec<(PathBuf, u32)> = self
            .image_path_cache
            .iter()
            .filter(|(k, _)| k.to_string_lossy().starts_with("::embedded::"))
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        embedded_entries.sort_by_key(|(_, id)| *id);

        let mut old_slots: Vec<Option<RegisteredTexture>> =
            self.textures.drain(..).map(Some).collect();
        let mut new_textures = Vec::with_capacity(1 + embedded_entries.len());
        if let Some(Some(fallback)) = old_slots.get_mut(0).map(Option::take) {
            new_textures.push(fallback);
        }
        self.image_path_cache.clear();

        for (path, old_id) in embedded_entries {
            if let Some(Some(mut reg)) = old_slots.get_mut(old_id as usize).map(Option::take) {
                let new_id = new_textures.len() as u32;
                reg.handle.texture_id = new_id;
                new_textures.push(reg);
                self.image_path_cache.insert(path, new_id);
            }
        }
        self.textures = new_textures;
    }

    pub fn persist_pipeline_cache_once(&mut self) {
        if self.pipeline_cache_persisted {
            return;
        }
        self.pipeline_cache_persisted = true;
        if let Some(ref cache) = self.pipeline_cache {
            persist_pipeline_cache_async(cache, self.pipeline_cache_path.clone());
        }
    }
}

fn clamp_scissor(
    scissor: Option<[u32; 4]>,
    vp_w: u32,
    vp_h: u32,
    scale_factor: f32,
) -> Option<(u32, u32, u32, u32)> {
    match scissor {
        None => Some((0, 0, vp_w.max(1), vp_h.max(1))),
        Some([x, y, w, h]) => {
            if w == 0 || h == 0 {
                return None;
            }
            let scale = scale_factor.max(0.5);
            let sx = ((x as f32) * scale).floor().max(0.0) as u32;
            let sy = ((y as f32) * scale).floor().max(0.0) as u32;
            let ex = (((x.saturating_add(w)) as f32) * scale).ceil().max(0.0) as u32;
            let ey = (((y.saturating_add(h)) as f32) * scale).ceil().max(0.0) as u32;
            if sx >= vp_w || sy >= vp_h {
                return None;
            }
            let clamped_ex = ex.min(vp_w);
            let clamped_ey = ey.min(vp_h);
            let cw = clamped_ex.saturating_sub(sx);
            let ch = clamped_ey.saturating_sub(sy);
            if cw == 0 || ch == 0 {
                None
            } else {
                Some((sx, sy, cw, ch))
            }
        }
    }
}

fn draw_image_runs<'a>(
    rpass: &mut wgpu::RenderPass<'a>,
    scratch_images: &[(u32, ImageInstance)],
    textures: &'a [RegisteredTexture],
    range: Range<u32>,
) {
    let start = range.start as usize;
    let end = range.end as usize;
    let Some(first) = scratch_images.get(start) else {
        return;
    };
    if start >= end {
        return;
    }
    let mut run_start = start;
    let mut run_tex = first.0;
    for (offset, (tex_id, _)) in scratch_images[start..end].iter().enumerate().skip(1) {
        if *tex_id != run_tex {
            let idx = start + offset;
            let bg = &textures
                .get(run_tex as usize)
                .unwrap_or(&textures[0])
                .bind_group;
            rpass.set_bind_group(1, bg, &[]);
            rpass.draw(0..6, run_start as u32..idx as u32);
            run_start = idx;
            run_tex = *tex_id;
        }
    }
    let bg = &textures
        .get(run_tex as usize)
        .unwrap_or(&textures[0])
        .bind_group;
    rpass.set_bind_group(1, bg, &[]);
    rpass.draw(0..6, run_start as u32..end as u32);
}

fn create_texture_with_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    label: &'static str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (tex, bg)
}

#[cfg(test)]
mod tests {
    use super::clamp_scissor;

    #[test]
    fn clamp_scissor_scales_logical_to_physical() {
        assert_eq!(
            clamp_scissor(Some([10, 20, 100, 50]), 1000, 800, 1.0),
            Some((10, 20, 100, 50))
        );
        assert_eq!(
            clamp_scissor(Some([10, 20, 100, 50]), 2000, 1600, 2.0),
            Some((20, 40, 200, 100))
        );
        assert_eq!(
            clamp_scissor(Some([11, 21, 101, 51]), 1500, 1200, 1.5),
            Some((16, 31, 152, 77))
        );
        assert_eq!(
            clamp_scissor(Some([900, 700, 300, 300]), 2000, 1600, 2.0),
            Some((1800, 1400, 200, 200))
        );
        assert_eq!(clamp_scissor(Some([1000, 0, 10, 10]), 2000, 1600, 2.0), None);
        assert_eq!(clamp_scissor(Some([0, 0, 0, 10]), 2000, 1600, 2.0), None);
        assert_eq!(clamp_scissor(None, 2000, 1600, 2.0), Some((0, 0, 2000, 1600)));
    }
}
