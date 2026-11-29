//! Update checks and selection review.

use std::future::Future;
use std::sync::Arc;

use maintainer_core::jobs::{CancellationToken, JobExecutor};

use super::{await_job, vector_bytes};
pub use crate::state::{format_update_summary, update_selection_reviewed};

/// Updates check result.
#[derive(Debug, Clone)]
pub enum UpdatesCheckOutcome {
    Available {
        summary: String,
        security_count: usize,
        total_count: usize,
        plan: maintainer_core::updates::UpdatePlan,
    },
    UpToDate,
    Failed {
        message: String,
    },
}

/// Launch an update check through the shared `JobExecutor`.
pub fn dispatch_updates_check(
    executor: &Arc<JobExecutor>,
) -> (
    CancellationToken,
    impl Future<Output = UpdatesCheckOutcome> + 'static,
) {
    let token = CancellationToken::new();
    let token_for_worker = token.clone();

    let job = move || -> maintainer_core::error::Result<UpdatesCheckOutcome> {
        use maintainer_core::capability::Capability;
        use maintainer_core::command::SystemCommandRunner;
        use maintainer_core::updates::{AptDiscovery, DiscoveryResult};

        let runner = SystemCommandRunner;
        let result = AptDiscovery::check_full_upgrade(&runner, &token_for_worker);

        let outcome = match result {
            Capability::Available(DiscoveryResult::Available(mut plan)) => {
                AptDiscovery::annotate_applications(
                    &mut plan.candidates,
                    &runner,
                    &token_for_worker,
                );
                let total_count = plan.candidates.len();
                if total_count == 0 {
                    UpdatesCheckOutcome::UpToDate
                } else {
                    let security_count = plan.security_count();
                    let upgrade_count = plan.candidates.iter().filter(|c| !c.is_new).count();
                    let new_count = plan.candidates.iter().filter(|c| c.is_new).count();
                    let summary = format_update_summary(
                        upgrade_count,
                        new_count,
                        plan.removals.len(),
                        plan.held.len(),
                        plan.total_download_bytes,
                    );
                    UpdatesCheckOutcome::Available {
                        summary,
                        security_count,
                        total_count,
                        plan,
                    }
                }
            }
            Capability::Available(DiscoveryResult::UpToDate) => UpdatesCheckOutcome::UpToDate,
            Capability::Available(DiscoveryResult::Failed(err)) => UpdatesCheckOutcome::Failed {
                message: err.to_string(),
            },
            Capability::Unavailable(reason) => UpdatesCheckOutcome::Failed {
                message: reason.message,
            },
            Capability::PermissionRequired(reason) => UpdatesCheckOutcome::Failed {
                message: format!("Permission required: {}", reason.explanation),
            },
        };

        Ok(outcome)
    };

    let rx = executor.execute_sized(vec![job], token.clone(), updates_bytes);
    let fut = await_job(rx, |message| UpdatesCheckOutcome::Failed { message });

    (token, fut)
}

/// Re-plan for a user-selected subset of update candidates through apt's
/// dependency resolver.
pub fn dispatch_replan_selection(
    executor: &Arc<JobExecutor>,
    selected: Vec<maintainer_core::updates::UpdateCandidate>,
) -> (
    CancellationToken,
    impl Future<Output = UpdatesCheckOutcome> + 'static,
) {
    let token = CancellationToken::new();
    let token_for_worker = token.clone();

    let job = move || -> maintainer_core::error::Result<UpdatesCheckOutcome> {
        use maintainer_core::capability::Capability;
        use maintainer_core::command::SystemCommandRunner;
        use maintainer_core::updates::{AptDiscovery, DiscoveryResult};

        let runner = SystemCommandRunner;
        let result = AptDiscovery::plan_for_selection(&runner, &token_for_worker, &selected);

        let outcome = match result {
            Capability::Available(DiscoveryResult::Available(mut plan)) => {
                AptDiscovery::annotate_applications(
                    &mut plan.candidates,
                    &runner,
                    &token_for_worker,
                );
                let total_count = plan.candidates.len();
                if total_count == 0 {
                    UpdatesCheckOutcome::UpToDate
                } else {
                    let security_count = plan.security_count();
                    let upgrade_count = plan.candidates.iter().filter(|c| !c.is_new).count();
                    let new_count = plan.candidates.iter().filter(|c| c.is_new).count();
                    let summary = format_update_summary(
                        upgrade_count,
                        new_count,
                        plan.removals.len(),
                        plan.held.len(),
                        plan.total_download_bytes,
                    );
                    UpdatesCheckOutcome::Available {
                        summary,
                        security_count,
                        total_count,
                        plan,
                    }
                }
            }
            Capability::Available(DiscoveryResult::UpToDate) => UpdatesCheckOutcome::UpToDate,
            Capability::Available(DiscoveryResult::Failed(err)) => UpdatesCheckOutcome::Failed {
                message: err.to_string(),
            },
            Capability::Unavailable(reason) => UpdatesCheckOutcome::Failed {
                message: reason.message,
            },
            Capability::PermissionRequired(reason) => UpdatesCheckOutcome::Failed {
                message: format!("Permission required: {}", reason.explanation),
            },
        };

        Ok(outcome)
    };

    let rx = executor.execute_sized(vec![job], token.clone(), updates_bytes);
    let fut = await_job(rx, |message| UpdatesCheckOutcome::Failed { message });

    (token, fut)
}

