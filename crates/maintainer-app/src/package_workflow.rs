//! Pure-Rust state and async control for the independent package owner's
//! reviewed transaction.

use std::sync::mpsc;
use std::time::Duration;

use maintainer_core::package_transaction::{PackagePhase, PackageReceipt, new_transaction_id};

use crate::package_client::PackageClient;

/// Control command sent to an active package transaction worker.
#[derive(Debug, Clone)]
pub enum PackageControl {
    Approve(String),
    Cancel,
}

/// Event emitted by the package transaction worker to the UI.
#[derive(Debug, Clone)]
pub enum PackageWorkflowEvent {
    Progress {
        receipt: PackageReceipt,
        can_cancel: bool,
        message: String,
    },
    Error(String),
    Finished,
}

/// Pure-Rust UI state for active package installation or kernel removal.
#[derive(Debug, Clone, Default)]
pub struct PackageWorkflowState {
    pub active: bool,
    pub status_message: Option<String>,
    pub can_cancel: bool,
    pub recovery_id: Option<String>,
    pub pending_review: Option<PackageReceipt>,
    pub destructive_acknowledged: bool,
    pub last_error: Option<String>,
}

impl PackageWorkflowState {
    pub fn start_pending(&mut self) {
        self.active = true;
        self.last_error = None;
        self.pending_review = None;
        self.destructive_acknowledged = false;
        self.can_cancel = false;
        self.status_message = Some(
            "Starting update process. You may be asked for your administrator password.".into(),
        );
    }

    pub fn can_apply_pending_review(&self) -> bool {
        match &self.pending_review {
            Some(receipt) => !stronger_confirmation(receipt) || self.destructive_acknowledged,
            None => false,
        }
    }

    pub fn apply_event(&mut self, event: PackageWorkflowEvent) {
        match event {
            PackageWorkflowEvent::Progress {
                receipt,
                can_cancel,
                message,
            } => {
                self.can_cancel = can_cancel && receipt.phase.can_cancel();
                if receipt.phase == PackagePhase::RecoveryRequired {
                    self.recovery_id = Some(receipt.id.clone());
                } else if receipt.phase == PackagePhase::Succeeded {
                    self.recovery_id = None;
                }
                if receipt.phase == PackagePhase::Review {
                    if self
                        .pending_review
                        .as_ref()
                        .and_then(|r| r.fingerprint.as_ref())
                        != receipt.fingerprint.as_ref()
                    {
                        self.destructive_acknowledged = false;
                    }
                    self.pending_review = Some(receipt);
                } else {
                    self.pending_review = None;
                }
                self.status_message = Some(message);
            }
            PackageWorkflowEvent::Error(err) => {
                self.last_error = Some(err);
                self.pending_review = None;
                self.can_cancel = false;
                self.active = false;
            }
            PackageWorkflowEvent::Finished => {
                self.active = false;
                self.can_cancel = false;
                self.pending_review = None;
            }
        }
    }
}

