use iced::widget::{column, container, row, text};
use iced::{Element, Length};

use crate::ui::theme::{self, AppPalette};

/// Rounded Apple-style card container on the 4px spacing grid.
pub fn card<'a, M: 'a>(
    palette: AppPalette,
    content: impl Into<Element<'a, M>>,
) -> container::Container<'a, M> {
    container(content)
        .padding(20)
        .width(Length::Fill)
        .style(move |_| theme::card_style(palette))
}

/// Section header with title and optional muted subtitle.
pub fn section_header<'a, M: 'a>(
    palette: AppPalette,
    title: impl Into<String>,
    subtitle: Option<String>,
) -> Element<'a, M> {
    let mut col = column![
        text(title.into())
            .size(16)
            .font(theme::HEADING)
            .color(palette.text)
    ]
    .spacing(4);
    if let Some(sub) = subtitle {
        col = col.push(text(sub).size(13).color(palette.text_secondary));
    }
    col.into()
}

/// Key-value detail row used inside info cards.
pub fn detail_row<'a, M: 'a>(
    palette: AppPalette,
    label: impl Into<String>,
    value: impl Into<String>,
) -> Element<'a, M> {
    row![
        text(label.into())
            .size(13)
            .color(palette.text_secondary)
            .width(Length::FillPortion(2)),
        text(value.into())
            .size(13)
            .color(palette.text)
            .width(Length::FillPortion(3)),
    ]
    .spacing(12)
    .into()
}
