#!/usr/bin/env python3
"""Build the embedded 512x256 GPU UI & file-type sprite atlas for OneText.

Single source of truth:
  - assets/icons/ui/*.svg -> assets/icons/ui-atlas.png (8x4 grid, 64x64 cell)

Existing App brand icons (assets/icons/onetext.*) are intentionally left untouched.
Requires: /usr/bin/rsvg-convert and Pillow (PIL).
"""

from __future__ import annotations

import shutil
import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ICONS_DIR = ROOT / "assets" / "icons"
UI_DIR = ICONS_DIR / "ui"
ATLAS_PNG = ICONS_DIR / "ui-atlas.png"

ATLAS_COLS = 8
ATLAS_ROWS = 4
CELL_PX = 64

# 24x24 Lucide/Linear-grade SVG masters (2px padding, 1.9px rounded strokes).
# Mono icons are drawn in pure #FFFFFF and tinted in linear space by the GPU shader.
# Colored icons carry OneText's semantic palette from docs/ICON_SPEC.md.
UI_ICONS: dict[str, tuple[int, int, str]] = {
    # Row 0 (mono #FFFFFF)
    "chevron-down": (
        0,
        0,
        '<path d="m6 9 6 6 6-6" fill="none" stroke="#FFFFFF" stroke-width="2.2" '
        'stroke-linecap="round" stroke-linejoin="round"/>',
    ),
    "chevron-right": (
        1,
        0,
        '<path d="m9 6 6 6-6 6" fill="none" stroke="#FFFFFF" stroke-width="2.2" '
        'stroke-linecap="round" stroke-linejoin="round"/>',
    ),
    "sidebar-panel": (
        2,
        0,
        '<rect x="3" y="4" width="18" height="16" rx="3" fill="none" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<path d="M9 4v16" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<rect x="4.6" y="5.6" width="3.2" height="12.8" rx="1.2" fill="#FFFFFF" opacity="0.55"/>',
    ),
    "right-dock-panel": (
        3,
        0,
        '<rect x="3" y="4" width="18" height="16" rx="3" fill="none" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<path d="M15 4v16" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<rect x="16.2" y="5.6" width="3.2" height="12.8" rx="1.2" fill="#FFFFFF" opacity="0.55"/>',
    ),
    "explorer-files": (
        4,
        0,
        '<path d="M15 3H8a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V6.5L15 3Z" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.9" stroke-linejoin="round"/>'
        '<path d="M14.5 3.5V7h3.5" fill="none" stroke="#FFFFFF" stroke-width="1.7" stroke-linejoin="round"/>'
        '<path d="M4 8.5v9.5a2.5 2.5 0 0 0 2.5 2.5H15" fill="none" stroke="#FFFFFF" '
        'stroke-width="1.9" stroke-linecap="round"/>',
    ),
    "search": (
        5,
        0,
        '<circle cx="11" cy="11" r="6.5" fill="none" stroke="#FFFFFF" stroke-width="2"/>'
        '<path d="m16 16 4.5 4.5" stroke="#FFFFFF" stroke-width="2.1" stroke-linecap="round"/>',
    ),
    "maven": (
        6,
        0,
        '<path d="M12 2.8 20 7.4v9.2L12 21.2 4 16.6V7.4L12 2.8Z" fill="none" stroke="#FFFFFF" '
        'stroke-width="1.85" stroke-linejoin="round"/>'
        '<path d="M8 15.6V9.2l4 3.4 4-3.4v6.4" fill="none" stroke="#FFFFFF" stroke-width="1.95" '
        'stroke-linecap="round" stroke-linejoin="round"/>',
    ),
    "layers": (
        7,
        0,
        '<path d="m12 3.2 8.8 4.6L12 12.4 3.2 7.8 12 3.2Z" fill="none" stroke="#FFFFFF" '
        'stroke-width="1.85" stroke-linejoin="round"/>'
        '<path d="m3.6 12.2 8.4 4.4 8.4-4.4" fill="none" stroke="#FFFFFF" stroke-width="1.85" '
        'stroke-linecap="round" stroke-linejoin="round"/>'
        '<path d="m3.6 16.4 8.4 4.4 8.4-4.4" fill="none" stroke="#FFFFFF" stroke-width="1.85" '
        'stroke-linecap="round" stroke-linejoin="round"/>',
    ),
    # Row 1 (mono #FFFFFF)
    "terminal": (
        0,
        1,
        '<rect x="3" y="4" width="18" height="16" rx="3" fill="none" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<path d="m7.2 9.2 3.2 2.8-3.2 2.8" fill="none" stroke="#FFFFFF" stroke-width="1.95" '
        'stroke-linecap="round" stroke-linejoin="round"/>'
        '<path d="M12.6 15h4.2" stroke="#FFFFFF" stroke-width="1.95" stroke-linecap="round"/>',
    ),
    "extensions": (
        1,
        1,
        '<rect x="3.5" y="3.5" width="7" height="7" rx="1.8" fill="none" stroke="#FFFFFF" stroke-width="1.85"/>'
        '<rect x="3.5" y="13.5" width="7" height="7" rx="1.8" fill="none" stroke="#FFFFFF" stroke-width="1.85"/>'
        '<rect x="13.5" y="13.5" width="7" height="7" rx="1.8" fill="none" stroke="#FFFFFF" stroke-width="1.85"/>'
        '<rect x="14" y="3" width="6.5" height="6.5" rx="1.8" transform="rotate(14 17.25 6.25)" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85"/>',
    ),
    "plus": (
        2,
        1,
        '<path d="M12 5v14M5 12h14" stroke="#FFFFFF" stroke-width="2.1" stroke-linecap="round"/>',
    ),
    "new-file": (
        3,
        1,
        '<path d="M13.5 3.2H7a2 2 0 0 0-2 2v13.6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.7l-5.5-5.5Z" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85" stroke-linejoin="round"/>'
        '<path d="M13 3.4V9h5.6" fill="none" stroke="#FFFFFF" stroke-width="1.75" stroke-linejoin="round"/>'
        '<path d="M12 11.8v5.4M9.3 14.5h5.4" stroke="#FFFFFF" stroke-width="1.9" stroke-linecap="round"/>',
    ),
    "folder-plus": (
        4,
        1,
        '<path d="M3.2 7.2a2.2 2.2 0 0 1 2.2-2.2h4l2 2.2h7.2a2.2 2.2 0 0 1 2.2 2.2v8.2a2.2 2.2 0 0 1-2.2 2.2H5.4a2.2 2.2 0 0 1-2.2-2.2V7.2Z" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85" stroke-linejoin="round"/>'
        '<path d="M12 10.6v5.2M9.4 13.2h5.2" stroke="#FFFFFF" stroke-width="1.9" stroke-linecap="round"/>',
    ),
    "sliders": (
        5,
        1,
        '<path d="M4 7h9M17 7h3M4 12h4M12 12h8M4 17h11M19 17h1" stroke="#FFFFFF" stroke-width="1.9" stroke-linecap="round"/>'
        '<circle cx="15" cy="7" r="2.1" fill="none" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<circle cx="10" cy="12" r="2.1" fill="none" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<circle cx="17" cy="17" r="2.1" fill="none" stroke="#FFFFFF" stroke-width="1.9"/>',
    ),
    "split-columns": (
        6,
        1,
        '<rect x="3" y="4" width="18" height="16" rx="3" fill="none" stroke="#FFFFFF" stroke-width="1.9"/>'
        '<path d="M12 4v16" stroke="#FFFFFF" stroke-width="1.9"/>',
    ),
    "close": (
        7,
        1,
        '<path d="M6.5 6.5 17.5 17.5M17.5 6.5 6.5 17.5" stroke="#FFFFFF" stroke-width="2.1" '
        'stroke-linecap="round"/>',
    ),
    # Row 2 (0-4 mono #FFFFFF, 5-7 colored folders)
    "more-dots": (
        0,
        2,
        '<circle cx="5.5" cy="12" r="1.85" fill="#FFFFFF"/>'
        '<circle cx="12" cy="12" r="1.85" fill="#FFFFFF"/>'
        '<circle cx="18.5" cy="12" r="1.85" fill="#FFFFFF"/>',
    ),
    "edit": (
        1,
        2,
        '<path d="M16.2 3.8a2.3 2.3 0 0 1 3.3 3.3L9.2 17.4 4 19l1.6-5.2L16.2 3.8Z" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85" stroke-linejoin="round"/>'
        '<path d="m14 6 4 4" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round"/>',
    ),
    "trash": (
        2,
        2,
        '<path d="M4 6.5h16M9.2 6.5V4.6a1.4 1.4 0 0 1 1.4-1.4h2.8a1.4 1.4 0 0 1 1.4 1.4v1.9" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"/>'
        '<path d="M6.2 6.5l.9 12.1a2 2 0 0 0 2 1.8h5.8a2 2 0 0 0 2-1.8l.9-12.1" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85" stroke-linejoin="round"/>'
        '<path d="M10.2 10.6v5.8M13.8 10.6v5.8" stroke="#FFFFFF" stroke-width="1.75" stroke-linecap="round"/>',
    ),
    "copy": (
        3,
        2,
        '<rect x="9" y="8.5" width="11" height="12" rx="2.2" fill="none" stroke="#FFFFFF" stroke-width="1.85"/>'
        '<path d="M6 15.5H5.2A2.2 2.2 0 0 1 3 13.3V5.7a2.2 2.2 0 0 1 2.2-2.2h7.6a2.2 2.2 0 0 1 2.2 2.2V6" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85" stroke-linecap="round"/>',
    ),
    "warning": (
        4,
        2,
        '<path d="M10.3 4.3a2 2 0 0 1 3.4 0l7.5 12.9a2 2 0 0 1-1.7 3H4.5a2 2 0 0 1-1.7-3L10.3 4.3Z" '
        'fill="none" stroke="#FFFFFF" stroke-width="1.85" stroke-linejoin="round"/>'
        '<path d="M12 9.4v4.6" stroke="#FFFFFF" stroke-width="2" stroke-linecap="round"/>'
        '<circle cx="12" cy="17.1" r="1.15" fill="#FFFFFF"/>',
    ),
    "project-folder": (
        5,
        2,
        '<defs>'
        '<linearGradient id="pfBack" x1="2" y1="4" x2="22" y2="20" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#0EA5E9"/><stop offset="100%" stop-color="#0284C7"/>'
        '</linearGradient>'
        '<linearGradient id="pfFront" x1="2" y1="8" x2="22" y2="20" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#7DD3FC"/><stop offset="100%" stop-color="#38BDF8"/>'
        '</linearGradient>'
        '</defs>'
        '<path d="M2.5 6.8a2.5 2.5 0 0 1 2.5-2.5h4.1c.7 0 1.3.3 1.7.8l1.2 1.5h7a2.5 2.5 0 0 1 2.5 2.5v8.2a2.5 2.5 0 0 1-2.5 2.5H5a2.5 2.5 0 0 1-2.5-2.5V6.8Z" fill="url(#pfBack)"/>'
        '<rect x="2.5" y="8.4" width="19" height="11.4" rx="2.4" fill="url(#pfFront)"/>'
        '<path d="M4.8 9.7h14.4" stroke="#E0F2FE" stroke-width="1.1" stroke-linecap="round" opacity="0.7"/>'
        '<circle cx="17.6" cy="14.1" r="1.75" fill="#0C4A6E" opacity="0.65"/>',
    ),
    "folder-open": (
        6,
        2,
        '<defs>'
        '<linearGradient id="foBack" x1="2" y1="4" x2="20" y2="18" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#3B82F6"/><stop offset="100%" stop-color="#2563EB"/>'
        '</linearGradient>'
        '<linearGradient id="foFront" x1="2" y1="10" x2="22" y2="20" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#93C5FD"/><stop offset="100%" stop-color="#60A5FA"/>'
        '</linearGradient>'
        '</defs>'
        '<path d="M2.4 7a2.4 2.4 0 0 1 2.4-2.4h3.9c.7 0 1.3.3 1.7.8l1.1 1.4h6.7a2.4 2.4 0 0 1 2.4 2.4V17a2.4 2.4 0 0 1-2.4 2.4H4.8A2.4 2.4 0 0 1 2.4 17V7Z" fill="url(#foBack)"/>'
        '<path d="M2.3 11.4a1.9 1.9 0 0 1 1.9-1.6h16.2a1.7 1.7 0 0 1 1.65 2.1l-1.5 6a2.3 2.3 0 0 1-2.2 1.7H4.8a2.3 2.3 0 0 1-2.3-2.3l-.2-5.9Z" fill="url(#foFront)"/>'
        '<path d="M4.8 11.1h14.4" stroke="#DBEAFE" stroke-width="1" stroke-linecap="round" opacity="0.65"/>',
    ),
    "folder-closed": (
        7,
        2,
        '<defs>'
        '<linearGradient id="fcBack" x1="2" y1="4" x2="22" y2="20" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#D97706"/><stop offset="100%" stop-color="#B45309"/>'
        '</linearGradient>'
        '<linearGradient id="fcFront" x1="2" y1="8" x2="22" y2="20" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#FCD34D"/><stop offset="100%" stop-color="#E5A93B"/>'
        '</linearGradient>'
        '</defs>'
        '<path d="M2.5 6.8a2.5 2.5 0 0 1 2.5-2.5h4.1c.7 0 1.3.3 1.7.8l1.2 1.5h7a2.5 2.5 0 0 1 2.5 2.5v8.2a2.5 2.5 0 0 1-2.5 2.5H5a2.5 2.5 0 0 1-2.5-2.5V6.8Z" fill="url(#fcBack)"/>'
        '<rect x="2.5" y="8.4" width="19" height="11.4" rx="2.4" fill="url(#fcFront)"/>'
        '<path d="M4.8 9.7h14.4" stroke="#FEF3C7" stroke-width="1.1" stroke-linecap="round" opacity="0.7"/>',
    ),
    # Row 3 (colored file-type icons)
    "file-markdown": (
        0,
        3,
        '<defs>'
        '<linearGradient id="mdBg" x1="2" y1="4" x2="22" y2="20" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#38BDF8"/><stop offset="100%" stop-color="#0284C7"/>'
        '</linearGradient>'
        '</defs>'
        '<rect x="2" y="4.5" width="20" height="15" rx="3.4" fill="url(#mdBg)"/>'
        '<rect x="2.75" y="5.25" width="18.5" height="13.5" rx="2.7" fill="none" stroke="#E0F2FE" stroke-width="0.9" opacity="0.45"/>'
        '<path d="M5.7 15.2V8.8l3.1 3.7 3.1-3.7v6.4" fill="none" stroke="#FFFFFF" stroke-width="2.15" '
        'stroke-linecap="round" stroke-linejoin="round"/>'
        '<path d="M16.4 8.6v6.2M14.1 12.6l2.3 2.4 2.3-2.4" fill="none" stroke="#FFFFFF" stroke-width="2" '
        'stroke-linecap="round" stroke-linejoin="round"/>',
    ),
    "file-rust": (
        1,
        3,
        '<defs>'
        '<linearGradient id="rsGrad" x1="3" y1="3" x2="21" y2="21" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#FB923C"/><stop offset="100%" stop-color="#EA580C"/>'
        '</linearGradient>'
        '<mask id="rsHole">'
        '<rect x="0" y="0" width="24" height="24" fill="#FFFFFF"/>'
        '<circle cx="12" cy="12" r="3.4" fill="#000000"/>'
        '</mask>'
        '</defs>'
        '<g fill="url(#rsGrad)" mask="url(#rsHole)">'
        '<rect x="10.4" y="2.2" width="3.2" height="4.2" rx="1"/>'
        '<rect x="10.4" y="17.6" width="3.2" height="4.2" rx="1"/>'
        '<rect x="2.2" y="10.4" width="4.2" height="3.2" rx="1"/>'
        '<rect x="17.6" y="10.4" width="4.2" height="3.2" rx="1"/>'
        '<rect x="10.4" y="2.2" width="3.2" height="4.2" rx="1" transform="rotate(45 12 12)"/>'
        '<rect x="10.4" y="17.6" width="3.2" height="4.2" rx="1" transform="rotate(45 12 12)"/>'
        '<rect x="2.2" y="10.4" width="4.2" height="3.2" rx="1" transform="rotate(45 12 12)"/>'
        '<rect x="17.6" y="10.4" width="4.2" height="3.2" rx="1" transform="rotate(45 12 12)"/>'
        '<circle cx="12" cy="12" r="7.4"/>'
        '</g>'
        '<circle cx="12" cy="12" r="3.4" fill="none" stroke="#FED7AA" stroke-width="0.9" opacity="0.55"/>',
    ),
    "file-code": (
        2,
        3,
        '<path d="M8.5 7 3.5 12l5 5" fill="none" stroke="#A78BFA" stroke-width="2.3" '
        'stroke-linecap="round" stroke-linejoin="round"/>'
        '<path d="m15.5 7 5 5-5 5" fill="none" stroke="#A78BFA" stroke-width="2.3" '
        'stroke-linecap="round" stroke-linejoin="round"/>'
        '<path d="m13.4 5.2-2.8 13.6" stroke="#C4B5FD" stroke-width="2.1" stroke-linecap="round"/>',
    ),
    "file-config": (
        3,
        3,
        '<path d="M9.4 4.5C7.4 4.5 6.8 5.6 6.8 7.6v1.6c0 1.4-.7 2.4-2.1 2.8 1.4.4 2.1 1.4 2.1 2.8v1.6c0 2 .6 3.1 2.6 3.1" '
        'fill="none" stroke="#F59E0B" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>'
        '<path d="M14.6 4.5c2 0 2.6 1.1 2.6 3.1v1.6c0 1.4.7 2.4 2.1 2.8-1.4.4-2.1 1.4-2.1 2.8v1.6c0 2-.6 3.1-2.6 3.1" '
        'fill="none" stroke="#FBBF24" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>'
        '<circle cx="12" cy="12" r="1.4" fill="#FDE68A"/>',
    ),
    "file-image": (
        4,
        3,
        '<rect x="3" y="4.2" width="18" height="15.6" rx="3" fill="#064E3B" fill-opacity="0.55" '
        'stroke="#34D399" stroke-width="1.9"/>'
        '<circle cx="8.6" cy="9.4" r="2" fill="#6EE7B7"/>'
        '<path d="m4.2 17.6 4.7-4.8a1.2 1.2 0 0 1 1.7 0l2.1 2.2 3-3.2a1.2 1.2 0 0 1 1.8.1l2.8 3.6v2.1a1.4 1.4 0 0 1-1.4 1.4H5.6a1.4 1.4 0 0 1-1.4-1.4Z" '
        'fill="#34D399"/>',
    ),
    "file-binary": (
        5,
        3,
        '<defs>'
        '<linearGradient id="binTop" x1="4" y1="3" x2="20" y2="11" gradientUnits="userSpaceOnUse">'
        '<stop offset="0%" stop-color="#94A3B8"/><stop offset="100%" stop-color="#64748B"/>'
        '</linearGradient>'
        '</defs>'
        '<path d="M12 2.8 20 7.4v9.2L12 21.2 4 16.6V7.4L12 2.8Z" fill="#334155" stroke="#94A3B8" '
        'stroke-width="1.4" stroke-linejoin="round"/>'
        '<path d="M12 2.8 20 7.4 12 12 4 7.4 12 2.8Z" fill="url(#binTop)"/>'
        '<path d="M12 12v9.2" stroke="#94A3B8" stroke-width="1.4"/>'
        '<path d="m4 7.4 8 4.6 8-4.6" fill="none" stroke="#CBD5E1" stroke-width="1.15" opacity="0.7"/>',
    ),
    "file-text": (
        6,
        3,
        '<path d="M6.5 3.2h7.6l4.6 4.6v11a2 2 0 0 1-2 2H6.5a2 2 0 0 1-2-2V5.2a2 2 0 0 1 2-2Z" '
        'fill="#1E293B" stroke="#94A3B8" stroke-width="1.75" stroke-linejoin="round"/>'
        '<path d="M13.8 3.4V8h4.6" fill="#475569" stroke="#94A3B8" stroke-width="1.4" stroke-linejoin="round"/>'
        '<path d="M8.2 11.4h7.6M8.2 14.4h7.6M8.2 17.4h5" stroke="#CBD5E1" stroke-width="1.7" stroke-linecap="round"/>',
    ),
}


