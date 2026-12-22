//! Design tokens and widget styles for GlassKey's Pure Achromatic Optical Liquid Glass
//! aesthetic (matching DeckPanel Style 1 + Focus C).
//!
//! - When Wayland compositor blur (`ext_background_effect_v1`) is active on `wgpu`,
//!   translucent smoked obsidian glass (`α 0.55–0.62`) refracts the scene behind.
//! - Without blur (GNOME, X11, VMs, or CPU `tiny-skia`), surfaces step up to deep
//!   high-contrast smoked obsidian (`α 0.85–0.90`).
//! - Zero blue color bias anywhere: active modifiers and layer lenses use pure frosted
//!   crystal white and optical light/depth physics.

use iced::{
    Background, Border, Color, Degrees, Gradient, Padding, Radians, Shadow, Theme, Vector, border,
    gradient::Linear,
    widget::{button, container},
};

// ---------------------------------------------------------------------------
// Layout & spacing tokens
// ---------------------------------------------------------------------------

/// Visual margin between the floating keyboard dock and left/right/bottom screen edges.
pub const SCREEN_MARGIN: f32 = 14.0;
/// Shadow apron padding inside the layer surface when running on `wgpu`.
/// Left/right/bottom match `SCREEN_MARGIN` so the compositor margin drops to 0
/// while the visible dock edges stay exactly 14 px from the screen edges.
pub const SHADOW_PAD_TOP: f32 = 26.0;
pub const SHADOW_PAD_RIGHT: f32 = SCREEN_MARGIN;
pub const SHADOW_PAD_BOTTOM: f32 = SCREEN_MARGIN;
pub const SHADOW_PAD_LEFT: f32 = SCREEN_MARGIN;
/// Compositor margin (top, right, bottom, left) on CPU `tiny-skia` fallback.
pub const LAYER_MARGIN: i32 = SCREEN_MARGIN as i32;

/// Visual height of the floating keyboard dock (excluding shadow apron).
/// Includes the 40 px live preview bar above the toolbar.
pub const DOCK_HEIGHT: f32 = 396.0;
/// Live text preview bar height above the utility toolbar.
pub const PREVIEW_BAR_HEIGHT: f32 = 40.0;
/// Default floating preview window width (matches 1280×720 minus 14px left/right margins).
pub const FLOATING_WIDTH: f32 = 1280.0 - SCREEN_MARGIN * 2.0;
/// Layer surface height on `wgpu` including top/bottom shadow apron.
pub const LAYER_SURFACE_HEIGHT_GPU: u32 =
    (DOCK_HEIGHT + SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM) as u32;

pub const DOCK_PAD: Padding = Padding {
    top: 8.0,
    right: 12.0,
    bottom: 10.0,
    left: 12.0,
};
pub const TOP_BAR_HEIGHT: f32 = 42.0;
pub const KEY_GAP: f32 = 5.0;
pub const ROW_GAP: f32 = 5.0;
pub const SECTION_GAP: f32 = 8.0;

// ---------------------------------------------------------------------------
// Concentric corner radii
// ---------------------------------------------------------------------------

pub const RADIUS_DOCK: f32 = 24.0;
pub const RADIUS_KEY: f32 = 11.0;
pub const RADIUS_TRACK: f32 = 14.0;
pub const RADIUS_PILL: f32 = 12.0;
pub const RADIUS_BANNER: f32 = 10.0;
pub const RADIUS_FULL: f32 = 999.0;

// ---------------------------------------------------------------------------
// Color palette (Pure Achromatic Optical Liquid Glass — Zero Blue Bias)
// ---------------------------------------------------------------------------

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba8(r, g, b, a)
}

// Pure frosted crystal white (active sticky modifiers, CapsLock)
pub const CRYSTAL_ACTIVE: Color = rgba(255, 255, 255, 0.92);
pub const CRYSTAL_HOVER: Color = rgba(255, 255, 255, 0.98);
pub const CRYSTAL_PRESSED: Color = rgba(226, 226, 228, 0.88);
/// Dark obsidian ink `#0c0f16` on frosted crystal white keys/badges.
pub const ON_CRYSTAL: Color = rgba(12, 15, 22, 1.0);

