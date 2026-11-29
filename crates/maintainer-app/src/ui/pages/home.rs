use iced::widget::{
    button, canvas, column, container, horizontal_space, progress_bar, row, stack, text,
};
use iced::{Alignment, Color, Element, Length};

use crate::monitoring::{
    AttentionItem, AttentionSeverity, OverviewViewModel, SystemViewModel, format_bytes_human,
};
use crate::ui::components::card::{card, detail_row, section_header};
use crate::ui::components::icons::{Icon, icon, status_dot};
use crate::ui::components::pill::{PillTone, status_pill};
use crate::ui::theme::{self, AppPalette};
use crate::ui::{MaintainerApp, Message};

const GAP: u16 = 12;
const INSET: u16 = 16;
const CHART_CHROME: f32 = 104.0;

/// Render the Home overview page with health status, live metric tiles, and device specs.
pub fn view(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let overview = &app.runtime.monitoring.overview;

    let header = header_row(overview, palette);

    let mut content = column![header].spacing(GAP).width(Length::Fill);

    if !overview.attention_items.is_empty() {
        content = content.push(attention_card(&overview.attention_items, palette));
    }

    let width = app.home_content_width();
    let four_across = width >= 800.0;
    let [cpu, memory, storage, network] = [
        cpu_metric_tile(overview, palette),
        memory_metric_tile(overview, palette),
        storage_metric_tile(overview, palette),
        network_metric_tile(overview, palette),
    ];
    let tile_height = if width < 420.0 { 132 } else { 116 };
    let root = root_drive(&app.runtime.monitoring.system);
    if four_across {
        content = content.push(
            row![cpu, memory, storage, network]
                .spacing(GAP)
                .height(tile_height),
        );
    } else {
        content = content
            .push(row![cpu, memory].spacing(GAP).height(tile_height))
            .push(row![storage, network].spacing(GAP).height(tile_height));
    }

    if width < 712.0 {
        content = content
            .push(live_activity_card(app, overview, palette, 208.0))
            .push(this_computer_card(app, overview, root, palette, None));
    } else {
        let alerts = overview.attention_items.len();
        let alert_height = match alerts {
            0 => 0.0,
            1 => 56.0,
            n => 52.0 + n as f32 * 36.0,
        };
        let metric_height = if four_across {
            f32::from(tile_height)
        } else {
            f32::from(tile_height) * 2.0 + f32::from(GAP)
        };
        let panel_height =
            desktop_panel_height(width, app.window_size.height, metric_height, alert_height);
        content = content.push(
            row![
                live_activity_card(app, overview, palette, panel_height - CHART_CHROME)
                    .width(Length::FillPortion(2))
                    .height(Length::Fill),
                this_computer_card(app, overview, root, palette, Some(panel_height))
                    .width(Length::FillPortion(1))
                    .height(Length::Fill),
            ]
            .spacing(GAP)
            .height(panel_height),
        );
    }

    content.into()
}

fn desktop_panel_height(width: f32, height: f32, metrics: f32, alerts: f32) -> f32 {
    // Fill the remaining viewport while keeping the plot wider than it is tall.
    let plot_width = (width - f32::from(GAP)) * (2.0 / 3.0) - 80.0;
    let aspect_limit = (plot_width * 0.76 + CHART_CHROME).max(372.0);
    let chrome = 48.0 /* page padding */ + 62.0 /* heading and rounding */ + 24.0 /* row gaps */;
    (height - chrome - metrics - alerts).clamp(372.0, aspect_limit)
}

