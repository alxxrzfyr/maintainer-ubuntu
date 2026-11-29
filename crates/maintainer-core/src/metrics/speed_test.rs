//! Internet speed test service using Cloudflare's fixed endpoint.
//!
//! Runs curl against `speed.cloudflare.com` with a finite upload payload.
//! Supports cancellation (terminates child process) and reports typed results.
//!
//! Provider: Cloudflare (speed.cloudflare.com)
//! Endpoints:
//!   - Latency: `https://speed.cloudflare.com/__down?bytes=0`
//!   - Download: `https://speed.cloudflare.com/__down?bytes=10000000`
//!   - Upload: `https://speed.cloudflare.com/__up`
//!
//! Transfer payload limits: 100 MB downloaded and 10 MB uploaded per full test run.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::command::{CommandRunner, CommandSpec, SystemCommandRunner};
use crate::error::MaintainerError;
use crate::jobs::Cancellation;

/// Cloudflare latency endpoint (zero-byte download for TTFB measurement).
pub const LATENCY_URL: &str = "https://speed.cloudflare.com/__down?bytes=0";

/// Cloudflare download endpoint (10 MB payload for single-stream args helper).
pub const DOWNLOAD_URL: &str = "https://speed.cloudflare.com/__down?bytes=10000000";

/// Cloudflare multi-stream download endpoint (25 MB per parallel stream, time-boxed).
const MULTI_DOWNLOAD_URL: &str = "https://speed.cloudflare.com/__down?bytes=25000000";

/// Number of parallel download streams.
const DOWNLOAD_STREAMS: usize = 4;

/// Maximum duration for the download sampling window.
const DOWNLOAD_WINDOW: Duration = Duration::from_secs(5);

/// Initial warm-up window excluded from steady-state download calculation.
const DOWNLOAD_WARMUP: Duration = Duration::from_millis(400);

/// Number of parallel upload streams.
const UPLOAD_STREAMS: usize = 2;

/// Cloudflare upload endpoint.
pub const UPLOAD_URL: &str = "https://speed.cloudflare.com/__up";

/// Size of the finite upload payload in bytes (5 MB).
pub const UPLOAD_SIZE_BYTES: usize = 5_000_000;

/// Fixed absolute path to curl, if it exists at the standard location.
const CURL_ABSOLUTE: &str = "/usr/bin/curl";

/// Result of a completed speed test.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedTestResult {
    /// Download speed in megabits per second.
    pub download_mbps: f64,
    /// Upload speed in megabits per second.
    pub upload_mbps: f64,
    /// Latency (median TTFB) in milliseconds.
    pub latency_ms: f64,
    /// Latency jitter (mean consecutive RTT delta) in milliseconds.
    pub jitter_ms: Option<f64>,
}

/// Live progress snapshot emitted while a speed test is running.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedTestProgress {
    /// Active measurement stage.
    pub stage: SpeedTestStage,
    /// Overall normalized progress (`0.0..=1.0`).
    pub fraction: f32,
    /// Measured median latency in milliseconds once available.
    pub latency_ms: Option<f64>,
    /// Measured jitter in milliseconds once available.
    pub jitter_ms: Option<f64>,
    /// Final download throughput once complete.
    pub download_mbps: Option<f64>,
    /// Final upload throughput once complete.
    pub upload_mbps: Option<f64>,
    /// Instantaneous throughput sample in Mbps for live chart display.
    pub live_mbps: Option<f64>,
}

/// Current phase of the speed test for progress reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedTestStage {
    /// Measuring latency (TTFB).
    Latency,
    /// Running download measurement.
    Download,
    /// Running upload measurement.
    Upload,
}

impl SpeedTestStage {
    /// Human-readable label for this stage.
    pub fn label(self) -> &'static str {
        match self {
            Self::Latency => "Measuring latency",
            Self::Download => "Testing download speed",
            Self::Upload => "Testing upload speed",
        }
    }
}

/// Resolve the curl binary path: prefer absolute path, fall back to PATH lookup.
pub fn resolve_curl_path() -> Result<PathBuf, String> {
    let absolute = Path::new(CURL_ABSOLUTE);
    if absolute.is_file() {
        return Ok(absolute.to_path_buf());
    }
    // Fall back to searching PATH via `which`.
    match which_curl() {
        Some(path) => Ok(path),
        None => Err("curl is not installed (checked /usr/bin/curl and PATH)".to_string()),
    }
}

