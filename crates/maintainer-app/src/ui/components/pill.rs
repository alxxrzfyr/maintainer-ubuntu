use iced::widget::{button, container, row, text};
use iced::{Color, Element, Length};

use crate::ui::theme::{self, AppPalette};

/// Tone for semantic status pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

/// Rounded status pill badge.
pub fn status_pill<'a, M: 'a>(
    palette: AppPalette,
    label: impl Into<String>,
    tone: PillTone,
) -> Element<'a, M> {
    let (bg, fg, border) = match tone {
        PillTone::Neutral => (palette.well, palette.text_secondary, palette.border),
        PillTone::Accent => (palette.accent_soft, palette.accent, Color::TRANSPARENT),
        PillTone::Success => (palette.success_soft, palette.success, Color::TRANSPARENT),
        PillTone::Warning => (palette.warning_soft, palette.warning, Color::TRANSPARENT),
        PillTone::Danger => (palette.danger_soft, palette.danger, Color::TRANSPARENT),
    };
    container(text(label.into()).size(12).color(fg))
        .padding([4, 8])
        .style(move |_| theme::pill_style(bg, fg, border))
        .into()
}

/// Apple-style segmented control over a slice of `(label, value)` pairs.
pub fn segmented_control<'a, T, M>(
    palette: AppPalette,
    options: &[(&'a str, T)],
    active: T,
    on_select: impl Fn(T) -> M + 'a,
) -> Element<'a, M>
where
    T: Copy + PartialEq + 'a,
    M: Clone + 'a,
{
    let mut items = row![].spacing(4);
    for &(label, val) in options {
        let is_active = val == active;
        let btn = button(
            text(label)
                .size(13)
                .align_x(iced::alignment::Horizontal::Center),
        )
        .padding([8, 12])
        .style(theme::segmented_button(palette, is_active))
        .on_press(on_select(val));
        items = items.push(btn);
    }
    container(items)
        .padding(4)
        .width(Length::Shrink)
        .style(move |_| theme::well_style(palette))
        .into()
}
