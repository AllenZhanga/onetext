use std::fs;
use std::path::{Path, PathBuf};

/// Resolves the cross-platform cache directory for OneText (`PipelineCache` + `font_index`).
pub fn default_cache_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("ONETEXT_CACHE_DIR")
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Library/Caches/onetext");
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local_app_data).join("onetext");
        }
    }

    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("onetext");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".cache/onetext");
    }

    std::env::temp_dir().join("onetext_cache")
}

/// Deterministic filename for a GPU adapter's compiled `wgpu::PipelineCache` binary.
pub fn pipeline_cache_file(cache_dir: &Path, info: &wgpu::AdapterInfo) -> PathBuf {
    let backend = format!("{:?}", info.backend).to_ascii_lowercase();
    cache_dir.join(format!(
        "pipeline_cache_v3_{backend}_{:04x}_{:04x}.bin",
        info.vendor, info.device
    ))
}

/// Creates a `wgpu::PipelineCache` seeded from disk when supported by the adapter.
///
/// Returns `(Option<PipelineCache>, bool /* hit_existing_disk_cache */)`.
pub fn load_or_create_pipeline_cache(
    device: &wgpu::Device,
    cache_file: &Path,
) -> (Option<wgpu::PipelineCache>, bool) {
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return (None, false);
    }

    let existing_bytes = fs::read(cache_file).ok();
    let hit_disk = existing_bytes.as_ref().is_some_and(|b| !b.is_empty());

    // SAFETY: `fallback: true` instructs `wgpu` / Vulkan driver to safely discard mismatched or
    // corrupted cache blobs and rebuild cleanly without undefined behavior.
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("onetext_pipeline_cache"),
            data: existing_bytes.as_deref(),
            fallback: true,
        })
    };

    (Some(cache), hit_disk)
}

/// Atomically persists compiled `wgpu::PipelineCache` data to disk on a detached background thread.
///
/// Called *after* First Paint so disk writes add `0ms` to cold-start TTFF.
pub fn persist_pipeline_cache_async(cache: &wgpu::PipelineCache, target_path: PathBuf) {
    let Some(bytes) = cache.get_data() else {
        return;
    };
    if bytes.is_empty() {
        return;
    }

    std::thread::spawn(move || {
        if let Some(parent) = target_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp_path = target_path.with_extension(format!("tmp.{}", std::process::id()));
        if fs::write(&tmp_path, &bytes).is_ok() {
            let _ = fs::rename(&tmp_path, &target_path);
        }
    });
}