/// Check if curl binary is available.
pub fn check_curl_available() -> Result<PathBuf, String> {
    resolve_curl_path()
}

/// Build the argument array for the latency measurement.
pub fn build_latency_args() -> Vec<String> {
    vec![
        "--silent".to_string(),
        "--fail".to_string(),
        "--output".to_string(),
        "/dev/null".to_string(),
        "--max-time".to_string(),
        "10".to_string(),
        "--write-out".to_string(),
        "%{time_starttransfer}".to_string(),
        LATENCY_URL.to_string(),
    ]
}

/// Build the argument array for the download measurement.
pub fn build_download_args() -> Vec<String> {
    vec![
        "--silent".to_string(),
        "--fail".to_string(),
        "--output".to_string(),
        "/dev/null".to_string(),
        "--max-time".to_string(),
        "30".to_string(),
        "--write-out".to_string(),
        "%{speed_download}".to_string(),
        DOWNLOAD_URL.to_string(),
    ]
}

/// Build the argument array for the upload measurement.
///
/// Uses a finite file (never `/dev/zero`). Does not set a manual
/// `Content-Length` header — curl computes it from the file size.
pub fn build_upload_args(payload_path: &Path) -> Vec<String> {
    let data_arg = format!("@{}", payload_path.display());
    vec![
        "--silent".to_string(),
        "--fail".to_string(),
        "--output".to_string(),
        "/dev/null".to_string(),
        "--max-time".to_string(),
        "30".to_string(),
        "--write-out".to_string(),
        "%{speed_upload}".to_string(),
        "--data-binary".to_string(),
        data_arg,
        UPLOAD_URL.to_string(),
    ]
}

/// Create a finite upload payload file of exactly `UPLOAD_SIZE_BYTES`.
pub fn create_upload_payload(dir: &Path) -> Result<PathBuf, MaintainerError> {
    for _ in 0..8 {
        let path = dir.join(format!("maintainer-speedtest-{}.bin", uuid::Uuid::new_v4()));
        let file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(MaintainerError::io("creating upload payload", error)),
        };
        if let Err(error) = file.set_len(UPLOAD_SIZE_BYTES as u64) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(MaintainerError::io("writing upload payload", error));
        }
        return Ok(path);
    }
    Err(MaintainerError::Internal {
        context: "creating upload payload".into(),
        message: "could not reserve a unique temporary file".into(),
    })
}

/// Parse curl's `%{speed_download}` or `%{speed_upload}` output (bytes/sec)
/// into megabits per second. Returns `None` if the value is not a finite
/// positive number.
pub fn parse_speed_bps_to_mbps(raw: &str) -> Option<f64> {
    let bps: f64 = raw.trim().parse().ok()?;
    if !bps.is_finite() || bps <= 0.0 {
        return None;
    }
    Some((bps * 8.0) / 1_000_000.0)
}

/// Parse curl's `%{time_starttransfer}` output (seconds) into milliseconds.
/// Returns `None` if the value is not a finite positive number.
pub fn parse_latency_secs_to_ms(raw: &str) -> Option<f64> {
    let secs: f64 = raw.trim().parse().ok()?;
    if !secs.is_finite() || secs <= 0.0 {
        return None;
    }
    Some(secs * 1000.0)
}

/// Parse multi-probe `"<pretransfer> <starttransfer>"` lines from a keep-alive
/// curl invocation into `(median_latency_ms, jitter_ms)`.
///
/// When at least two valid probes are present, the first probe (cold TCP/TLS
/// handshake) is dropped so steady-state RTT is measured cleanly.
pub fn parse_latency_samples(raw: &str) -> Option<(f64, f64)> {
    let mut samples_ms = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pre_str), Some(start_str)) = (parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(pre), Ok(start)) = (pre_str.parse::<f64>(), start_str.parse::<f64>()) else {
            continue;
        };
        if !pre.is_finite() || !start.is_finite() || start <= 0.0 {
            continue;
        }
        let delta_ms = (start - pre) * 1000.0;
        let ms = if delta_ms > 0.0 {
            delta_ms
        } else {
            start * 1000.0
        };
        samples_ms.push(ms);
    }
    if samples_ms.is_empty() {
        return None;
    }
    let steady = if samples_ms.len() >= 2 {
        &samples_ms[1..]
    } else {
        &samples_ms[..]
    };
    let mut sorted = steady.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) * 0.5
    };
    let jitter = if steady.len() >= 2 {
        let diffs: f64 = steady.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        diffs / (steady.len() - 1) as f64
    } else {
        0.0
    };
    Some((median, jitter))
}

