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
    let lower_name = file_name.to_ascii_lowercase();
    if matches!(
        file_name,
        "Cargo.lock"
            | "Dockerfile"
            | "Makefile"
            | "CMakeLists.txt"
            | "Jenkinsfile"
            | "Vagrantfile"
            | "Brewfile"
            | ".gitignore"
            | ".gitattributes"
            | ".editorconfig"
            | ".npmrc"
            | ".yarnrc"
            | ".env"
            | "pom.xml"
            | "settings.xml"
    ) || lower_name.starts_with(".env.")
    {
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
        "svg" | "toml" | "json" | "jsonc" | "json5" | "hjson" | "yaml" | "yml" | "ini" | "cfg"
        | "conf" | "env" | "properties" | "lock" | "plist" | "xml" | "xhtml" | "jsp" | "ftl"
        | "hcl" | "tf" | "tfvars" | "nix" | "graphql" | "gql" | "proto" | "cmake" | "mk"
        | "gradle" | "csv" | "tsv" | "log" | "arb" => FileIconKind::Config,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "c" | "h" | "cpp" | "hpp"
        | "cc" | "java" | "kt" | "kts" | "groovy" | "scala" | "dart" | "cs" | "fs" | "swift"
        | "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" | "sql" | "css" | "scss"
        | "less" | "html" | "htm" | "vue" | "svelte" | "wgsl" | "glsl" | "lua" | "rb" | "php"
        | "zig" | "ex" | "exs" | "erl" | "hs" | "ml" | "r" | "m" | "mm" | "v" | "sv" | "vhdl" => {
            FileIconKind::Code
        }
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

/// Decodes raw text file bytes into UTF-8 with automatic encoding detection:
/// UTF-8 BOM, UTF-16 LE/BE BOM, strict UTF-8, GB18030/GBK/GB2312, Big5, Shift-JIS,
/// lossy UTF-8 (when mostly valid UTF-8), and Windows-1252 fallback.
pub fn decode_bytes_to_utf8(bytes: &[u8]) -> (String, &'static str) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF])
        && let Ok(s) = std::str::from_utf8(rest)
    {
        return (s.to_string(), "UTF-8 BOM");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(rest);
        return (cow.into_owned(), "UTF-16 LE");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(rest);
        return (cow.into_owned(), "UTF-16 BE");
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), "UTF-8");
    }
    let (gb_cow, _, gb_err) = encoding_rs::GB18030.decode(bytes);
    if !gb_err {
        return (gb_cow.into_owned(), "GB18030");
    }
    let (b5_cow, _, b5_err) = encoding_rs::BIG5.decode(bytes);
    if !b5_err {
        return (b5_cow.into_owned(), "Big5");
    }
    let (sj_cow, _, sj_err) = encoding_rs::SHIFT_JIS.decode(bytes);
    if !sj_err {
        return (sj_cow.into_owned(), "Shift-JIS");
    }
    let lossy = String::from_utf8_lossy(bytes);
    let repl_count = lossy.chars().take(1024).filter(|&c| c == '\u{FFFD}').count();
    if repl_count <= 4 {
        return (lossy.into_owned(), "UTF-8 (lossy)");
    }
    let (w_cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    (w_cow.into_owned(), "Windows-1252")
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

    // UTF-16 LE/BE and UTF-8 BOM are valid text encodings (UTF-16 naturally contains NUL bytes)
    if head.starts_with(&[0xFF, 0xFE])
        || head.starts_with(&[0xFE, 0xFF])
        || head.starts_with(&[0xEF, 0xBB, 0xBF])
    {
        return Ok(FileOpenDisposition::EditableText);
    }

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

    // Non-UTF-8 text files (GB18030/GBK/Big5/Shift-JIS/Windows-1252) are transparently decoded
    // by `Document::open_file` via `decode_bytes_to_utf8` instead of being blocked here.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_and_decodes_multilingual_yaml_and_rejects_binaries() {
        let tmp = std::env::temp_dir().join(format!("onetext_inspect_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // 1. UTF-8 YAML
        let p_utf8 = tmp.join("app.yaml");
        fs::write(&p_utf8, "server:\n  port: 8080 # 服务端口\n").unwrap();
        assert_eq!(inspect_file_for_open(&p_utf8).unwrap(), FileOpenDisposition::EditableText);
        assert_eq!(classify_file_icon(&p_utf8), FileIconKind::Config);

        // 2. UTF-8 BOM YAML
        let p_bom = tmp.join("bom.yml");
        let mut bom_bytes = vec![0xEF, 0xBB, 0xBF];
        bom_bytes.extend_from_slice("name: 测试\n".as_bytes());
        fs::write(&p_bom, &bom_bytes).unwrap();
        assert_eq!(inspect_file_for_open(&p_bom).unwrap(), FileOpenDisposition::EditableText);
        let (decoded, enc) = decode_bytes_to_utf8(&bom_bytes);
        assert_eq!(enc, "UTF-8 BOM");
        assert_eq!(decoded, "name: 测试\n");

        // 3. GB18030/GBK YAML (Chinese comments)
        let p_gbk = tmp.join("gbk.yaml");
        let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("title: 中文配置\nport: 9000\n");
        fs::write(&p_gbk, &*gbk_bytes).unwrap();
        assert_eq!(inspect_file_for_open(&p_gbk).unwrap(), FileOpenDisposition::EditableText);
        let (decoded, enc) = decode_bytes_to_utf8(&gbk_bytes);
        assert_eq!(enc, "GB18030");
        assert_eq!(decoded, "title: 中文配置\nport: 9000\n");

        // 4. UTF-16 LE BOM YAML (contains NUL bytes!)
        let p_u16 = tmp.join("utf16.yaml");
        let mut u16_bytes = vec![0xFF, 0xFE];
        for unit in "key: 配置\n".encode_utf16() {
            u16_bytes.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(&p_u16, &u16_bytes).unwrap();
        assert_eq!(inspect_file_for_open(&p_u16).unwrap(), FileOpenDisposition::EditableText);
        let (decoded, enc) = decode_bytes_to_utf8(&u16_bytes);
        assert_eq!(enc, "UTF-16 LE");
        assert_eq!(decoded, "key: 配置\n");

        // 5. Real binary files remain blocked by default
        let p_elf = tmp.join("prog");
        fs::write(&p_elf, b"\x7FELF\x02\x01\x01\x00\x00\x00").unwrap();
        assert!(matches!(
            inspect_file_for_open(&p_elf).unwrap(),
            FileOpenDisposition::UnsupportedNotice { .. }
        ));

        let p_zip = tmp.join("archive.dat");
        fs::write(&p_zip, b"PK\x03\x04\x14\x00\x00\x00").unwrap();
        assert!(matches!(
            inspect_file_for_open(&p_zip).unwrap(),
            FileOpenDisposition::UnsupportedNotice { .. }
        ));

        let p_nul = tmp.join("raw.dat");
        fs::write(&p_nul, b"abc\x00def").unwrap();
        assert!(matches!(
            inspect_file_for_open(&p_nul).unwrap(),
            FileOpenDisposition::UnsupportedNotice { .. }
        ));

        let _ = fs::remove_dir_all(&tmp);
    }
}
