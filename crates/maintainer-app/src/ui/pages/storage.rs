use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use iced::widget::{button, checkbox, column, container, horizontal_space, row, text, text_input};
use iced::{Alignment, Element, Length};
use maintainer_core::cleanup::analyze::Reversibility;
use maintainer_core::cleanup::plan::CleanupItem;

use crate::monitoring::format_bytes_human;
use crate::state::{CleanupPhase, LargeFileSort, ScanPhase, StorageSubPage};
use crate::ui::components::card::card;
use crate::ui::components::pill::{PillTone, segmented_control, status_pill};
use crate::ui::components::status::{inline_banner, status_card};
use crate::ui::theme::{self, AppPalette};
use crate::ui::{MaintainerApp, Message};

const MAX_VISIBLE_LARGE_FILES: usize = 100;
const MAX_SUBFOLDER_CHIPS: usize = 8;

/// Render the Storage & Cleanup page.
pub fn view(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let header = view_header(app, palette);
    let body = match app.storage.sub_page {
        StorageSubPage::Overview => view_quick_clean(app, palette),
        StorageSubPage::LargeFiles => view_large_files(app, palette),
        StorageSubPage::Duplicates => view_duplicates(app, palette),
    };

    column![header, body].spacing(16).width(Length::Fill).into()
}