/// Convert steady-state byte throughput over `elapsed_secs` into Mbps.
pub fn compute_steady_state_mbps(bytes_during_window: u64, elapsed_secs: f64) -> Option<f64> {
    if !elapsed_secs.is_finite() || elapsed_secs <= 0.0 || bytes_during_window == 0 {
        return None;
    }
    let mbps = (bytes_during_window as f64 * 8.0) / (elapsed_secs * 1_000_000.0);
    (mbps.is_finite() && mbps > 0.0).then_some(mbps)
}

struct ChildKillGuard {
    children: Arc<Mutex<Vec<Child>>>,
}

impl ChildKillGuard {
    fn kill_all(&self) {
        let mut guard = self
            .children
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for child in guard.iter_mut() {
            let _ = child.kill();
        }
        for child in guard.iter_mut() {
            let _ = child.wait();
        }
        guard.clear();
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        self.kill_all();
    }
}

struct TempFileGuard {
    path: PathBuf,
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Run the full speed test, reporting only stage transitions.
pub fn run_speed_test(
    cancel: &Arc<AtomicBool>,
    on_stage: impl Fn(SpeedTestStage) + Send + Sync,
) -> Result<SpeedTestResult, MaintainerError> {
    let last_stage = Mutex::new(None);
    run_speed_test_live(cancel, |progress| {
        let mut guard = last_stage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if *guard != Some(progress.stage) {
            *guard = Some(progress.stage);
            on_stage(progress.stage);
        }
    })
}

/// Run a multi-stream, live-reporting speed test (latency/jitter, 4-stream
/// steady-state download, and 2-stream parallel upload).
///
/// Cancellation kills all active `curl` child processes promptly.
pub fn run_speed_test_live(
    cancel: &Arc<AtomicBool>,
    on_progress: impl Fn(SpeedTestProgress) + Send + Sync,
) -> Result<SpeedTestResult, MaintainerError> {
    let curl_path =
        resolve_curl_path().map_err(|msg| MaintainerError::CommandFailed { message: msg })?;

    if cancel.load(Ordering::SeqCst) {
        return Err(MaintainerError::Cancelled);
    }

    // --- Latency & Jitter (single keep-alive curl invocation, 4 probes) ---
    on_progress(SpeedTestProgress {
        stage: SpeedTestStage::Latency,
        fraction: 0.05,
        latency_ms: None,
        jitter_ms: None,
        download_mbps: None,
        upload_mbps: None,
        live_mbps: None,
    });
    let (latency_ms, jitter_ms) = {
        let mut args = vec![
            "--silent".to_string(),
            "--fail".to_string(),
            "--output".to_string(),
            "/dev/null".to_string(),
            "--connect-timeout".to_string(),
            "4".to_string(),
            "--max-time".to_string(),
            "8".to_string(),
            "--write-out".to_string(),
            "%{time_pretransfer} %{time_starttransfer}\\n".to_string(),
        ];
        for _ in 0..4 {
            args.push(LATENCY_URL.to_string());
        }
        let output = run_curl_cancellable(&curl_path, &args, cancel)?;
        parse_latency_samples(&output).ok_or_else(|| MaintainerError::InvalidData {
            source_name: "speed-test-latency",
            message: format!("could not parse latency from curl output: '{output}'"),
        })?
    };

    if cancel.load(Ordering::SeqCst) {
        return Err(MaintainerError::Cancelled);
    }

    // --- 4-Stream Time-Boxed Download ---
    on_progress(SpeedTestProgress {
        stage: SpeedTestStage::Download,
        fraction: 0.15,
        latency_ms: Some(latency_ms),
        jitter_ms: Some(jitter_ms),
        download_mbps: None,
        upload_mbps: None,
        live_mbps: None,
    });
    let download_mbps =
        run_parallel_download(&curl_path, cancel, latency_ms, jitter_ms, &on_progress)?;

    if cancel.load(Ordering::SeqCst) {
        return Err(MaintainerError::Cancelled);
    }

    // --- 2-Stream Parallel Upload ---
    on_progress(SpeedTestProgress {
        stage: SpeedTestStage::Upload,
        fraction: 0.65,
        latency_ms: Some(latency_ms),
        jitter_ms: Some(jitter_ms),
        download_mbps: Some(download_mbps),
        upload_mbps: None,
        live_mbps: None,
    });
    let upload_mbps = run_parallel_upload(
        &curl_path,
        cancel,
        latency_ms,
        jitter_ms,
        download_mbps,
        &on_progress,
    )?;

    on_progress(SpeedTestProgress {
        stage: SpeedTestStage::Upload,
        fraction: 1.0,
        latency_ms: Some(latency_ms),
        jitter_ms: Some(jitter_ms),
        download_mbps: Some(download_mbps),
        upload_mbps: Some(upload_mbps),
        live_mbps: Some(upload_mbps),
    });

    Ok(SpeedTestResult {
        download_mbps,
        upload_mbps,
        latency_ms,
        jitter_ms: Some(jitter_ms),
    })
}

fn run_parallel_download(
    curl_path: &Path,
    cancel: &Arc<AtomicBool>,
    latency_ms: f64,
    jitter_ms: f64,
    on_progress: &(impl Fn(SpeedTestProgress) + Send + Sync),
) -> Result<f64, MaintainerError> {
    let total_bytes = Arc::new(AtomicU64::new(0));
    let active_readers = Arc::new(AtomicU64::new(0));
    let children = Arc::new(Mutex::new(Vec::with_capacity(DOWNLOAD_STREAMS)));
    let guard = ChildKillGuard {
        children: Arc::clone(&children),
    };
    let mut readers = Vec::with_capacity(DOWNLOAD_STREAMS);
    let started = Instant::now();

    for _ in 0..DOWNLOAD_STREAMS {
        let mut child = Command::new(curl_path)
            .args([
                "--silent",
                "--fail",
                "--connect-timeout",
                "4",
                "--max-time",
                "6",
                MULTI_DOWNLOAD_URL,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| MaintainerError::CommandFailed {
                message: format!("failed to start curl download: {e}"),
            })?;

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            continue;
        };
        children
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(child);
        active_readers.fetch_add(1, Ordering::Relaxed);
        let bytes_counter = Arc::clone(&total_bytes);
        let readers_counter = Arc::clone(&active_readers);
        readers.push(std::thread::spawn(move || {
            let mut buf = [0u8; 64 * 1024];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                bytes_counter.fetch_add(n as u64, Ordering::Relaxed);
            }
            readers_counter.fetch_sub(1, Ordering::Relaxed);
        }));
    }

