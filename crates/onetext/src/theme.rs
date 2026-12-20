//! Semantic UI Design Tokens implementing `docs/UI_SPEC.md`.
//! All UI modules MUST reference [`Theme`] tokens rather than scattering raw hex literals.

use onetext_gpu::Rgba;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub bg_canvas: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_titlebar: Rgba,
    pub bg_elevated: Rgba,
    pub bg_input: Rgba,
    pub bg_hover: Rgba,
    pub bg_selected: Rgba,
    pub bg_gutter: Rgba,

    pub border_hairline: Rgba,
    pub border_popover: Rgba,

    pub accent: Rgba,
    pub accent_bg: Rgba,
    pub accent_border: Rgba,

    pub fg_primary: Rgba,
    pub fg_secondary: Rgba,
    pub fg_muted: Rgba,

    pub danger: Rgba,
    pub danger_bg: Rgba,
    pub warning: Rgba,
    pub warning_bg: Rgba,
    pub success: Rgba,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            bg_canvas: Rgba::from_hex(0x0E1117, 1.0),
            bg_sidebar: Rgba::from_hex(0x12161F, 1.0),
            bg_titlebar: Rgba::from_hex(0x141822, 1.0),
            bg_elevated: Rgba::from_hex(0x181E2B, 0.99),
            bg_input: Rgba::from_hex(0x0D1119, 1.0),
            bg_hover: Rgba::from_hex(0x1F2738, 1.0),
            bg_selected: Rgba::from_hex(0x1C2C42, 1.0),
            bg_gutter: Rgba::from_hex(0x11151E, 1.0),

            border_hairline: Rgba::from_hex(0x232A3B, 1.0),
            border_popover: Rgba::from_hex(0x2E3950, 1.0),

            accent: Rgba::from_hex(0x38BDF8, 1.0),
            accent_bg: Rgba::from_hex(0x15304B, 1.0),
            accent_border: Rgba::from_hex(0x38BDF8, 0.65),

            fg_primary: Rgba::from_hex(0xE6EDF3, 1.0),
            fg_secondary: Rgba::from_hex(0x94A3B8, 1.0),
            fg_muted: Rgba::from_hex(0x5C677D, 1.0),

            danger: Rgba::from_hex(0xF87171, 1.0),
            danger_bg: Rgba::from_hex(0x321D26, 1.0),
            warning: Rgba::from_hex(0xFBBF24, 1.0),
            warning_bg: Rgba::from_hex(0x2E2414, 1.0),
            success: Rgba::from_hex(0x34D399, 1.0),
        }
    }
}