def find_rsvg() -> str:
    path = shutil.which("rsvg-convert")
    if not path:
        raise SystemExit("Error: rsvg-convert is required but not found on PATH.")
    return path


def rasterize_svg(rsvg: str, svg_path: Path, out_png: Path, size: int) -> None:
    subprocess.run(
        [rsvg, "-w", str(size), "-h", str(size), "-o", str(out_png), str(svg_path)],
        check=True,
    )


def build_ui_atlas(rsvg: str) -> None:
    UI_DIR.mkdir(parents=True, exist_ok=True)
    atlas = Image.new("RGBA", (ATLAS_COLS * CELL_PX, ATLAS_ROWS * CELL_PX), (0, 0, 0, 0))

    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        for name, (col, row, body) in UI_ICONS.items():
            svg_src = (
                '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">\n'
                f"  {body}\n"
                "</svg>\n"
            )
            svg_path = UI_DIR / f"{name}.svg"
            svg_path.write_text(svg_src, encoding="utf-8")

            cell_png = tmp_dir / f"{name}.png"
            rasterize_svg(rsvg, svg_path, cell_png, CELL_PX)
            cell_img = Image.open(cell_png).convert("RGBA")
            atlas.paste(cell_img, (col * CELL_PX, row * CELL_PX))

    atlas.save(ATLAS_PNG, format="PNG", optimize=True)


def main() -> None:
    rsvg = find_rsvg()
    build_ui_atlas(rsvg)
    print(f"Built {len(UI_ICONS)}-icon UI atlas -> {ATLAS_PNG}")


if __name__ == "__main__":
    main()