    let mut last_tick = started;
    let mut last_bytes = 0u64;
    let mut warmup_bytes: Option<(Instant, u64)> = None;

    loop {
        if cancel.load(Ordering::Acquire) {
            guard.kill_all();
            for handle in readers {
                let _ = handle.join();
            }
            return Err(MaintainerError::Cancelled);
        }

        let now = Instant::now();
        let elapsed = now.duration_since(started);
        let cur_bytes = total_bytes.load(Ordering::Relaxed);

        if warmup_bytes.is_none() && elapsed >= DOWNLOAD_WARMUP {
            warmup_bytes = Some((now, cur_bytes));
        }

        let dt = now.duration_since(last_tick).as_secs_f64();
        if dt >= 0.12 {
            let inst_mbps = compute_steady_state_mbps(cur_bytes.saturating_sub(last_bytes), dt);
            last_tick = now;
            last_bytes = cur_bytes;
            let frac = 0.15
                + 0.50 * (elapsed.as_secs_f32() / DOWNLOAD_WINDOW.as_secs_f32()).clamp(0.0, 1.0);
            on_progress(SpeedTestProgress {
                stage: SpeedTestStage::Download,
                fraction: frac,
                latency_ms: Some(latency_ms),
                jitter_ms: Some(jitter_ms),
                download_mbps: None,
                upload_mbps: None,
                live_mbps: inst_mbps,
            });
        }

        if elapsed >= DOWNLOAD_WINDOW || active_readers.load(Ordering::Relaxed) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let end = Instant::now();
    let final_bytes = total_bytes.load(Ordering::Relaxed);
    guard.kill_all();
    for handle in readers {
        let _ = handle.join();
    }

    let steady_mbps = warmup_bytes
        .and_then(|(w_time, w_bytes)| {
            compute_steady_state_mbps(
                final_bytes.saturating_sub(w_bytes),
                end.duration_since(w_time).as_secs_f64(),
            )
        })
        .or_else(|| {
            compute_steady_state_mbps(final_bytes, end.duration_since(started).as_secs_f64())
        });

    steady_mbps.ok_or_else(|| MaintainerError::CommandFailed {
        message: "download test transferred zero bytes".into(),
    })
}

fn run_parallel_upload(
    curl_path: &Path,
    cancel: &Arc<AtomicBool>,
    latency_ms: f64,
    jitter_ms: f64,
    download_mbps: f64,
    on_progress: &(impl Fn(SpeedTestProgress) + Send + Sync),
) -> Result<f64, MaintainerError> {
    let payload_path = create_upload_payload(&std::env::temp_dir())?;
    let _payload_guard = TempFileGuard {
        path: payload_path.clone(),
    };
    let data_arg = format!("@{}", payload_path.display());
    let children = Arc::new(Mutex::new(Vec::with_capacity(UPLOAD_STREAMS)));
    let guard = ChildKillGuard {
        children: Arc::clone(&children),
    };
    let started = Instant::now();

    for _ in 0..UPLOAD_STREAMS {
        let child = Command::new(curl_path)
            .args([
                "--silent",
                "--fail",
                "--output",
                "/dev/null",
                "--connect-timeout",
                "4",
                "--max-time",
                "6",
                "--write-out",
                "%{size_upload}",
                "--data-binary",
                &data_arg,
                UPLOAD_URL,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| MaintainerError::CommandFailed {
                message: format!("failed to start curl upload: {e}"),
            })?;
        children
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(child);
    }

    let mut total_uploaded = 0u64;
    let max_wait = Duration::from_secs(7);
    loop {
        if cancel.load(Ordering::Acquire) {
            guard.kill_all();
            return Err(MaintainerError::Cancelled);
        }

        let mut remaining = Vec::new();
        {
            let mut list = children.lock().unwrap_or_else(|poison| poison.into_inner());
            for mut child in list.drain(..) {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if let Some(mut stdout) = child.stdout.take() {
                            let mut s = String::new();
                            if stdout.read_to_string(&mut s).is_ok() {
                                total_uploaded = total_uploaded
                                    .saturating_add(parse_uploaded_bytes(status.code(), &s));
                            }
                        }
                    }
                    Ok(None) => remaining.push(child),
                    Err(_) => {}
                }
            }
            *list = remaining;
            if list.is_empty() {
                break;
            }
        }

        let elapsed = started.elapsed();
        if elapsed >= max_wait {
            guard.kill_all();
            break;
        }
        on_progress(SpeedTestProgress {
            stage: SpeedTestStage::Upload,
            fraction: 0.65 + 0.30 * (elapsed.as_secs_f32() / 6.0).clamp(0.0, 1.0),
            latency_ms: Some(latency_ms),
            jitter_ms: Some(jitter_ms),
            download_mbps: Some(download_mbps),
            upload_mbps: None,
            live_mbps: None,
        });
        std::thread::sleep(Duration::from_millis(50));
    }

