//! Application Settings & History page.

use iced::widget::{button, column, row, text, text_input};
use iced::{Alignment, Element, Length};

use maintainer_core::persistence::history::OperationStatus;

use crate::monitoring::format_bytes_human;
use crate::state::Theme;
use crate::ui::components::card::{card, section_header};
use crate::ui::components::pill::{PillTone, segmented_control, status_pill};
use crate::ui::theme::{self, AppPalette};
use crate::ui::{MaintainerApp, Message};

const MB: u64 = 1024 * 1024;
const GB: u64 = 1024 * MB;

/// Render the Settings page.
pub fn view(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let header = column![
        text("Settings")
            .size(24)
            .font(theme::HEADING)
            .color(palette.text),
        text("Customize appearance, monitoring speed, and scan exclusions")
            .size(13)
            .color(palette.text_secondary),
    ]
    .spacing(4);

    let appearance_card = card(
        palette,
        row![
            column![section_header(
                palette,
                "Appearance",
                Some("Choose light, dark, or match your system appearance".to_string()),
            )]
            .width(Length::Fill),
            segmented_control(
                palette,
                &[
                    ("System", Theme::System),
                    ("Light", Theme::Light),
                    ("Dark", Theme::Dark),
                ],
                app.settings.snapshot.theme,
                Message::SetTheme,
            ),
        ]
        .align_y(Alignment::Center)
        .spacing(12),
    );

    let monitoring_card = card(
        palette,
        column![
            section_header(
                palette,
                "Monitoring",
                Some("Control how often live system metrics refresh".to_string()),
            ),
            row![
                text("Active refresh rate")
                    .size(13)
                    .color(palette.text)
                    .width(Length::Fill),
                segmented_control(
                    palette,
                    &[("1s", 1u32), ("2s", 2u32), ("5s", 5u32)],
                    app.settings.snapshot.refresh_interval_secs,
                    Message::SetRefreshInterval,
                ),
            ]
            .align_y(Alignment::Center)
            .spacing(12),
            row![
                text("Background refresh rate")
                    .size(13)
                    .color(palette.text)
                    .width(Length::Fill),
                segmented_control(
                    palette,
                    &[("10s", 10u32), ("30s", 30u32), ("60s", 60u32)],
                    app.settings.snapshot.hidden_interval_secs,
                    Message::SetHiddenInterval,
                ),
            ]
            .align_y(Alignment::Center)
            .spacing(12),
        ]
        .spacing(12),
    );

    let storage_card = view_storage_card(app, palette);
    let privacy_card = view_privacy_card(app, palette);

    column![
        header,
        appearance_card,
        monitoring_card,
        storage_card,
        privacy_card,
    ]
    .spacing(16)
    .width(Length::Fill)
    .into()
}

fn view_storage_card(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let mut add_btn = button(text("Add").size(13))
        .padding([8, 16])
        .style(theme::primary_button(palette));
    if !app.exclusion_input.trim().is_empty() {
        add_btn = add_btn.on_press(Message::AddExclusion);
    }

    let mut col = column![
        section_header(
            palette,
            "Storage scans",
            Some("Configure large file thresholds and folders to skip during scans".to_string()),
        ),
        row![
            text("Large file threshold")
                .size(13)
                .color(palette.text)
                .width(Length::Fill),
            segmented_control(
                palette,
                &[
                    ("50 MB", 50 * MB),
                    ("100 MB", 100 * MB),
                    ("500 MB", 500 * MB),
                    ("1 GB", GB),
                ],
                app.settings.snapshot.large_file_threshold_bytes,
                Message::SetLargeFileThreshold,
            ),
        ]
        .align_y(Alignment::Center)
        .spacing(12),
        text("Excluded folders").size(13).color(palette.text),
        row![
            text_input("Add folder path to exclude...", &app.exclusion_input)
                .on_input(Message::ExclusionInputChanged)
                .on_submit(Message::AddExclusion)
                .padding([8, 12])
                .width(Length::Fill)
                .style(theme::input_style(palette)),
            add_btn,
        ]
        .align_y(Alignment::Center)
        .spacing(8),
    ]
    .spacing(12);

    if app.settings.snapshot.scan_exclusions.is_empty() {
        col = col.push(
            text("No folders excluded")
                .size(12)
                .color(palette.text_secondary),
        );
    } else {
        for (idx, path) in app.settings.snapshot.scan_exclusions.iter().enumerate() {
            col = col.push(
                row![
                    text(path).size(13).color(palette.text).width(Length::Fill),
                    button(text("Remove").size(12))
                        .padding([4, 12])
                        .style(theme::secondary_button(palette))
                        .on_press(Message::RemoveExclusion(idx)),
                ]
                .align_y(Alignment::Center)
                .spacing(12),
            );
        }
    }

    card(palette, col).into()
}

fn history_status_pill<'a>(palette: AppPalette, status: OperationStatus) -> Element<'a, Message> {
    let (label, tone) = match status {
        OperationStatus::Success => ("Success", PillTone::Success),
        OperationStatus::PartialFailure => ("Partial", PillTone::Warning),
        OperationStatus::Failure => ("Failed", PillTone::Danger),
        OperationStatus::Cancelled => ("Cancelled", PillTone::Neutral),
    };
    status_pill(palette, label, tone)
}

fn view_privacy_card(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let history_toggle = button(
        text(if app.history_expanded {
            "Hide history"
        } else {
            "Maintenance history"
        })
        .size(13),
    )
    .padding([8, 12])
    .style(theme::secondary_button(palette))
    .on_press(Message::ToggleHistoryExpanded);

    let mut col = column![
        section_header(
            palette,
            "Privacy & history",
            Some("Review local maintenance records or remove stored data".to_string()),
        ),
        row![
            history_toggle,
            button(text("Clear history").size(13))
                .padding([8, 12])
                .style(theme::secondary_button(palette))
                .on_press(Message::RequestClearHistory),
            button(text("Reset all data").size(13))
                .padding([8, 12])
                .style(theme::destructive_button(palette))
                .on_press(Message::RequestResetAllData),
        ]
        .align_y(Alignment::Center)
        .spacing(8),
    ]
    .spacing(12);

    if app.history_expanded {
        if app.history_entries.is_empty() {
            col = col.push(
                text("No maintenance history recorded yet")
                    .size(13)
                    .color(palette.text_secondary),
            );
        } else {
            for entry in &app.history_entries {
                let mut entry_row = row![
                    text(&entry.operation)
                        .size(13)
                        .color(palette.text)
                        .width(Length::Fill),
                    history_status_pill(palette, entry.status),
                ]
                .align_y(Alignment::Center)
                .spacing(12);
                if entry.recovered_bytes > 0 {
                    entry_row = entry_row.push(
                        text(format_bytes_human(entry.recovered_bytes))
                            .size(12)
                            .color(palette.text_secondary),
                    );
                }
                col = col.push(entry_row);
            }
        }
    }

    card(palette, col).into()
}
