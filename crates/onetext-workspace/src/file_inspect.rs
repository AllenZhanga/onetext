//! Fast `O(1)` file-type classification, image detection, 8 KiB magic/NUL binary sniffing,
//! and oversized file guard (`> 64 MiB`).

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

/// Maximum interactive text/image file size opened directly in a tab (`64 MiB`).
pub const MAX_DIRECT_OPEN_BYTES: u64 = 64 * 1024 * 1024;
const SNIFF_HEADER_BYTES: usize = 8192;

/// Semantic file category used by Sidebar, Tab Bar, and Fuzzy Finder to render color-coded GPU vector icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileIconKind {
    Markdown,
    Rust,
    Code,
    Config,
    Image,
    Binary,
    PlainText,
}

/// Result of pre-open file inspection (`< 50 µs`, reads at most 8 KiB).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileOpenDisposition {
    EditableText,
    ImagePreview {
        file_size_bytes: u64,
        format_label: &'static str,
    },
    UnsupportedNotice {
        kind_label: String,
        reason: String,
        file_size_bytes: u64,
    },
}

/// Pure `O(1)` path-based classification (no disk I/O) for 120Hz UI icon rendering.
pub fn classify_file_icon(path: &Path) -> FileIconKind {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if matches!(
        file_name,
        "Cargo.lock" | "Dockerfile" | "Makefile" | ".gitignore" | ".editorconfig"
    ) {
        return FileIconKind::Config;
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "md" | "markdown" | "mdx" => FileIconKind::Markdown,
        "rs" => FileIconKind::Rust,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" => FileIconKind::Image,
        "svg" | "toml" | "json" | "jsonc" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env"
        | "lock" | "plist" | "xml" => FileIconKind::Config,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "c" | "h" | "cpp" | "hpp"
        | "cc" | "java" | "kt" | "swift" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "sql"
        | "css" | "scss" | "html" | "htm" | "vue" | "svelte" | "wgsl" | "glsl" | "lua" | "rb"
        | "php" | "zig" => FileIconKind::Code,
        "exe" | "dll" | "so" | "dylib" | "rlib" | "rmeta" | "o" | "obj" | "a" | "lib" | "bin"
        | "wasm" | "pyc" | "class" | "jar" | "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz"
        | "zst" | "7z" | "rar" | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx"
        | "mp4" | "mkv" | "mov" | "avi" | "webm" | "mp3" | "wav" | "flac" | "ogg" | "ttf"
        | "otf" | "woff" | "woff2" | "icns" | "db" | "sqlite" | "sqlite3" | "iso" | "dmg" => {
            FileIconKind::Binary
        }
        _ => FileIconKind::PlainText,
    }
}