// Smoked obsidian glass: fallback without compositor blur (α 0.85–0.90).
pub const SHELL_TOP: Color = rgba(22, 22, 24, 0.85);
pub const SHELL_MID: Color = rgba(12, 12, 14, 0.90);
pub const SHELL_BOT: Color = rgba(17, 17, 19, 0.86);

// Smoked obsidian glass: active Wayland compositor blur (α 0.55–0.62).
pub const SHELL_BLUR_TOP: Color = rgba(16, 16, 18, 0.55);
pub const SHELL_BLUR_MID: Color = rgba(10, 10, 12, 0.62);
pub const SHELL_BLUR_BOT: Color = rgba(14, 14, 16, 0.57);

// Alphanumeric glass keys (tactile translucent frosted glass)
pub const KEY_ALPHA_TOP: Color = rgba(255, 255, 255, 0.10);
pub const KEY_ALPHA_BOT: Color = rgba(255, 255, 255, 0.045);
pub const KEY_ALPHA_HOVER_TOP: Color = rgba(255, 255, 255, 0.18);
pub const KEY_ALPHA_HOVER_BOT: Color = rgba(255, 255, 255, 0.085);
pub const KEY_ALPHA_PRESSED: Color = rgba(255, 255, 255, 0.28);

// Special / modifier / arrow keys (deeper recessed smoked glass)
pub const KEY_SPECIAL_BG: Color = rgba(0, 0, 0, 0.30);
pub const KEY_SPECIAL_HOVER: Color = rgba(255, 255, 255, 0.11);
pub const KEY_SPECIAL_PRESSED: Color = rgba(255, 255, 255, 0.20);

// Focus Mode C (Pure Achromatic Optical Liquid Glass — Zero Color Bias):
// Focused keycap lifts into luminous frosted crystal with a crisp 1.75 px white border
// and subtle white outer glow, while unfocused keys recede slightly.
pub const KEY_FOCUS_TOP: Color = rgba(255, 255, 255, 0.36);
pub const KEY_FOCUS_BOT: Color = rgba(255, 255, 255, 0.28);
pub const KEY_FOCUS_PRESSED: Color = rgba(255, 255, 255, 0.44);
pub const RIM_KEY_FOCUS: Color = rgba(255, 255, 255, 0.92);
pub const RIM_KEY_FOCUS_WIDTH: f32 = 1.75;

pub const KEY_ALPHA_DIM_TOP: Color = rgba(255, 255, 255, 0.065);
pub const KEY_ALPHA_DIM_BOT: Color = rgba(255, 255, 255, 0.03);
pub const KEY_SPECIAL_DIM_BG: Color = rgba(0, 0, 0, 0.34);
pub const RIM_KEY_ALPHA_DIM: Color = rgba(255, 255, 255, 0.09);
pub const RIM_KEY_SPECIAL_DIM: Color = rgba(255, 255, 255, 0.07);

pub const KEY_FOCUS_GLOW_GPU: Shadow = Shadow {
    color: rgba(255, 255, 255, 0.26),
    offset: Vector::ZERO,
    blur_radius: 10.0,
};

// Pure monochrome controller badge pills (zero Xbox color tints)
pub const PAD_BADGE_BG: Color = rgba(255, 255, 255, 0.11);
pub const PAD_BADGE_BORDER: Color = rgba(255, 255, 255, 0.24);
pub const PAD_BADGE_TEXT: Color = rgba(238, 238, 238, 0.88);
pub const RADIUS_BADGE: f32 = 4.0;

// Recessed tracks & utility pills
pub const TRACK_BG: Color = rgba(0, 0, 0, 0.38);
pub const GLASS_LENS_TOP: Color = rgba(255, 255, 255, 0.23);
pub const GLASS_LENS_BOT: Color = rgba(255, 255, 255, 0.12);
pub const GLASS_LENS_HOVER_TOP: Color = rgba(255, 255, 255, 0.29);
pub const GLASS_LENS_HOVER_BOT: Color = rgba(255, 255, 255, 0.16);
pub const GLASS_PILL: Color = rgba(255, 255, 255, 0.075);
pub const GLASS_PILL_HOVER: Color = rgba(255, 255, 255, 0.15);
pub const GLASS_PILL_PRESSED: Color = rgba(255, 255, 255, 0.05);

