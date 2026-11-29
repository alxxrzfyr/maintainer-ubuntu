use iced::widget::{
    button, column, container, horizontal_space, progress_bar, row, text, text_input,
};
use iced::{Alignment, Element, Length};

use maintainer_core::capability::Capability;
use maintainer_core::metrics::ProcessSnapshot;

use crate::monitoring::{ProcessSort, format_bytes_human, format_bytes_rate, humanize_sensor_name};
use crate::state::ActivityTab;
use crate::ui::components::card::{card, detail_row, section_header};
use crate::ui::components::metric_tile::metric_tile;
use crate::ui::components::pill::{PillTone, segmented_control, status_pill};
use crate::ui::components::status::status_card;
use crate::ui::theme::{self, AppPalette};
use crate::ui::{MaintainerApp, Message, SpeedTestPhase};

const PROCESSES_PER_PAGE: usize = 25;

/// Render the Activity page with System, Processes, and Network tabs.
pub fn view(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let tab_options: Vec<(&'static str, ActivityTab)> = ActivityTab::ALL
        .iter()
        .map(|&tab| (tab.label(), tab))
        .collect();

    let header = row![
        column![
            text("Activity")
                .size(24)
                .font(theme::HEADING)
                .color(palette.text),
            text("Live system performance, running apps, and network")
                .size(13)
                .color(palette.text_secondary),
        ]
        .spacing(4),
        horizontal_space(),
        segmented_control(
            palette,
            &tab_options,
            app.shell.activity_tab,
            Message::SelectActivityTab,
        ),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let body = match app.shell.activity_tab {
        ActivityTab::System => system_tab(app, palette),
        ActivityTab::Processes => processes_tab(app, palette),
        ActivityTab::Network => network_tab(app, palette),
    };

    column![header, body].spacing(16).width(Length::Fill).into()
}

fn system_tab(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let overview = &app.runtime.monitoring.overview;
    let system = &app.runtime.monitoring.system;

    let cpu_chart: Element<'_, Message> = if overview.cpu_available {
        app.cpu_sparkline
            .view(overview.cpu_ring.samples(), palette.cpu, 68.0)
    } else {
        text(
            overview
                .cpu_unavailable_reason
                .as_deref()
                .unwrap_or("Processor data unavailable"),
        )
        .size(13)
        .color(palette.text_secondary)
        .into()
    };

    let cpu_card = card(
        palette,
        column![
            row![
                text("Processor").size(13).color(palette.text_secondary),
                horizontal_space(),
                text(&overview.cpu_text).size(20).color(palette.text),
            ]
            .align_y(Alignment::Center),
            cpu_chart,
        ]
        .spacing(12),
    );

    let mem_chart: Element<'_, Message> = if overview.memory_available {
        app.mem_sparkline
            .view(overview.memory_ring.samples(), palette.memory, 68.0)
    } else {
        text(
            overview
                .memory_unavailable_reason
                .as_deref()
                .unwrap_or("Memory data unavailable"),
        )
        .size(13)
        .color(palette.text_secondary)
        .into()
    };

    let mem_card = card(
        palette,
        column![
            row![
                text("Memory").size(13).color(palette.text_secondary),
                horizontal_space(),
                text(&overview.memory_text).size(20).color(palette.text),
            ]
            .align_y(Alignment::Center),
            mem_chart,
        ]
        .spacing(12),
    );

    let sparkline_row = row![cpu_card, mem_card].spacing(16).width(Length::Fill);

    let cores_card = processor_cores_card(system, palette);
    let mem_breakdown_card = memory_breakdown_card(system, palette);
    let drives_card = drives_card(system, palette);
    let temps_card = temperatures_card(system, palette);

    column![
        sparkline_row,
        cores_card,
        mem_breakdown_card,
        drives_card,
        temps_card,
    ]
    .spacing(16)
    .width(Length::Fill)
    .into()
}

