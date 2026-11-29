use std::collections::HashSet;

use maintainer_core::updates::{UpdateCandidate, UpdateIntent, UpdatePlan};

/// Selection mode for the Updates page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionMode {
    #[default]
    Everything,
    SecurityOnly,
    Custom,
}

/// Format a plain-English summary of available updates.
pub fn format_update_summary(
    upgrade_count: usize,
    new_count: usize,
    removal_count: usize,
    held_count: usize,
    total_download_bytes: Option<u64>,
) -> String {
    let mut parts = Vec::new();
    if upgrade_count > 0 {
        parts.push(format!(
            "{upgrade_count} update{}",
            if upgrade_count == 1 { "" } else { "s" }
        ));
    }
    if new_count > 0 {
        parts.push(format!(
            "{new_count} new package{}",
            if new_count == 1 { "" } else { "s" }
        ));
    }
    if removal_count > 0 {
        parts.push(format!(
            "{removal_count} removal{}",
            if removal_count == 1 { "" } else { "s" }
        ));
    }
    if held_count > 0 {
        parts.push(format!("{held_count} kept back"));
    }
    if let Some(bytes) = total_download_bytes {
        parts.push(format!(
            "{} download",
            crate::monitoring::format_bytes_human(bytes)
        ));
    }
    if parts.is_empty() {
        "System is up to date.".to_string()
    } else {
        parts.join(" · ")
    }
}

/// Check whether a candidate list matches a reviewed native APT plan.
pub fn update_selection_reviewed(
    mode: SelectionMode,
    replanned: bool,
    selected: &HashSet<String>,
    plan: &UpdatePlan,
) -> bool {
    let intent_matches = matches!(
        (mode, &plan.intent),
        (SelectionMode::Everything, UpdateIntent::FullUpgrade)
            | (SelectionMode::Custom, UpdateIntent::Selected(_))
    );
    intent_matches
        && replanned
        && selected.len() == plan.candidates.len()
        && plan
            .candidates
            .iter()
            .all(|candidate| selected.contains(&candidate.selection_key()))
}

/// Collect selected candidates from a plan.
pub fn selected_candidates_from_plan(
    plan: &UpdatePlan,
    selected: &HashSet<String>,
) -> Vec<UpdateCandidate> {
    plan.candidates
        .iter()
        .filter(|candidate| selected.contains(&candidate.selection_key()))
        .cloned()
        .collect()
}