// Hairline rims
pub const RIM_KEY_ALPHA: Color = rgba(255, 255, 255, 0.14);
pub const RIM_KEY_ALPHA_HOVER: Color = rgba(255, 255, 255, 0.30);
pub const RIM_KEY_SPECIAL: Color = rgba(255, 255, 255, 0.10);
pub const RIM_KEY_SPECIAL_HOVER: Color = rgba(255, 255, 255, 0.22);
pub const RIM_TRACK: Color = rgba(255, 255, 255, 0.085);
pub const RIM_LENS: Color = rgba(255, 255, 255, 0.44);
pub const RIM_PILL: Color = rgba(255, 255, 255, 0.12);
pub const RIM_CRYSTAL: Color = rgba(255, 255, 255, 0.96);

// Text hierarchy (pure achromatic grayscale — zero blue bias)
pub const TEXT_PRIMARY: Color = rgba(252, 252, 252, 0.98);
pub const TEXT_SECONDARY: Color = rgba(232, 232, 232, 0.92);
pub const TEXT_MUTED: Color = rgba(218, 218, 218, 0.84);
pub const TEXT_HINT: Color = rgba(232, 232, 232, 0.88);
pub const TEXT_DIM_PRIMARY: Color = rgba(224, 224, 224, 0.84);
pub const TEXT_DIM_SECONDARY: Color = rgba(212, 212, 212, 0.78);

// Pure achromatic status & close-hover tokens (high-contrast frosted neutral glass)
pub const WARN_TEXT: Color = rgba(248, 248, 248, 0.96);
pub const WARN_BG: Color = rgba(255, 255, 255, 0.14);
pub const WARN_BORDER: Color = rgba(255, 255, 255, 0.42);

pub const DANGER_TEXT: Color = rgba(255, 255, 255, 1.0);
pub const DANGER_SOFT_HOVER: Color = rgba(255, 255, 255, 0.24);
pub const DANGER_BORDER: Color = rgba(255, 255, 255, 0.52);

// GPU-only dock shadow (`iced_tiny_skia` 0.14.1 ignores clip_mask on quad shadows).
pub const DOCK_SHADOW_GPU: Shadow = Shadow {
    color: rgba(0, 0, 0, 0.48),
    offset: Vector::new(0.0, 10.0),
    blur_radius: 26.0,
};