/// Drive a package transaction on a background thread and stream events via `tokio::sync::mpsc`.
pub fn spawn_package_transaction(
    request: Option<(String, Vec<String>)>,
    reconcile: Option<String>,
) -> (
    mpsc::SyncSender<PackageControl>,
    tokio::sync::mpsc::UnboundedReceiver<PackageWorkflowEvent>,
) {
    let (ctrl_tx, ctrl_rx) = mpsc::sync_channel::<PackageControl>(4);
    let (evt_tx, evt_rx) = tokio::sync::mpsc::unbounded_channel();

    std::thread::Builder::new()
        .name("package-workflow".into())
        .spawn(move || {
            let client = PackageClient::default();
            let run = || -> Result<(), String> {
                let id = if let Some(id) = reconcile {
                    client.reconcile(&id)?;
                    id
                } else {
                    match request {
                        Some((intent, requests)) => {
                            let id = new_transaction_id();
                            let returned = client.begin(&intent, &requests, &id)?;
                            if returned != id {
                                return Err(
                                    "Package service returned a different operation.".into()
                                );
                            }
                            id
                        }
                        None => choose_recent(&client)?,
                    }
                };
                let mut approved = false;
                loop {
                    match ctrl_rx.try_recv() {
                        Ok(PackageControl::Approve(hash)) => {
                            client.approve(&id, &hash)?;
                            approved = true;
                        }
                        Ok(PackageControl::Cancel) => {
                            client.cancel(&id)?;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            if !approved {
                                let _ = client.cancel(&id);
                            }
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                    let (receipt, can_cancel) = client.status(&id)?;
                    approved |= matches!(
                        receipt.phase,
                        PackagePhase::Fetching | PackagePhase::Mutating
                    );
                    let terminal = receipt.phase.is_terminal();
                    let message = phase_message(&receipt);
                    let _ = evt_tx.send(PackageWorkflowEvent::Progress {
                        receipt,
                        can_cancel,
                        message,
                    });
                    if terminal {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                Ok(())
            };
            if let Err(err) = run() {
                let _ = evt_tx.send(PackageWorkflowEvent::Error(err));
            }
            let _ = evt_tx.send(PackageWorkflowEvent::Finished);
        })
        .ok();

    (ctrl_tx, evt_rx)
}

fn choose_recent(client: &PackageClient) -> Result<String, String> {
    let ids = client.recent()?;
    for id in &ids {
        if let Ok((receipt, _)) = client.status(id)
            && !receipt.phase.is_terminal()
        {
            return Ok(id.clone());
        }
    }
    ids.into_iter()
        .next()
        .ok_or_else(|| "No recent package operation was found.".into())
}

pub(crate) fn stronger_confirmation(receipt: &PackageReceipt) -> bool {
    receipt
        .changes
        .iter()
        .any(|change| matches!(change.operation.as_str(), "remove" | "downgrade"))
}

pub(crate) fn review_text(receipt: &PackageReceipt) -> String {
    let mut text = String::new();
    for change in &receipt.changes {
        text.push_str(&change.operation);
        text.push(' ');
        text.push_str(&change.name);
        text.push(':');
        text.push_str(&change.architecture);
        text.push_str("  ");
        text.push_str(change.old_version.as_deref().unwrap_or("—"));
        text.push_str(" → ");
        text.push_str(change.new_version.as_deref().unwrap_or("—"));
        text.push('\n');
    }
    text
}

pub(crate) fn phase_message(receipt: &PackageReceipt) -> String {
    if receipt.phase == PackagePhase::Failed {
        let reason = match receipt.error_code.as_deref() {
            Some("maintainer_requires_external_update") => {
                Some("Update Maintainer with your normal system package manager, then check again.")
            }
            Some("held_package") => {
                Some("The plan would change a held package. No installation was started.")
            }
            Some("kernel_fallback_required") => {
                Some("Removal would leave no spare installed kernel. Keep a fallback kernel.")
            }
            Some("protected_package") => Some(
                "The plan would remove a protected package or the running kernel. No installation was started.",
            ),
            Some("package_lock_unavailable") => {
                Some("Another package manager is busy. Wait for it to finish, then check again.")
            }
            Some("repaired_outcome_unknown") => Some(
                "Package manager state is healthy again, but the previous operation outcome could not be confirmed. Check for updates again.",
            ),
            _ => None,
        };
        if let Some(reason) = reason {
            return reason.into();
        }
    }
    match receipt.phase {
        PackagePhase::Locking => "Waiting for other package updates to finish...",
        PackagePhase::Resolving => "Preparing the exact update plan...",
        PackagePhase::Review => "Ready to review before installing.",
        PackagePhase::Fetching => "Downloading and verifying updates...",
        PackagePhase::Mutating => {
            "Installing updates. This continues safely even if you close this window."
        }
        PackagePhase::Succeeded => "Updates installed and verified.",
        PackagePhase::Cancelled => "Update cancelled before anything was changed.",
        PackagePhase::Failed => "Update could not be started. Check for updates again.",
        PackagePhase::RecoveryRequired => {
            "Your package manager needs repair with your system tools before continuing."
        }
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use maintainer_core::package_transaction::PackageChange;

    fn receipt() -> PackageReceipt {
        PackageReceipt {
            id: "a".repeat(32),
            uid: 1000,
            backend_pid: 12,
            backend_start_ticks: 1,
            phase: PackagePhase::Review,
            intent: "full".into(),
            requests: vec![],
            fingerprint: Some("b".repeat(64)),
            download_bytes: 100,
            changes: vec![PackageChange {
                operation: "upgrade".into(),
                name: "example".into(),
                architecture: "amd64".into(),
                old_version: Some("1".into()),
                new_version: Some("2".into()),
            }],
            error_code: None,
        }
    }

    #[test]
    fn complete_review_keeps_all_operations_architectures_and_versions() {
        let mut receipt = receipt();
        receipt.changes = (0..4096)
            .map(|i| PackageChange {
                name: format!("package-{i}"),
                architecture: if i % 2 == 0 { "amd64" } else { "i386" }.into(),
                ..receipt.changes[0].clone()
            })
            .collect();
        let text = review_text(&receipt);
        assert_eq!(text.lines().count(), 4096);
        assert!(text.contains("upgrade package-4095:i386  1 → 2"));
        assert!(!stronger_confirmation(&receipt));
        receipt.changes[0].operation = "remove".into();
        assert!(stronger_confirmation(&receipt));
        receipt.changes[0].operation = "downgrade".into();
        assert!(stronger_confirmation(&receipt));
    }

    #[test]
    fn destructive_review_requires_explicit_acknowledgement_before_apply() {
        let mut state = PackageWorkflowState::default();
        state.start_pending();
        let mut r = receipt();
        r.changes[0].operation = "remove".into();
        state.apply_event(PackageWorkflowEvent::Progress {
            receipt: r,
            can_cancel: true,
            message: "Ready to review".into(),
        });
        assert!(!state.can_apply_pending_review());
        state.destructive_acknowledged = true;
        assert!(state.can_apply_pending_review());
    }
}