fn header_row(overview: &OverviewViewModel, palette: AppPalette) -> Element<'_, Message> {
    let title = column![
        text("Home")
            .size(30)
            .font(theme::HEADING)
            .color(palette.text),
        text("System overview and health")
            .size(13)
            .color(palette.text_secondary),
    ]
    .spacing(4);
    if overview.attention_items.is_empty() && overview.disk_text != "—" {
        row![
            title,
            horizontal_space(),
            row![
                status_dot(palette.success),
                text("No alerts").size(13).color(palette.text)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .align_y(Alignment::Center)
        .into()
    } else {
        title.into()
    }
}

fn attention_card(items: &[AttentionItem], palette: AppPalette) -> Element<'_, Message> {
    let marker = if items
        .iter()
        .any(|item| item.severity == AttentionSeverity::Critical)
    {
        palette.danger
    } else if items
        .iter()
        .any(|item| item.severity == AttentionSeverity::Warning)
    {
        palette.warning
    } else {
        palette.accent
    };
    let mut rows = column![].spacing(8);
    if items.len() > 1 {
        rows = rows.push(
            row![
                icon(Icon::Attention, marker),
                section_header(palette, "Needs attention", None),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }

    for item in items {
        let (sev_label, sev_tone) = match item.severity {
            AttentionSeverity::Critical => ("Critical", PillTone::Danger),
            AttentionSeverity::Warning => ("Warning", PillTone::Warning),
            AttentionSeverity::Info => ("Info", PillTone::Accent),
        };
        let action = button(
            row![
                text(item.destination.label()).size(12),
                icon(Icon::Arrow, palette.text_secondary)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([6, 10])
        .style(theme::secondary_button(palette))
        .on_press(Message::Navigate(item.destination));
        let evidence = row![
            text(&item.evidence)
                .size(13)
                .color(palette.text)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(if items.len() == 1 {
                    Length::Shrink
                } else {
                    Length::Fill
                }),
            action,
        ]
        .spacing(GAP)
        .align_y(Alignment::Center);
        let item_row = if items.len() == 1 {
            row![
                icon(Icon::Attention, marker),
                status_pill(palette, sev_label, sev_tone),
                evidence
            ]
        } else {
            row![status_pill(palette, sev_label, sev_tone), evidence]
        };
        rows = rows.push(item_row.spacing(8).align_y(Alignment::Center));
    }

    card(palette, rows).padding([8, INSET]).into()
}

fn metric_tile<'a>(
    palette: AppPalette,
    glyph: Icon,
    label: &'a str,
    value: &'a str,
    detail: impl Into<String>,
) -> Element<'a, Message> {
    let (ink, fill) = match glyph {
        Icon::Memory => (palette.memory, palette.memory_soft),
        Icon::Drive | Icon::Network => (palette.text_secondary, palette.well),
        _ => (palette.accent, palette.accent_soft),
    };
    card(
        palette,
        column![
            row![
                container(icon(glyph, ink))
                    .center_x(24)
                    .center_y(24)
                    .style(move |_| theme::icon_well(fill)),
                text(label).size(13).color(palette.text_secondary)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(value)
                .size(24)
                .font(theme::HEADING)
                .color(palette.text)
                .wrapping(text::Wrapping::WordOrGlyph),
            text(detail.into()).size(12).color(palette.text_muted),
        ]
        .spacing(6),
    )
    .padding(INSET)
    .height(Length::Fill)
    .into()
}

fn cpu_metric_tile(overview: &OverviewViewModel, palette: AppPalette) -> Element<'_, Message> {
    let subtitle = if overview.cpu_available {
        "Processor usage"
    } else {
        overview
            .cpu_unavailable_reason
            .as_deref()
            .unwrap_or("Processor data unavailable")
    };

    metric_tile(palette, Icon::Cpu, "CPU", &overview.cpu_text, subtitle)
}

fn memory_metric_tile(overview: &OverviewViewModel, palette: AppPalette) -> Element<'_, Message> {
    let subtitle = if overview.memory_available {
        "Active memory"
    } else {
        overview
            .memory_unavailable_reason
            .as_deref()
            .unwrap_or("Memory data unavailable")
    };

    metric_tile(
        palette,
        Icon::Memory,
        "Memory",
        &overview.memory_text,
        subtitle,
    )
}

fn storage_metric_tile(overview: &OverviewViewModel, palette: AppPalette) -> Element<'_, Message> {
    let subtitle = overview.root_fs_type.as_deref().map_or_else(
        || "Primary drive".to_string(),
        |fs| format!("Used on primary drive ({fs})"),
    );

    metric_tile(
        palette,
        Icon::Drive,
        "Storage",
        overview.disk_text.trim_end_matches(" used"),
        subtitle,
    )
}

fn network_metric_tile(overview: &OverviewViewModel, palette: AppPalette) -> Element<'_, Message> {
    let detail = if overview.net_tx_text == "—" {
        "Network rates unavailable".to_string()
    } else {
        format!("Download · {} up", overview.net_tx_text)
    };
    metric_tile(
        palette,
        Icon::Network,
        "Network",
        &overview.net_rx_text,
        detail,
    )
}