pub const fn dock_shadow(is_gpu: bool) -> Shadow {
    if is_gpu {
        DOCK_SHADOW_GPU
    } else {
        Shadow {
            color: Color::TRANSPARENT,
            offset: Vector::ZERO,
            blur_radius: 0.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Tone adaptation
// ---------------------------------------------------------------------------

/// The palette above is written for dark glass. Over a bright backdrop the
/// glass turns light, so white ink and overlays become dark ones.
pub fn ink(c: Color) -> Color {
    match crate::glass::tone() {
        crate::glass::Tone::Dark => c,
        crate::glass::Tone::Light => on_light(c),
    }
}

fn on_light(c: Color) -> Color {
    let (max, min) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    if max - min > 0.15 {
        // A status colour: same hue, deep enough to read on pale glass.
        Color::from_rgba(c.r * 0.55, c.g * 0.55, c.b * 0.55, c.a)
    } else if max > 0.5 {
        Color::from_rgba(0.05, 0.06, 0.08, c.a)
    } else {
        Color::from_rgba(c.r, c.g, c.b, c.a * 0.25)
    }
}

/// Ink on a solid crystal surface: the opposite of the current tone's.
pub fn on_crystal() -> Color {
    match crate::glass::tone() {
        crate::glass::Tone::Dark => ON_CRYSTAL,
        crate::glass::Tone::Light => TEXT_PRIMARY,
    }
}

// ---------------------------------------------------------------------------
// Gradients
// ---------------------------------------------------------------------------

fn linear(css_deg: f32, stops: &[(f32, Color)]) -> Background {
    let mut grad = Linear::new(Radians::from(Degrees(css_deg)));
    for &(offset, color) in stops {
        grad = grad.add_stop(offset, color);
    }
    Background::Gradient(Gradient::Linear(grad))
}

pub fn shell_bg(blur_active: bool) -> Background {
    if blur_active {
        linear(
            165.0,
            &[
                (0.0, SHELL_BLUR_TOP),
                (0.55, SHELL_BLUR_MID),
                (1.0, SHELL_BLUR_BOT),
            ],
        )
    } else {
        linear(
            165.0,
            &[(0.0, SHELL_TOP), (0.55, SHELL_MID), (1.0, SHELL_BOT)],
        )
    }
}

pub fn alpha_key_bg(hovered: bool) -> Background {
    if hovered {
        linear(
            180.0,
            &[(0.0, KEY_ALPHA_HOVER_TOP), (1.0, KEY_ALPHA_HOVER_BOT)],
        )
    } else {
        linear(180.0, &[(0.0, KEY_ALPHA_TOP), (1.0, KEY_ALPHA_BOT)])
    }
}

pub fn alpha_key_dim_bg() -> Background {
    linear(
        180.0,
        &[(0.0, KEY_ALPHA_DIM_TOP), (1.0, KEY_ALPHA_DIM_BOT)],
    )
}

pub fn focus_key_bg() -> Background {
    linear(180.0, &[(0.0, KEY_FOCUS_TOP), (1.0, KEY_FOCUS_BOT)])
}

pub fn pad_badge_style(solid: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        if solid {
            container::Style {
                background: Some(Color { a: 0.14, ..on_crystal() }.into()),
                border: Border {
                    color: Color { a: 0.30, ..on_crystal() },
                    width: 1.0,
                    radius: RADIUS_BADGE.into(),
                },
                text_color: Some(on_crystal()),
                ..container::Style::default()
            }
        } else {
            container::Style {
                background: Some(ink(PAD_BADGE_BG).into()),
                border: Border {
                    color: ink(PAD_BADGE_BORDER),
                    width: 1.0,
                    radius: RADIUS_BADGE.into(),
                },
                text_color: Some(ink(PAD_BADGE_TEXT)),
                ..container::Style::default()
            }
        }
    }
}

pub fn glass_lens_bg(hovered: bool) -> Background {
    if hovered {
        linear(
            180.0,
            &[(0.0, GLASS_LENS_HOVER_TOP), (1.0, GLASS_LENS_HOVER_BOT)],
        )
    } else {
        linear(180.0, &[(0.0, GLASS_LENS_TOP), (1.0, GLASS_LENS_BOT)])
    }
}

// ---------------------------------------------------------------------------
// Container styles
// ---------------------------------------------------------------------------

pub fn dock_outer_style(is_gpu: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: None,
        border: border::rounded(RADIUS_DOCK),
        shadow: dock_shadow(is_gpu),
        ..container::Style::default()
    }
}

pub fn dock_inner_style(blur_active: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(shell_bg(blur_active)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_DOCK.into(),
        },
        text_color: Some(ink(TEXT_PRIMARY)),
        ..container::Style::default()
    }
}

/// Transparent inner style when the optical glass shader paints the dock.
pub fn dock_inner_shader_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: None,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_DOCK.into(),
        },
        text_color: Some(ink(TEXT_PRIMARY)),
        ..container::Style::default()
    }
}

/// Transparent preview bar style when the optical glass shader paints it.
pub fn preview_bar_shader_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: None,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        text_color: Some(ink(TEXT_PRIMARY)),
        ..container::Style::default()
    }
}

pub fn preview_bar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(ink(rgba(255, 255, 255, 0.065)))),
        border: Border {
            color: ink(rgba(255, 255, 255, 0.14)),
            width: 1.0,
            radius: RADIUS_PILL.into(),
        },
        text_color: Some(ink(TEXT_PRIMARY)),
        ..container::Style::default()
    }
}

pub fn segmented_track_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(ink(TRACK_BG).into()),
        border: Border {
            color: ink(RIM_TRACK),
            width: 1.0,
            radius: RADIUS_TRACK.into(),
        },
        ..container::Style::default()
    }
}

pub fn mod_badge_style(locked: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(
            if locked {
                CRYSTAL_ACTIVE
            } else {
                ink(rgba(255, 255, 255, 0.20))
            }
            .into(),
        ),
        border: Border {
            color: if locked { RIM_CRYSTAL } else { ink(RIM_LENS) },
            width: 1.0,
            radius: RADIUS_FULL.into(),
        },
        text_color: Some(if locked { ON_CRYSTAL } else { ink(TEXT_PRIMARY) }),
        ..container::Style::default()
    }
}

