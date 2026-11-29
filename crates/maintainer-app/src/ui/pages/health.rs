//! Health & Hardware diagnostics page.

use iced::widget::{button, column, container, row, text, vertical_space};
use iced::{Alignment, Element, Length};

use maintainer_core::diagnostics::{DiagnosticFinding, SmartAssessment, SmartDrive};
use maintainer_core::hardware::HardwareSnapshot;

use crate::state::HealthTab;
use crate::ui::components::card::{card, detail_row, section_header};
use crate::ui::components::pill::{PillTone, segmented_control, status_pill};
use crate::ui::components::status::{inline_banner, status_card};
use crate::ui::theme::{self, AppPalette};
use crate::ui::{MaintainerApp, Message};

const EVIDENCE_CHAR_LIMIT: usize = 180;

/// Render the Health & hardware page.
pub fn view(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let tabs = segmented_control(
        palette,
        &[
            ("System health", HealthTab::Overview),
            ("Drive health", HealthTab::Drives),
            ("Hardware", HealthTab::Hardware),
        ],
        app.shell.health_tab,
        Message::SelectHealthTab,
    );

    let mut export_btn = button(
        text(if app.report_loading {
            "Preparing..."
        } else {
            "Export report"
        })
        .size(13),
    )
    .padding([8, 16])
    .style(theme::secondary_button(palette));
    if !app.report_loading {
        export_btn = export_btn.on_press(Message::OpenExportReport);
    }

    let header = row![
        column![
            text("Health & hardware")
                .size(24)
                .font(theme::HEADING)
                .color(palette.text),
            text("Check system services, drive health, and hardware details")
                .size(13)
                .color(palette.text_secondary),
        ]
        .spacing(4)
        .width(Length::Fill),
        tabs,
        export_btn,
    ]
    .align_y(Alignment::Center)
    .spacing(12);

    let body = match app.shell.health_tab {
        HealthTab::Overview => view_overview(app, palette),
        HealthTab::Drives => view_drives(app, palette),
        HealthTab::Hardware => view_hardware(app, palette),
    };

    column![header, body].spacing(16).width(Length::Fill).into()
}

fn view_overview(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let scan_label = if app.health_scanning {
        "Scanning..."
    } else {
        "Run health check"
    };
    let mut scan_btn = button(text(scan_label).size(13))
        .padding([8, 16])
        .style(theme::primary_button(palette));
    if !app.health_scanning {
        scan_btn = scan_btn.on_press(Message::RunHealthCheck);
    }

    let action_card = card(
        palette,
        row![
            column![
                text("System diagnostics").size(16).color(palette.text),
                text("Inspect failed services and recent system logs for issues")
                    .size(12)
                    .color(palette.text_secondary),
            ]
            .spacing(4)
            .width(Length::Fill),
            scan_btn,
        ]
        .align_y(Alignment::Center)
        .spacing(12),
    );

    let mut col = column![action_card].spacing(12).width(Length::Fill);

    if let Some(err) = &app.health_error {
        col = col.push(inline_banner(palette, PillTone::Danger, err.as_str(), None));
    }

    if !app.health_scanned && !app.health_scanning {
        col = col.push(status_card(
            palette,
            "Ready",
            PillTone::Neutral,
            "Run a health check",
            "Inspect system services and recent logs for problems",
            None,
        ));
    } else if app.health_scanning {
        col = col.push(status_card(
            palette,
            "Scanning",
            PillTone::Accent,
            "Checking system health",
            "Inspecting system services and recent logs...",
            None,
        ));
    } else if app.health_findings.is_empty() {
        col = col.push(status_card(
            palette,
            "Healthy",
            PillTone::Success,
            "No issues found",
            "All checked system services and logs look normal",
            None,
        ));
    } else {
        for (idx, finding) in app.health_findings.iter().enumerate() {
            col = col.push(view_finding_card(app, palette, idx, finding));
        }
    }

    col.into()
}

fn finding_severity(finding: &DiagnosticFinding) -> (&'static str, PillTone) {
    let lower = finding.detected.to_ascii_lowercase();
    if lower.contains("fail") || lower.contains("critical") || lower.contains("oom") {
        ("Attention", PillTone::Danger)
    } else {
        ("Warning", PillTone::Warning)
    }
}

pub(crate) fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut out: String = input.chars().take(max_chars).collect();
    if input.chars().nth(max_chars).is_some() {
        out.push_str("...");
    }
    out
}

