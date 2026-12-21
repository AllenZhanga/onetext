use std::fs::{self, File};
use std::path::{Path, PathBuf};

use memmap2::Mmap;
use swash::{FontRef, NormalizedCoord, StringId, Tag, tag_from_bytes};

const WGHT_TAG: Tag = tag_from_bytes(b"wght");
const OPSZ_TAG: Tag = tag_from_bytes(b"opsz");

/// Computes variable-font normalized coordinates (`wght` + optional `opsz` and named instance axes)
/// so variable fonts like `SFNSMono.ttf` (default Light 295) render at proper Regular (400) or
/// Semibold/Bold weight instead of looking spindly or bloated.
pub(crate) fn compute_variation_coords(
    font: FontRef<'_>,
    bold: bool,
    logical_size: f32,
) -> ([NormalizedCoord; 8], usize, bool) {
    let mut coords = [0i16; 8];
    let vars = font.variations();
    let Some(wght_var) = vars.find_by_tag(WGHT_TAG) else {
        return (coords, 0, false);
    };
    let len = vars.len().min(8);
    if len == 0 {
        return (coords, 0, false);
    }

    let wanted_names: &[&str] = if bold {
        &["semibold", "bold"]
    } else {
        &["regular"]
    };

    let mut matched_instance = false;
    for wanted in wanted_names {
        if let Some(inst) = font.instances().find(|inst| {
            inst.name(Some("en"))
                .or_else(|| inst.name(None))
                .is_some_and(|n| n.chars().collect::<String>().trim().eq_ignore_ascii_case(wanted))
        }) {
            for (slot, c) in coords[..len].iter_mut().zip(inst.normalized_coords()) {
                *slot = c;
            }
            matched_instance = true;
            break;
        }
    }

    if !matched_instance {
        let target_wght = if bold { 620.0f32 } else { 400.0f32 }
            .clamp(wght_var.min_value(), wght_var.max_value());
        if wght_var.index() < len {
            coords[wght_var.index()] = wght_var.normalize(target_wght);
        }
    }

    if let Some(opsz_var) = vars.find_by_tag(OPSZ_TAG)
        && opsz_var.index() < len
    {
        let target_opsz = logical_size.clamp(opsz_var.min_value(), opsz_var.max_value());
        coords[opsz_var.index()] = opsz_var.normalize(target_opsz);
    }

    (coords, len, true)
}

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
/// and on-demand lazy Bold / Sans / CJK / Emoji fallback mapping.
pub struct FontSet {
    primary_mono: MappedFont,
    mono_bold_path: Option<(PathBuf, usize)>,
    mono_bold_loaded: Option<MappedFont>,
    sans_path: Option<(PathBuf, usize)>,
    sans_loaded: Option<MappedFont>,
    sans_bold_path: Option<(PathBuf, usize)>,
    sans_bold_loaded: Option<MappedFont>,
    cjk_path: Option<(PathBuf, usize)>,
    cjk_loaded: Option<MappedFont>,
    cjk_bold_path: Option<(PathBuf, usize)>,
    cjk_bold_loaded: Option<MappedFont>,
    emoji_path: Option<(PathBuf, usize)>,
    emoji_loaded: Option<MappedFont>,
}