pub fn status_banner_style(is_preview: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        if is_preview {
            container::Style {
                background: Some(ink(rgba(255, 255, 255, 0.07)).into()),
                border: Border {
                    color: ink(rgba(255, 255, 255, 0.14)),
                    width: 1.0,
                    radius: RADIUS_BANNER.into(),
                },
                text_color: Some(ink(TEXT_SECONDARY)),
                ..container::Style::default()
            }
        } else {
            container::Style {
                background: Some(ink(WARN_BG).into()),
                border: Border {
                    color: ink(WARN_BORDER),
                    width: 1.0,
                    radius: RADIUS_BANNER.into(),
                },
                text_color: Some(ink(WARN_TEXT)),
                ..container::Style::default()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Keycap & utility button styles
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStyleKind {
    Alpha,
    Special,
    ActiveCrystal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyVisual {
    pub kind: KeyStyleKind,
    pub focused: bool,
    pub dimmed: bool,
    pub is_gpu: bool,
    /// True when the optical glass shader paints this key's background.
    pub shader_bg: bool,
}

impl KeyVisual {
    pub const fn new(kind: KeyStyleKind, focused: bool, dimmed: bool, is_gpu: bool) -> Self {
        Self {
            kind,
            focused,
            dimmed,
            is_gpu,
            shader_bg: false,
        }
    }

    pub const fn with_shader_bg(mut self, shader_bg: bool) -> Self {
        self.shader_bg = shader_bg;
        self
    }
}

pub fn key_button_style(visual: KeyVisual) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);

        if visual.shader_bg {
            // Glass, focus and press are all painted by the shader; a hover
            // wash is the only thing left to Iced.
            let text_color = match (visual.kind, visual.focused) {
                (KeyStyleKind::ActiveCrystal, _) => on_crystal(),
                (KeyStyleKind::Special, false) => ink(TEXT_SECONDARY),
                _ => ink(TEXT_PRIMARY),
            };
            let wash = if hovered && !pressed {
                ink(rgba(255, 255, 255, 0.07))
            } else {
                Color::TRANSPARENT
            };
            return button::Style {
                background: Some(wash.into()),
                text_color,
                border: border::rounded(RADIUS_KEY),
                shadow: Shadow::default(),
                snap: true,
            };
        }

        if visual.focused {
            let (bg, border_color, text_color) = match visual.kind {
                KeyStyleKind::ActiveCrystal => {
                    let bg = if pressed {
                        Background::Color(CRYSTAL_PRESSED)
                    } else {
                        Background::Color(CRYSTAL_HOVER)
                    };
                    (bg, RIM_CRYSTAL, ON_CRYSTAL)
                }
                KeyStyleKind::Alpha | KeyStyleKind::Special => {
                    let bg = if pressed {
                        Background::Color(KEY_FOCUS_PRESSED)
                    } else {
                        focus_key_bg()
                    };
                    (bg, RIM_KEY_FOCUS, ink(TEXT_PRIMARY))
                }
            };
            let shadow = if visual.is_gpu {
                KEY_FOCUS_GLOW_GPU
            } else {
                Shadow::default()
            };
            return button::Style {
                background: Some(bg),
                text_color,
                border: Border {
                    color: border_color,
                    width: RIM_KEY_FOCUS_WIDTH,
                    radius: RADIUS_KEY.into(),
                },
                shadow,
                snap: true,
            };
        }

        let (bg, border_color, text_color) = match visual.kind {
            KeyStyleKind::Alpha => {
                let bg = if pressed {
                    Background::Color(KEY_ALPHA_PRESSED)
                } else if hovered {
                    alpha_key_bg(true)
                } else if visual.dimmed {
                    alpha_key_dim_bg()
                } else {
                    alpha_key_bg(false)
                };
                let rim = if pressed {
                    ink(RIM_LENS)
                } else if hovered {
                    RIM_KEY_ALPHA_HOVER
                } else if visual.dimmed {
                    RIM_KEY_ALPHA_DIM
                } else {
                    RIM_KEY_ALPHA
                };
                let fg = if visual.dimmed && !hovered && !pressed {
                    ink(TEXT_DIM_PRIMARY)
                } else {
                    ink(TEXT_PRIMARY)
                };
                (bg, rim, fg)
            }
            KeyStyleKind::Special => {
                let bg = if pressed {
                    Background::Color(KEY_SPECIAL_PRESSED)
                } else if hovered {
                    Background::Color(KEY_SPECIAL_HOVER)
                } else if visual.dimmed {
                    Background::Color(KEY_SPECIAL_DIM_BG)
                } else {
                    Background::Color(KEY_SPECIAL_BG)
                };
                let rim = if pressed {
                    ink(RIM_LENS)
                } else if hovered {
                    ink(RIM_KEY_SPECIAL_HOVER)
                } else if visual.dimmed {
                    RIM_KEY_SPECIAL_DIM
                } else {
                    RIM_KEY_SPECIAL
                };
                let fg = if hovered || pressed {
                    ink(TEXT_PRIMARY)
                } else if visual.dimmed {
                    ink(TEXT_DIM_SECONDARY)
                } else {
                    ink(TEXT_SECONDARY)
                };
                (bg, rim, fg)
            }
            KeyStyleKind::ActiveCrystal => {
                let bg = if pressed {
                    Background::Color(CRYSTAL_PRESSED)
                } else if hovered {
                    Background::Color(CRYSTAL_HOVER)
                } else {
                    Background::Color(CRYSTAL_ACTIVE)
                };
                (bg, RIM_CRYSTAL, ON_CRYSTAL)
            }
        };

        button::Style {
            background: Some(bg),
            text_color,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: RADIUS_KEY.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// A button whose glass is painted underneath it.
fn glass_text(color: Color, wash: Color) -> button::Style {
    button::Style {
        background: Some(wash.into()),
        text_color: color,
        border: border::rounded(RADIUS_PILL),
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn segment_button_style(
    selected: bool,
    shader: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        if shader {
            let hovered = matches!(status, button::Status::Hovered);
            let color = if selected || hovered { TEXT_PRIMARY } else { TEXT_SECONDARY };
            return glass_text(ink(color), Color::TRANSPARENT);
        }
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let (bg, border_color, border_width, text_color) = if selected {
            let bg = if pressed {
                Background::Color(ink(rgba(255, 255, 255, 0.16)))
            } else {
                glass_lens_bg(hovered)
            };
            (bg, ink(RIM_LENS), 1.0, ink(TEXT_PRIMARY))
        } else if pressed {
            (
                Background::Color(ink(GLASS_PILL_PRESSED)),
                Color::TRANSPARENT,
                0.0,
                ink(TEXT_PRIMARY),
            )
        } else if hovered {
            (
                Background::Color(ink(rgba(255, 255, 255, 0.08))),
                ink(rgba(255, 255, 255, 0.14)),
                1.0,
                ink(TEXT_PRIMARY),
            )
        } else {
            (
                Background::Color(Color::TRANSPARENT),
                Color::TRANSPARENT,
                0.0,
                ink(TEXT_MUTED),
            )
        };

        button::Style {
            background: Some(bg),
            text_color,
            border: Border {
                color: border_color,
                width: border_width,
                radius: RADIUS_PILL.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn utility_pill_style(
    danger_hover: bool,
    shader: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        if shader {
            let hovered = matches!(status, button::Status::Hovered);
            let color = if hovered { TEXT_PRIMARY } else { TEXT_SECONDARY };
            let wash = if hovered { rgba(255, 255, 255, 0.07) } else { Color::TRANSPARENT };
            return glass_text(ink(color), ink(wash));
        }
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);

        let (bg, border_color, text_color) = if danger_hover && (hovered || pressed) {
            (
                if pressed {
                    ink(rgba(255, 255, 255, 0.16))
                } else {
                    ink(DANGER_SOFT_HOVER)
                },
                ink(DANGER_BORDER),
                ink(DANGER_TEXT),
            )
        } else {
            (
                if pressed {
                    ink(GLASS_PILL_PRESSED)
                } else if hovered {
                    ink(GLASS_PILL_HOVER)
                } else {
                    ink(GLASS_PILL)
                },
                if hovered { ink(RIM_KEY_SPECIAL_HOVER) } else { ink(RIM_PILL) },
                if hovered {
                    ink(TEXT_PRIMARY)
                } else {
                    ink(TEXT_SECONDARY)
                },
            )
        };

        button::Style {
            background: Some(bg.into()),
            text_color,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: RADIUS_PILL.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(c: Color) -> f32 {
        fn channel(v: f32) -> f32 {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
    }

    fn contrast_ratio(a: Color, b: Color) -> f32 {
        let l1 = relative_luminance(a);
        let l2 = relative_luminance(b);
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    fn composite_over(fg: Color, bg: Color) -> Color {
        Color::from_rgba(
            fg.r * fg.a + bg.r * (1.0 - fg.a),
            fg.g * fg.a + bg.g * (1.0 - fg.a),
            fg.b * fg.a + bg.b * (1.0 - fg.a),
            1.0,
        )
    }

    #[test]
    fn glass_alpha_ranges_match_spec() {
        for c in [SHELL_BLUR_TOP, SHELL_BLUR_MID, SHELL_BLUR_BOT] {
            assert!(
                (0.55..=0.62).contains(&c.a),
                "blur surface alpha {} out of 0.55..=0.62",
                c.a
            );
        }
        for c in [SHELL_TOP, SHELL_MID, SHELL_BOT] {
            assert!(
                (0.85..=0.90).contains(&c.a),
                "fallback surface alpha {} out of 0.85..=0.90",
                c.a
            );
        }
        assert!((CRYSTAL_ACTIVE.a - 0.92).abs() < 0.001);
        assert_eq!(ON_CRYSTAL, Color::from_rgba8(0x0c, 0x0f, 0x16, 1.0));
    }

    #[test]
    fn palette_is_achromatic_without_blue_bias() {
        for (name, c) in [
            ("SHELL_TOP", SHELL_TOP),
            ("SHELL_MID", SHELL_MID),
            ("SHELL_BOT", SHELL_BOT),
            ("SHELL_BLUR_TOP", SHELL_BLUR_TOP),
            ("SHELL_BLUR_MID", SHELL_BLUR_MID),
            ("SHELL_BLUR_BOT", SHELL_BLUR_BOT),
            ("CRYSTAL_ACTIVE", CRYSTAL_ACTIVE),
            ("KEY_ALPHA_TOP", KEY_ALPHA_TOP),
            ("KEY_SPECIAL_BG", KEY_SPECIAL_BG),
            ("TEXT_PRIMARY", TEXT_PRIMARY),
            ("TEXT_SECONDARY", TEXT_SECONDARY),
            ("TEXT_HINT", TEXT_HINT),
            ("TEXT_DIM_PRIMARY", TEXT_DIM_PRIMARY),
            ("TEXT_DIM_SECONDARY", TEXT_DIM_SECONDARY),
            ("WARN_TEXT", WARN_TEXT),
            ("WARN_BG", WARN_BG),
            ("WARN_BORDER", WARN_BORDER),
            ("DANGER_TEXT", DANGER_TEXT),
            ("DANGER_SOFT_HOVER", DANGER_SOFT_HOVER),
            ("DANGER_BORDER", DANGER_BORDER),
            ("KEY_FOCUS_TOP", KEY_FOCUS_TOP),
            ("KEY_FOCUS_BOT", KEY_FOCUS_BOT),
            ("RIM_KEY_FOCUS", RIM_KEY_FOCUS),
            ("KEY_FOCUS_GLOW_GPU", KEY_FOCUS_GLOW_GPU.color),
            ("PAD_BADGE_BG", PAD_BADGE_BG),
            ("PAD_BADGE_BORDER", PAD_BADGE_BORDER),
            ("PAD_BADGE_TEXT", PAD_BADGE_TEXT),
        ] {
            assert!(
                (c.b - c.r).abs() <= 0.015 && (c.g - c.r).abs() <= 0.015,
                "{name} is not achromatic: r={} g={} b={}",
                c.r,
                c.g,
                c.b
            );
        }
    }

    #[test]
    fn text_contrast_ratios_are_crisp() {
        let dark_bg = composite_over(SHELL_MID, Color::BLACK);
        let light_bg = composite_over(CRYSTAL_ACTIVE, dark_bg);

        assert!(
            contrast_ratio(TEXT_PRIMARY, dark_bg) >= 14.0,
            "primary text contrast on obsidian too low"
        );
        assert!(
            contrast_ratio(ON_CRYSTAL, light_bg) >= 14.0,
            "obsidian ink contrast on crystal white too low"
        );
        // Even over a pure white background, fallback smoked obsidian stays readable.
        let worst_case_bg = composite_over(SHELL_MID, Color::WHITE);
        assert!(
            contrast_ratio(TEXT_PRIMARY, worst_case_bg) >= 12.0,
            "fallback contrast over white wallpaper too low"
        );
    }
}
