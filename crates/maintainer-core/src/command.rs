use std::collections::HashSet;
use std::io::Read;
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use crate::error::{CommandSpecError, MaintainerError};
use crate::jobs::Cancellation;

/// Shell programs that must never be invoked.
static FORBIDDEN_SHELLS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "sh", "bash", "zsh", "dash", "csh", "tcsh", "fish", "ksh", "ash",
    ]
    .into_iter()
    .collect()
});

/// Programs allowed without an absolute path (common Linux utilities).
static ALLOWED_RELATIVE: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "apt",
        "apt-get",
        "apt-cache",
        "dpkg",
        "dpkg-query",
        "systemctl",
        "journalctl",
        "smartctl",
        "lsblk",
        "findmnt",
        "df",
        "du",
        "ps",
        "kill",
        "uname",
        "cat",
        "head",
        "tail",
        "wc",
        "sort",
        "uniq",
        "grep",
        "id",
        "stat",
        "readlink",
        "realpath",
        "flatpak",
        "fwupdmgr",
        "sensors",
        "free",
        "uptime",
        "hostname",
        "ip",
        "ss",
        "mount",
        "umount",
        "blkid",
        "lscpu",
        "lspci",
        "lsusb",
        "nproc",
        "xdg-open",
        "gio",
    ]
    .into_iter()
    .collect()
});

/// Maximum bytes captured from stdout or stderr.
const DEFAULT_OUTPUT_CAP_BYTES: usize = 10 * 1024 * 1024; // 10 MiB
const MAX_STREAM_LINE_BYTES: usize = 64 * 1024;

/// Default command timeout.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// A validated, shell-free command specification.
///
/// Constructed only through `CommandSpec::new`, which rejects shell programs
/// and unrecognized relative paths.
#[derive(Debug, Clone)]
pub struct CommandSpec {
    program: String,
    args: Vec<String>,
    timeout: Duration,
    output_cap_bytes: usize,
}

impl CommandSpec {
    /// Create a new command spec after validation.
    ///
    /// # Errors
    ///
    /// - `CommandSpecError::EmptyProgram` if `program` is empty.
    /// - `CommandSpecError::ForbiddenProgram` if the program is a known shell.
    /// - `CommandSpecError::RelativePath` if the program is not an absolute path
    ///   and is not in the allowlist.
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> std::result::Result<Self, CommandSpecError> {
        let program = program.into();
        if program.is_empty() {
            return Err(CommandSpecError::EmptyProgram);
        }

        let basename = program.rsplit('/').next().unwrap_or(&program);

        if FORBIDDEN_SHELLS.contains(basename) {
            return Err(CommandSpecError::ForbiddenProgram(program));
        }

        // If it's not an absolute path, it must be in the allowlist.
        if !program.starts_with('/') && !ALLOWED_RELATIVE.contains(program.as_str()) {
            return Err(CommandSpecError::RelativePath(program));
        }

        Ok(Self {
            program,
            args: args.into_iter().map(Into::into).collect(),
            timeout: DEFAULT_TIMEOUT,
            output_cap_bytes: DEFAULT_OUTPUT_CAP_BYTES,
        })
    }

    /// Override the default timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Override the default output capture cap.
    pub fn with_output_cap(mut self, bytes: usize) -> Self {
        self.output_cap_bytes = bytes;
        self
    }

    /// The program path or name.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The argument list.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// The configured timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// The output capture cap in bytes.
    pub fn output_cap_bytes(&self) -> usize {
        self.output_cap_bytes
    }
}

/// Result of running a command.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    /// Process exit code, if the process exited normally.
    pub exit_code: Option<i32>,
    /// Captured stdout (truncated to output cap).
    pub stdout: String,
    /// Captured stderr (truncated to output cap).
    pub stderr: String,
    /// Whether stdout was truncated due to the output cap.
    pub stdout_truncated: bool,
    /// Whether stderr was truncated due to the output cap.
    pub stderr_truncated: bool,
}