fn live_activity_card<'a>(
    app: &'a MaintainerApp,
    overview: &'a OverviewViewModel,
    palette: AppPalette,
    plot_height: f32,
) -> container::Container<'a, Message> {
    let header = row![
        section_header(palette, "Live activity", None),
        horizontal_space(),
        row![
            status_dot(palette.cpu),
            text("CPU").size(12).color(palette.text_secondary),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        row![
            status_dot(palette.memory),
            text("Memory").size(12).color(palette.text_secondary),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let chart: Element<'a, Message> = if overview.cpu_available || overview.memory_available {
        let plot = app.overview_sparkline.dual_view(
            overview.cpu_available.then(|| overview.cpu_ring.samples()),
            palette.cpu,
            overview
                .memory_available
                .then(|| overview.memory_ring.samples()),
            palette.memory,
            palette.border,
            plot_height,
        );
        let labels = column![
            text("100%").size(10).color(palette.text_muted),
            iced::widget::vertical_space(),
            text("50%").size(10).color(palette.text_muted),
            iced::widget::vertical_space(),
            text("0%").size(10).color(palette.text_muted),
        ]
        .align_x(Alignment::End)
        .height(plot_height);
        container(row![labels, plot].spacing(8))
            .padding([8, 12])
            .style(move |_| theme::plot_style(palette))
            .into()
    } else {
        container(
            text("Live activity data unavailable")
                .size(13)
                .color(palette.text_secondary),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fixed(plot_height + 16.0))
        .style(move |_| theme::plot_style(palette))
        .into()
    };

    let axis = row![
        text("Older samples").size(11).color(palette.text_muted),
        horizontal_space(),
        text("Latest").size(11).color(palette.text_muted),
    ]
    .width(Length::Fill);
    card(
        palette,
        column![header, column![chart, axis].spacing(8)].spacing(GAP),
    )
    .padding(INSET)
}

pub(in crate::ui) fn root_drive(
    system: &SystemViewModel,
) -> Option<&maintainer_core::metrics::DiskSnapshot> {
    system
        .disks
        .iter()
        .find(|drive| drive.mount_point == "/" && drive.total_bytes > 0)
}

pub(in crate::ui) fn drive_color(palette: AppPalette, pct: f32) -> Color {
    if pct >= 90.0 {
        palette.danger
    } else if pct >= 75.0 {
        palette.warning
    } else {
        palette.accent
    }
}

fn this_computer_card<'a>(
    app: &'a MaintainerApp,
    overview: &'a OverviewViewModel,
    drive: Option<&maintainer_core::metrics::DiskSnapshot>,
    palette: AppPalette,
    panel_height: Option<f32>,
) -> container::Container<'a, Message> {
    let info = &overview.device_info;
    let pct = drive.map_or(0.0, |drive| {
        (100.0 * drive.used_bytes as f64 / drive.total_bytes as f64).clamp(0.0, 100.0) as f32
    });
    let gauge_size = panel_height
        .filter(|height| *height >= 480.0)
        .map(|height| ((height - 308.0) * 0.72).clamp(112.0, 244.0));
    let show_gauge = gauge_size.is_some() && drive.is_some();
    let mut storage = column![
        row![
            text("Root drive")
                .size(14)
                .font(theme::HEADING)
                .color(palette.text),
            horizontal_space(),
            text(if show_gauge {
                drive.map_or(String::new(), |drive| drive.fs_type.clone())
            } else if drive.is_some() {
                format!("{pct:.0}% used")
            } else {
                "Unavailable".into()
            })
            .size(12)
            .color(palette.text_secondary),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
    ]
    .spacing(8)
    .width(Length::Fill);
    if let Some(drive) = drive {
        storage = if let Some(size) = gauge_size {
            storage.height(Length::Fill).push(
                container(capacity_gauge(&app.capacity_gauge, size, pct, palette))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            )
        } else {
            storage.push(
                progress_bar(0.0..=100.0, pct)
                    .height(8)
                    .style(theme::progress_style(palette, drive_color(palette, pct))),
            )
        };
        storage = storage.push(
            text(if show_gauge {
                format!(
                    "{} available of {}",
                    format_bytes_human(drive.available_bytes),
                    format_bytes_human(drive.total_bytes)
                )
            } else {
                format!(
                    "{} available · {}",
                    format_bytes_human(drive.available_bytes),
                    drive.fs_type
                )
            })
            .size(12)
            .color(palette.text_secondary),
        );
    }

    let details_btn = button(
        row![
            text("Hardware details").size(12),
            icon(Icon::Arrow, palette.accent)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 0])
    .style(theme::ghost_button(palette))
    .on_press(Message::OpenHardwareDetails);

    let mut body = column![
        section_header(palette, "This computer", None),
        column![
            detail_row(palette, "Device", &info.model),
            detail_row(palette, "OS", &info.os),
            detail_row(palette, "Kernel", &info.kernel),
            detail_row(palette, "Processor", &info.cpu),
            detail_row(palette, "Graphics", &info.gpu),
            detail_row(palette, "Desktop", &info.desktop_env),
        ]
        .spacing(8),
        details_btn,
    ]
    .spacing(GAP)
    .width(Length::Fill);
    let storage = container(storage)
        .padding(12)
        .width(Length::Fill)
        .style(move |_| theme::plot_style(palette));
    if show_gauge {
        body = body.height(Length::Fill).push(storage.height(Length::Fill));
    } else {
        body = body.push(storage);
    }
    card(palette, body).padding(INSET)
}