fn view_finding_card<'a>(
    app: &'a MaintainerApp,
    palette: AppPalette,
    idx: usize,
    finding: &'a DiagnosticFinding,
) -> Element<'a, Message> {
    let (sev_label, sev_tone) = finding_severity(finding);
    let expanded = app.expanded_findings.contains(&idx);

    let mut col = column![
        row![
            status_pill(palette, sev_label, sev_tone),
            text(&finding.detected)
                .size(13)
                .color(palette.text)
                .width(Length::Fill),
        ]
        .align_y(Alignment::Center)
        .spacing(12),
    ]
    .spacing(8);

    if let Some(rec) = &finding.recommendation {
        col = col.push(text(rec).size(13).color(palette.text_secondary));
    }

    col = col.push(
        button(
            text(if expanded {
                "Hide technical details"
            } else {
                "Technical details"
            })
            .size(12),
        )
        .padding([8, 12])
        .style(theme::secondary_button(palette))
        .on_press(Message::ToggleFindingDetails(idx)),
    );

    if expanded {
        let mut details = column![].spacing(8);
        if finding.evidence.is_empty() {
            details = details.push(
                text("No additional technical evidence recorded")
                    .size(12)
                    .color(palette.text_secondary),
            );
        } else {
            for ev in &finding.evidence {
                let snippet = truncate_chars(&ev.observation, EVIDENCE_CHAR_LIMIT);
                let line = match ev.count {
                    Some(count) => format!("[{} x{}] {}", ev.source, count, snippet),
                    None => format!("[{}] {}", ev.source, snippet),
                };
                details = details.push(text(line).size(12).color(palette.text_secondary));
            }
        }
        col = col.push(
            container(details)
                .padding([12, 12])
                .width(Length::Fill)
                .style(move |_| theme::well_style(palette)),
        );
    }

    card(palette, col).into()
}

fn view_drives(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let refresh_label = if app.smart_loading {
        "Refreshing..."
    } else {
        "Refresh drives"
    };
    let mut refresh_btn = button(text(refresh_label).size(13))
        .padding([8, 16])
        .style(theme::primary_button(palette));
    if !app.smart_loading {
        refresh_btn = refresh_btn.on_press(Message::RefreshDriveHealth);
    }

    let header_card = card(
        palette,
        row![
            column![
                text("Storage drives").size(16).color(palette.text),
                text("View SMART health status and temperatures reported by your drives")
                    .size(12)
                    .color(palette.text_secondary),
            ]
            .spacing(4)
            .width(Length::Fill),
            refresh_btn,
        ]
        .align_y(Alignment::Center)
        .spacing(12),
    );

    let mut col = column![header_card].spacing(12).width(Length::Fill);

    if let Some(err) = &app.smart_error {
        col = col.push(inline_banner(palette, PillTone::Danger, err.as_str(), None));
    }

    if app.smart_drives.is_empty() && !app.smart_loading && app.smart_error.is_none() {
        col = col.push(status_card(
            palette,
            "Drive health",
            PillTone::Neutral,
            "No drive health data loaded",
            "Select Refresh drives to inspect connected drives",
            None,
        ));
    } else {
        for drive in &app.smart_drives {
            col = col.push(view_drive_card(palette, drive));
        }
    }

    col.into()
}

fn drive_interface_badge(drive: &SmartDrive) -> &'static str {
    let path_lower = drive.object_path.to_ascii_lowercase();
    let model_lower = drive.model.to_ascii_lowercase();
    if path_lower.contains("nvme") || model_lower.contains("nvme") {
        "NVMe"
    } else if drive.removable {
        "Removable"
    } else {
        "SATA"
    }
}

fn drive_assessment_tone(assessment: &SmartAssessment) -> PillTone {
    match assessment {
        SmartAssessment::Passed => PillTone::Success,
        SmartAssessment::WarningReportedByDrive | SmartAssessment::DataStale => PillTone::Warning,
        SmartAssessment::FailureReportedByDrive => PillTone::Danger,
        SmartAssessment::Unavailable => PillTone::Neutral,
    }
}

fn view_drive_card(palette: AppPalette, drive: &SmartDrive) -> Element<'_, Message> {
    let title = if drive.model.trim().is_empty() {
        "Storage drive"
    } else {
        drive.model.as_str()
    };
    let badge = drive_interface_badge(drive);
    let tone = drive_assessment_tone(&drive.assessment);

    let mut top = row![
        text(title).size(16).color(palette.text).width(Length::Fill),
        status_pill(palette, badge, PillTone::Neutral),
        status_pill(palette, drive.assessment.label(), tone),
    ]
    .align_y(Alignment::Center)
    .spacing(8);

    if let Some(temp) = drive.temperature_celsius {
        top = top.push(
            text(format!("{:.0} °C", temp.value()))
                .size(13)
                .color(palette.text_secondary),
        );
    }

    let mut details = column![top].spacing(8);
    if !drive.firmware.trim().is_empty() {
        details = details.push(detail_row(palette, "Firmware", drive.firmware.as_str()));
    }
    if let Some(hours) = drive.power_on_hours {
        details = details.push(detail_row(palette, "Power-on hours", format!("{hours} h")));
    }

    card(palette, details).into()
}