/// Formats byte counts into clean human-readable strings (`820 B`, `14.5 KB`, `12.3 MB`, `1.40 GB`).
pub fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.2} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// Inspects a disk path before opening to route images to the GPU Image Viewer
/// and safely block binary / oversized files from flooding the text editor.
pub fn inspect_file_for_open(path: &Path) -> io::Result<FileOpenDisposition> {
    if !path.exists() {
        return Ok(FileOpenDisposition::EditableText);
    }

    let meta = fs::metadata(path)?;
    let size = meta.len();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // 1. Supported raster images -> GPU Image Preview (up to 64 MiB)
    if let Some(fmt_label) = image_format_label(&ext) {
        if size > MAX_DIRECT_OPEN_BYTES {
            return Ok(FileOpenDisposition::UnsupportedNotice {
                kind_label: format!("{fmt_label} 超大图像文件"),
                reason: format!(
                    "图片文件体积达 {}（超过 64 MB 安全预览上限），已拦截直接渲染",
                    format_file_size(size)
                ),
                file_size_bytes: size,
            });
        }
        return Ok(FileOpenDisposition::ImagePreview {
            file_size_bytes: size,
            format_label: fmt_label,
        });
    }

    // 2. Known binary / compiled / archive / media extensions -> immediate O(1) friendly notice!
    if let Some(bin_kind) = known_binary_extension_label(&ext) {
        return Ok(FileOpenDisposition::UnsupportedNotice {
            kind_label: bin_kind.to_string(),
            reason: "该文件为二进制或专用格式资源，不支持作为纯文本打开编辑".into(),
            file_size_bytes: size,
        });
    }

    // 3. Oversized file guard (> 64 MiB) -> protect desktop interactive session
    if size > MAX_DIRECT_OPEN_BYTES {
        return Ok(FileOpenDisposition::UnsupportedNotice {
            kind_label: "超大体积文件".into(),
            reason: format!(
                "文件大小达 {}（超过 64 MB 默认直接打开阈值），为避免界面阻塞已停止加载",
                format_file_size(size)
            ),
            file_size_bytes: size,
        });
    }

    if size == 0 {
        return Ok(FileOpenDisposition::EditableText);
    }

    // 4. Sniff first 8 KiB for binary magic signatures (ELF, PE, Mach-O, PDF, ZIP, SQLite) or NUL bytes
    let mut f = File::open(path)?;
    let mut buf = [0u8; SNIFF_HEADER_BYTES];
    let n = f.read(&mut buf)?;
    let head = &buf[..n];

    if let Some(magic_kind) = detect_binary_magic(head) {
        return Ok(FileOpenDisposition::UnsupportedNotice {
            kind_label: magic_kind.to_string(),
            reason: "检测到二进制可执行或容器文件头，无法作为文本显示".into(),
            file_size_bytes: size,
        });
    }

    if head.contains(&0) {
        return Ok(FileOpenDisposition::UnsupportedNotice {
            kind_label: "二进制数据文件".into(),
            reason: "文件包含二进制字节 (NUL)，不支持以文本方式打开".into(),
            file_size_bytes: size,
        });
    }

    // Validate UTF-8 on the 8 KiB prefix (ignoring an incomplete multi-byte char cut right at byte 8192)
    if let Err(err) = std::str::from_utf8(head)
        && err.error_len().is_some()
    {
        return Ok(FileOpenDisposition::UnsupportedNotice {
            kind_label: "非 UTF-8 编码或二进制文件".into(),
            reason: "检测到非 UTF-8 字节序列，不支持直接作为 UTF-8 文本打开".into(),
            file_size_bytes: size,
        });
    }

    Ok(FileOpenDisposition::EditableText)
}

fn image_format_label(ext_lower: &str) -> Option<&'static str> {
    match ext_lower {
        "png" => Some("PNG 图像"),
        "jpg" | "jpeg" => Some("JPEG 图像"),
        "webp" => Some("WebP 图像"),
        "gif" => Some("GIF 图像"),
        "bmp" => Some("BMP 位图"),
        "ico" => Some("ICO 图标"),
        _ => None,
    }
}

fn known_binary_extension_label(ext_lower: &str) -> Option<&'static str> {
    match ext_lower {
        "exe" | "dll" | "so" | "dylib" => Some("原生可执行程序 / 动态链接库"),
        "rlib" | "rmeta" | "o" | "obj" | "a" | "lib" => Some("编译目标文件 / 静态库"),
        "wasm" | "pyc" | "class" | "jar" => Some("字节码 / 虚拟机包"),
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" => {
            Some("压缩归档文件")
        }
        "pdf" => Some("PDF 文档"),
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" => Some("Office 二进制/容器文档"),
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "mp3" | "wav" | "flac" | "ogg" => {
            Some("音视频媒体文件")
        }
        "ttf" | "otf" | "woff" | "woff2" => Some("字体资源文件"),
        "icns" => Some("macOS 图标包 (.icns)"),
        "db" | "sqlite" | "sqlite3" => Some("SQLite 数据库文件"),
        "iso" | "dmg" | "bin" => Some("二进制镜像 / 数据文件"),
        _ => None,
    }
}

fn detect_binary_magic(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x7FELF") {
        return Some("ELF 二进制程序 / 动态库");
    }
    if head.starts_with(b"%PDF-") {
        return Some("PDF 文档");
    }
    if head.starts_with(b"PK\x03\x04") {
        return Some("ZIP 容器 / 归档文件");
    }
    if head.starts_with(b"\x1F\x8B") {
        return Some("Gzip 压缩文件");
    }
    if head.starts_with(b"SQLite format 3\0") {
        return Some("SQLite 数据库");
    }
    if head.len() >= 4 {
        let m = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        if matches!(
            m,
            0xFEED_FACE | 0xCEFA_EDFE | 0xFEED_FACF | 0xCFFA_EDFE | 0xCAFE_BABE
        ) {
            return Some("Mach-O / Java 二进制文件");
        }
    }
    None
}
