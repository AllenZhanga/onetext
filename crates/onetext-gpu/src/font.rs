use std::fs::{self, File};
use std::path::{Path, PathBuf};

use memmap2::Mmap;
use swash::FontRef;

/// Logical font family role used across Code (`Mono`) and UI / Live Markdown (`Sans`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontFamily {
    #[default]
    Mono,
    Sans,
}

/// Physical pixel metrics for a font face at a specific pixel size.
#[derive(Clone, Copy, Debug)]
pub struct FontMetrics {
    pub font_size_px: f32,
    pub cell_width_px: f32,
    pub line_height_px: f32,
    pub ascent_px: f32,
    pub descent_px: f32,
}

struct MappedFont {
    mmap: Mmap,
    face_index: usize,
}

impl MappedFont {
    fn open(path: &Path, face_index: usize) -> Option<Self> {
        let file = File::open(path).ok()?;
        // SAFETY: System font files are read-only immutable assets.
        let mmap = unsafe { Mmap::map(&file).ok()? };
        FontRef::from_index(&mmap, face_index)?;
        Some(Self { mmap, face_index })
    }

    #[inline]
    fn as_ref(&self) -> FontRef<'_> {
        FontRef::from_index(&self.mmap, self.face_index)
            .expect("validated FontRef index during open")
    }
}

/// Fast `mmap`-backed font set with disk-cached font path index (`< 0.2ms` cold start)
/// and on-demand lazy Sans / CJK / Emoji fallback mapping.
pub struct FontSet {
    primary_mono: MappedFont,
    sans_path: Option<(PathBuf, usize)>,
    sans_loaded: Option<MappedFont>,
    cjk_path: Option<(PathBuf, usize)>,
    cjk_loaded: Option<MappedFont>,
    emoji_path: Option<(PathBuf, usize)>,
    emoji_loaded: Option<MappedFont>,
}

impl FontSet {
    /// Loads the primary monospace font via disk-cached index + `mmap`, deferring Sans/CJK/Emoji `mmap` until needed.
    pub fn load_cached(cache_dir: &Path) -> Result<Self, String> {
        let index_path = cache_dir.join("font_index_v2.txt");
        if let Some(loaded) = Self::try_from_index_file(&index_path) {
            return Ok(loaded);
        }

        let mono_spec = discover_primary_mono_font()
            .ok_or_else(|| "No usable system monospace TrueType/OpenType font found".to_string())?;
        let sans_spec = discover_primary_sans_font();
        let cjk_spec = discover_cjk_fallback_font();
        let emoji_spec = discover_emoji_fallback_font();

        let primary_mono = MappedFont::open(&mono_spec.0, mono_spec.1)
            .ok_or_else(|| format!("Failed to mmap primary font {:?}", mono_spec.0))?;

        let _ = fs::create_dir_all(cache_dir);
        let mut cache_contents = format!("mono\t{}\t{}\n", mono_spec.0.display(), mono_spec.1);
        if let Some((ref p, idx)) = sans_spec {
            cache_contents.push_str(&format!("sans\t{}\t{idx}\n", p.display()));
        }
        if let Some((ref p, idx)) = cjk_spec {
            cache_contents.push_str(&format!("cjk\t{}\t{idx}\n", p.display()));
        }
        if let Some((ref p, idx)) = emoji_spec {
            cache_contents.push_str(&format!("emoji\t{}\t{idx}\n", p.display()));
        }
        let _ = fs::write(&index_path, cache_contents);

        Ok(Self {
            primary_mono,
            sans_path: sans_spec,
            sans_loaded: None,
            cjk_path: cjk_spec,
            cjk_loaded: None,
            emoji_path: emoji_spec,
            emoji_loaded: None,
        })
    }

    fn try_from_index_file(index_path: &Path) -> Option<Self> {
        let text = fs::read_to_string(index_path).ok()?;
        let mut mono = None;
        let mut sans = None;
        let mut cjk = None;
        let mut emoji = None;

        for line in text.lines() {
            let mut parts = line.splitn(3, '\t');
            let role = parts.next()?;
            let path = PathBuf::from(parts.next()?);
            let idx: usize = parts.next()?.parse().ok()?;
            match role {
                "mono" => mono = Some((path, idx)),
                "sans" if path.exists() => sans = Some((path, idx)),
                "cjk" if path.exists() => cjk = Some((path, idx)),
                "emoji" if path.exists() => emoji = Some((path, idx)),
                _ => {}
            }
        }

        let (mono_path, mono_idx) = mono?;
        let primary_mono = MappedFont::open(&mono_path, mono_idx)?;
        Some(Self {
            primary_mono,
            sans_path: sans,
            sans_loaded: None,
            cjk_path: cjk,
            cjk_loaded: None,
            emoji_path: emoji,
            emoji_loaded: None,
        })
    }

