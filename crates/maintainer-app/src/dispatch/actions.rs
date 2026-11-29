//! Local and privileged action scheduling.

use std::future::Future;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use maintainer_core::jobs::{CancellationToken, JobExecutor};
use maintainer_core::metrics::{SpeedTestProgress, SpeedTestResult, run_speed_test_live};

use super::await_job;

/// Local action failures include scheduler rejection and worker termination.
pub trait LocalActionError: Send + 'static {
    fn from_job_failure(message: String) -> Self;
    fn retained_bytes(&self) -> usize;
}

impl LocalActionError for String {
    fn from_job_failure(message: String) -> Self {
        message
    }
    fn retained_bytes(&self) -> usize {
        self.capacity()
    }
}

impl LocalActionError for std::io::Error {
    fn from_job_failure(message: String) -> Self {
        Self::other(message)
    }
    fn retained_bytes(&self) -> usize {
        4096
    }
}

/// Run a local blocking action and await its typed result.
pub fn dispatch_local_action<T: Send + 'static, E: LocalActionError>(
    executor: &Arc<JobExecutor>,
    operation: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> (
    CancellationToken,
    impl Future<Output = Result<T, E>> + 'static,
) {
    let token = CancellationToken::new();
    let job = move || -> maintainer_core::error::Result<Result<T, E>> { Ok(operation()) };
    let receiver = executor.execute_sized(vec![job], token.clone(), |value| {
        std::mem::size_of_val(value)
            + value
                .as_ref()
                .err()
                .map_or(0, LocalActionError::retained_bytes)
    });
    let fut = await_job(receiver, |message| Err(E::from_job_failure(message)));
    (token, fut)
}

pub fn dispatch_helper_call(
    executor: &Arc<JobExecutor>,
    operation: impl FnOnce() -> crate::helper_client::HelperResult + Send + 'static,
) -> (
    CancellationToken,
    impl Future<Output = crate::helper_client::HelperResult> + 'static,
) {
    let token = CancellationToken::new();
    let job = move || -> maintainer_core::error::Result<crate::helper_client::HelperResult> {
        Ok(operation())
    };
    let receiver = executor.execute_sized(vec![job], token.clone(), helper_bytes);
    let fut = await_job(receiver, helper_failure);
    (token, fut)
}

/// Launch the live multi-stream speed test on the shared `JobExecutor`.
pub fn dispatch_speed_test(
    executor: &Arc<JobExecutor>,
    progress: Arc<Mutex<SpeedTestProgress>>,
) -> (
    Arc<AtomicBool>,
    impl Future<Output = Result<SpeedTestResult, String>> + 'static,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let token = CancellationToken::from_shared_flag(Arc::clone(&cancel));
    let job = move || -> maintainer_core::error::Result<Result<SpeedTestResult, String>> {
        let res = run_speed_test_live(&cancel_worker, |snap| {
            if let Ok(mut guard) = progress.lock() {
                *guard = snap;
            }
        })
        .map_err(|e| e.to_string());
        Ok(res)
    };
    let receiver = executor.execute_sized(vec![job], token, |value| {
        std::mem::size_of_val(value) + value.as_ref().err().map_or(0, String::capacity)
    });
    let fut = await_job(receiver, Err);
    (cancel, fut)
}

fn helper_failure(message: String) -> crate::helper_client::HelperResult {
    maintainer_core::capability::Capability::Unavailable(
        maintainer_core::capability::UnavailableReason {
            code: "background-operation-failed",
            message,
            remediation: None,
        },
    )
}

fn helper_bytes(value: &crate::helper_client::HelperResult) -> usize {
    use maintainer_core::capability::Capability;
    std::mem::size_of_val(value)
        + match value {
            Capability::Available(response) => response.message.capacity(),
            Capability::Unavailable(reason) => {
                reason.message.capacity() + reason.remediation.as_ref().map_or(0, String::capacity)
            }
            Capability::PermissionRequired(request) => {
                request.action_id.capacity() + request.explanation.capacity()
            }
        }
}