fn view_header(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let title_col = column![
        text("Storage")
            .size(24)
            .font(theme::HEADING)
            .color(palette.text),
        text("Free up space, find large files, and remove duplicate copies")
            .size(13)
            .color(palette.text_secondary),
    ]
    .spacing(4);

    let tabs = segmented_control(
        palette,
        &[
            ("Quick clean", StorageSubPage::Overview),
            ("Large files", StorageSubPage::LargeFiles),
            ("Duplicates", StorageSubPage::Duplicates),
        ],
        app.storage.sub_page,
        Message::SelectStorageTab,
    );

    row![title_col, horizontal_space(), tabs]
        .spacing(16)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

fn view_quick_clean(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let is_busy = matches!(
        app.cleanup.phase,
        CleanupPhase::Scanning { .. } | CleanupPhase::Executing { .. }
    );

    let mut scan_btn = button(text("Scan space").size(13))
        .padding([8, 16])
        .style(theme::primary_button(palette));
    if !is_busy {
        scan_btn = scan_btn.on_press(Message::StartQuickCleanScan);
    }

    let pkg_btn = button(text("Package cache").size(13))
        .padding([8, 12])
        .style(theme::secondary_button(palette))
        .on_press(Message::CleanPackageCache);

    let logs_btn = button(text("System logs").size(13))
        .padding([8, 12])
        .style(theme::secondary_button(palette))
        .on_press(Message::VacuumSystemLogs);

    let recover_btn = button(text("Recover files").size(13))
        .padding([8, 12])
        .style(theme::secondary_button(palette))
        .on_press(Message::OpenRecoveryModal);

    let action_card = card(
        palette,
        column![
            text("Review temporary files, browser caches, and Trash before freeing space. Nothing is deleted until you confirm.")
                .size(13)
                .color(palette.text_secondary),
            row![scan_btn, pkg_btn, logs_btn, recover_btn]
                .spacing(8)
                .align_y(Alignment::Center),
        ]
        .spacing(12),
    );

    let mut content = column![action_card].spacing(16).width(Length::Fill);

    match &app.cleanup.phase {
        CleanupPhase::Idle => {
            content = content.push(status_card(
                palette,
                "Ready",
                PillTone::Neutral,
                "No scan run yet",
                "Click Scan space above to inspect caches, thumbnails, and Trash items",
                None,
            ));
        }
        CleanupPhase::Scanning { message } => {
            content = content.push(inline_banner(palette, PillTone::Accent, message, None));
        }
        CleanupPhase::Executing { message } => {
            content = content.push(inline_banner(palette, PillTone::Accent, message, None));
        }
        CleanupPhase::Completed { summary } => {
            content = content.push(inline_banner(palette, PillTone::Success, summary, None));
        }
        CleanupPhase::Reviewing {
            item_count,
            total_bytes,
        } => {
            let summary_text = format!(
                "Found {item_count} item(s) · {} can be freed",
                format_bytes_human(*total_bytes)
            );

            let select_all_btn = button(text("Select all").size(12))
                .padding([4, 12])
                .style(theme::secondary_button(palette))
                .on_press(Message::SelectAllQuickClean(true));

            let deselect_all_btn = button(text("Deselect all").size(12))
                .padding([4, 12])
                .style(theme::secondary_button(palette))
                .on_press(Message::SelectAllQuickClean(false));

            let clean_label = format!("Clean selected ({})", app.cleanup.selected_count);
            let mut clean_btn = if app.cleanup.has_permanent_items {
                button(text(clean_label).size(13))
                    .padding([8, 16])
                    .style(theme::destructive_button(palette))
            } else {
                button(text(clean_label).size(13))
                    .padding([8, 16])
                    .style(theme::primary_button(palette))
            };
            if app.cleanup.selected_count > 0 {
                clean_btn = clean_btn.on_press(Message::RequestConfirmQuickClean);
            }

            let summary_bar = card(
                palette,
                row![
                    text(summary_text)
                        .size(16)
                        .color(palette.text)
                        .width(Length::Fill),
                    select_all_btn,
                    deselect_all_btn,
                    clean_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            content = content.push(summary_bar);

            if let Some(plan) = &app.cleanup_plan {
                if plan.items.is_empty() {
                    content = content.push(status_card(
                        palette,
                        "Clean",
                        PillTone::Success,
                        "Nothing to clean",
                        "No temporary files, caches, or Trash items were found",
                        None,
                    ));
                } else {
                    let mut grouped: BTreeMap<&'static str, Vec<(usize, &CleanupItem)>> =
                        BTreeMap::new();
                    for (idx, item) in plan.items.iter().enumerate() {
                        grouped
                            .entry(item.category.label())
                            .or_default()
                            .push((idx, item));
                    }

                    for (category_label, items) in grouped {
                        let cat_bytes: u64 = items.iter().map(|(_, it)| it.size_bytes).sum();
                        let mut cat_col = column![
                            row![
                                text(category_label).size(16).color(palette.text),
                                horizontal_space(),
                                text(format!(
                                    "{} item(s) · {}",
                                    items.len(),
                                    format_bytes_human(cat_bytes)
                                ))
                                .size(12)
                                .color(palette.text_secondary),
                            ]
                            .align_y(Alignment::Center),
                        ]
                        .spacing(8);

                        for (idx, item) in items {
                            let is_selected = app.cleanup_selected.contains(&idx);
                            let mut cb =
                                checkbox("", is_selected).style(theme::checkbox_style(palette));
                            if item.reviewed.is_some() {
                                cb = cb.on_toggle(move |_| Message::ToggleQuickCleanItem(idx));
                            }

                            let (rev_label, rev_tone) = match item.reversibility {
                                Reversibility::TrashRecoverable => ("Trash", PillTone::Success),
                                Reversibility::PermanentOnly => ("Permanent", PillTone::Warning),
                            };

                            let mut path_col =
                                column![text(&item.display_path).size(13).color(palette.text),]
                                    .spacing(4)
                                    .width(Length::Fill);

                            if let Some(reason) = &item.unavailable_reason {
                                path_col = path_col
                                    .push(text(reason).size(12).color(palette.text_secondary));
                            }

                            let item_row = row![
                                cb,
                                path_col,
                                text(format_bytes_human(item.size_bytes))
                                    .size(13)
                                    .color(palette.text_secondary),
                                status_pill(palette, rev_label, rev_tone),
                            ]
                            .spacing(12)
                            .align_y(Alignment::Center);

                            cat_col = cat_col.push(
                                container(item_row)
                                    .padding([8, 12])
                                    .width(Length::Fill)
                                    .style(move |_| theme::well_style(palette)),
                            );
                        }

                        content = content.push(card(palette, cat_col));
                    }
                }
            }
        }
    }

    content.into()
}

fn view_large_files(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let is_running = matches!(
        app.storage.storage_scan.as_ref().map(|s| &s.phase),
        Some(ScanPhase::Running { .. })
    );

    let action_btn = if is_running {
        button(text("Cancel").size(13))
            .padding([8, 16])
            .style(theme::destructive_button(palette))
            .on_press(Message::CancelLargeFileScan)
    } else {
        button(text("Scan").size(13))
            .padding([8, 16])
            .style(theme::primary_button(palette))
            .on_press(Message::StartLargeFileScan)
    };

    let target_card = view_scan_target_card(app, palette, action_btn);
    let mut content = column![target_card].spacing(16).width(Length::Fill);

    if let Some(err) = &app.storage_error {
        content = content.push(inline_banner(palette, PillTone::Danger, err, None));
    }

    if is_running {
        let msg = app
            .storage_progress
            .as_ref()
            .and_then(|p| p.peek())
            .map(|p| {
                if p.message.is_empty() {
                    format!("Scanning... {} items inspected", p.completed)
                } else {
                    p.message
                }
            })
            .unwrap_or_else(|| "Scanning for large files...".to_string());
        content = content.push(inline_banner(palette, PillTone::Accent, msg, None));
    }

    if !app.storage.scan_issues.is_empty() {
        let msg = format!(
            "{} folder(s) could not be read due to permissions or system restrictions",
            app.storage.scan_issues.len()
        );
        content = content.push(inline_banner(palette, PillTone::Warning, msg, None));
    }

    let has_scan = app.storage.storage_scan.is_some();
    if !has_scan && app.storage.large_files.is_empty() {
        if !is_running {
            content = content.push(status_card(
                palette,
                "Ready",
                PillTone::Neutral,
                "Find large files",
                "Choose a folder and click Scan to find large files",
                None,
            ));
        }
        return content.into();
    }

    let current_label = app
        .storage
        .drill_down_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "All results".to_string());

    let mut drill_header = row![
        text(format!("Location: {current_label}"))
            .size(13)
            .color(palette.text)
            .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if app.storage.drill_down_path.is_some() {
        drill_header = drill_header.push(
            button(text("Back").size(12))
                .padding([4, 12])
                .style(theme::secondary_button(palette))
                .on_press(Message::DrillUpFolder),
        );
    }

    let subdirs = immediate_subfolders(
        &app.storage.large_files,
        app.storage.drill_down_path.as_deref(),
        app.storage.scan_root.as_deref(),
    );

    let mut drill_col = column![drill_header].spacing(12);
    if !subdirs.is_empty() {
        let mut chips = row![].spacing(8);
        for subdir in subdirs {
            let label = subdir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| subdir.display().to_string());
            chips = chips.push(
                button(text(label).size(12))
                    .padding([4, 12])
                    .style(theme::secondary_button(palette))
                    .on_press(Message::DrillDownFolder(subdir)),
            );
        }
        drill_col = drill_col.push(chips);
    }

    let sort_control = segmented_control(
        palette,
        &[
            ("Largest first", LargeFileSort::SizeDesc),
            ("Smallest first", LargeFileSort::SizeAsc),
            ("Name A-Z", LargeFileSort::PathAsc),
        ],
        app.storage.large_file_sort,
        Message::LargeFileSortChanged,
    );

    content = content.push(card(
        palette,
        column![
            drill_col,
            row![
                text("Sort by").size(12).color(palette.text_secondary),
                sort_control,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    ));

    let filtered = visible_large_files(
        &app.storage.large_files,
        app.storage.drill_down_path.as_deref(),
    );

    if filtered.is_empty() && !is_running {
        content = content.push(status_card(
            palette,
            "Empty",
            PillTone::Neutral,
            "No large files found",
            "No files in this folder met the large-file threshold",
            None,
        ));
    } else if !filtered.is_empty() {
        let header_row = container(
            row![
                text("File")
                    .size(12)
                    .color(palette.text_secondary)
                    .width(Length::Fill),
                text("Size")
                    .size(12)
                    .color(palette.text_secondary)
                    .width(Length::Fixed(96.0))
                    .align_x(iced::alignment::Horizontal::Right),
                text("Actions")
                    .size(12)
                    .color(palette.text_secondary)
                    .width(Length::Fixed(200.0))
                    .align_x(iced::alignment::Horizontal::Right),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .width(Length::Fill)
        .style(move |_| theme::well_style(palette));

        let mut list_col = column![header_row].spacing(8);
        for file in filtered {
            let file_name = file
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.display_path());
            let parent_path = file
                .path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();

            let copy_btn = button(text("Copy path").size(12))
                .padding([4, 12])
                .style(theme::secondary_button(palette))
                .on_press(Message::CopyToClipboard(file.display_path()));

            let trash_btn = button(text("Move to trash").size(12))
                .padding([4, 12])
                .style(theme::destructive_button(palette))
                .on_press(Message::RequestTrashLargeFile(
                    file.path.clone(),
                    file.size_bytes,
                ));

            let row_item = container(
                row![
                    column![
                        text(file_name).size(13).color(palette.text),
                        text(parent_path).size(12).color(palette.text_secondary),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    text(format_bytes_human(file.size_bytes))
                        .size(13)
                        .color(palette.text)
                        .width(Length::Fixed(96.0))
                        .align_x(iced::alignment::Horizontal::Right),
                    container(
                        row![copy_btn, trash_btn]
                            .spacing(8)
                            .align_y(Alignment::Center),
                    )
                    .width(Length::Fixed(200.0))
                    .align_x(iced::alignment::Horizontal::Right),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .style(move |_| theme::well_style(palette));

            list_col = list_col.push(row_item);
        }
        content = content.push(card(palette, list_col));
    }

    content.into()
}

fn view_duplicates(app: &MaintainerApp, palette: AppPalette) -> Element<'_, Message> {
    let is_running = matches!(
        app.storage.duplicate_scan.as_ref().map(|s| &s.phase),
        Some(ScanPhase::Running { .. })
    );

    let action_btn = if is_running {
        button(text("Cancel").size(13))
            .padding([8, 16])
            .style(theme::destructive_button(palette))
            .on_press(Message::CancelDuplicateScan)
    } else {
        button(text("Find duplicates").size(13))
            .padding([8, 16])
            .style(theme::primary_button(palette))
            .on_press(Message::StartDuplicateScan)
    };

    let target_card = view_scan_target_card(app, palette, action_btn);
    let mut content = column![target_card].spacing(16).width(Length::Fill);

    if let Some(err) = &app.duplicate_error {
        content = content.push(inline_banner(palette, PillTone::Danger, err, None));
    }

    if is_running {
        let msg = app
            .duplicate_progress
            .as_ref()
            .and_then(|p| p.peek())
            .map(|p| {
                if p.message.is_empty() {
                    format!("Checking for duplicates... {} items inspected", p.completed)
                } else {
                    p.message
                }
            })
            .unwrap_or_else(|| "Scanning for duplicate files...".to_string());
        content = content.push(inline_banner(palette, PillTone::Accent, msg, None));
    }

    if !app.storage.duplicate_issues.is_empty() {
        let preview = app
            .storage
            .duplicate_issues
            .first()
            .map(|i| i.message.as_str())
            .unwrap_or("");
        let msg = if preview.is_empty() {
            format!(
                "{} file(s) or folder(s) could not be checked during the duplicate scan",
                app.storage.duplicate_issues.len()
            )
        } else {
            format!(
                "{} item(s) could not be checked ({preview})",
                app.storage.duplicate_issues.len()
            )
        };
        content = content.push(inline_banner(palette, PillTone::Warning, msg, None));
    }

    if !app.storage.duplicate_groups.is_empty() {
        let has_selection = !app.storage.duplicate_selections.is_empty();
        let select_newer_btn = button(text("Select newer").size(12))
            .padding([4, 12])
            .style(theme::secondary_button(palette))
            .on_press(Message::SelectNewerDuplicates);

        let mut clear_btn = button(text("Clear").size(12))
            .padding([4, 12])
            .style(theme::secondary_button(palette));
        if has_selection {
            clear_btn = clear_btn.on_press(Message::ClearDuplicateSelections);
        }

        let review_label = format!("Move to trash ({})", app.storage.duplicate_selections.len());
        let mut review_btn = button(text(review_label).size(13))
            .padding([8, 16])
            .style(theme::destructive_button(palette));
        if has_selection {
            review_btn = review_btn.on_press(Message::RequestConfirmDuplicateTrash);
        }

        content = content.push(card(
            palette,
            row![select_newer_btn, clear_btn, horizontal_space(), review_btn,]
                .spacing(8)
                .align_y(Alignment::Center),
        ));

        for (g_idx, group) in app
            .storage
            .duplicate_groups
            .iter()
            .enumerate()
            .take(app.duplicate_visible_groups)
        {
            let filename = group
                .files
                .first()
                .and_then(|f| f.path.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".to_string());
            let each_size = format_bytes_human(group.size_bytes);
            let mut inodes: Vec<(u64, u64)> = group
                .files
                .iter()
                .map(|f| (f.identity.device, f.identity.inode))
                .collect();
            inodes.sort_unstable();
            inodes.dedup();
            let reclaimable = format_bytes_human(
                group
                    .size_bytes
                    .saturating_mul(inodes.len().saturating_sub(1) as u64),
            );
            let group_header = format!(
                "{} identical copies of {filename} · {each_size} each · {reclaimable} can be freed",
                group.files.len()
            );

            let oldest_idx = group
                .files
                .iter()
                .enumerate()
                .min_by_key(|(_, f)| f.modified)
                .map(|(i, _)| i);

            let mut group_col = column![text(group_header).size(16).color(palette.text)].spacing(8);

            for (f_idx, file) in group.files.iter().enumerate() {
                let checked = app.storage.duplicate_selections.contains(&(g_idx, f_idx));
                let cb = checkbox("", checked)
                    .on_toggle(move |_| Message::ToggleDuplicateSelection(g_idx, f_idx))
                    .style(theme::checkbox_style(palette));

                let mut file_row = row![
                    cb,
                    text(file.path.display().to_string())
                        .size(13)
                        .color(palette.text)
                        .width(Length::Fill),
                ]
                .spacing(12)
                .align_y(Alignment::Center);

                if Some(f_idx) == oldest_idx {
                    file_row = file_row.push(status_pill(palette, "Oldest", PillTone::Success));
                }

                group_col = group_col.push(
                    container(file_row)
                        .padding([8, 12])
                        .width(Length::Fill)
                        .style(move |_| theme::well_style(palette)),
                );
            }

            content = content.push(card(palette, group_col));
        }
        if app.storage.duplicate_groups.len() > app.duplicate_visible_groups {
            let remaining = app.storage.duplicate_groups.len() - app.duplicate_visible_groups;
            content = content.push(
                button(text(format!("Show more groups ({remaining} remaining)")).size(13))
                    .padding([8, 16])
                    .style(theme::secondary_button(palette))
                    .on_press(Message::ShowMoreDuplicateGroups),
            );
        }
    } else if !is_running {
        match app.storage.duplicate_scan.as_ref().map(|s| &s.phase) {
            Some(ScanPhase::Completed) => {
                content = content.push(status_card(
                    palette,
                    "No duplicates",
                    PillTone::Success,
                    "No duplicate files found",
                    "No duplicate files found in the inspected folders",
                    None,
                ));
            }
            Some(ScanPhase::Cancelled) => {
                content = content.push(status_card(
                    palette,
                    "Cancelled",
                    PillTone::Neutral,
                    "Duplicate scan cancelled",
                    "Choose a folder and click Find duplicates to scan again",
                    None,
                ));
            }
            _ => {
                content = content.push(status_card(
                    palette,
                    "Ready",
                    PillTone::Neutral,
                    "Find duplicate files",
                    "Choose a folder and click Find duplicates to scan",
                    None,
                ));
            }
        }
    }

    content.into()
}

fn view_scan_target_card<'a>(
    app: &'a MaintainerApp,
    palette: AppPalette,
    action_button: button::Button<'a, Message>,
) -> Element<'a, Message> {
    let home = app.home_dir.clone();
    let downloads = format!("{home}/Downloads");
    let documents = format!("{home}/Documents");

    let chips = row![
        button(text("Home").size(12))
            .padding([4, 12])
            .style(theme::secondary_button(palette))
            .on_press(Message::StorageRootChanged(home)),
        button(text("Downloads").size(12))
            .padding([4, 12])
            .style(theme::secondary_button(palette))
            .on_press(Message::StorageRootChanged(downloads)),
        button(text("Documents").size(12))
            .padding([4, 12])
            .style(theme::secondary_button(palette))
            .on_press(Message::StorageRootChanged(documents)),
        horizontal_space(),
        button(text("Choose folder").size(12))
            .padding([4, 12])
            .style(theme::secondary_button(palette))
            .on_press(Message::PickStorageFolder),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let input_row = row![
        text_input("Enter folder path...", &app.storage_root_input)
            .on_input(Message::StorageRootChanged)
            .padding([8, 12])
            .size(13)
            .width(Length::Fill)
            .style(theme::input_style(palette)),
        action_button,
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    card(
        palette,
        column![
            text("Folder to scan").size(16).color(palette.text),
            chips,
            input_row,
        ]
        .spacing(12),
    )
    .into()
}

/// Return the bounded visible slice of large files for the active drill-down prefix.
pub fn visible_large_files<'a>(
    files: &'a [maintainer_core::storage::LargeFile],
    drill_down: Option<&Path>,
) -> Vec<&'a maintainer_core::storage::LargeFile> {
    files
        .iter()
        .filter(|f| match drill_down {
            Some(prefix) => f.path.starts_with(prefix),
            None => true,
        })
        .take(MAX_VISIBLE_LARGE_FILES)
        .collect()
}

/// Return deduplicated immediate child folders under the active drill-down or scan root.
pub fn immediate_subfolders(
    files: &[maintainer_core::storage::LargeFile],
    drill_down: Option<&Path>,
    scan_root: Option<&Path>,
) -> Vec<PathBuf> {
    let Some(prefix) = drill_down.or(scan_root) else {
        return Vec::new();
    };
    let mut subdirs = BTreeSet::new();
    for file in files {
        if let Ok(rel) = file.path.strip_prefix(prefix) {
            let mut comps = rel.components();
            if let (Some(Component::Normal(first)), Some(_)) = (comps.next(), comps.next()) {
                subdirs.insert(prefix.join(first));
                if subdirs.len() >= MAX_SUBFOLDER_CHIPS {
                    break;
                }
            }
        }
    }
    subdirs.into_iter().collect()
}
