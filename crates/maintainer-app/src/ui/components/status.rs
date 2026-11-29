use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length};

use crate::ui::components::pill::{PillTone, status_pill};
use crate::ui::theme::{self, AppPalette};

/// Unified empty/unavailable/error card with optional action button.
pub fn status_card<'a, M: Clone + 'a>(
    palette: AppPalette,
    badge: &'a str,
    tone: PillTone,
    title: impl Into<String>,
    detail: impl Into<String>,
    action: Option<(&'a str, M)>,
) -> Element<'a, M> {
    let mut col = column![
        status_pill(palette, badge, tone),
        text(title.into()).size(16).color(palette.text),
        text(detail.into()).size(13).color(palette.text_secondary),
    ]
    .spacing(8);

    if let Some((label, msg)) = action {
        col = col.push(
            button(text(label).size(13))
                .padding([8, 16])
                .style(theme::secondary_button(palette))
                .on_press(msg),
        );
    }

    container(col)
        .padding(20)
        .width(Length::Fill)
        .style(move |_| theme::card_style(palette))
        .into()
}

/// Quiet inline status banner for persistent error, warning, or success feedback.
pub fn inline_banner<'a, M: Clone + 'a>(
    palette: AppPalette,
    tone: PillTone,
    message: impl Into<String>,
    dismiss: Option<M>,
) -> Element<'a, M> {
    let (bg, fg) = match tone {
        PillTone::Success => (palette.success_soft, palette.success),
        PillTone::Warning => (palette.warning_soft, palette.warning),
        PillTone::Danger => (palette.danger_soft, palette.danger),
        _ => (palette.accent_soft, palette.accent),
    };
    let mut content = row![text(message.into()).size(13).color(fg).width(Length::Fill),]
        .align_y(Alignment::Center)
        .spacing(12);

    if let Some(msg) = dismiss {
        content = content.push(
            button(text("Dismiss").size(12))
                .padding([4, 8])
                .style(theme::ghost_button(palette))
                .on_press(msg),
        );
    }

    container(content)
        .padding([12, 16])
        .width(Length::Fill)
        .style(move |_| container::Style {
            text_color: Some(fg),
            background: Some(iced::Background::Color(bg)),
            border: iced::Border {
                color: palette.border,
                width: 1.0,
                radius: iced::border::Radius::from(12.0),
            },
            ..Default::default()
        })
        .into()
}