    #[inline]
    pub fn primary_ref(&self) -> FontRef<'_> {
        self.primary_mono.as_ref()
    }

    pub fn sans_ref(&mut self) -> FontRef<'_> {
        if self.sans_loaded.is_none()
            && let Some((ref path, idx)) = self.sans_path
        {
            self.sans_loaded = MappedFont::open(path, idx);
        }
        self.sans_loaded
            .as_ref()
            .map_or_else(|| self.primary_mono.as_ref(), MappedFont::as_ref)
    }

    pub fn cjk_ref(&mut self) -> Option<FontRef<'_>> {
        if self.cjk_loaded.is_none()
            && let Some((ref path, idx)) = self.cjk_path
        {
            self.cjk_loaded = MappedFont::open(path, idx);
        }
        self.cjk_loaded.as_ref().map(MappedFont::as_ref)
    }

    pub fn emoji_ref(&mut self) -> Option<FontRef<'_>> {
        if self.emoji_loaded.is_none()
            && let Some((ref path, idx)) = self.emoji_path
        {
            self.emoji_loaded = MappedFont::open(path, idx);
        }
        self.emoji_loaded.as_ref().map(MappedFont::as_ref)
    }

    /// Computes crisp pixel-snapped monospace cell metrics for `font_size_px`.
    pub fn metrics(&self, font_size_px: f32) -> FontMetrics {
        let font = self.primary_ref();
        metrics_for_face(font, font_size_px)
    }

    /// Computes metrics for `family` at `font_size_px`.
    pub fn family_metrics(&mut self, family: FontFamily, font_size_px: f32) -> FontMetrics {
        let font = match family {
            FontFamily::Mono => self.primary_ref(),
            FontFamily::Sans => self.sans_ref(),
        };
        metrics_for_face(font, font_size_px)
    }
}

fn metrics_for_face(font: FontRef<'_>, font_size_px: f32) -> FontMetrics {
    let m = font.metrics(&[]).scale(font_size_px);
    let gm = font.glyph_metrics(&[]).scale(font_size_px);
    let zero_gid = font.charmap().map('0');
    let raw_advance = if zero_gid != 0 {
        gm.advance_width(zero_gid)
    } else {
        font_size_px * 0.6
    };
    let cell_width_px = raw_advance.max(1.0);
    let ascent_px = m.ascent.ceil();
    let descent_px = m.descent.ceil();
    let natural_height = (ascent_px + descent_px + m.leading.max(0.0)).ceil();
    let line_height_px = natural_height.max((font_size_px * 1.42).round());

    FontMetrics {
        font_size_px,
        cell_width_px,
        line_height_px,
        ascent_px,
        descent_px,
    }
}

fn discover_primary_mono_font() -> Option<(PathBuf, usize)> {
    const KNOWN_MONO: &[&str] = &[
        "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf",
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Menlo.ttc",
        "/System/Library/Fonts/Monaco.ttf",
        "/System/Library/Fonts/Supplemental/Courier New.ttf",
        "/Library/Fonts/SF-Mono-Regular.otf",
        "C:\\Windows\\Fonts\\CascadiaMono.ttf",
        "C:\\Windows\\Fonts\\consola.ttf",
        "C:\\Windows\\Fonts\\cour.ttf",
    ];

    for candidate in KNOWN_MONO {
        let p = Path::new(candidate);
        if p.exists() && MappedFont::open(p, 0).is_some() {
            return Some((p.to_path_buf(), 0));
        }
    }
    scan_font_dirs(&["mono", "consola", "menlo", "courier", "code"])
}

fn discover_primary_sans_font() -> Option<(PathBuf, usize)> {
    const KNOWN_SANS: &[&str] = &[
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
        "/usr/share/fonts/cantarell/Cantarell-VF.otf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
        "/System/Library/Fonts/HelveticaNeue.ttc",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    ];

    for candidate in KNOWN_SANS {
        let p = Path::new(candidate);
        if p.exists() && MappedFont::open(p, 0).is_some() {
            return Some((p.to_path_buf(), 0));
        }
    }
    None
}

fn discover_cjk_fallback_font() -> Option<(PathBuf, usize)> {
    const KNOWN_CJK: &[&str] = &[
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Light.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Medium.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
    ];

    for candidate in KNOWN_CJK {
        let p = Path::new(candidate);
        if p.exists() && MappedFont::open(p, 0).is_some() {
            return Some((p.to_path_buf(), 0));
        }
    }
    scan_font_dirs(&["cjk", "pingfang", "yahei", "hei", "sc"])
}

fn discover_emoji_fallback_font() -> Option<(PathBuf, usize)> {
    const KNOWN_EMOJI: &[&str] = &[
        "/usr/share/fonts/noto/NotoColorEmoji.ttf",
        "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
        "/System/Library/Fonts/Apple Color Emoji.ttc",
        "C:\\Windows\\Fonts\\seguiemj.ttf",
    ];

    for candidate in KNOWN_EMOJI {
        let p = Path::new(candidate);
        if p.exists() && MappedFont::open(p, 0).is_some() {
            return Some((p.to_path_buf(), 0));
        }
    }
    None
}

fn scan_font_dirs(keywords: &[&str]) -> Option<(PathBuf, usize)> {
    let roots = [
        "/usr/share/fonts",
        "/usr/local/share/fonts",
        "/System/Library/Fonts",
        "C:\\Windows\\Fonts",
    ];

    for root in roots {
        let root_path = Path::new(root);
        if !root_path.is_dir() {
            continue;
        }
        if let Some(found) = scan_dir_bounded(root_path, keywords, 2) {
            return Some((found, 0));
        }
    }
    None
}

fn scan_dir_bounded(dir: &Path, keywords: &[&str], depth: u8) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && depth > 0 {
            if let Some(found) = scan_dir_bounded(&path, keywords, depth - 1) {
                return Some(found);
            }
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            let lower = stem.to_ascii_lowercase();
            if keywords.iter().any(|k| lower.contains(k)) && MappedFont::open(&path, 0).is_some() {
                return Some(path);
            }
        }
    }
    None
}
