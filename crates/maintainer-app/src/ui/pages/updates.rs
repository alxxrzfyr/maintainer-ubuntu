//! Updates & System Kernels page.

use iced::widget::{
    button, checkbox, column, container, horizontal_space, row, text, vertical_space,
};
use iced::{Alignment, Element, Length};

use maintainer_core::updates::UpdateClassification;

use crate::monitoring::format_bytes_human;
use crate::state::SelectionMode;
use crate::ui::components::card::{card, section_header};
use crate::ui::components::pill::{PillTone, segmented_control, status_pill};
use crate::ui::components::status::{inline_banner, status_card};
use crate::ui::theme::{self, AppPalette};
use crate::ui::{MaintainerApp, Message};

/// Render the Updates page.
pub fn view(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let check_label = if app.updates_checking {
        "Checking..."
    } else {
        "Check updates"
    };
    let mut check_btn = button(text(check_label).size(13))
        .padding([8, 16])
        .style(theme::primary_button(palette));
    if !app.updates_checking {
        check_btn = check_btn.on_press(Message::CheckUpdates);
    }

    let header = row![
        column![
            text("Updates")
                .size(24)
                .font(theme::HEADING)
                .color(palette.text),
            text("Keep your system and security patches up to date")
                .size(13)
                .color(palette.text_secondary),
        ]
        .spacing(4)
        .width(Length::Fill),
        check_btn,
    ]
    .align_y(Alignment::Center)
    .spacing(12);

    let mut content = column![header].spacing(16).width(Length::Fill);

    if (app.package_workflow.active || app.package_workflow.last_error.is_none())
        && let Some(status_msg) = &app.package_workflow.status_message
    {
        let mut status_row = row![
            text(status_msg.as_str())
                .size(13)
                .color(palette.text)
                .width(Length::Fill),
        ]
        .align_y(Alignment::Center)
        .spacing(12);
        if app.package_workflow.can_cancel {
            status_row = status_row.push(
                button(text("Cancel").size(12))
                    .padding([8, 12])
                    .style(theme::secondary_button(palette))
                    .on_press(Message::CancelActivePackageOperation),
            );
        }
        content = content.push(card(palette, status_row));
    }

    if let Some(err) = &app.updates_error {
        content = content.push(inline_banner(palette, PillTone::Danger, err.as_str(), None));
    }
    if let Some(err) = &app.package_workflow.last_error {
        content = content.push(inline_banner(palette, PillTone::Danger, err.as_str(), None));
    }

    if should_show_recovery(app) {
        let recovery_row = row![
            column![
                text("Package operation needs attention")
                    .size(13)
                    .color(palette.text),
                text("An interrupted update or removal can be checked or resumed safely")
                    .size(12)
                    .color(palette.text_secondary),
            ]
            .spacing(4)
            .width(Length::Fill),
            button(text("Check recovery").size(12))
                .padding([8, 12])
                .style(theme::secondary_button(palette))
                .on_press(Message::RecheckPackageRecovery),
            button(text("Resume package operation").size(12))
                .padding([8, 12])
                .style(theme::primary_button(palette))
                .on_press(Message::ResumePackageOperation),
        ]
        .align_y(Alignment::Center)
        .spacing(8);
        content = content.push(card(palette, recovery_row));
    }

    if app.updates_up_to_date {
        content = content.push(status_card(
            palette,
            "Up to date",
            PillTone::Success,
            "Your system is up to date",
            "All installed packages and security patches are current",
            None,
        ));
    } else if let Some(plan) = &app.updates_plan {
        content = content.push(view_updates_plan(app, palette, plan));
    } else if !app.updates_checking && app.updates_error.is_none() {
        content = content.push(status_card(
            palette,
            "Updates",
            PillTone::Neutral,
            "Check for available updates",
            "Scan your configured software sources for system and security updates",
            None,
        ));
    }

    content = content.push(view_kernels_card(app, palette));

    content.into()
}

fn should_show_recovery(app: &MaintainerApp) -> bool {
    if app.package_workflow.recovery_id.is_some() {
        return true;
    }
    let mentions_recovery = |msg: &str| {
        let lower = msg.to_ascii_lowercase();
        lower.contains("resume") || lower.contains("recovery") || lower.contains("interrupted")
    };
    app.package_workflow
        .last_error
        .as_deref()
        .is_some_and(mentions_recovery)
        || app.updates_error.as_deref().is_some_and(mentions_recovery)
}

