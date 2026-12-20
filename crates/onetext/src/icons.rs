//! 100% GPU SDF / Geometric Vector Icon Library (`0%` missing-glyph tofu across Linux, SpinelOS, macOS, Windows).
//!
//! Every icon is composed from hardware anti-aliased `QuadInstance` rounded rectangles and rings,
//! scaling crisply at any HiDPI factor without relying on system symbol fonts.

use onetext_gpu::{QuadInstance, RenderLayer, Rgba};
use onetext_workspace::{ActivityIconId, FileIconKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorIcon {
    ChevronDown,
    ChevronRight,
    SidebarPanel,
    RightDockPanel,
    ExplorerFiles,
    Search,
    Maven,
    Layers,
    Terminal,
    Extensions,
    Plus,
    NewFile,
    FolderPlus,
    Sliders,
    SplitColumns,
    ProjectFolder,
    FolderOpen,
    FolderClosed,
    FileType(FileIconKind),
    Close,
    MoreDots,
    Edit,
    Trash,
    Copy,
    Warning,
}

impl VectorIcon {
    #[inline]
    pub const fn from_activity(id: ActivityIconId) -> Self {
        match id {
            ActivityIconId::Explorer => Self::ExplorerFiles,
            ActivityIconId::Search => Self::Search,
            ActivityIconId::Maven => Self::Maven,
            ActivityIconId::Layers => Self::Layers,
            ActivityIconId::Terminal => Self::Terminal,
            ActivityIconId::Extensions => Self::Extensions,
        }
    }
}

/// Renders a crisp vector icon inside `(x, y, size, size)`.
pub fn draw_icon(
    layer: &mut RenderLayer,
    icon: VectorIcon,
    x: f32,
    y: f32,
    size: f32,
    color: Rgba,
) {
    let s = size.max(10.0);
    match icon {
        VectorIcon::ChevronDown => {
            // Crisp stepped V-chevron pointing down
            let cy = (y + s * 0.38).round();
            let cx = (x + s * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                cx - 3.5,
                cy,
                2.2,
                2.0,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                cx + 1.3,
                cy,
                2.2,
                2.0,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                cx - 2.2,
                cy + 1.5,
                4.4,
                1.9,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                cx - 1.0,
                cy + 3.0,
                2.0,
                1.8,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::ChevronRight => {
            // Crisp stepped chevron pointing right
            let cx = (x + s * 0.36).round();
            let cy = (y + s * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                cx,
                cy - 3.5,
                2.0,
                2.2,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                cx,
                cy + 1.3,
                2.0,
                2.2,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                cx + 1.5,
                cy - 2.2,
                1.9,
                4.4,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                cx + 3.0,
                cy - 1.0,
                1.8,
                2.0,
                0.9,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::SidebarPanel => {
            // Clean dual-panel sidebar toggle icon (`◧` from reference design)
            let w = (s * 0.94).round();
            let h = (s * 0.80).round();
            let ox = (x + (s - w) * 0.5).round();
            let oy = (y + (s - h) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.4,
                Rgba::TRANSPARENT,
                1.35,
                color,
            ));
            let sb_w = (w * 0.36).round().max(3.5);
            layer.fg_quads.push(QuadInstance::rounded(
                ox + 1.5,
                oy + 1.5,
                sb_w,
                (h - 3.0).max(2.0),
                1.2,
                color.with_alpha(color.0[3] * 0.75),
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::RightDockPanel => {
            let w = (s * 0.94).round();
            let h = (s * 0.80).round();
            let ox = (x + (s - w) * 0.5).round();
            let oy = (y + (s - h) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.4,
                Rgba::TRANSPARENT,
                1.35,
                color,
            ));
            let sb_w = (w * 0.36).round().max(3.5);
            layer.fg_quads.push(QuadInstance::rounded(
                ox + w - sb_w - 1.5,
                oy + 1.5,
                sb_w,
                (h - 3.0).max(2.0),
                1.2,
                color.with_alpha(color.0[3] * 0.75),
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::ExplorerFiles => {
            // Classic VS Code overlapping two-document Explorer icon
            let w = (s * 0.58).round();
            let h = (s * 0.68).round();
            layer.fg_quads.push(QuadInstance::rounded(
                x + 1.5,
                y + 1.2,
                w,
                h,
                1.8,
                Rgba::TRANSPARENT,
                1.3,
                color.with_alpha(color.0[3] * 0.65),
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                (x + s - w - 1.5).round(),
                (y + s - h - 1.2).round(),
                w,
                h,
                1.8,
                Rgba::from_hex(0x0E121B, 1.0),
                1.4,
                color,
            ));
        }

        VectorIcon::Maven => {
            // Crisp geometric 'M' badge inside rounded frame for Apache Maven
            let d = (s * 0.86).round();
            let ox = (x + (s - d) * 0.5).round();
            let oy = (y + (s - d) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                d,
                d,
                3.0,
                Rgba::TRANSPARENT,
                1.35,
                color,
            ));
            let leg_h = (d * 0.50).round().max(5.0);
            let leg_y = (oy + (d - leg_h) * 0.5).round();
            let stroke = 1.65;
            // Left pillar, center V-pillar, right pillar forming bold 'M'
            layer.fg_quads.push(QuadInstance::rounded(
                ox + 2.6,
                leg_y,
                stroke,
                leg_h,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox + d - 2.6 - stroke,
                leg_y,
                stroke,
                leg_h,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox + 2.8,
                leg_y,
                (d - 5.6).max(4.0),
                1.6,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                (ox + d * 0.5 - 0.8).round(),
                leg_y + 1.2,
                1.6,
                (leg_h * 0.68).max(3.0),
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::Layers => {
            // Stacked modular layers (Maven / Build / Custom Plugin panels)
            let w = (s * 0.78).round();
            let ox = (x + (s - w) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                (y + s * 0.18).round(),
                w,
                (s * 0.34).round(),
                2.0,
                Rgba::TRANSPARENT,
                1.35,
                color,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox + 1.0,
                (y + s * 0.56).round(),
                w - 2.0,
                2.0,
                1.0,
                color.with_alpha(color.0[3] * 0.85),
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox + 2.0,
                (y + s * 0.74).round(),
                w - 4.0,
                2.0,
                1.0,
                color.with_alpha(color.0[3] * 0.65),
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::Terminal => {
            // Crisp `>_` Terminal frame
            let w = (s * 0.90).round();
            let h = (s * 0.76).round();
            let ox = (x + (s - w) * 0.5).round();
            let oy = (y + (s - h) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.2,
                Rgba::TRANSPARENT,
                1.35,
                color,
            ));
            // `>` chevron inside terminal
            let px = ox + 3.0;
            let py = (oy + h * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                px,
                py - 2.2,
                2.2,
                1.5,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                px + 1.2,
                py - 0.8,
                2.0,
                1.6,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                px,
                py + 0.7,
                2.2,
                1.5,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            // `_` prompt cursor bar
            layer.fg_quads.push(QuadInstance::rounded(
                px + 4.4,
                py + 1.0,
                (w * 0.28).max(3.2),
                1.5,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::Extensions => {
            // VS Code 4-tile Extensions grid (3 anchored squares + 1 offset top-right plugin block)
            let tile = ((s - 5.0) * 0.44).round().max(4.5);
            let ox = (x + 1.5).round();
            let oy = (y + 1.5).round();
            let gap = tile + 1.6;
            for (gx, gy, detached) in [
                (ox, oy + 1.0, false),
                (ox, oy + 1.0 + gap, false),
                (ox + gap, oy + 1.0 + gap, false),
                (ox + gap + 1.0, oy, true),
            ] {
                layer.fg_quads.push(QuadInstance::rounded(
                    gx,
                    gy,
                    tile,
                    tile,
                    1.3,
                    if detached {
                        color.with_alpha(color.0[3] * 0.25)
                    } else {
                        Rgba::TRANSPARENT
                    },
                    1.3,
                    color,
                ));
            }
        }

        VectorIcon::SplitColumns => {
            let w = (s * 0.94).round();
            let h = (s * 0.80).round();
            let ox = (x + (s - w) * 0.5).round();
            let oy = (y + (s - h) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.4,
                Rgba::TRANSPARENT,
                1.35,
                color,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                (ox + w * 0.5 - 0.6).round(),
                oy + 1.0,
                1.3,
                h - 2.0,
                color,
            ));
        }

        VectorIcon::Search => {
            // Magnifying glass: SDF circle ring + stepped bottom-right handle
            let r_sz = (s * 0.66).round();
            let ox = x + 1.0;
            let oy = y + 1.0;
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                r_sz,
                r_sz,
                r_sz * 0.5,
                Rgba::TRANSPARENT,
                1.45,
                color,
            ));
            let hx = ox + r_sz - 1.2;
            let hy = oy + r_sz - 1.2;
            for step in 0..3 {
                let d = (step as f32) * 1.3;
                layer.fg_quads.push(QuadInstance::rounded(
                    hx + d,
                    hy + d,
                    2.0,
                    2.0,
                    1.0,
                    color,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
        }

        VectorIcon::Plus => {
            let mid_x = (x + s * 0.5 - 0.8).round();
            let mid_y = (y + s * 0.5 - 0.8).round();
            let arm = (s * 0.68).round();
            let pad = ((s - arm) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                x + pad,
                mid_y,
                arm,
                1.7,
                0.8,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                mid_x,
                y + pad,
                1.7,
                arm,
                0.8,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::NewFile => {
            let w = (s * 0.68).round();
            let h = (s * 0.84).round();
            let ox = x + 1.0;
            let oy = (y + (s - h) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.0,
                Rgba::TRANSPARENT,
                1.3,
                color,
            ));
            // Mini '+' badge on bottom-right
            let px = ox + w - 1.5;
            let py = oy + h - 4.5;
            layer.fg_quads.push(QuadInstance::rounded(
                px - 1.5,
                py + 1.8,
                5.4,
                1.5,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                px + 0.5,
                py - 0.2,
                1.5,
                5.4,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::FolderPlus => {
            let w = (s * 0.82).round();
            let h = (s * 0.62).round();
            let ox = x + 0.5;
            let oy = (y + s * 0.24).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy - 2.2,
                (w * 0.44).round(),
                3.0,
                1.2,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.0,
                Rgba::TRANSPARENT,
                1.3,
                color,
            ));
            // Mini '+' inside folder
            let cx = (ox + w * 0.5).round();
            let cy = (oy + h * 0.5).round();
            layer.fg_quads.push(QuadInstance::solid(cx - 2.2, cy - 0.7, 4.4, 1.4, color));
            layer.fg_quads.push(QuadInstance::solid(cx - 0.7, cy - 2.2, 1.4, 4.4, color));
        }

        VectorIcon::Sliders => {
            // Reference Image 2 right-side `Projects` 3-track slider icon!
            let pad_x = 1.5;
            let track_w = (s - pad_x * 2.0).max(8.0);
            let ys = [y + s * 0.24, y + s * 0.50, y + s * 0.76];
            let knobs = [0.68f32, 0.30, 0.58];
            for (idx, &ty) in ys.iter().enumerate() {
                let ry = ty.round();
                layer.fg_quads.push(QuadInstance::rounded(
                    x + pad_x,
                    ry,
                    track_w,
                    1.3,
                    0.6,
                    color,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
                let kx = (x + pad_x + track_w * knobs[idx] - 1.2).round();
                layer.fg_quads.push(QuadInstance::rounded(
                    kx,
                    ry - 1.4,
                    2.4,
                    4.1,
                    1.1,
                    color,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
        }

        VectorIcon::ProjectFolder | VectorIcon::FolderOpen | VectorIcon::FolderClosed => {
            let fill = match icon {
                VectorIcon::ProjectFolder => Rgba::from_hex(0x38BDF8, 0.95),
                VectorIcon::FolderOpen => Rgba::from_hex(0x60A5FA, 0.92),
                _ => Rgba::from_hex(0xEAB308, 0.90),
            };
            let w = (s * 0.88).round();
            let h = (s * 0.64).round();
            let ox = (x + (s - w) * 0.5).round();
            let oy = (y + s * 0.24).round();
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy - 2.2,
                (w * 0.45).round(),
                3.2,
                1.3,
                fill,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.2,
                if matches!(icon, VectorIcon::FolderOpen) {
                    fill.with_alpha(0.26)
                } else {
                    fill
                },
                if matches!(icon, VectorIcon::FolderOpen) {
                    1.35
                } else {
                    0.0
                },
                fill,
            ));
        }

        VectorIcon::FileType(kind) => draw_file_type_icon(layer, kind, x, y, s),

        VectorIcon::Close => {
            // Crisp 5-dot diagonal cross `×`
            let cx = (x + s * 0.5).round();
            let cy = (y + s * 0.5).round();
            for offset in [-2.6f32, -1.3, 0.0, 1.3, 2.6] {
                layer.fg_quads.push(QuadInstance::rounded(
                    cx + offset - 0.9,
                    cy + offset - 0.9,
                    1.9,
                    1.9,
                    0.9,
                    color,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
                layer.fg_quads.push(QuadInstance::rounded(
                    cx + offset - 0.9,
                    cy - offset - 0.9,
                    1.9,
                    1.9,
                    0.9,
                    color,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
        }

        VectorIcon::MoreDots => {
            let cy = (y + s * 0.5 - 1.2).round();
            let cx = (x + s * 0.5).round();
            for dx in [-4.2f32, 0.0, 4.2] {
                layer.fg_quads.push(QuadInstance::rounded(
                    cx + dx - 1.2,
                    cy,
                    2.4,
                    2.4,
                    1.2,
                    color,
                    0.0,
                    Rgba::TRANSPARENT,
                ));
            }
        }

        VectorIcon::Edit => {
            // Clean pencil / rename bar + baseline
            let ox = x + 2.0;
            let oy = y + 2.0;
            layer.fg_quads.push(QuadInstance::rounded(
                ox + 1.0,
                oy + 1.0,
                (s - 5.0).max(5.0),
                (s - 7.0).max(4.0),
                1.8,
                Rgba::TRANSPARENT,
                1.3,
                color,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                y + s - 3.0,
                s - 4.0,
                1.5,
                0.7,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }

        VectorIcon::Trash => {
            let w = (s * 0.62).round();
            let h = (s * 0.62).round();
            let ox = (x + (s - w) * 0.5).round();
            let oy = (y + s * 0.28).round();
            // Lid
            layer.fg_quads.push(QuadInstance::rounded(
                ox - 1.5,
                oy - 2.2,
                w + 3.0,
                1.6,
                0.8,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            // Body
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                1.6,
                Rgba::TRANSPARENT,
                1.3,
                color,
            ));
        }

        VectorIcon::Copy => {
            let w = (s * 0.56).round();
            let h = (s * 0.64).round();
            layer.fg_quads.push(QuadInstance::rounded(
                x + 1.5,
                y + 1.5,
                w,
                h,
                1.6,
                Rgba::TRANSPARENT,
                1.2,
                color.with_alpha(color.0[3] * 0.65),
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                x + 4.2,
                y + 3.8,
                w,
                h,
                1.6,
                Rgba::from_hex(0x181E2B, 1.0),
                1.3,
                color,
            ));
        }

        VectorIcon::Warning => {
            // Amber circular shield + exclamation bar & dot
            layer.fg_quads.push(QuadInstance::rounded(
                x,
                y,
                s,
                s,
                s * 0.28,
                color.with_alpha(0.16),
                1.5,
                color,
            ));
            let cx = (x + s * 0.5 - 1.1).round();
            layer.fg_quads.push(QuadInstance::rounded(
                cx,
                (y + s * 0.23).round(),
                2.2,
                (s * 0.34).round(),
                1.1,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                cx,
                (y + s * 0.67).round(),
                2.2,
                2.2,
                1.1,
                color,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
    }
}

fn draw_file_type_icon(layer: &mut RenderLayer, kind: FileIconKind, x: f32, y: f32, s: f32) {
    let w = (s * 0.74).round().max(9.0);
    let h = (s * 0.88).round().max(11.0);
    let ox = (x + (s - w) * 0.5).round();
    let oy = (y + (s - h) * 0.5).round();

    match kind {
        FileIconKind::Markdown => {
            let col = Rgba::from_hex(0x38BDF8, 1.0);
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.0,
                Rgba::from_hex(0x38BDF8, 0.16),
                1.25,
                col,
            ));
            // Twin 'M' pillars inside document
            layer.fg_quads.push(QuadInstance::solid(
                ox + 2.2,
                oy + 3.2,
                1.4,
                (h - 6.2).max(3.0),
                col,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                ox + w - 3.6,
                oy + 3.2,
                1.4,
                (h - 6.2).max(3.0),
                col,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                (ox + w * 0.5 - 0.7).round(),
                oy + 4.4,
                1.4,
                (h - 8.0).max(2.0),
                col,
            ));
        }
        FileIconKind::Rust => {
            let col = Rgba::from_hex(0xF97316, 1.0);
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.2,
                Rgba::from_hex(0xF97316, 0.18),
                1.25,
                col,
            ));
            let r = (w * 0.44).round().max(3.6);
            layer.fg_quads.push(QuadInstance::rounded(
                (ox + (w - r) * 0.5).round(),
                (oy + (h - r) * 0.5).round(),
                r,
                r,
                r * 0.5,
                col,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
        FileIconKind::Code => {
            let col = Rgba::from_hex(0xA78BFA, 1.0);
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.0,
                Rgba::from_hex(0xA78BFA, 0.14),
                1.2,
                col,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                ox + 2.2,
                oy + 3.6,
                (w - 4.4).max(3.0),
                1.3,
                col,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                ox + 2.2,
                oy + 6.4,
                (w - 5.6).max(2.0),
                1.3,
                col,
            ));
        }
        FileIconKind::Config => {
            let col = Rgba::from_hex(0xFBBF24, 0.90);
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.0,
                Rgba::from_hex(0xFBBF24, 0.12),
                1.2,
                col,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                ox + 2.4,
                oy + 3.8,
                (w - 4.8).max(2.5),
                1.3,
                col,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                ox + 2.4,
                oy + 6.6,
                (w - 4.8).max(2.5),
                1.3,
                col,
            ));
        }
        FileIconKind::Image => {
            // Emerald picture frame + sun dot + mountain base
            let col = Rgba::from_hex(0x34D399, 1.0);
            let fw = (s * 0.86).round();
            let fh = (s * 0.72).round();
            let fx = (x + (s - fw) * 0.5).round();
            let fy = (y + (s - fh) * 0.5).round();
            layer.fg_quads.push(QuadInstance::rounded(
                fx,
                fy,
                fw,
                fh,
                2.2,
                Rgba::from_hex(0x34D399, 0.15),
                1.25,
                col,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                fx + 2.2,
                fy + 2.2,
                2.4,
                2.4,
                1.2,
                col,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                fx + 2.0,
                fy + fh - 3.6,
                fw - 4.0,
                2.0,
                1.0,
                col,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
        FileIconKind::Binary => {
            let col = Rgba::from_hex(0x64748B, 0.95);
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.0,
                Rgba::from_hex(0x334155, 0.35),
                1.2,
                col,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox + 2.4,
                oy + 3.2,
                2.0,
                2.0,
                0.8,
                col,
                0.0,
                Rgba::TRANSPARENT,
            ));
            layer.fg_quads.push(QuadInstance::rounded(
                ox + w - 4.4,
                oy + h - 5.2,
                2.0,
                2.0,
                0.8,
                col,
                0.0,
                Rgba::TRANSPARENT,
            ));
        }
        FileIconKind::PlainText => {
            let col = Rgba::from_hex(0x94A3B8, 0.88);
            layer.fg_quads.push(QuadInstance::rounded(
                ox,
                oy,
                w,
                h,
                2.0,
                Rgba::TRANSPARENT,
                1.2,
                col,
            ));
            layer.fg_quads.push(QuadInstance::solid(
                ox + 2.2,
                oy + 4.0,
                (w - 4.4).max(2.5),
                1.1,
                Rgba::from_hex(0x64748B, 0.9),
            ));
            layer.fg_quads.push(QuadInstance::solid(
                ox + 2.2,
                oy + 6.6,
                (w - 5.2).max(2.0),
                1.1,
                Rgba::from_hex(0x64748B, 0.9),
            ));
        }
    }
}
