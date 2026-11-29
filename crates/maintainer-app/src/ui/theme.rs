//! Maintainer's light and dark design tokens and `iced` style helpers.
//!
//! The blue navigation ramp follows the shipped icon's #3584E4 / #1C71D8
//! body and #62A0EA pulse, with separate shades for legible text. The logo's
//! yellow wrench (#F6D32D) is reserved for warnings.

use iced::border::Radius;
use iced::widget::{button, checkbox, container, progress_bar, text_input};
use iced::{Background, Border, Color, Font, Shadow, Vector, color};

pub const INTER: Font = Font::with_name("Inter");
pub const HEADING: Font = Font {
    weight: iced::font::Weight::Bold,
    // Google's v32 static asset has this legacy family name; its OS/2 weight is 700.
    ..Font::with_name("Nunito ExtraLight")
};

/// Semantic color palette for the light and dark appearances.
#[derive(Debug, Clone, Copy)]
pub struct AppPalette {
    pub is_dark: bool,
    /// Main content canvas.
    pub canvas: Color,
    /// Saturated end of the sidebar's tonal blue surface.
    pub sidebar: Color,
    pub sidebar_end: Color,
    pub sidebar_selection: Color,
    pub on_sidebar_selection: Color,
    /// Primary rounded card surface.
    pub card: Color,
    /// Elevated inner surface (segmented tracks, subtle wells).
    pub well: Color,
    pub plot: Color,
    /// Hairline border around cards and controls.
    pub border: Color,
    /// Visible outline for empty inputs and checkboxes.
    pub control_border: Color,
    /// Primary body text.
    pub text: Color,
    /// Secondary descriptive text.
    pub text_secondary: Color,
    /// Muted caption / meta text.
    pub text_muted: Color,
    /// Blue ink for inline actions and focus indicators.
    pub accent: Color,
    /// Solid blue for primary controls.
    pub primary_fill: Color,
    /// Foreground text on accent-filled buttons/pills.
    pub on_accent: Color,
    /// Soft tinted accent fill for active sidebar/pills.
    pub accent_soft: Color,
    /// Success / Healthy green.
    pub success: Color,
    pub success_soft: Color,
    /// Warning / Attention amber.
    pub warning: Color,
    pub warning_soft: Color,
    /// Danger / Critical red.
    pub danger: Color,
    pub danger_soft: Color,
    pub on_danger: Color,
    pub cpu: Color,
    /// Secondary telemetry series, independent of success status.
    pub memory: Color,
    pub memory_soft: Color,
    /// Soft neutral card drop shadow (light theme only; dark relies on surface steps).
    pub card_shadow: Shadow,
}

const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a)
}

pub const LIGHT_PALETTE: AppPalette = AppPalette {
    is_dark: false,
    canvas: color!(0xE9EEF5),
    sidebar: color!(0xB7D2F4),
    sidebar_end: color!(0xDDEAFC),
    sidebar_selection: color!(0x1C54B8),
    on_sidebar_selection: Color::WHITE,
    card: Color::WHITE,
    well: color!(0xE8EFFA),
    plot: color!(0xF2F6FB),
    border: color!(0xD3DFEF),
    control_border: color!(0x8798AD),
    text: color!(0x0E2036),
    text_secondary: color!(0x334B66),
    text_muted: color!(0x3A5270),
    accent: color!(0x1A5FD6),
    primary_fill: color!(0x1663E8),
    on_accent: Color::WHITE,
    accent_soft: color!(0xDCE9FF),
    success: color!(0x14624B),
    success_soft: color!(0xDFF0E8),
    warning: color!(0x7A4614),
    warning_soft: color!(0xFFF1C4),
    danger: color!(0x9E2B40),
    danger_soft: color!(0xF8E5E9),
    on_danger: Color::WHITE,
    cpu: color!(0x1B64DF),
    memory: color!(0x0A6F63),
    memory_soft: color!(0xE2F6F0),
    card_shadow: Shadow {
        color: rgba(0x00, 0x00, 0x00, 0.06),
        offset: Vector::new(0.0, 3.0),
        blur_radius: 12.0,
    },
};