fn processor_cores_card(
    system: &crate::monitoring::SystemViewModel,
    palette: AppPalette,
) -> Element<'_, Message> {
    let mut col = column![section_header(palette, "Processor cores", None)].spacing(12);

    match &system.cpu {
        Some(cpu) if !cpu.per_core_percent.is_empty() => {
            let mut grid = column![].spacing(12).width(Length::Fill);
            let mut idx = 0;
            while idx < cpu.per_core_percent.len() {
                let left = core_bar(idx + 1, cpu.per_core_percent[idx], palette);
                let right: Element<'_, Message> = if idx + 1 < cpu.per_core_percent.len() {
                    core_bar(idx + 2, cpu.per_core_percent[idx + 1], palette)
                } else {
                    container(horizontal_space()).width(Length::Fill).into()
                };
                grid = grid.push(row![left, right].spacing(16).width(Length::Fill));
                idx += 2;
            }
            col = col.push(grid);
        }
        _ => {
            col = col.push(
                text("Waiting for per-core processor readings...")
                    .size(13)
                    .color(palette.text_secondary),
            );
        }
    }

    card(palette, col).into()
}

fn core_bar(core_num: usize, percent: f64, palette: AppPalette) -> Element<'static, Message> {
    let pct = (percent as f32).clamp(0.0, 100.0);
    let bar_color = if pct >= 90.0 {
        palette.danger
    } else if pct >= 75.0 {
        palette.warning
    } else {
        palette.accent
    };

    column![
        row![
            text(format!("Core {core_num}"))
                .size(13)
                .color(palette.text),
            horizontal_space(),
            text(format!("{pct:.0}%"))
                .size(13)
                .color(palette.text_secondary),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
        progress_bar(0.0..=100.0, pct)
            .height(8)
            .style(theme::progress_style(palette, bar_color)),
    ]
    .spacing(4)
    .width(Length::Fill)
    .into()
}

fn memory_breakdown_card(
    system: &crate::monitoring::SystemViewModel,
    palette: AppPalette,
) -> Element<'_, Message> {
    let mut col = column![section_header(palette, "Memory breakdown", None)].spacing(12);

    if let Some(mem) = &system.memory {
        let buffers_and_cache = mem.buffers_bytes.saturating_add(mem.cached_bytes);
        let swap_text = if mem.swap_total_bytes == 0 {
            "None configured".to_string()
        } else {
            format!(
                "{} / {}",
                format_bytes_human(mem.swap_used_bytes),
                format_bytes_human(mem.swap_total_bytes)
            )
        };

        col = col
            .push(detail_row(
                palette,
                "Active",
                format_bytes_human(mem.used_bytes),
            ))
            .push(detail_row(
                palette,
                "Available",
                format_bytes_human(mem.available_bytes),
            ))
            .push(detail_row(
                palette,
                "Buffers & cache",
                format_bytes_human(buffers_and_cache),
            ))
            .push(detail_row(palette, "Swap", swap_text));
    } else {
        col = col.push(
            text("Waiting for memory breakdown...")
                .size(13)
                .color(palette.text_secondary),
        );
    }

    card(palette, col).into()
}

fn drives_card(
    system: &crate::monitoring::SystemViewModel,
    palette: AppPalette,
) -> Element<'_, Message> {
    let mut col = column![section_header(palette, "Drives", None)].spacing(12);

    if system.disks.is_empty() {
        col = col.push(
            text("No mounted drives detected")
                .size(13)
                .color(palette.text_secondary),
        );
    } else {
        for disk in &system.disks {
            let pct = if disk.total_bytes > 0 {
                ((disk.used_bytes as f64 / disk.total_bytes as f64) * 100.0) as f32
            } else {
                0.0
            }
            .clamp(0.0, 100.0);

            let bar_color = if pct >= 90.0 {
                palette.danger
            } else if pct >= 75.0 {
                palette.warning
            } else {
                palette.accent
            };

            let drive_row = column![
                row![
                    text(&disk.mount_point).size(13).color(palette.text),
                    status_pill(palette, &disk.fs_type, PillTone::Neutral),
                    horizontal_space(),
                    text(format!(
                        "{} / {}",
                        format_bytes_human(disk.used_bytes),
                        format_bytes_human(disk.total_bytes)
                    ))
                    .size(13)
                    .color(palette.text_secondary),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .width(Length::Fill),
                progress_bar(0.0..=100.0, pct)
                    .height(8)
                    .style(theme::progress_style(palette, bar_color)),
            ]
            .spacing(4)
            .width(Length::Fill);

            col = col.push(drive_row);
        }
    }

    card(palette, col).into()
}

