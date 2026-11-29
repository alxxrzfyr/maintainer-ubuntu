use iced::widget::{column, container, text};
use iced::{Element, Length};

use crate::ui::theme::{self, AppPalette};

/// Crisp stat card: label, primary figure, and optional comparison/footer.
pub fn metric_tile<'a, M: 'a>(
    palette: AppPalette,
    title: &'a str,
    value: impl Into<String>,
    subtitle: impl Into<String>,
    footer: Option<Element<'a, M>>,
) -> Element<'a, M> {
    let mut body = column![
        text(title).size(13).color(palette.text_secondary),
        text(value.into()).size(24).color(palette.text),
        text(subtitle.into()).size(12).color(palette.text_muted),
    ]
    .spacing(4);

    if let Some(extra) = footer {
        body = body.push(extra);
    }

    container(body)
        .padding(20)
        .width(Length::Fill)
        .style(move |_| theme::card_style(palette))
        .into()
}