pub const DARK_PALETTE: AppPalette = AppPalette {
    is_dark: true,
    canvas: color!(0x0D1627),
    sidebar: color!(0x154DA9),
    sidebar_end: color!(0x12346C),
    sidebar_selection: color!(0xBBD9FF),
    on_sidebar_selection: color!(0x102B60),
    card: color!(0x172841),
    well: color!(0x243B5E),
    plot: color!(0x11213B),
    border: color!(0x324C74),
    control_border: color!(0x68778C),
    text: color!(0xF4F8FF),
    text_secondary: color!(0xD9E7FF),
    text_muted: color!(0xC4D7F5),
    accent: color!(0xA4CFFF),
    primary_fill: color!(0x4384FF),
    on_accent: color!(0x091628),
    accent_soft: color!(0x214E96),
    success: color!(0x92DABB),
    success_soft: color!(0x243D35),
    warning: color!(0xFFDD4B),
    warning_soft: color!(0x473B23),
    danger: color!(0xFFAAB6),
    danger_soft: color!(0x452E3A),
    on_danger: color!(0x391A24),
    cpu: color!(0x69A9FF),
    memory: color!(0x4BE9C2),
    memory_soft: color!(0x165345),
    card_shadow: Shadow {
        color: Color::TRANSPARENT,
        offset: Vector::new(0.0, 0.0),
        blur_radius: 0.0,
    },
};

pub fn palette_for(is_dark: bool) -> AppPalette {
    if is_dark { DARK_PALETTE } else { LIGHT_PALETTE }
}

pub fn iced_theme(is_dark: bool) -> iced::Theme {
    static LIGHT: std::sync::OnceLock<iced::Theme> = std::sync::OnceLock::new();
    static DARK: std::sync::OnceLock<iced::Theme> = std::sync::OnceLock::new();
    let (slot, name) = if is_dark {
        (&DARK, "Ink")
    } else {
        (&LIGHT, "Porcelain")
    };
    slot.get_or_init(|| {
        let p = palette_for(is_dark);
        iced::Theme::custom(
            name.into(),
            iced::theme::Palette {
                background: p.canvas,
                text: p.text,
                primary: p.primary_fill,
                success: p.success,
                danger: p.danger,
            },
        )
    })
    .clone()
}

pub fn canvas_style(p: AppPalette) -> container::Style {
    container::Style {
        text_color: Some(p.text),
        background: Some(Background::Color(p.canvas)),
        ..Default::default()
    }
}

pub fn sidebar_style(p: AppPalette) -> container::Style {
    container::Style {
        text_color: Some(p.text),
        background: Some(Background::Gradient(
            iced::gradient::Linear::new(std::f32::consts::PI)
                .add_stop(0.0, p.sidebar)
                .add_stop(1.0, p.sidebar_end)
                .into(),
        )),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: Radius::from(0.0),
        },
        ..Default::default()
    }
}

pub fn card_style(p: AppPalette) -> container::Style {
    container::Style {
        text_color: Some(p.text),
        background: Some(Background::Color(p.card)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: Radius::from(16.0),
        },
        shadow: p.card_shadow,
    }
}

pub fn well_style(p: AppPalette) -> container::Style {
    container::Style {
        text_color: Some(p.text),
        background: Some(Background::Color(p.well)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: Radius::from(12.0),
        },
        ..Default::default()
    }
}

pub fn plot_style(p: AppPalette) -> container::Style {
    container::Style {
        background: Some(Background::Color(p.plot)),
        ..well_style(p)
    }
}

pub fn icon_well(fill: Color) -> container::Style {
    container::Style {
        background: Some(Background::Color(fill)),
        border: Border::default().rounded(8),
        ..Default::default()
    }
}