impl FontSet {
    /// Loads the primary monospace font via disk-cached index + `mmap`, deferring Bold/Sans/CJK/Emoji `mmap` until needed.
    pub fn load_cached(cache_dir: &Path) -> Result<Self, String> {
        let index_path = cache_dir.join("font_index_v3.txt");
        if let Some(loaded) = Self::try_from_index_file(&index_path) {
            return Ok(loaded);
        }

        let mono_spec = discover_primary_mono_font()
            .ok_or_else(|| "No usable system monospace TrueType/OpenType font found".to_string())?;
        let primary_mono = MappedFont::open(&mono_spec.0, mono_spec.1)
            .ok_or_else(|| format!("Failed to mmap primary font {:?}", mono_spec.0))?;
        let mono_bold_spec = discover_mono_bold_font(primary_mono.as_ref());
        let sans_spec = discover_primary_sans_font();
        let sans_bold_spec = discover_sans_bold_font(sans_spec.as_ref());
        let cjk_spec = discover_cjk_fallback_font();
        let cjk_bold_spec = discover_cjk_bold_font(cjk_spec.as_ref());
        let emoji_spec = discover_emoji_fallback_font();

        let _ = fs::create_dir_all(cache_dir);
        let mut cache_contents = format!("mono\t{}\t{}\n", mono_spec.0.display(), mono_spec.1);
        if let Some((ref p, idx)) = mono_bold_spec {
            cache_contents.push_str(&format!("mono_bold\t{}\t{idx}\n", p.display()));
        }
        if let Some((ref p, idx)) = sans_spec {
            cache_contents.push_str(&format!("sans\t{}\t{idx}\n", p.display()));
        }
        if let Some((ref p, idx)) = sans_bold_spec {
            cache_contents.push_str(&format!("sans_bold\t{}\t{idx}\n", p.display()));
        }
        if let Some((ref p, idx)) = cjk_spec {
            cache_contents.push_str(&format!("cjk\t{}\t{idx}\n", p.display()));
        }
        if let Some((ref p, idx)) = cjk_bold_spec {
            cache_contents.push_str(&format!("cjk_bold\t{}\t{idx}\n", p.display()));
        }
        if let Some((ref p, idx)) = emoji_spec {
            cache_contents.push_str(&format!("emoji\t{}\t{idx}\n", p.display()));
        }
        let _ = fs::write(&index_path, cache_contents);

        Ok(Self {
            primary_mono,
            mono_bold_path: mono_bold_spec,
            mono_bold_loaded: None,
            sans_path: sans_spec,
            sans_loaded: None,
            sans_bold_path: sans_bold_spec,
            sans_bold_loaded: None,
            cjk_path: cjk_spec,
            cjk_loaded: None,
            cjk_bold_path: cjk_bold_spec,
            cjk_bold_loaded: None,
            emoji_path: emoji_spec,
            emoji_loaded: None,
        })
    }

    fn try_from_index_file(index_path: &Path) -> Option<Self> {
        let text = fs::read_to_string(index_path).ok()?;
        let mut mono = None;
        let mut mono_bold = None;
        let mut sans = None;
        let mut sans_bold = None;
        let mut cjk = None;
        let mut cjk_bold = None;
        let mut emoji = None;

        for line in text.lines() {
            let mut parts = line.splitn(3, '\t');
            let role = parts.next()?;
            let path = PathBuf::from(parts.next()?);
            let idx: usize = parts.next()?.parse().ok()?;
            match role {
                "mono" => mono = Some((path, idx)),
                "mono_bold" if path.exists() => mono_bold = Some((path, idx)),
                "sans" if path.exists() => sans = Some((path, idx)),
                "sans_bold" if path.exists() => sans_bold = Some((path, idx)),
                "cjk" if path.exists() => cjk = Some((path, idx)),
                "cjk_bold" if path.exists() => cjk_bold = Some((path, idx)),
                "emoji" if path.exists() => emoji = Some((path, idx)),
                _ => {}
            }
        }

        let (mono_path, mono_idx) = mono?;
        let primary_mono = MappedFont::open(&mono_path, mono_idx)?;
        Some(Self {
            primary_mono,
            mono_bold_path: mono_bold,
            mono_bold_loaded: None,
            sans_path: sans,
            sans_loaded: None,
            sans_bold_path: sans_bold,
            sans_bold_loaded: None,
            cjk_path: cjk,
            cjk_loaded: None,
            cjk_bold_path: cjk_bold,
            cjk_bold_loaded: None,
            emoji_path: emoji,
            emoji_loaded: None,
        })
    }