    let elapsed_secs = started.elapsed().as_secs_f64();
    compute_steady_state_mbps(total_uploaded, elapsed_secs).ok_or_else(|| {
        MaintainerError::CommandFailed {
            message: "upload test transferred zero bytes".into(),
        }
    })
}

/// Parse curl's `%{size_upload}` output for completed (`0`) or `--max-time`
/// timed-out (`28`) upload streams so slow connections still report throughput.
pub(crate) fn parse_uploaded_bytes(exit_code: Option<i32>, raw_stdout: &str) -> u64 {
    if !matches!(exit_code, Some(0) | Some(28)) {
        return 0;
    }
    raw_stdout.trim().parse::<u64>().unwrap_or(0)
}

/// Execute curl with the given arguments. Supports cancellation by killing the
/// child process. With `--fail` in the argument array, curl returns exit code 22
/// on HTTP 4xx/5xx responses, which `status.success()` correctly rejects.
fn run_curl_cancellable(
    curl_path: &Path,
    args: &[String],
    cancel: &Arc<AtomicBool>,
) -> Result<String, MaintainerError> {
    struct AtomicCancellation<'a>(&'a AtomicBool);
    impl Cancellation for AtomicCancellation<'_> {
        fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }
    }

    let program = curl_path.to_string_lossy().into_owned();
    let spec = CommandSpec::new(program, args.iter().cloned())
        .map_err(|error| MaintainerError::CommandFailed {
            message: error.to_string(),
        })?
        .with_timeout(std::time::Duration::from_secs(40))
        .with_output_cap(64 * 1024);
    let output = SystemCommandRunner.run(&spec, &AtomicCancellation(cancel))?;
    if !output.success() || output.stdout_truncated {
        return Err(MaintainerError::CommandFailed {
            message: "curl failed or returned oversized output".into(),
        });
    }
    Ok(output.stdout.trim().to_string())
}