pub fn pill_style(bg: Color, fg: Color, border_color: Color) -> container::Style {
    container::Style {
        text_color: Some(fg),
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: Radius::from(999.0),
        },
        ..Default::default()
    }
}

pub fn modal_scrim_style() -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.45))),
        ..Default::default()
    }
}

pub fn primary_button(p: AppPalette) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(Background::Color(action_fill(p, p.primary_fill, status))),
        text_color: if status == button::Status::Disabled {
            p.text_muted
        } else {
            p.on_accent
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(8.0),
        },
        ..Default::default()
    }
}

pub fn secondary_button(p: AppPalette) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Active => p.card,
            button::Status::Hovered | button::Status::Pressed => p.well,
            button::Status::Disabled => Color { a: 0.50, ..p.well },
        };
        let text_color = if matches!(status, button::Status::Disabled) {
            p.text_muted
        } else {
            p.text
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: p.border,
                width: 1.0,
                radius: Radius::from(8.0),
            },
            ..Default::default()
        }
    }
}

pub fn ghost_button(p: AppPalette) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => Some(Background::Color(p.well)),
            _ => None,
        };
        button::Style {
            background: bg,
            text_color: match status {
                button::Status::Disabled => p.text_muted,
                _ => p.accent,
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(8.0),
            },
            ..Default::default()
        }
    }
}

pub fn destructive_button(p: AppPalette) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(Background::Color(action_fill(p, p.danger, status))),
        text_color: if status == button::Status::Disabled {
            p.text_muted
        } else {
            p.on_danger
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(8.0),
        },
        ..Default::default()
    }
}

fn action_fill(p: AppPalette, color: Color, status: button::Status) -> Color {
    let amount = match status {
        button::Status::Active => return color,
        button::Status::Hovered => 0.08,
        button::Status::Pressed => 0.16,
        button::Status::Disabled => return p.well,
    };
    let end = if p.is_dark { 1.0 } else { 0.0 };
    Color::from_rgb(
        color.r + (end - color.r) * amount,
        color.g + (end - color.g) * amount,
        color.b + (end - color.b) * amount,
    )
}

pub fn sidebar_nav_button(
    p: AppPalette,
    selected: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = if selected {
            Some(Background::Color(action_fill(
                p,
                p.sidebar_selection,
                status,
            )))
        } else {
            let opacity = match status {
                button::Status::Hovered => 0.08,
                button::Status::Pressed => 0.12,
                _ => 0.0,
            };
            (opacity > 0.0).then_some(Background::Color(Color {
                a: opacity,
                ..p.text
            }))
        };
        button::Style {
            background,
            text_color: if status == button::Status::Disabled {
                p.text_muted
            } else if selected {
                p.on_sidebar_selection
            } else {
                p.text
            },
            border: Border::default().rounded(9),
            ..Default::default()
        }
    }
}

pub fn segmented_button(
    p: AppPalette,
    active: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if active {
            Some(Background::Color(p.card))
        } else if matches!(status, button::Status::Hovered) {
            Some(Background::Color(Color { a: 0.5, ..p.card }))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: if active { p.text } else { p.text_secondary },
            border: Border {
                color: if active { p.border } else { Color::TRANSPARENT },
                width: if active { 1.0 } else { 0.0 },
                radius: Radius::from(8.0),
            },
            shadow: if active && !p.is_dark {
                Shadow {
                    color: rgba(0x00, 0x00, 0x00, 0.05),
                    offset: Vector::new(0.0, 1.0),
                    blur_radius: 2.0,
                }
            } else {
                Shadow::default()
            },
        }
    }
}

pub fn input_style(
    p: AppPalette,
) -> impl Fn(&iced::Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let border_color = match status {
            text_input::Status::Focused => p.accent,
            text_input::Status::Disabled => p.border,
            _ => p.control_border,
        };
        text_input::Style {
            background: Background::Color(p.card),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: Radius::from(8.0),
            },
            icon: p.text_secondary,
            placeholder: p.text_muted,
            value: p.text,
            selection: p.accent_soft,
        }
    }
}

