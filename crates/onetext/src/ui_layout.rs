//! Reusable immediate-mode GPU UI layout primitives (`VStack`, `HStack`, modal frames,
//! labeled text inputs, toggle switches, and action buttons).
//!
//! Keeps modal and panel code declarative without allocating widget trees or sacrificing 120Hz batching.

use onetext_gpu::{QuadInstance, RenderLayer, Rgba, TextShaper, TextStyle};
use onetext_workspace::TAB_SPACES;

use crate::icons::{VectorIcon, draw_icon};
use crate::theme::Theme;
use crate::ui_types::{Rect, UiAction, draw_pill_button};

/// Vertical auto-advancing cursor layout container.
#[derive(Clone, Copy, Debug)]
pub struct VStack {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub gap: f32,
}

impl VStack {
    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, gap: f32) -> Self {
        Self { x, y, w, gap }
    }

    #[inline]
    pub fn spacer(&mut self, px: f32) {
        self.y += px;
    }

    #[inline]
    pub fn alloc_row(&mut self, height: f32) -> Rect {
        let rect = Rect::new(self.x, self.y, self.w, height);
        self.y += height + self.gap;
        rect
    }

    #[inline]
    pub fn split_two(&self, inner_gap: f32) -> (f32, f32, f32) {
        let half = ((self.w - inner_gap) * 0.5).max(0.0);
        (self.x, self.x + half + inner_gap, half)
    }

    #[allow(dead_code)]
    pub fn divider(&mut self, overlay: &mut RenderLayer, color: Rgba) {
        overlay
            .bg_quads
            .push(QuadInstance::solid(self.x, self.y, self.w, 1.0, color));
        self.y += 1.0 + self.gap;
    }

    pub fn section_header(
        &mut self,
        overlay: &mut RenderLayer,
        shaper: &mut TextShaper,
        style: TextStyle,
        text: &str,
        color: Rgba,
    ) {
        let r = self.alloc_row(20.0);
        shaper.shape_styled(
            text,
            style,
            r.x,
            r.y,
            r.h,
            r.x,
            r.x + r.w,
            TAB_SPACES,
            color,
            &mut overlay.fg_mono_glyphs,
            &mut overlay.color_glyphs,
        );
    }
}

/// Horizontal auto-advancing cursor layout container.
#[derive(Clone, Copy, Debug)]
pub struct HStack {
    pub x: f32,
    pub y: f32,
    pub h: f32,
    pub gap: f32,
}