fn temperatures_card(
    system: &crate::monitoring::SystemViewModel,
    palette: AppPalette,
) -> Element<'_, Message> {
    let mut col = column![section_header(palette, "Temperatures", None)].spacing(12);

    if system.temperature_groups.is_empty() {
        col = col.push(
            text("No temperature sensors detected")
                .size(13)
                .color(palette.text_secondary),
        );
    } else {
        for group in &system.temperature_groups {
            let sensor_name = humanize_sensor_name(
                &group.representative.hwmon_name,
                group.representative.label.as_deref(),
            );
            let (temp_label, tone) = match &group.representative.celsius {
                Capability::Available(c) => {
                    let tone = if *c >= 90.0 {
                        PillTone::Danger
                    } else if *c >= 80.0 {
                        PillTone::Warning
                    } else {
                        PillTone::Neutral
                    };
                    (format!("{c:.1} C"), tone)
                }
                Capability::PermissionRequired(_) => {
                    ("Permission needed".to_string(), PillTone::Warning)
                }
                Capability::Unavailable(_) => ("Unavailable".to_string(), PillTone::Neutral),
            };

            let temp_row = row![
                text(sensor_name)
                    .size(13)
                    .color(palette.text)
                    .width(Length::Fill),
                status_pill(palette, temp_label, tone),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            col = col.push(temp_row);
        }
    }

    card(palette, col).into()
}