pub fn progress_style(
    p: AppPalette,
    bar_color: Color,
) -> impl Fn(&iced::Theme) -> progress_bar::Style {
    move |_| progress_bar::Style {
        background: Background::Color(p.well),
        bar: Background::Color(bar_color),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(999.0),
        },
    }
}

pub fn checkbox_style(p: AppPalette) -> impl Fn(&iced::Theme, checkbox::Status) -> checkbox::Style {
    move |_, status| {
        let checked = matches!(
            status,
            checkbox::Status::Active { is_checked: true }
                | checkbox::Status::Hovered { is_checked: true }
                | checkbox::Status::Disabled { is_checked: true }
        );
        checkbox::Style {
            background: Background::Color(if checked { p.primary_fill } else { p.card }),
            icon_color: p.on_accent,
            border: Border {
                color: if checked {
                    p.primary_fill
                } else {
                    p.control_border
                },
                width: 1.5,
                radius: Radius::from(6.0),
            },
            text_color: Some(p.text),
        }
    }
}

/// Relative luminance per WCAG 2.1.
pub fn relative_luminance(c: Color) -> f32 {
    fn lin(v: f32) -> f32 {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// Contrast ratio between two opaque colors (1.0 .. 21.0).
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_palette_text_pairs_meet_wcag_aa() {
        for p in [LIGHT_PALETTE, DARK_PALETTE] {
            for surface in [p.canvas, p.sidebar, p.sidebar_end, p.card, p.well, p.plot] {
                for text in [p.text, p.text_secondary, p.text_muted] {
                    assert!(
                        contrast_ratio(text, surface) >= 4.5,
                        "{text:?} on {surface:?}"
                    );
                }
            }
            for (text, fill) in [
                (p.accent, p.accent_soft),
                (p.success, p.success_soft),
                (p.warning, p.warning_soft),
                (p.danger, p.danger_soft),
            ] {
                assert!(contrast_ratio(text, fill) >= 4.5, "{text:?} on {fill:?}");
            }
            for status in [
                button::Status::Active,
                button::Status::Hovered,
                button::Status::Pressed,
            ] {
                assert!(contrast_ratio(p.on_accent, action_fill(p, p.primary_fill, status)) >= 4.5);
                assert!(contrast_ratio(p.on_danger, action_fill(p, p.danger, status)) >= 4.5);
                assert!(
                    contrast_ratio(
                        p.on_sidebar_selection,
                        action_fill(p, p.sidebar_selection, status)
                    ) >= 4.5
                );
            }
            assert!(contrast_ratio(p.cpu, p.plot) >= 3.0);
            assert!(contrast_ratio(p.memory, p.plot) >= 3.0);
            assert!(
                contrast_ratio(p.text, p.card) >= 4.5,
                "text on card failed WCAG AA"
            );
            assert!(
                contrast_ratio(p.text, p.canvas) >= 4.5,
                "text on canvas failed WCAG AA"
            );
            assert!(
                contrast_ratio(p.text_secondary, p.card) >= 4.5,
                "secondary text on card failed WCAG AA"
            );
            assert!(
                contrast_ratio(p.accent, p.card) >= 4.5,
                "accent on card failed WCAG AA"
            );
            assert!(
                contrast_ratio(p.on_accent, p.accent) >= 4.5,
                "on_accent on accent failed WCAG AA"
            );
            assert!(
                contrast_ratio(p.success, p.card) >= 4.5,
                "success on card failed WCAG AA"
            );
            assert!(
                contrast_ratio(p.warning, p.card) >= 4.5,
                "warning on card failed WCAG AA"
            );
            assert!(
                contrast_ratio(p.danger, p.card) >= 4.5,
                "danger on card failed WCAG AA"
            );
        }
    }
}