impl HStack {
    #[inline]
    pub const fn new(x: f32, y: f32, h: f32, gap: f32) -> Self {
        Self { x, y, h, gap }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn button(
        &mut self,
        overlay: &mut RenderLayer,
        shaper: &mut TextShaper,
        theme: &Theme,
        style: TextStyle,
        label: &str,
        primary: bool,
        danger: bool,
        mx: f32,
        my: f32,
        action: UiAction,
        hit_regions: &mut Vec<(Rect, UiAction)>,
    ) {
        self.x = draw_action_button(
            overlay,
            shaper,
            theme,
            style,
            self.x,
            self.y,
            self.h,
            label,
            primary,
            danger,
            mx,
            my,
            action,
            hit_regions,
        ) + self.gap;
    }
}

/// Geometry returned by [`draw_modal_scrim_and_card`].
#[derive(Clone, Copy, Debug)]
pub struct ModalCardFrame {
    pub card: Rect,
    pub pad_x: f32,
    pub content_w: f32,
    pub body_y: f32,
    pub footer_y: f32,
    pub max_body_y: f32,
}

/// Renders a dimmed backdrop scrim, centered elevated modal card, header icon/title, close button,
/// and horizontal separator rule.
#[allow(clippy::too_many_arguments)]
pub fn draw_modal_scrim_and_card(
    overlay: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    ui_style: TextStyle,
    ui_bold: TextStyle,
    vw: f32,
    vh: f32,
    max_w: f32,
    max_h: f32,
    icon: VectorIcon,
    title: &str,
    mx: f32,
    my: f32,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> ModalCardFrame {
    overlay
        .bg_quads
        .push(QuadInstance::solid(0.0, 0.0, vw, vh, Rgba::from_hex(0x04070D, 0.58)));
    hit_regions.push((Rect::new(0.0, 0.0, vw, vh), UiAction::CloseModal));

    let bw = max_w.min((vw - 32.0).max(320.0));
    let bh = max_h.min((vh - 48.0).max(320.0));
    let bx = ((vw - bw) * 0.5).round();
    let by = ((vh - bh) * 0.45).round().max(16.0);
    let card = Rect::new(bx, by, bw, bh);

    overlay.bg_quads.push(QuadInstance::elevated(
        bx,
        by,
        bw,
        bh,
        12.0,
        theme.bg_elevated,
        1.0,
        theme.accent_border,
        22.0,
    ));
    hit_regions.push((card, UiAction::ConsumeModalClick));

    draw_icon(overlay, icon, bx + 18.0, by + 16.0, 16.0, theme.accent);
    shaper.shape_styled(
        title,
        ui_bold,
        bx + 42.0,
        by + 12.0,
        26.0,
        bx + 40.0,
        bx + bw - 60.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    let _ = draw_pill_button(
        overlay,
        shaper,
        theme,
        ui_style,
        bx + bw - 16.0,
        by + 12.0,
        24.0,
        "×",
        false,
        mx,
        my,
        UiAction::CloseModal,
        hit_regions,
    );
    overlay.bg_quads.push(QuadInstance::solid(
        bx + 14.0,
        by + 44.0,
        bw - 28.0,
        1.0,
        theme.border_hairline,
    ));

    let footer_y = by + bh - 34.0;
    ModalCardFrame {
        card,
        pad_x: bx + 18.0,
        content_w: bw - 36.0,
        body_y: by + 56.0,
        footer_y,
        max_body_y: footer_y - 12.0,
    }
}

/// Renders a labeled rounded text input box with placeholder, focus border, caret, and click action.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_input(
    overlay: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    ui_style: TextStyle,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    value: &str,
    placeholder: &str,
    focused: bool,
    cursor_visible: bool,
    on_click: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    shaper.shape_styled(
        label,
        ui_style,
        x,
        y,
        18.0,
        x,
        x + w,
        TAB_SPACES,
        theme.fg_secondary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    let box_rect = Rect::new(x, y + 20.0, w, 32.0);
    overlay.bg_quads.push(QuadInstance::rounded(
        box_rect.x,
        box_rect.y,
        box_rect.w,
        box_rect.h,
        6.0,
        Rgba::from_hex(0x0D121D, 1.0),
        1.0,
        if focused {
            theme.accent_border
        } else {
            theme.border_hairline
        },
    ));
    let shown = if value.is_empty() { placeholder } else { value };
    let pen_x = shaper.shape_styled(
        shown,
        ui_style,
        box_rect.x + 10.0,
        box_rect.y,
        box_rect.h,
        box_rect.x + 8.0,
        box_rect.x + box_rect.w - 10.0,
        TAB_SPACES,
        if value.is_empty() {
            theme.fg_muted
        } else {
            theme.fg_primary
        },
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    if focused && cursor_visible {
        let cx = if value.is_empty() {
            box_rect.x + 10.0
        } else {
            pen_x.min(box_rect.x + box_rect.w - 8.0)
        };
        overlay.fg_quads.push(QuadInstance::solid(
            cx.round(),
            box_rect.y + 7.0,
            2.0,
            18.0,
            theme.accent,
        ));
    }
    hit_regions.push((box_rect, on_click));
}

/// Renders a labeled option row with a clickable pill toggle switch inside `rect`.
#[allow(clippy::too_many_arguments)]
pub fn draw_toggle_row(
    overlay: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    ui_style: TextStyle,
    rect: Rect,
    title: &str,
    subtitle: &str,
    enabled: bool,
    mx: f32,
    my: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) {
    let hov = rect.contains(mx, my);
    overlay.bg_quads.push(QuadInstance::rounded(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        7.0,
        if hov {
            theme.bg_hover
        } else {
            Rgba::from_hex(0x131926, 0.72)
        },
        1.0,
        theme.border_hairline,
    ));
    shaper.shape_styled(
        title,
        ui_style,
        rect.x + 12.0,
        rect.y + 4.0,
        18.0,
        rect.x + 10.0,
        rect.x + rect.w - 64.0,
        TAB_SPACES,
        theme.fg_primary,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    shaper.shape_styled(
        subtitle,
        ui_style,
        rect.x + 12.0,
        rect.y + 22.0,
        16.0,
        rect.x + 10.0,
        rect.x + rect.w - 64.0,
        TAB_SPACES,
        theme.fg_muted,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );

    let sw_w = 38.0;
    let sw_h = 20.0;
    let sw_x = rect.x + rect.w - sw_w - 12.0;
    let sw_y = rect.y + (rect.h - sw_h) * 0.5;
    overlay.bg_quads.push(QuadInstance::rounded(
        sw_x,
        sw_y,
        sw_w,
        sw_h,
        10.0,
        if enabled {
            Rgba::from_hex(0x34D399, 0.85)
        } else {
            Rgba::from_hex(0x334155, 0.90)
        },
        0.0,
        Rgba::TRANSPARENT,
    ));
    let knob_x = if enabled { sw_x + sw_w - 18.0 } else { sw_x + 2.0 };
    overlay.fg_quads.push(QuadInstance::rounded(
        knob_x,
        sw_y + 2.0,
        16.0,
        16.0,
        8.0,
        Rgba::from_hex(0xF8FAFC, 1.0),
        0.0,
        Rgba::TRANSPARENT,
    ));
    hit_regions.push((rect, action));
}

/// Renders a left-anchored rounded button and returns its right edge `x` coordinate.
#[allow(clippy::too_many_arguments)]
pub fn draw_action_button(
    overlay: &mut RenderLayer,
    shaper: &mut TextShaper,
    theme: &Theme,
    style: TextStyle,
    x: f32,
    y: f32,
    h: f32,
    label: &str,
    primary: bool,
    danger: bool,
    mx: f32,
    my: f32,
    action: UiAction,
    hit_regions: &mut Vec<(Rect, UiAction)>,
) -> f32 {
    let tw = shaper.x_offset_for_styled_byte(label, style, label.len(), TAB_SPACES);
    let w = (tw + 22.0).ceil();
    let rect = Rect::new(x, y, w, h);
    let hov = rect.contains(mx, my);
    let (bg, border, fg) = if danger {
        (
            if hov {
                Rgba::from_hex(0x5C1D24, 1.0)
            } else {
                theme.danger_bg
            },
            theme.danger,
            theme.danger,
        )
    } else if primary {
        (
            if hov {
                Rgba::from_hex(0x1E3F63, 1.0)
            } else {
                theme.accent_bg
            },
            theme.accent_border,
            theme.accent,
        )
    } else {
        (
            if hov {
                theme.bg_hover
            } else {
                Rgba::from_hex(0x182030, 0.90)
            },
            theme.border_hairline,
            theme.fg_primary,
        )
    };
    overlay.bg_quads.push(QuadInstance::rounded(
        rect.x, rect.y, rect.w, rect.h, 6.0, bg, 1.0, border,
    ));
    shaper.shape_styled(
        label,
        style,
        rect.x + 11.0,
        rect.y,
        rect.h,
        rect.x,
        rect.x + rect.w,
        TAB_SPACES,
        fg,
        &mut overlay.fg_mono_glyphs,
        &mut overlay.color_glyphs,
    );
    hit_regions.push((rect, action));
    x + w
}