/// Try to find curl in PATH (fallback if /usr/bin/curl doesn't exist).
fn which_curl() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join("curl"))
        .find(|path| {
            path.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_payload_is_finite_and_correct_size() {
        let dir = std::env::temp_dir();
        let path = create_upload_payload(&dir).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.len(), UPLOAD_SIZE_BYTES as u64);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn upload_args_use_finite_file_not_dev_zero() {
        let args = build_upload_args(Path::new("/tmp/payload.bin"));
        assert!(
            !args.iter().any(|a| a.contains("/dev/zero")),
            "upload must never reference /dev/zero"
        );
        assert!(
            args.iter().any(|a| a.contains("@/tmp/payload.bin")),
            "upload must reference the finite payload file"
        );
    }

    #[test]
    fn upload_args_do_not_set_manual_content_length() {
        let args = build_upload_args(Path::new("/tmp/payload.bin"));
        assert!(
            !args.iter().any(|a| a.contains("Content-Length")),
            "upload must not set a manual Content-Length header"
        );
    }

    #[test]
    fn upload_args_do_not_use_explicit_request_post() {
        let args = build_upload_args(Path::new("/tmp/payload.bin"));
        assert!(
            !args.iter().any(|a| a == "--request" || a == "POST"),
            "--data-binary implies POST; explicit --request POST is redundant"
        );
    }

    #[test]
    fn latency_args_are_well_formed() {
        let args = build_latency_args();
        assert!(args.contains(&"--silent".to_string()));
        assert!(args.contains(&"%{time_starttransfer}".to_string()));
        assert!(args.contains(&LATENCY_URL.to_string()));
    }

    #[test]
    fn download_args_are_well_formed() {
        let args = build_download_args();
        assert!(args.contains(&"--silent".to_string()));
        assert!(args.contains(&"%{speed_download}".to_string()));
        assert!(args.contains(&DOWNLOAD_URL.to_string()));
    }

    #[test]
    fn all_curl_args_include_fail_flag_for_http_error_detection() {
        let latency_args = build_latency_args();
        assert!(
            latency_args.contains(&"--fail".to_string()),
            "latency args must include --fail to reject HTTP 4xx/5xx"
        );

        let download_args = build_download_args();
        assert!(
            download_args.contains(&"--fail".to_string()),
            "download args must include --fail to reject HTTP 4xx/5xx"
        );

        let upload_args = build_upload_args(Path::new("/tmp/payload.bin"));
        assert!(
            upload_args.contains(&"--fail".to_string()),
            "upload args must include --fail to reject HTTP 4xx/5xx"
        );
    }

    #[test]
    fn parse_speed_bps_valid_float() {
        // 1234567.890 bytes/sec → ~9.876 Mbps
        let mbps = parse_speed_bps_to_mbps("1234567.890").unwrap();
        assert!((mbps - 9.876).abs() < 0.01);
    }

    #[test]
    fn parse_speed_bps_zero_returns_none() {
        assert_eq!(parse_speed_bps_to_mbps("0.000"), None);
        assert_eq!(parse_speed_bps_to_mbps("0"), None);
    }

    #[test]
    fn parse_speed_bps_negative_returns_none() {
        assert_eq!(parse_speed_bps_to_mbps("-100.0"), None);
    }

    #[test]
    fn parse_speed_bps_nan_returns_none() {
        assert_eq!(parse_speed_bps_to_mbps("NaN"), None);
        assert_eq!(parse_speed_bps_to_mbps("inf"), None);
    }

    #[test]
    fn parse_speed_bps_garbage_returns_none() {
        assert_eq!(parse_speed_bps_to_mbps("not_a_number"), None);
        assert_eq!(parse_speed_bps_to_mbps(""), None);
    }

    #[test]
    fn parse_latency_valid() {
        let ms = parse_latency_secs_to_ms("0.042").unwrap();
        assert!((ms - 42.0).abs() < 0.001);
    }

    #[test]
    fn parse_latency_zero_returns_none() {
        assert_eq!(parse_latency_secs_to_ms("0.000"), None);
    }

    #[test]
    fn parse_latency_garbage_returns_none() {
        assert_eq!(parse_latency_secs_to_ms("abc"), None);
    }

    #[test]
    fn cancellation_before_start_returns_cancelled() {
        let cancel = Arc::new(AtomicBool::new(true));
        let result = run_speed_test(&cancel, |_| {});
        match result {
            Err(MaintainerError::Cancelled) => {} // expected
            other => panic!("expected Cancelled, got {other:?}"),
        }
    }

    #[test]
    fn stage_labels_are_descriptive() {
        assert_eq!(SpeedTestStage::Latency.label(), "Measuring latency");
        assert_eq!(SpeedTestStage::Download.label(), "Testing download speed");
        assert_eq!(SpeedTestStage::Upload.label(), "Testing upload speed");
    }

    #[test]
    fn curl_path_uses_absolute_when_available() {
        // This test verifies the constant is an absolute path.
        assert!(CURL_ABSOLUTE.starts_with('/'));
    }

    #[test]
    fn parse_latency_samples_drops_handshake_and_computes_median_and_jitter() {
        // First line includes TCP/TLS handshake (high starttransfer), followed by 3 steady probes:
        // steady RTTs: (0.025-0.001)=24ms, (0.031-0.001)=30ms, (0.029-0.001)=28ms -> sorted [24, 28, 30]
        // median = 28.0 ms; consecutive deltas: |30-24|=6, |28-30|=2 -> mean jitter = 4.0 ms
        let raw = "0.080 0.150\n0.001 0.025\n0.001 0.031\n0.001 0.029\n";
        let (median, jitter) = parse_latency_samples(raw).unwrap();
        assert!((median - 28.0).abs() < 1e-6);
        assert!((jitter - 4.0).abs() < 1e-6);
    }

    #[test]
    fn parse_latency_samples_rejects_empty_or_invalid() {
        assert!(parse_latency_samples("").is_none());
        assert!(parse_latency_samples("bad line\n0.0 0.0\n").is_none());
    }

    #[test]
    fn compute_steady_state_mbps_validates_inputs() {
        assert_eq!(compute_steady_state_mbps(0, 1.0), None);
        assert_eq!(compute_steady_state_mbps(1_000_000, 0.0), None);
        assert_eq!(compute_steady_state_mbps(1_000_000, -1.0), None);
        assert_eq!(compute_steady_state_mbps(1_000_000, f64::NAN), None);
        let mbps = compute_steady_state_mbps(12_500_000, 1.0).unwrap();
        assert!((mbps - 100.0).abs() < 1e-6);
    }

    #[test]
    fn temp_file_guard_removes_payload_on_drop() {
        let dir = std::env::temp_dir();
        let path = create_upload_payload(&dir).unwrap();
        assert!(path.exists());
        {
            let _guard = TempFileGuard { path: path.clone() };
        }
        assert!(!path.exists());
    }

    #[test]
    fn parse_uploaded_bytes_accepts_success_and_max_time_timeout() {
        assert_eq!(parse_uploaded_bytes(Some(0), "5000000\n"), 5_000_000);
        assert_eq!(parse_uploaded_bytes(Some(28), "1250000"), 1_250_000);
        assert_eq!(parse_uploaded_bytes(Some(22), "5000000"), 0);
        assert_eq!(parse_uploaded_bytes(None, "5000000"), 0);
        assert_eq!(parse_uploaded_bytes(Some(28), "invalid"), 0);
    }
}