    #[inline]
    pub fn primary_ref(&self) -> FontRef<'_> {
        self.primary_mono.as_ref()
    }

    pub(crate) fn primary_for_weight(&mut self, bold: bool) -> (FontRef<'_>, bool) {
        if bold {
            if self.mono_bold_loaded.is_none()
                && let Some((ref path, idx)) = self.mono_bold_path
            {
                self.mono_bold_loaded = MappedFont::open(path, idx);
            }
            if let Some(ref f) = self.mono_bold_loaded {
                return (f.as_ref(), true);
            }
        }
        (self.primary_mono.as_ref(), false)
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

    pub(crate) fn sans_for_weight(&mut self, bold: bool) -> (FontRef<'_>, bool) {
        if bold {
            if self.sans_bold_loaded.is_none()
                && let Some((ref path, idx)) = self.sans_bold_path
            {
                self.sans_bold_loaded = MappedFont::open(path, idx);
            }
            if let Some(ref f) = self.sans_bold_loaded {
                return (f.as_ref(), true);
            }
        }
        if self.sans_loaded.is_none()
            && let Some((ref path, idx)) = self.sans_path
        {
            self.sans_loaded = MappedFont::open(path, idx);
        }
        let f = self
            .sans_loaded
            .as_ref()
            .map_or_else(|| self.primary_mono.as_ref(), MappedFont::as_ref);
        (f, false)
    }

    pub fn cjk_ref(&mut self) -> Option<FontRef<'_>> {
        if self.cjk_loaded.is_none()
            && let Some((ref path, idx)) = self.cjk_path
        {
            self.cjk_loaded = MappedFont::open(path, idx);
        }
        self.cjk_loaded.as_ref().map(MappedFont::as_ref)
    }

    pub(crate) fn cjk_for_weight(&mut self, bold: bool) -> Option<(FontRef<'_>, bool)> {
        if bold {
            if self.cjk_bold_loaded.is_none()
                && let Some((ref path, idx)) = self.cjk_bold_path
            {
                self.cjk_bold_loaded = MappedFont::open(path, idx);
            }
            if let Some(ref f) = self.cjk_bold_loaded {
                return Some((f.as_ref(), true));
            }
        }
        self.cjk_ref().map(|f| (f, false))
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
    let (coords, len, _) = compute_variation_coords(font, false, font_size_px);
    let m = font.metrics(&coords[..len]).scale(font_size_px);
    let gm = font.glyph_metrics(&coords[..len]).scale(font_size_px);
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

fn has_wght_axis(font: FontRef<'_>) -> bool {
    font.variations().find_by_tag(WGHT_TAG).is_some()
}

fn select_ttc_face(
    path: &Path,
    prefer_all: &[&str],
    prefer_any: &[&str],
    avoid: &[&str],
) -> Option<usize> {
    let file = File::open(path).ok()?;
    // SAFETY: System font files are read-only immutable assets.
    let mmap = unsafe { Mmap::map(&file).ok()? };
    for idx in 0..64usize {
        let Some(face) = FontRef::from_index(&mmap, idx) else {
            break;
        };
        let mut combined = String::new();
        for s in face.localized_strings() {
            if matches!(
                s.id(),
                StringId::Full | StringId::Family | StringId::SubFamily | StringId::PostScript
            ) {
                let text: String = s.chars().collect();
                combined.push(' ');
                combined.push_str(&text.to_ascii_lowercase());
            }
        }
        if avoid.iter().any(|bad| combined.contains(bad)) {
            continue;
        }
        let all_ok = prefer_all.iter().all(|tok| combined.contains(tok));
        let any_ok = prefer_any.is_empty() || prefer_any.iter().any(|tok| combined.contains(tok));
        if all_ok && any_ok {
            return Some(idx);
        }
    }
    None
}

fn discover_macos_asset_pingfang() -> Option<PathBuf> {
    let assets_root = Path::new("/System/Library/AssetsV2");
    if !assets_root.is_dir() {
        return None;
    }
    let mut font_dirs: Vec<PathBuf> = fs::read_dir(assets_root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("com_apple_MobileAsset_Font"))
        })
        .collect();
    // Prefer newest MobileAsset catalog (e.g. Font8 over Font7).
    font_dirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    for catalog in font_dirs {
        let Ok(entries) = fs::read_dir(&catalog) else {
            continue;
        };
        for entry in entries.flatten() {
            let candidate = entry.path().join("AssetData/PingFang.ttc");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn discover_mono_bold_font(primary_mono: FontRef<'_>) -> Option<(PathBuf, usize)> {
    if has_wght_axis(primary_mono) {
        return None;
    }
    const KNOWN_MONO_BOLD: &[(&str, &[&str], &[&str])] = &[
        ("/usr/share/fonts/TTF/JetBrainsMono-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/Adwaita/AdwaitaMono-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/liberation/LiberationMono-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/noto/NotoSansMono-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/truetype/liberation/LiberationMono-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/truetype/ubuntu/UbuntuMono-B.ttf", &[], &[]),
        ("/System/Library/Fonts/Menlo.ttc", &["bold"], &[]),
        ("C:\\Windows\\Fonts\\consolab.ttf", &[], &[]),
    ];
    for &(candidate, prefer_all, prefer_any) in KNOWN_MONO_BOLD {
        let p = Path::new(candidate);
        if !p.exists() {
            continue;
        }
        let idx = if prefer_all.is_empty() && prefer_any.is_empty() {
            0
        } else {
            select_ttc_face(p, prefer_all, prefer_any, &["italic", "oblique"]).unwrap_or(0)
        };
        if MappedFont::open(p, idx).is_some() {
            return Some((p.to_path_buf(), idx));
        }
    }
    None
}

fn discover_sans_bold_font(sans_spec: Option<&(PathBuf, usize)>) -> Option<(PathBuf, usize)> {
    if let Some((path, idx)) = sans_spec
        && let Some(face) = MappedFont::open(path, *idx)
        && has_wght_axis(face.as_ref())
    {
        return None;
    }
    const KNOWN_SANS_BOLD: &[(&str, &[&str], &[&str])] = &[
        ("/usr/share/fonts/noto/NotoSans-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/Adwaita/AdwaitaSans-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/TTF/DejaVuSans-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/liberation/LiberationSans-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", &[], &[]),
        ("/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf", &[], &[]),
        ("/System/Library/Fonts/HelveticaNeue.ttc", &["bold"], &[]),
        ("/System/Library/Fonts/Helvetica.ttc", &["bold"], &[]),
        ("C:\\Windows\\Fonts\\segoeuib.ttf", &[], &[]),
        ("C:\\Windows\\Fonts\\arialbd.ttf", &[], &[]),
    ];
    for &(candidate, prefer_all, prefer_any) in KNOWN_SANS_BOLD {
        let p = Path::new(candidate);
        if !p.exists() {
            continue;
        }
        let idx = if prefer_all.is_empty() && prefer_any.is_empty() {
            0
        } else {
            select_ttc_face(p, prefer_all, prefer_any, &["italic", "oblique"]).unwrap_or(0)
        };
        if MappedFont::open(p, idx).is_some() {
            return Some((p.to_path_buf(), idx));
        }
    }
    None
}

fn discover_cjk_fallback_font() -> Option<(PathBuf, usize)> {
    const LINUX_CJK: &[&str] = &[
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Light.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
    ];
    for candidate in LINUX_CJK {
        let p = Path::new(candidate);
        if p.exists() {
            let idx = select_ttc_face(p, &["sc"], &[], &[]).unwrap_or(0);
            if MappedFont::open(p, idx).is_some() {
                return Some((p.to_path_buf(), idx));
            }
        }
    }

    // macOS native PingFang SC (system path, MobileAsset catalog, then reserved variable PingFangUI)
    let mac_pingfang = Path::new("/System/Library/Fonts/PingFang.ttc");
    if mac_pingfang.exists() {
        let idx = select_ttc_face(mac_pingfang, &["pingfang sc", "regular"], &[], &[])
            .or_else(|| select_ttc_face(mac_pingfang, &["pingfang sc"], &[], &[]))
            .unwrap_or(0);
        if MappedFont::open(mac_pingfang, idx).is_some() {
            return Some((mac_pingfang.to_path_buf(), idx));
        }
    }
    if let Some(asset_pf) = discover_macos_asset_pingfang() {
        let idx = select_ttc_face(&asset_pf, &["pingfang sc", "regular"], &[], &[])
            .or_else(|| select_ttc_face(&asset_pf, &["pingfang sc"], &[], &[]))
            .unwrap_or(0);
        if MappedFont::open(&asset_pf, idx).is_some() {
            return Some((asset_pf, idx));
        }
    }
    let mac_pf_ui = Path::new(
        "/System/Library/PrivateFrameworks/FontServices.framework/Versions/A/Resources/Reserved/PingFangUI.ttc",
    );
    if mac_pf_ui.exists() {
        let idx = select_ttc_face(mac_pf_ui, &[".pingfang sc"], &[], &[])
            .or_else(|| select_ttc_face(mac_pf_ui, &["pingfang", "sc"], &[], &[]))
            .unwrap_or(0);
        if MappedFont::open(mac_pf_ui, idx).is_some() {
            return Some((mac_pf_ui.to_path_buf(), idx));
        }
    }

    const FALLBACK_CJK: &[(&str, &[&str])] = &[
        ("/System/Library/Fonts/Hiragino Sans GB.ttc", &["w3"]),
        ("/System/Library/Fonts/STHeiti Medium.ttc", &["heiti sc"]),
        ("/System/Library/Fonts/STHeiti Light.ttc", &["heiti sc"]),
        ("C:\\Windows\\Fonts\\msyh.ttc", &[]),
        ("C:\\Windows\\Fonts\\msyh.ttf", &[]),
        ("C:\\Windows\\Fonts\\simhei.ttf", &[]),
    ];
    for &(candidate, prefer_all) in FALLBACK_CJK {
        let p = Path::new(candidate);
        if p.exists() {
            let idx = if prefer_all.is_empty() {
                0
            } else {
                select_ttc_face(p, prefer_all, &[], &[]).unwrap_or(0)
            };
            if MappedFont::open(p, idx).is_some() {
                return Some((p.to_path_buf(), idx));
            }
        }
    }
    scan_font_dirs(&["cjk", "pingfang", "yahei", "hei", "sc"])
}

fn discover_cjk_bold_font(cjk_spec: Option<&(PathBuf, usize)>) -> Option<(PathBuf, usize)> {
    if let Some((path, idx)) = cjk_spec
        && let Some(face) = MappedFont::open(path, *idx)
        && has_wght_axis(face.as_ref())
    {
        return None;
    }

    // If the selected regular CJK font is a static TTC with a companion bold face (PingFang / Hiragino)
    if let Some((path, _)) = cjk_spec {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name == "pingfang.ttc"
            && let Some(bold_idx) = select_ttc_face(
                path,
                &["pingfang sc"],
                &["semibold", "medium", "bold"],
                &[],
            )
            && MappedFont::open(path, bold_idx).is_some()
        {
            return Some((path.clone(), bold_idx));
        }
        if name.contains("hiragino")
            && let Some(bold_idx) = select_ttc_face(path, &["w6"], &[], &[])
            && MappedFont::open(path, bold_idx).is_some()
        {
            return Some((path.clone(), bold_idx));
        }
    }

    const KNOWN_CJK_BOLD: &[(&str, &[&str])] = &[
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", &["sc"]),
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", &["sc"]),
        ("C:\\Windows\\Fonts\\msyhbd.ttc", &[]),
        ("C:\\Windows\\Fonts\\msyhbd.ttf", &[]),
    ];
    for &(candidate, prefer_all) in KNOWN_CJK_BOLD {
        let p = Path::new(candidate);
        if p.exists() {
            let idx = if prefer_all.is_empty() {
                0
            } else {
                select_ttc_face(p, prefer_all, &[], &[]).unwrap_or(0)
            };
            if MappedFont::open(p, idx).is_some() {
                return Some((p.to_path_buf(), idx));
            }
        }
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_discovery_resolves_cjk_and_variable_weights() {
        let tmp = std::env::temp_dir().join(format!("onetext_font_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let mut fonts = FontSet::load_cached(&tmp).expect("FontSet::load_cached should succeed");
        let _ = fs::remove_dir_all(&tmp);

        #[cfg(target_os = "macos")]
        {
            if let Some((ref cjk_path, _)) = fonts.cjk_path {
                let name = cjk_path.to_string_lossy().to_ascii_lowercase();
                assert!(
                    name.contains("pingfang"),
                    "expected PingFang on macOS, got {cjk_path:?}"
                );
                assert!(!name.contains("stheiti"), "should not fall back to STHeiti");
            }
            let (mono_face, _) = fonts.primary_for_weight(false);
            let (r_coords, r_len, has_var) = compute_variation_coords(mono_face, false, 15.0);
            if has_var {
                let (b_coords, b_len, _) = compute_variation_coords(mono_face, true, 15.0);
                assert!(r_len > 0 && r_len == b_len);
                assert_ne!(
                    &r_coords[..r_len],
                    &b_coords[..b_len],
                    "Regular and Bold variation coords should differ"
                );
            }
            let (sans_face, _) = fonts.sans_for_weight(false);
            let (sr_coords, sr_len, s_has_var) = compute_variation_coords(sans_face, false, 15.0);
            if s_has_var {
                let (sb_coords, sb_len, _) = compute_variation_coords(sans_face, true, 15.0);
                assert!(sr_len > 0 && sr_len == sb_len);
                assert_ne!(&sr_coords[..sr_len], &sb_coords[..sb_len]);
            }
        }
    }
}
