use iced::widget::{button, center, column, container, mouse_area, opaque, row, stack, text};
use iced::{Element, Length};

use crate::ui::theme::{self, AppPalette};

/// Wrap `base` with a centered, dimmed modal overlay when `modal` is `Some`.
pub fn with_modal<'a, M: Clone + 'a>(
    base: impl Into<Element<'a, M>>,
    modal: Option<Element<'a, M>>,
    on_dismiss: M,
) -> Element<'a, M> {
    match modal {
        None => base.into(),
        Some(dialog) => stack![
            base.into(),
            opaque(
                mouse_area(
                    center(opaque(dialog))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(|_| theme::modal_scrim_style())
                )
                .on_press(on_dismiss)
            )
        ]
        .into(),
    }
}

/// Standard rounded confirmation dialog card.
pub fn confirm_dialog<'a, M: Clone + 'a>(
    palette: AppPalette,
    title: impl Into<String>,
    body: impl Into<String>,
    confirm_label: impl Into<String>,
    destructive: bool,
    on_confirm: M,
    on_cancel: M,
) -> Element<'a, M> {
    let confirm_btn = if destructive {
        button(text(confirm_label.into()).size(13))
            .padding([9, 16])
            .style(theme::destructive_button(palette))
            .on_press(on_confirm)
    } else {
        button(text(confirm_label.into()).size(13))
            .padding([9, 16])
            .style(theme::primary_button(palette))
            .on_press(on_confirm)
    };

    let card_content = column![
        text(title.into()).size(18).color(palette.text),
        text(body.into()).size(14).color(palette.text_secondary),
        row![
            button(text("Cancel").size(13))
                .padding([9, 16])
                .style(theme::secondary_button(palette))
                .on_press(on_cancel),
            confirm_btn,
        ]
        .spacing(10),
    ]
    .spacing(14);

    container(card_content)
        .padding(22)
        .width(Length::Fixed(460.0))
        .style(move |_| theme::card_style(palette))
        .into()
}