impl CommandOutput {
    /// Returns `true` if the command exited with code 0.
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

/// Trait for executing validated commands without a shell.
pub trait CommandRunner: Send + Sync {
    /// Run the command, checking for cancellation. Returns structured output.
    fn run(
        &self,
        spec: &CommandSpec,
        cancel: &dyn Cancellation,
    ) -> crate::error::Result<CommandOutput>;
}

/// Standard implementation that uses `std::process::Command`.
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(
        &self,
        spec: &CommandSpec,
        cancel: &dyn Cancellation,
    ) -> crate::error::Result<CommandOutput> {
        run_lifecycle(spec, cancel, None)
    }
}

struct ChildLifecycle {
    child: std::process::Child,
    grouped: bool,
    armed: bool,
}

impl ChildLifecycle {
    fn terminate(&mut self) {
        if self.grouped {
            let _ = terminate_process_group(self.child.id());
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildLifecycle {
    fn drop(&mut self) {
        if self.armed {
            self.terminate();
        }
    }
}

fn command_failure(message: &str) -> MaintainerError {
    MaintainerError::CommandFailed {
        message: message.to_owned(),
    }
}

fn set_nonblocking(fd: std::os::fd::RawFd) -> std::io::Result<()> {
    // SAFETY: `fd` is an open pipe descriptor owned by the caller; only O_NONBLOCK is added.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn try_pidfd_open(pid: u32) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: `pidfd_open` returns a new file descriptor on success or -1 on failure.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0 as libc::c_uint) };
    if fd >= 0 {
        // SAFETY: `fd` is a valid, newly-created file descriptor owned by this function.
        Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as std::os::fd::RawFd) })
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn drain_stdout(
    pipe: &mut std::process::ChildStdout,
    output: &mut Vec<u8>,
    output_cap: usize,
    output_truncated: &mut bool,
    streaming: bool,
    line_buf: &mut Vec<u8>,
    on_line: &mut Option<&mut dyn FnMut(&str)>,
    scratch: &mut [u8],
) -> crate::error::Result<bool> {
    loop {
        match pipe.read(scratch) {
            Ok(0) => {
                if streaming && !line_buf.is_empty() {
                    let text = std::str::from_utf8(line_buf).map_err(|_| {
                        MaintainerError::invalid_data(
                            "command output",
                            "stdout protocol contains invalid UTF-8",
                        )
                    })?;
                    if let Some(callback) = on_line.as_mut() {
                        callback(text);
                    }
                    line_buf.clear();
                }
                return Ok(false);
            }
            Ok(count) => {
                let remaining = output_cap.saturating_sub(output.len());
                let captured = count.min(remaining);
                output.extend_from_slice(&scratch[..captured]);
                *output_truncated |= captured < count;

                if streaming {
                    for &byte in &scratch[..count] {
                        if byte == b'\n' {
                            let text = std::str::from_utf8(line_buf).map_err(|_| {
                                MaintainerError::invalid_data(
                                    "command output",
                                    "stdout protocol contains invalid UTF-8",
                                )
                            })?;
                            if let Some(callback) = on_line.as_mut() {
                                callback(text);
                            }
                            line_buf.clear();
                        } else if line_buf.len() < MAX_STREAM_LINE_BYTES {
                            line_buf.push(byte);
                        } else {
                            return Err(MaintainerError::invalid_data(
                                "command output",
                                format!(
                                    "stdout line exceeded the {MAX_STREAM_LINE_BYTES}-byte limit"
                                ),
                            ));
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(MaintainerError::io("reading stdout", error)),
        }
    }
}

fn drain_stderr(
    pipe: &mut std::process::ChildStderr,
    output: &mut Vec<u8>,
    output_cap: usize,
    output_truncated: &mut bool,
    scratch: &mut [u8],
) -> crate::error::Result<bool> {
    loop {
        match pipe.read(scratch) {
            Ok(0) => return Ok(false),
            Ok(count) => {
                let remaining = output_cap.saturating_sub(output.len());
                let captured = count.min(remaining);
                output.extend_from_slice(&scratch[..captured]);
                *output_truncated |= captured < count;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(MaintainerError::io("reading stderr", error)),
        }
    }
}

fn run_lifecycle(
    spec: &CommandSpec,
    cancel: &dyn Cancellation,
    mut on_line: Option<&mut dyn FnMut(&str)>,
) -> crate::error::Result<CommandOutput> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    if cancel.is_cancelled() {
        return Err(MaintainerError::Cancelled);
    }
    let streaming = on_line.is_some();
    // Elevated transaction cancellation retains its existing direct-child behavior.
    let grouped = spec.program().rsplit('/').next() != Some("pkexec");
    let mut command = Command::new(spec.program());
    command
        .args(spec.args())
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if grouped {
        command.process_group(0);
    }
    let child = command
        .spawn()
        .map_err(|error| MaintainerError::io("spawning command", error))?;
    let mut child = ChildLifecycle {
        child,
        grouped,
        armed: true,
    };
    let start = Instant::now();
    let mut stdout = child
        .child
        .stdout
        .take()
        .ok_or_else(|| command_failure("command stdout pipe unavailable"))?;
    let mut stderr = child
        .child
        .stderr
        .take()
        .ok_or_else(|| command_failure("command stderr pipe unavailable"))?;
    set_nonblocking(stdout.as_raw_fd())
        .map_err(|error| MaintainerError::io("configuring stdout capture", error))?;
    set_nonblocking(stderr.as_raw_fd())
        .map_err(|error| MaintainerError::io("configuring stderr capture", error))?;

    let mut pidfd = try_pidfd_open(child.child.id());
    let cap = spec.output_cap_bytes().min(DEFAULT_OUTPUT_CAP_BYTES);
    let mut stdout_bytes = Vec::with_capacity(cap.min(64 * 1024));
    let mut stderr_bytes = Vec::with_capacity(cap.min(64 * 1024));
    let mut line_buf = if streaming {
        Vec::with_capacity(4096)
    } else {
        Vec::new()
    };
    let mut scratch = [0_u8; 8192];
    let mut stdout_truncated = false;
    let mut stderr_truncated = false;
    let mut stdout_open = true;
    let mut stderr_open = true;
    let mut status = None;

    #[derive(Clone, Copy)]
    enum PollTarget {
        Stdout,
        Stderr,
        Pidfd,
    }

    loop {
        if cancel.is_cancelled() {
            return Err(MaintainerError::Cancelled);
        }
        let elapsed = start.elapsed();
        if elapsed >= spec.timeout() {
            return Err(command_failure(
                "command timed out before process and capture completed",
            ));
        }
        if status.is_none() {
            status = child
                .child
                .try_wait()
                .map_err(|error| MaintainerError::io("waiting for command", error))?;
            if status.is_some() {
                pidfd = None;
            }
        }
        if !stdout_open
            && !stderr_open
            && let Some(exit_status) = status
        {
            child.armed = false;
            if streaming && stdout_truncated {
                return Err(MaintainerError::invalid_data(
                    "command output",
                    "stdout exceeded capture limit",
                ));
            }
            return Ok(CommandOutput {
                exit_code: exit_status.code(),
                stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
                stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
                stdout_truncated,
                stderr_truncated,
            });
        }

        let mut pollfds = [libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        }; 3];
        let mut targets = [PollTarget::Stdout; 3];
        let mut nfds = 0usize;
        if stdout_open {
            pollfds[nfds] = libc::pollfd {
                fd: stdout.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            targets[nfds] = PollTarget::Stdout;
            nfds += 1;
        }
        if stderr_open {
            pollfds[nfds] = libc::pollfd {
                fd: stderr.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            targets[nfds] = PollTarget::Stderr;
            nfds += 1;
        }
        if status.is_none()
            && let Some(ref pfd) = pidfd
        {
            pollfds[nfds] = libc::pollfd {
                fd: pfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            targets[nfds] = PollTarget::Pidfd;
            nfds += 1;
        }

        let remaining_ms = spec
            .timeout()
            .saturating_sub(elapsed)
            .as_millis()
            .min(i32::MAX as u128) as i32;
        let max_slice_ms = if pidfd.is_none() && status.is_none() {
            10
        } else {
            50
        };
        let poll_timeout_ms = remaining_ms.min(max_slice_ms).max(1);

        // SAFETY: `pollfds[..nfds]` contains valid open file descriptors (or nfds == 0).
        let ready =
            unsafe { libc::poll(pollfds.as_mut_ptr(), nfds as libc::nfds_t, poll_timeout_ms) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(MaintainerError::io("polling command pipes", err));
        }

        for idx in 0..nfds {
            let revents = pollfds[idx].revents;
            if revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
                continue;
            }
            match targets[idx] {
                PollTarget::Stdout => {
                    stdout_open = drain_stdout(
                        &mut stdout,
                        &mut stdout_bytes,
                        cap,
                        &mut stdout_truncated,
                        streaming,
                        &mut line_buf,
                        &mut on_line,
                        &mut scratch,
                    )?;
                }
                PollTarget::Stderr => {
                    stderr_open = drain_stderr(
                        &mut stderr,
                        &mut stderr_bytes,
                        cap,
                        &mut stderr_truncated,
                        &mut scratch,
                    )?;
                }
                PollTarget::Pidfd => {}
            }
        }
    }
}

fn terminate_process_group(child_pid: u32) -> std::io::Result<()> {
    // The child is started as its own process-group leader, so its negative PID
    // cannot target the GUI or unrelated processes.
    let result = unsafe { libc::kill(-(child_pid as libc::pid_t), libc::SIGKILL) };
    if result == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error)
    }
}

#[cfg(test)]
fn read_capped(mut reader: impl Read, cap: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut captured = Vec::with_capacity(cap.min(64 * 1024));
    let mut buffer = [0_u8; 8192];
    let mut truncated = false;
    loop {
        let bytes_read = reader.read(&mut buffer)?;
        if bytes_read == 0 {
            return Ok((captured, truncated));
        }
        let remaining = cap.saturating_sub(captured.len());
        let captured_bytes = bytes_read.min(remaining);
        captured.extend_from_slice(&buffer[..captured_bytes]);
        truncated |= captured_bytes < bytes_read;
    }
}

/// Run a validated `CommandSpec` while streaming stdout line-by-line to a callback.
///
/// This is a free function (not a trait method) to avoid changing the
/// `CommandRunner` trait signature that many callers and mock implementations
/// depend on. It reuses the already-validated `CommandSpec` — the same
/// allowlist, absolute-path, and no-shell-strings guarantees apply.
///
/// # Behavior
///
/// - Spawns the process with piped stdout and stderr.
/// - Reads stdout line-by-line in a background thread, forwarding lines
///   through a channel to the calling thread.
/// - The calling thread polls the channel, checking cancellation and timeout
///   between polls — so even a process that blocks on stdout for a long time
///   will be killed promptly on cancel or timeout.
/// - Stderr is collected in a second background thread to avoid deadlock.
/// - Returns a `CommandOutput` with the full collected stdout and stderr,
///   identical to what `SystemCommandRunner::run()` would produce, so
///   callers can still inspect the final output for exit-code classification,
///   restart detection, etc.
///
/// # Safety invariants preserved
///
/// - `CommandSpec` validation is not bypassed (caller must pass an already-
///   validated spec).
/// - No shell interpretation: `Command::new` with explicit args.
/// - `LC_ALL=C` environment, null stdin.
pub fn run_streaming(
    spec: &CommandSpec,
    cancel: &dyn Cancellation,
    mut on_line: impl FnMut(&str),
) -> crate::error::Result<CommandOutput> {
    run_lifecycle(spec, cancel, Some(&mut on_line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::CancellationToken;

    #[test]
    fn command_spec_rejects_shell_execution() {
        let result = CommandSpec::new("sh", ["-c", "rm -rf /tmp/example"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_bash() {
        let result = CommandSpec::new("bash", ["-c", "echo hello"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_zsh() {
        let result = CommandSpec::new("zsh", ["-c", "echo hello"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_dash() {
        let result = CommandSpec::new("dash", ["-c", "echo hello"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_fish() {
        let result = CommandSpec::new("fish", ["-c", "echo hello"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_csh() {
        let result = CommandSpec::new("csh", ["-c", "echo hello"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_absolute_path_to_shell() {
        let result = CommandSpec::new("/bin/bash", ["-c", "echo hello"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_usr_bin_shell() {
        let result = CommandSpec::new("/usr/bin/zsh", ["-c", "echo hello"]);
        assert!(matches!(result, Err(CommandSpecError::ForbiddenProgram(_))));
    }

    #[test]
    fn command_spec_rejects_empty_program() {
        let result = CommandSpec::new("", Vec::<String>::new());
        assert!(matches!(result, Err(CommandSpecError::EmptyProgram)));
    }

    #[test]
    fn command_spec_rejects_unknown_relative_program() {
        let result = CommandSpec::new("my-custom-tool", ["--flag"]);
        assert!(matches!(result, Err(CommandSpecError::RelativePath(_))));
    }

    #[test]
    fn command_spec_allows_absolute_path() {
        let result = CommandSpec::new("/usr/bin/lsblk", ["--json"]);
        assert!(result.is_ok());
        let spec = result.unwrap();
        assert_eq!(spec.program(), "/usr/bin/lsblk");
        assert_eq!(spec.args(), &["--json"]);
    }

    #[test]
    fn command_spec_allows_allowlisted_relative() {
        let result = CommandSpec::new("systemctl", ["status", "NetworkManager"]);
        assert!(result.is_ok());
        let spec = result.unwrap();
        assert_eq!(spec.program(), "systemctl");
    }

    #[test]
    fn command_spec_preserves_arguments_exactly() {
        let result = CommandSpec::new("df", ["-h", "--output=source,size,used,avail"]);
        assert!(result.is_ok());
        let spec = result.unwrap();
        assert_eq!(spec.args(), &["-h", "--output=source,size,used,avail"]);
    }

    #[test]
    fn command_spec_custom_timeout() {
        let spec = CommandSpec::new("df", ["-h"])
            .unwrap()
            .with_timeout(Duration::from_secs(5));
        assert_eq!(spec.timeout(), Duration::from_secs(5));
    }

    #[test]
    fn command_spec_custom_output_cap() {
        let spec = CommandSpec::new("df", ["-h"])
            .unwrap()
            .with_output_cap(1024);
        assert_eq!(spec.output_cap_bytes(), 1024);
    }

    #[test]
    fn command_runner_executes_true() {
        let runner = SystemCommandRunner;
        let spec = CommandSpec::new("/usr/bin/true", Vec::<String>::new()).unwrap();
        let token = CancellationToken::new();
        let result = runner.run(&spec, &token);
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(output.success());
        assert_eq!(output.exit_code, Some(0));
    }

    #[test]
    fn command_runner_captures_stdout() {
        let runner = SystemCommandRunner;
        let spec = CommandSpec::new("/bin/echo", ["hello world"]).unwrap();
        let token = CancellationToken::new();
        let result = runner.run(&spec, &token).unwrap();
        assert!(result.success());
        assert_eq!(result.stdout.trim(), "hello world");
    }

    #[test]
    fn command_runner_reports_nonzero_exit() {
        let runner = SystemCommandRunner;
        let spec = CommandSpec::new("/usr/bin/false", Vec::<String>::new()).unwrap();
        let token = CancellationToken::new();
        let result = runner.run(&spec, &token).unwrap();
        assert!(!result.success());
        assert_ne!(result.exit_code, Some(0));
    }

    #[test]
    fn command_runner_sets_lc_all_c() {
        let runner = SystemCommandRunner;
        let spec = CommandSpec::new("/usr/bin/env", Vec::<String>::new()).unwrap();
        let token = CancellationToken::new();
        let result = runner.run(&spec, &token).unwrap();
        assert!(result.stdout.contains("LC_ALL=C"));
    }

    #[test]
    fn command_runner_cancellation_before_start() {
        let runner = SystemCommandRunner;
        let spec = CommandSpec::new("/bin/sleep", ["10"]).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let result = runner.run(&spec, &token);
        assert!(matches!(result, Err(MaintainerError::Cancelled)));
    }

    #[test]
    fn command_runner_timeout() {
        let runner = SystemCommandRunner;
        let spec = CommandSpec::new("/bin/sleep", ["10"])
            .unwrap()
            .with_timeout(Duration::from_millis(100));
        let token = CancellationToken::new();
        let result = runner.run(&spec, &token);
        assert!(matches!(result, Err(MaintainerError::CommandFailed { .. })));
    }

    #[test]
    fn command_runner_timeout_kills_descendant_holding_pipe() {
        let spec = CommandSpec::new(
            "/usr/bin/python3",
            [
                "-c",
                "import subprocess,time; subprocess.Popen(['/bin/sleep','10']); print('ready', flush=True); time.sleep(10)",
            ],
        )
        .unwrap()
        .with_timeout(Duration::from_millis(200));
        let token = CancellationToken::new();
        let started = Instant::now();

        let result = SystemCommandRunner.run(&spec, &token);

        assert!(matches!(result, Err(MaintainerError::CommandFailed { .. })));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn command_runner_output_cap_truncates() {
        let runner = SystemCommandRunner;
        let spec = CommandSpec::new("/usr/bin/yes", Vec::<String>::new())
            .unwrap()
            .with_output_cap(100)
            .with_timeout(Duration::from_millis(200));
        let token = CancellationToken::new();
        let result = runner.run(&spec, &token);
        match result {
            Ok(output) => {
                assert!(output.stdout.len() <= 100 || output.stdout_truncated);
            }
            Err(MaintainerError::CommandFailed { .. }) => {}
            Err(e) => panic!("unexpected error: {e}"),
        }
    }

    #[test]
    fn capped_reader_drains_past_capture_limit() {
        let input = vec![b'x'; 1024];
        let (captured, truncated) = read_capped(input.as_slice(), 16).unwrap();
        assert_eq!(captured, vec![b'x'; 16]);
        assert!(truncated);
    }

    #[test]
    fn relative_directory_cannot_bypass_program_allowlist() {
        assert!(CommandSpec::new("untrusted/apt", ["--version"]).is_err());
        assert!(CommandSpec::new("./apt", ["--version"]).is_err());
    }

    #[test]
    fn descendant_retained_pipes_obey_capture_deadline() {
        for streaming in [false, true] {
            let spec = CommandSpec::new("/usr/bin/python3", ["-c", "import os,time; child=os.fork(); os.close(1) if child == 0 else None; time.sleep(1) if child == 0 else None; os._exit(0)"])
                .unwrap().with_timeout(Duration::from_millis(100));
            let started = Instant::now();
            let result = if streaming {
                run_streaming(&spec, &CancellationToken::new(), |_| {})
            } else {
                SystemCommandRunner.run(&spec, &CancellationToken::new())
            };
            assert!(result.is_err());
            assert!(started.elapsed() < Duration::from_millis(700));
        }
    }

    #[test]
    fn both_capture_modes_drain_both_pipes_past_capacity() {
        for streaming in [false, true] {
            let spec = CommandSpec::new("/usr/bin/python3", ["-c", "import os,threading; t=threading.Thread(target=lambda: [os.write(2,b'e'*4096) for _ in range(512)]); t.start(); [os.write(1,b'x'*1023+b'\\n') for _ in range(2048)]; t.join()"])
                .unwrap().with_timeout(Duration::from_secs(5)).with_output_cap(8192);
            let started = Instant::now();
            if streaming {
                assert!(run_streaming(&spec, &CancellationToken::new(), |_| {}).is_err());
            } else {
                let output = SystemCommandRunner
                    .run(&spec, &CancellationToken::new())
                    .unwrap();
                assert!(output.success());
                assert!(output.stdout_truncated && output.stderr_truncated);
                assert_eq!(output.stdout.len(), 8192);
                assert_eq!(output.stderr.len(), 8192);
            }
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn streaming_rejects_invalid_utf8_while_raw_diagnostics_are_lossy() {
        let spec = CommandSpec::new(
            "/usr/bin/python3",
            ["-c", "import os; os.write(1,bytes([255,10]))"],
        )
        .unwrap();
        assert!(matches!(
            run_streaming(&spec, &CancellationToken::new(), |_| {}),
            Err(MaintainerError::InvalidData { .. })
        ));
        let output = SystemCommandRunner
            .run(&spec, &CancellationToken::new())
            .unwrap();
        assert!(output.stdout.contains('\u{fffd}'));
    }

    #[test]
    fn run_streaming_delivers_lines_incrementally() {
        let spec = CommandSpec::new("/usr/bin/printf", ["line1\\nline2\\nline3\\n"]).unwrap();
        let token = CancellationToken::new();
        let mut lines_received = Vec::new();
        let result = run_streaming(&spec, &token, |line| {
            lines_received.push(line.to_string());
        });
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(output.success());
        assert_eq!(lines_received, vec!["line1", "line2", "line3"]);
    }

    #[test]
    fn run_streaming_cancellation_before_start() {
        let spec = CommandSpec::new("/bin/sleep", ["10"]).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let result = run_streaming(&spec, &token, |_| {});
        assert!(matches!(result, Err(MaintainerError::Cancelled)));
    }

    #[test]
    fn run_streaming_timeout() {
        let spec = CommandSpec::new("/bin/sleep", ["10"])
            .unwrap()
            .with_timeout(Duration::from_millis(100));
        let token = CancellationToken::new();
        let result = run_streaming(&spec, &token, |_| {});
        assert!(matches!(result, Err(MaintainerError::CommandFailed { .. })));
    }

    #[test]
    fn run_streaming_timeout_still_applies_after_stdout_eof() {
        let spec = CommandSpec::new(
            "/usr/bin/python3",
            ["-c", "import os,time; os.close(1); time.sleep(10)"],
        )
        .unwrap()
        .with_timeout(Duration::from_millis(200));
        let token = CancellationToken::new();
        let started = Instant::now();

        let result = run_streaming(&spec, &token, |_| {});

        assert!(matches!(result, Err(MaintainerError::CommandFailed { .. })));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn run_streaming_rejects_newline_free_output_over_line_limit() {
        let spec = CommandSpec::new(
            "/usr/bin/python3",
            [
                "-c",
                "import sys; [sys.stdout.write('x' * 65536) for _ in range(512)]",
            ],
        )
        .unwrap()
        .with_timeout(Duration::from_secs(3));
        let token = CancellationToken::new();

        let result = run_streaming(&spec, &token, |_| {});

        assert!(matches!(result, Err(MaintainerError::InvalidData { .. })));
    }

    #[test]
    fn run_streaming_captures_full_output() {
        let spec = CommandSpec::new("/bin/echo", ["hello streaming"]).unwrap();
        let token = CancellationToken::new();
        let mut lines = Vec::new();
        let result = run_streaming(&spec, &token, |line| {
            lines.push(line.to_string());
        })
        .unwrap();
        assert!(result.success());
        // Full stdout is also available in the returned CommandOutput
        assert_eq!(result.stdout.trim(), "hello streaming");
        assert_eq!(lines, vec!["hello streaming"]);
    }

    #[test]
    fn run_streaming_reports_nonzero_exit() {
        let spec = CommandSpec::new("/usr/bin/false", Vec::<String>::new()).unwrap();
        let token = CancellationToken::new();
        let result = run_streaming(&spec, &token, |_| {}).unwrap();
        assert!(!result.success());
    }

    /// Proves that `run_streaming` delivers multiple progress callbacks during
    /// a single command invocation — the core property needed for incremental
    /// update progress reporting.
    #[test]
    fn run_streaming_multiple_progress_reports_during_execution() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        // /usr/bin/printf emits multiple lines — each triggers a callback.
        // Simulate pkcon-like output with multiple Status/Percentage lines.
        let pkcon_like_output = concat!(
            "Status: \\tWaiting in queue\\n",
            "Status: \\tStarting\\n",
            "Percentage:\\t0\\n",
            "Status: \\tLoading cache\\n",
            "Percentage:\\t50\\n",
            "Status: \\tInstalling packages\\n",
            "Package:\\tcurl-7.81.0-1ubuntu1.16.amd64\\n",
            "Percentage:\\t100\\n",
            "Status: \\tFinished\\n",
        );

        let spec = CommandSpec::new("/usr/bin/printf", [pkcon_like_output]).unwrap();
        let token = CancellationToken::new();
        let report_count = Arc::new(AtomicU32::new(0));
        let report_count_clone = report_count.clone();

        let result = run_streaming(&spec, &token, |line| {
            // Parse each line the same way dispatch_update_execution does.
            use crate::updates::pkcon_parser::parse_pkcon_plain_line;
            if parse_pkcon_plain_line(line).is_some() {
                report_count_clone.fetch_add(1, Ordering::Relaxed);
            }
        });

        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(output.success());

        // Must have received multiple progress-worthy lines (not just one).
        let count = report_count.load(Ordering::Relaxed);
        assert!(
            count >= 5,
            "Expected at least 5 progress-worthy lines, got {count}"
        );
    }
}