fn candidate_heap(candidate: &maintainer_core::updates::UpdateCandidate) -> usize {
    candidate.name.capacity()
        + candidate.architecture.as_ref().map_or(0, String::capacity)
        + candidate.available_version.capacity()
        + candidate
            .installed_version
            .as_ref()
            .map_or(0, String::capacity)
}

fn updates_bytes(value: &UpdatesCheckOutcome) -> usize {
    std::mem::size_of_val(value)
        + match value {
            UpdatesCheckOutcome::Available { summary, plan, .. } => {
                summary.capacity()
                    + match &plan.intent {
                        maintainer_core::updates::UpdateIntent::FullUpgrade => 0,
                        maintainer_core::updates::UpdateIntent::Selected(requests) => {
                            vector_bytes(requests, |request| {
                                request.name.capacity()
                                    + request.version.capacity()
                                    + request.architecture.as_ref().map_or(0, String::capacity)
                            })
                        }
                    }
                    + plan.plan_id.capacity()
                    + plan.content_hash.capacity()
                    + vector_bytes(&plan.candidates, candidate_heap)
                    + vector_bytes(&plan.held, candidate_heap)
                    + vector_bytes(&plan.removals, |r| {
                        r.name.capacity() + r.installed_version.capacity()
                    })
            }
            UpdatesCheckOutcome::Failed { message } => message.capacity(),
            UpdatesCheckOutcome::UpToDate => 0,
        }
}

#[cfg(test)]
mod update_execution_tests {
    use maintainer_core::updates::{
        HoldState, UpdateBackend, UpdateCandidate, UpdateClassification, UpdatePlan,
    };
    use std::time::SystemTime;

    fn candidate(name: &str, available_version: &str) -> UpdateCandidate {
        UpdateCandidate {
            architecture: None,
            name: name.to_string(),
            installed_version: Some("1.0".to_string()),
            available_version: available_version.to_string(),
            classification: UpdateClassification::Standard,
            download_bytes: None,
            hold_state: HoldState::None,
            backend: UpdateBackend::Apt,
            is_new: false,
            is_kernel: false,
            is_application: false,
        }
    }

    fn plan(candidates: Vec<UpdateCandidate>) -> UpdatePlan {
        UpdatePlan {
            intent: maintainer_core::updates::UpdateIntent::FullUpgrade,
            plan_id: "test-plan".to_string(),
            created_at: SystemTime::UNIX_EPOCH,
            candidates,
            removals: Vec::new(),
            held: Vec::new(),
            total_download_bytes: None,
            content_hash: "test-hash".to_string(),
            reboot_required: false,
        }
    }

    #[test]
    fn security_filter_requires_resolver_review_even_with_matching_counts() {
        use crate::state::SelectionMode;
        let plan = plan(vec![candidate("curl", "2.0")]);
        let selected = ["curl".to_string()].into_iter().collect();
        assert!(super::update_selection_reviewed(
            SelectionMode::Everything,
            true,
            &selected,
            &plan
        ));
        assert!(!super::update_selection_reviewed(
            SelectionMode::SecurityOnly,
            true,
            &selected,
            &plan
        ));
        assert!(!super::update_selection_reviewed(
            SelectionMode::Custom,
            true,
            &selected,
            &plan
        ));
        let mut selected_plan = plan.clone();
        selected_plan.intent = maintainer_core::updates::UpdateIntent::Selected(vec![
            maintainer_core::updates::UpdateRequest {
                architecture: None,
                name: "curl".into(),
                version: "2.0".into(),
            },
        ]);
        assert!(!super::update_selection_reviewed(
            SelectionMode::Everything,
            true,
            &selected,
            &selected_plan
        ));
        assert!(super::update_selection_reviewed(
            SelectionMode::Custom,
            true,
            &selected,
            &selected_plan
        ));
        assert!(!super::update_selection_reviewed(
            SelectionMode::Custom,
            false,
            &selected,
            &selected_plan
        ));
    }
}