fn processes_tab(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let vm = &app.runtime.monitoring.processes_vm;

    let sort_options = [
        ("CPU", ProcessSort::Cpu),
        ("Memory", ProcessSort::Memory),
        ("Name", ProcessSort::Name),
        ("PID", ProcessSort::Pid),
    ];

    let controls = row![
        text_input("Filter by name or PID", &app.process_search)
            .on_input(Message::ProcessSearchChanged)
            .padding([8, 12])
            .style(theme::input_style(palette))
            .width(Length::Fill),
        segmented_control(palette, &sort_options, vm.sort, Message::ProcessSortChanged),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if !vm.available {
        let detail = vm
            .unavailable_reason
            .as_deref()
            .unwrap_or("Waiting for process readings");
        return column![
            controls,
            status_card(
                palette,
                "Unavailable",
                PillTone::Neutral,
                "Process list unavailable",
                detail,
                None,
            ),
        ]
        .spacing(16)
        .width(Length::Fill)
        .into();
    }

    let query = app.process_search.trim().to_ascii_lowercase();
    let filtered: Vec<&ProcessSnapshot> = vm
        .processes
        .iter()
        .filter(|p| {
            if query.is_empty() {
                return true;
            }
            p.name.to_ascii_lowercase().contains(&query)
                || p.identity.pid.to_string().contains(&query)
        })
        .collect();

    let total_filtered = filtered.len();
    let total_pages = total_filtered.div_ceil(PROCESSES_PER_PAGE).max(1);
    let page = app.process_page.min(total_pages.saturating_sub(1));
    let start = page * PROCESSES_PER_PAGE;
    let end = (start + PROCESSES_PER_PAGE).min(total_filtered);
    let visible = &filtered[start..end];

    let table_header = container(
        row![
            text("Name")
                .size(12)
                .color(palette.text_secondary)
                .width(Length::FillPortion(4)),
            text("PID")
                .size(12)
                .color(palette.text_secondary)
                .width(Length::FillPortion(1)),
            text("CPU")
                .size(12)
                .color(palette.text_secondary)
                .align_x(iced::alignment::Horizontal::Right)
                .width(Length::FillPortion(1)),
            text("Memory")
                .size(12)
                .color(palette.text_secondary)
                .align_x(iced::alignment::Horizontal::Right)
                .width(Length::FillPortion(2)),
            text("Status")
                .size(12)
                .color(palette.text_secondary)
                .width(Length::FillPortion(2)),
            text("Action")
                .size(12)
                .color(palette.text_secondary)
                .width(Length::Fixed(72.0)),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([8, 12])
    .width(Length::Fill)
    .style(move |_| theme::well_style(palette));

    let mut table = column![table_header].spacing(8).width(Length::Fill);

    if visible.is_empty() {
        table = table.push(
            container(
                text("No matching processes found")
                    .size(13)
                    .color(palette.text_secondary),
            )
            .padding([8, 12]),
        );
    } else {
        for proc_item in visible {
            table = table.push(process_row(proc_item, palette));
        }
    }

    let range_text = if total_filtered == 0 {
        "0 of 0 processes".to_string()
    } else {
        format!("{}-{} of {} processes", start + 1, end, total_filtered)
    };

    let mut prev_btn = button(text("Previous").size(12))
        .padding([8, 12])
        .style(theme::secondary_button(palette));
    if page > 0 {
        prev_btn = prev_btn.on_press(Message::ProcessPagePrev);
    }

    let mut next_btn = button(text("Next").size(12))
        .padding([8, 12])
        .style(theme::secondary_button(palette));
    if page + 1 < total_pages {
        next_btn = next_btn.on_press(Message::ProcessPageNext);
    }

    let pagination = row![
        text(range_text).size(12).color(palette.text_secondary),
        horizontal_space(),
        prev_btn,
        text(format!("Page {} of {}", page + 1, total_pages))
            .size(12)
            .color(palette.text_secondary),
        next_btn,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    column![controls, card(palette, table), pagination]
        .spacing(16)
        .width(Length::Fill)
        .into()
}

fn process_row(proc_item: &ProcessSnapshot, palette: AppPalette) -> Element<'_, Message> {
    let cpu_text = proc_item
        .cpu_percent
        .map_or_else(|| "-".to_string(), |p| format!("{p:.1}%"));
    let mem_text = format_bytes_human(proc_item.rss_bytes);
    let status_text = match proc_item.state {
        'R' => "Running",
        'S' | 'I' => "Sleeping",
        'D' => "Waiting",
        'T' => "Paused",
        'Z' => "Stopped",
        _ => "Active",
    };

    container(
        row![
            text(&proc_item.name)
                .size(13)
                .color(palette.text)
                .width(Length::FillPortion(4)),
            text(proc_item.identity.pid.to_string())
                .size(13)
                .color(palette.text_secondary)
                .width(Length::FillPortion(1)),
            text(cpu_text)
                .size(13)
                .color(palette.text)
                .align_x(iced::alignment::Horizontal::Right)
                .width(Length::FillPortion(1)),
            text(mem_text)
                .size(13)
                .color(palette.text)
                .align_x(iced::alignment::Horizontal::Right)
                .width(Length::FillPortion(2)),
            text(status_text)
                .size(13)
                .color(palette.text_secondary)
                .width(Length::FillPortion(2)),
            container(
                button(text("Close").size(12))
                    .padding([4, 12])
                    .style(theme::secondary_button(palette))
                    .on_press(Message::RequestCloseProcess(
                        proc_item.identity.clone(),
                        proc_item.name.clone(),
                    )),
            )
            .width(Length::Fixed(72.0)),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([4, 12])
    .width(Length::Fill)
    .into()
}

fn network_tab(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let net_vm = &app.runtime.monitoring.network_vm;

    let summary_row = row![
        metric_tile(
            palette,
            "Download",
            format_bytes_rate(net_vm.total_rx_rate),
            "Total receive rate",
            None,
        ),
        metric_tile(
            palette,
            "Upload",
            format_bytes_rate(net_vm.total_tx_rate),
            "Total transmit rate",
            None,
        ),
    ]
    .spacing(16)
    .width(Length::Fill);

    let mut col = column![summary_row].spacing(16).width(Length::Fill);

    if !net_vm.available {
        let detail = net_vm
            .unavailable_reason
            .as_deref()
            .unwrap_or("Waiting for network interface readings");
        col = col.push(status_card(
            palette,
            "Unavailable",
            PillTone::Neutral,
            "Network metrics unavailable",
            detail,
            None,
        ));
    } else if net_vm.interfaces.is_empty() {
        col = col.push(status_card(
            palette,
            "Empty",
            PillTone::Neutral,
            "No network interfaces",
            "No active network adapters were detected",
            None,
        ));
    } else {
        for (idx, iface) in net_vm.interfaces.iter().enumerate() {
            let label = if iface.is_loopback {
                format!("Loopback ({})", iface.interface)
            } else {
                iface.interface.clone()
            };
            let is_up = iface.rx_bytes > 0 || iface.tx_bytes > 0 || iface.is_loopback;
            let (status_label, status_tone) = if is_up {
                ("Up", PillTone::Success)
            } else {
                ("Down", PillTone::Neutral)
            };

            let rx_rate = iface
                .rx_bytes_per_sec
                .map_or_else(|| "-".to_string(), format_bytes_rate);
            let tx_rate = iface
                .tx_bytes_per_sec
                .map_or_else(|| "-".to_string(), format_bytes_rate);

            let rx_chart: Element<'_, Message> = match (
                app.net_rx_sparklines.get(&iface.interface),
                net_vm.rx_rings.get(idx),
            ) {
                (Some(sparkline), Some(ring)) => {
                    sparkline.view(ring.samples(), palette.accent, 44.0)
                }
                _ => text("Collecting samples...")
                    .size(12)
                    .color(palette.text_secondary)
                    .into(),
            };

            let tx_chart: Element<'_, Message> = match (
                app.net_tx_sparklines.get(&iface.interface),
                net_vm.tx_rings.get(idx),
            ) {
                (Some(sparkline), Some(ring)) => {
                    sparkline.view(ring.samples(), palette.success, 44.0)
                }
                _ => text("Collecting samples...")
                    .size(12)
                    .color(palette.text_secondary)
                    .into(),
            };

            let iface_card = card(
                palette,
                column![
                    row![
                        text(label).size(16).color(palette.text),
                        horizontal_space(),
                        status_pill(palette, status_label, status_tone),
                    ]
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                    row![
                        column![
                            row![
                                text("Download").size(12).color(palette.text_secondary),
                                horizontal_space(),
                                text(rx_rate).size(13).color(palette.text),
                            ],
                            rx_chart,
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                        column![
                            row![
                                text("Upload").size(12).color(palette.text_secondary),
                                horizontal_space(),
                                text(tx_rate).size(13).color(palette.text),
                            ],
                            tx_chart,
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                    ]
                    .spacing(16)
                    .width(Length::Fill),
                ]
                .spacing(12),
            );

            col = col.push(iface_card);
        }
    }

    col = col.push(connection_details_card(app, palette));
    col = col.push(speed_test_card(app, palette));

    col.into()
}

fn connection_details_card(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let details = &app.runtime.monitoring.network_vm.connection_details;

    let mut col = column![section_header(palette, "Connection details", None)].spacing(12);

    col = col.push(copyable_detail_row(
        palette,
        "IP address",
        details.ip_address.as_deref(),
        "Not connected",
    ));
    col = col.push(copyable_detail_row(
        palette,
        "Gateway",
        details.gateway.as_deref(),
        "None",
    ));

    let dns_joined = if details.dns_servers.is_empty() {
        None
    } else {
        Some(details.dns_servers.join(", "))
    };
    col = col.push(copyable_detail_row(
        palette,
        "DNS servers",
        dns_joined.as_deref(),
        "None",
    ));

    let wifi_text = details
        .wifi
        .as_ref()
        .map(|w| format!("{} ({})", w.ssid, w.signal));
    col = col.push(copyable_detail_row(
        palette,
        "Wi-Fi",
        wifi_text.as_deref(),
        "Wired or disconnected",
    ));

    card(palette, col).into()
}

fn copyable_detail_row<'a>(
    palette: AppPalette,
    label: &'a str,
    value: Option<&str>,
    fallback: &'a str,
) -> Element<'a, Message> {
    let display = value.unwrap_or(fallback).to_string();
    let mut r = row![
        text(label)
            .size(13)
            .color(palette.text_secondary)
            .width(Length::FillPortion(2)),
        text(display.clone())
            .size(13)
            .color(palette.text)
            .width(Length::FillPortion(3)),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if let Some(copy_val) = value {
        r = r.push(
            button(text("Copy").size(12))
                .padding([4, 12])
                .style(theme::secondary_button(palette))
                .on_press(Message::CopyToClipboard(copy_val.to_string())),
        );
    }

    r.into()
}

fn speed_test_card(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let mut col = column![section_header(
        palette,
        "Speed test",
        Some("Measure latency, download, and upload throughput using Cloudflare".to_string()),
    )]
    .spacing(12);

    let live_snapshot = app
        .speed_test_live
        .as_ref()
        .and_then(|m| m.lock().ok())
        .map(|g| g.clone());

    let (dl_value, ul_value, ping_value, ping_sub) = if let Some(res) = &app.speed_test_result_data
    {
        let jitter_sub = res
            .jitter_ms
            .map(|j| format!("Jitter ±{j:.1} ms"))
            .unwrap_or_else(|| "Median RTT".to_string());
        (
            format!("{:.1} Mbps", res.download_mbps),
            format!("{:.1} Mbps", res.upload_mbps),
            format!("{:.0} ms", res.latency_ms),
            jitter_sub,
        )
    } else if let Some(live) = &live_snapshot {
        let dl = live
            .download_mbps
            .or_else(|| {
                (live.stage == maintainer_core::metrics::SpeedTestStage::Download)
                    .then_some(live.live_mbps)
                    .flatten()
            })
            .map_or_else(|| "-".to_string(), |v| format!("{v:.1} Mbps"));
        let ul = live
            .upload_mbps
            .map_or_else(|| "-".to_string(), |v| format!("{v:.1} Mbps"));
        let ping = live
            .latency_ms
            .map_or_else(|| "-".to_string(), |v| format!("{v:.0} ms"));
        let jitter = live
            .jitter_ms
            .map(|j| format!("Jitter ±{j:.1} ms"))
            .unwrap_or_else(|| "Measuring".to_string());
        (dl, ul, ping, jitter)
    } else {
        (
            "-".to_string(),
            "-".to_string(),
            "-".to_string(),
            "Not tested".to_string(),
        )
    };

    let stat_well = |label: &'static str, value: String, sub: String, accent: iced::Color| {
        container(
            column![
                text(label).size(12).color(palette.text_secondary),
                text(value).size(20).font(theme::HEADING).color(accent),
                text(sub).size(11).color(palette.text_muted),
            ]
            .spacing(4),
        )
        .padding([12, 14])
        .width(Length::Fill)
        .style(move |_| theme::well_style(palette))
    };

    col = col.push(
        row![
            stat_well("Download", dl_value, "4-stream HTTP".into(), palette.accent),
            stat_well("Upload", ul_value, "2-stream HTTP".into(), palette.success),
            stat_well("Ping", ping_value, ping_sub, palette.text),
        ]
        .spacing(12)
        .width(Length::Fill),
    );

    if let Some(live) = &live_snapshot
        && app.speed_test_phase == SpeedTestPhase::Running
    {
        let stage_row = row![
            text(format!("{}...", live.stage.label()))
                .size(13)
                .color(palette.text),
            horizontal_space(),
            status_pill(
                palette,
                format!("{:.0}%", (live.fraction * 100.0).clamp(0.0, 100.0)),
                PillTone::Accent,
            ),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill);

        col = col.push(stage_row);
        col = col.push(
            progress_bar(0.0..=1.0, live.fraction.clamp(0.0, 1.0))
                .height(6)
                .style(theme::progress_style(palette, palette.accent)),
        );

        if !app.speed_test_samples.is_empty() {
            col = col.push(
                container(app.speed_test_sparkline.view(
                    &app.speed_test_samples,
                    palette.accent,
                    56.0,
                ))
                .padding([8, 12])
                .width(Length::Fill)
                .style(move |_| theme::plot_style(palette)),
            );
        }
    }

    if let Some(err) = &app.speed_test_error {
        col = col.push(text(err).size(12).color(palette.danger));
    }

    let controls: Element<'_, Message> = match app.speed_test_phase {
        SpeedTestPhase::Idle => {
            let mut r = row![
                button(text("Run speed test").size(13))
                    .padding([8, 16])
                    .style(theme::primary_button(palette))
                    .on_press(Message::SpeedTestClicked),
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            if let Some(summary) = &app.speed_test_result
                && app.speed_test_result_data.is_some()
            {
                r = r.push(
                    button(text("Copy results").size(12))
                        .padding([6, 12])
                        .style(theme::secondary_button(palette))
                        .on_press(Message::CopyToClipboard(summary.clone())),
                );
            }
            r.into()
        }
        SpeedTestPhase::Confirming => column![
            text("Uses Cloudflare public endpoints (~10-100 MB depending on connection speed).")
                .size(12)
                .color(palette.text_secondary),
            row![
                button(text("Confirm & start").size(13))
                    .padding([8, 16])
                    .style(theme::primary_button(palette))
                    .on_press(Message::SpeedTestClicked),
                button(text("Cancel").size(13))
                    .padding([8, 16])
                    .style(theme::secondary_button(palette))
                    .on_press(Message::SpeedTestCancelled),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(8)
        .into(),
        SpeedTestPhase::Running => row![
            horizontal_space(),
            button(text("Cancel").size(13))
                .padding([8, 16])
                .style(theme::secondary_button(palette))
                .on_press(Message::SpeedTestCancelled),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into(),
    };

    col = col.push(controls);

    card(palette, col).into()
}