#[derive(Debug)]
pub struct CapacityGaugeState {
    cache: canvas::Cache,
    last_key: std::cell::Cell<Option<(u16, Color, Color)>>,
}

impl Default for CapacityGaugeState {
    fn default() -> Self {
        Self::new()
    }
}

impl CapacityGaugeState {
    pub fn new() -> Self {
        Self {
            cache: canvas::Cache::new(),
            last_key: std::cell::Cell::new(None),
        }
    }
}

fn capacity_gauge(
    state: &CapacityGaugeState,
    size: f32,
    used: f32,
    palette: AppPalette,
) -> Element<'_, Message> {
    let ink = drive_color(palette, used);
    let track = palette.border;
    let key = ((used * 10.0).round() as u16, ink, track);
    if state.last_key.replace(Some(key)) != Some(key) {
        state.cache.clear();
    }
    let gauge = canvas(CapacityGauge {
        cache: &state.cache,
        used,
        ink,
        track,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size));
    let readout = column![
        text(format!("{used:.0}%"))
            .size(32)
            .font(theme::HEADING)
            .color(palette.text),
        text("used").size(12).color(palette.text_secondary),
    ]
    .align_x(Alignment::Center);
    stack![gauge, container(readout).center_x(size).center_y(size)].into()
}

struct CapacityGauge<'a> {
    cache: &'a canvas::Cache,
    used: f32,
    ink: Color,
    track: Color,
}

impl canvas::Program<Message> for CapacityGauge<'_> {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        use iced::widget::canvas::{Frame, LineCap, Path, Stroke, path};
        use iced::{Point, Radians};
        use std::f32::consts::{FRAC_PI_2, TAU};

        let geom = self
            .cache
            .draw(renderer, bounds.size(), |frame: &mut Frame| {
                let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
                let radius = (bounds.width.min(bounds.height) * 0.5 - 8.0).max(0.0);
                if radius > 0.0 {
                    let stroke = Stroke::default()
                        .with_width(9.0)
                        .with_line_cap(LineCap::Round);
                    frame.stroke(&Path::circle(center, radius), stroke.with_color(self.track));
                    if self.used > 0.0 {
                        let arc = Path::new(|builder| {
                            builder.arc(path::Arc {
                                center,
                                radius,
                                start_angle: Radians(-FRAC_PI_2),
                                end_angle: Radians(-FRAC_PI_2 + TAU * self.used / 100.0),
                            })
                        });
                        frame.stroke(&arc, stroke.with_color(self.ink));
                    }
                }
            });
        vec![geom]
    }
}

#[cfg(test)]
mod tests {
    use super::desktop_panel_height;

    #[test]
    fn maximized_home_uses_new_height_and_keeps_plots_proportioned() {
        let at_720 = desktop_panel_height(1632.0, 720.0, 116.0, 56.0);
        let at_1080 = desktop_panel_height(1632.0, 1080.0, 116.0, 56.0);
        assert!(at_1080 - at_720 >= 300.0);
        assert!(desktop_panel_height(800.0, 1440.0, 116.0, 0.0) < at_1080);
    }
}