fn view_hardware(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let refresh_label = if app.hardware_loading {
        "Refreshing..."
    } else {
        "Refresh hardware"
    };
    let mut refresh_btn = button(text(refresh_label).size(13))
        .padding([8, 16])
        .style(theme::primary_button(palette));
    if !app.hardware_loading {
        refresh_btn = refresh_btn.on_press(Message::LoadHardwareInfo);
    }

    let header_card = card(
        palette,
        row![
            column![
                text("Hardware inventory").size(16).color(palette.text),
                text("Inspect graphics, system firmware, USB, and PCI devices")
                    .size(12)
                    .color(palette.text_secondary),
            ]
            .spacing(4)
            .width(Length::Fill),
            refresh_btn,
        ]
        .align_y(Alignment::Center)
        .spacing(12),
    );

    let mut col = column![header_card].spacing(12).width(Length::Fill);

    if let Some(err) = &app.hardware_error {
        col = col.push(inline_banner(palette, PillTone::Danger, err.as_str(), None));
    }

    match &app.hardware_snapshot {
        Some(hw) => {
            col = col.push(view_hardware_snapshot(palette, hw));
        }
        None if !app.hardware_loading && app.hardware_error.is_none() => {
            col = col.push(status_card(
                palette,
                "Hardware",
                PillTone::Neutral,
                "Hardware details not loaded",
                "Select Refresh hardware to inspect graphics, firmware, USB, and PCI devices",
                None,
            ));
        }
        None => {}
    }

    col.into()
}

fn value_or_dash(val: &str) -> &str {
    let trimmed = val.trim();
    if trimmed.is_empty() { "-" } else { trimmed }
}

fn view_hardware_snapshot(palette: AppPalette, hw: &HardwareSnapshot) -> Element<'_, Message> {
    let graphics_card = card(
        palette,
        column![
            section_header(palette, "Graphics", None),
            detail_row(palette, "Brand", value_or_dash(&hw.gpu.brand)),
            detail_row(palette, "Name", value_or_dash(&hw.gpu.name)),
            detail_row(palette, "Driver", value_or_dash(&hw.gpu.driver)),
            detail_row(palette, "Vulkan", value_or_dash(&hw.gpu.vulkan)),
            detail_row(palette, "OpenGL", value_or_dash(&hw.gpu.opengl)),
        ]
        .spacing(8),
    );

    let bios_card = card(
        palette,
        column![
            section_header(palette, "System & BIOS", None),
            detail_row(palette, "Motherboard", value_or_dash(&hw.bios.motherboard)),
            detail_row(palette, "Vendor", value_or_dash(&hw.bios.vendor)),
            detail_row(palette, "Version", value_or_dash(&hw.bios.version)),
            detail_row(
                palette,
                "Release date",
                value_or_dash(&hw.bios.release_date),
            ),
        ]
        .spacing(8),
    );

    let mut usb_col = column![section_header(palette, "USB devices", None)].spacing(8);
    if hw.usb_devices.is_empty() {
        usb_col = usb_col.push(
            text("No USB devices detected")
                .size(13)
                .color(palette.text_secondary),
        );
    } else {
        for (idx, dev) in hw.usb_devices.iter().enumerate() {
            if idx > 0 {
                usb_col = usb_col.push(divider(palette));
            }
            let meta = format!(
                "{} · {}",
                value_or_dash(&dev.speed),
                value_or_dash(&dev.bus)
            );
            usb_col = usb_col.push(
                row![
                    text(value_or_dash(&dev.name))
                        .size(13)
                        .color(palette.text)
                        .width(Length::Fill),
                    text(meta).size(12).color(palette.text_secondary),
                ]
                .align_y(Alignment::Center)
                .spacing(12),
            );
        }
    }

    let mut pci_col = column![section_header(palette, "PCI devices", None)].spacing(8);
    if hw.pci_devices.is_empty() {
        pci_col = pci_col.push(
            text("No PCI devices detected")
                .size(13)
                .color(palette.text_secondary),
        );
    } else {
        for (idx, dev) in hw.pci_devices.iter().enumerate() {
            if idx > 0 {
                pci_col = pci_col.push(divider(palette));
            }
            let title = format!(
                "{} {}",
                value_or_dash(&dev.brand),
                value_or_dash(&dev.device)
            );
            let meta = format!(
                "{} · Driver: {}",
                value_or_dash(&dev.dev_type),
                value_or_dash(&dev.driver)
            );
            pci_col = pci_col.push(
                column![
                    text(title).size(13).color(palette.text),
                    text(meta).size(12).color(palette.text_secondary),
                ]
                .spacing(4),
            );
        }
    }

    column![
        graphics_card,
        bios_card,
        card(palette, usb_col),
        card(palette, pci_col),
    ]
    .spacing(12)
    .width(Length::Fill)
    .into()
}

fn divider<'a>(palette: AppPalette) -> Element<'a, Message> {
    container(vertical_space().height(1))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(palette.border)),
            ..Default::default()
        })
        .into()
}