fn view_updates_plan<'a>(
    app: &'a MaintainerApp,
    palette: AppPalette,
    plan: &'a maintainer_core::updates::UpdatePlan,
) -> Element<'a, Message> {
    let summary_text = app
        .updates_summary
        .clone()
        .unwrap_or_else(|| format!("{} updates available", plan.candidates.len()));

    let filter_control = segmented_control(
        palette,
        &[
            ("All updates", SelectionMode::Everything),
            ("Security only", SelectionMode::SecurityOnly),
            ("Custom", SelectionMode::Custom),
        ],
        app.updates_mode,
        Message::UpdatesFilterChanged,
    );

    let all_selected =
        !plan.candidates.is_empty() && app.updates_selected.len() == plan.candidates.len();
    let select_btn = button(
        text(if all_selected {
            "Deselect all"
        } else {
            "Select all"
        })
        .size(12),
    )
    .padding([8, 12])
    .style(theme::secondary_button(palette))
    .on_press(Message::SelectAllUpdates(!all_selected));

    let install_label = format!("Review & install ({})", app.updates_selected.len());
    let mut install_btn = button(text(install_label).size(13))
        .padding([8, 16])
        .style(theme::primary_button(palette));
    if !app.updates_selected.is_empty() && !app.package_workflow.active {
        install_btn = install_btn.on_press(Message::ReviewAndInstallUpdates);
    }

    let mut summary_row = row![
        text(summary_text)
            .size(16)
            .color(palette.text)
            .width(Length::Fill),
    ]
    .align_y(Alignment::Center)
    .spacing(12);

    if plan.reboot_required {
        summary_row = summary_row.push(status_pill(
            palette,
            "Restart recommended",
            PillTone::Warning,
        ));
    }

    let controls_row = row![filter_control, horizontal_space(), select_btn, install_btn,]
        .align_y(Alignment::Center)
        .spacing(12);

    let action_card = card(palette, column![summary_row, controls_row].spacing(12));

    let visible: Vec<_> = plan
        .candidates
        .iter()
        .filter(|c| {
            if app.updates_mode == SelectionMode::SecurityOnly {
                c.classification == UpdateClassification::Security
            } else {
                true
            }
        })
        .collect();

    let mut list_col = column![].spacing(12);
    if visible.is_empty() {
        list_col = list_col.push(
            text("No security updates in the current list")
                .size(13)
                .color(palette.text_secondary),
        );
    } else {
        for (idx, candidate) in visible.iter().enumerate() {
            if idx > 0 {
                list_col = list_col.push(
                    container(vertical_space().height(1))
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(iced::Background::Color(palette.border)),
                            ..Default::default()
                        }),
                );
            }
            let key = candidate.selection_key();
            let checked = app.updates_selected.contains(&key);
            let version_text = match &candidate.installed_version {
                Some(installed) => format!("{installed} -> {}", candidate.available_version),
                None => format!("New -> {}", candidate.available_version),
            };

            let mut row_items = row![
                checkbox("", checked)
                    .on_toggle(move |_| Message::ToggleUpdateCandidate(key.clone()))
                    .style(theme::checkbox_style(palette)),
                column![
                    text(&candidate.name).size(13).color(palette.text),
                    text(version_text).size(12).color(palette.text_secondary),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .align_y(Alignment::Center)
            .spacing(12);

            if candidate.classification == UpdateClassification::Security {
                row_items = row_items.push(status_pill(palette, "Security", PillTone::Warning));
            }
            if candidate.is_kernel {
                row_items = row_items.push(status_pill(palette, "Kernel", PillTone::Accent));
            }
            if candidate.is_application {
                row_items = row_items.push(status_pill(palette, "Application", PillTone::Neutral));
            }
            if candidate.is_new {
                row_items = row_items.push(status_pill(palette, "New package", PillTone::Neutral));
            } else if !candidate.is_application
                && !candidate.is_kernel
                && candidate.classification != UpdateClassification::Security
            {
                let label = if candidate.classification == UpdateClassification::Standard {
                    "Standard"
                } else {
                    "Package"
                };
                row_items = row_items.push(status_pill(palette, label, PillTone::Neutral));
            }
            if let Some(bytes) = candidate.download_bytes {
                row_items = row_items.push(
                    text(format_bytes_human(bytes))
                        .size(12)
                        .color(palette.text_secondary),
                );
            }

            list_col = list_col.push(row_items);
        }
    }

    column![action_card, card(palette, list_col)]
        .spacing(12)
        .width(Length::Fill)
        .into()
}

fn view_kernels_card(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let toggle_label = if app.kernels_expanded { "Hide" } else { "Show" };
    let mut refresh_btn = button(
        text(if app.kernels_loading {
            "Refreshing..."
        } else {
            "Refresh"
        })
        .size(12),
    )
    .padding([8, 12])
    .style(theme::secondary_button(palette));
    if !app.kernels_loading {
        refresh_btn = refresh_btn.on_press(Message::RefreshKernels);
    }

    let header = row![
        column![section_header(
            palette,
            "System kernels",
            Some("Manage older Linux kernel packages safely".to_string()),
        )]
        .width(Length::Fill),
        refresh_btn,
        button(text(toggle_label).size(12))
            .padding([8, 12])
            .style(theme::secondary_button(palette))
            .on_press(Message::ToggleKernelsExpanded),
    ]
    .align_y(Alignment::Center)
    .spacing(8);

    let mut col = column![header].spacing(12);

    if app.kernels_expanded {
        col = col.push(
            text("Your currently running kernel is always protected")
                .size(12)
                .color(palette.text_secondary),
        );

        if let Some(err) = &app.kernels_error {
            col = col.push(inline_banner(palette, PillTone::Danger, err.as_str(), None));
        }

        if app.kernels_loading && app.kernels.is_empty() {
            col = col.push(
                text("Loading installed kernels...")
                    .size(13)
                    .color(palette.text_secondary),
            );
        } else if app.kernels.is_empty() {
            col = col.push(
                text("No kernel packages loaded yet. Select Refresh to check")
                    .size(13)
                    .color(palette.text_secondary),
            );
        } else {
            for kernel in &app.kernels {
                let mut k_row = row![
                    column![
                        text(&kernel.package_name).size(13).color(palette.text),
                        text(&kernel.version).size(12).color(palette.text_secondary),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ]
                .align_y(Alignment::Center)
                .spacing(12);

                if kernel.is_running {
                    k_row = k_row.push(status_pill(palette, "Active", PillTone::Success));
                } else if kernel.is_removable {
                    let mut remove_btn = button(text("Remove").size(12))
                        .padding([8, 12])
                        .style(theme::destructive_button(palette));
                    if !app.package_workflow.active {
                        remove_btn =
                            remove_btn.on_press(Message::RemoveKernel(kernel.package_name.clone()));
                    }
                    k_row = k_row.push(remove_btn);
                } else {
                    k_row = k_row.push(status_pill(palette, "Protected", PillTone::Neutral));
                }

                col = col.push(k_row);
            }
        }
    }

    card(palette, col).into()
}
