use std::ffi::OsString;
use std::process::{Command, Output};

use crate::error::ScrapmfError;

/// Stand-in for an empty stderr on a failed backend run.
///
/// The exit code is already printed by [`ScrapmfError::BackendFailed`], so
/// repeating it inside the stderr field only produced the doubled
/// `exit code 4 / stderr: exit code 4` a failed scrape used to show.
pub(crate) const NO_STDERR: &str = "(no output)";

pub(super) fn terminate_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(child.id()) {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(pid),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Spawn a command, transparently retrying transient `ETXTBSY` failures.
///
/// Under heavy parallel test execution, `exec` on a file written moments ago
/// can return `Text file busy` (os error 26) — a known kernel-side race
/// (see rust-lang/rust#888). Production never execs freshly-written files,
/// so the retry loop is compiled only for tests.
pub(super) fn spawn_with_retry(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    #[cfg(test)]
    {
        const ETXTBSY: i32 = 26;
        let mut attempts = 0;
        loop {
            match cmd.spawn() {
                Err(e) if e.raw_os_error() == Some(ETXTBSY) && attempts < 50 => {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                other => return other,
            }
        }
    }
    #[cfg(not(test))]
    {
        cmd.spawn()
    }
}

fn apply_managed_path(cmd: &mut std::process::Command) {
    if let Some(dir) = crate::application::backend::managed_dir() {
        let current = std::env::var_os("PATH").unwrap_or_default();
        let mut parts = vec![dir];
        parts.extend(std::env::split_paths(&current));
        if let Ok(joined) = std::env::join_paths(parts) {
            cmd.env("PATH", joined);
        }
    }
}

pub struct Executor;

/// Which pipe a streamed line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineStream {
    Stdout,
    Stderr,
}

impl Executor {
    /// Find binary in $PATH via `which` crate — cached to avoid repeated
    /// `stat` per `PATH` entry for every sub-URL (5+ calls per job).
    pub fn find_binary(name: &str) -> Option<std::path::PathBuf> {
        use std::collections::HashMap;
        use std::path::PathBuf;
        use std::sync::{Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
        // Bypass cache in tests so temp binaries created mid-test are found
        if cfg!(test) {
            return which::which(name).ok();
        }
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock()
            && let Some(cached) = guard.get(name)
            && cached.as_ref().is_none_or(|p| p.exists())
        {
            return cached.clone();
        }
        let res = which::which(name).ok();
        // Only cache successful lookups: a binary may be installed later in
        // the same process (setup/plugin enable), and a cached `None` would
        // hide it until restart.
        if res.is_some()
            && let Ok(mut guard) = cache.lock()
        {
            guard.insert(name.to_string(), res.clone());
        }
        res
    }

    /// Run with checked errors: maps NotFound to BackendNotFound with help, and
    /// non-zero to BackendFailed.
    ///
    /// stdout is streamed to the terminal so scripts and CI keep seeing the URL
    /// list or download progress live. stderr is **captured** rather than
    /// inherited:
    /// the error it carries is the only input to `classify_failure`, and with
    /// stderr inherited the classifier saw just "exit code 4" — so a 429 was
    /// never retried, a private account was never skipped, and a "not found"
    /// message could not even be recognised well enough to name the session it
    /// came from.
    pub fn run_inherited_checked(
        binary: &str,
        args: &[OsString],
    ) -> Result<std::process::ExitStatus, ScrapmfError> {
        Self::run_inherited_checked_with_limits(binary, args, super::ProcessLimits::streaming())
    }

    pub fn run_inherited_checked_with_limits(
        binary: &str,
        args: &[OsString],
        limits: super::ProcessLimits,
    ) -> Result<std::process::ExitStatus, ScrapmfError> {
        let abort = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _signals = super::cancellation::CancellationSignals::register(abort.clone())?;
        Self::run_streaming_with_limits(
            binary,
            args,
            &abort,
            limits,
            &mut |line| println!("{line}"),
            &mut |line| eprintln!("{line}"),
        )
    }

    /// Checked streaming run that reports both pipes through one callback.
    ///
    /// Used by interactive flows that render subprocess output in their own
    /// view instead of letting it write directly to the terminal.
    pub fn run_checked_streaming(
        binary: &str,
        args: &[OsString],
        limits: super::ProcessLimits,
        on_line: &mut dyn FnMut(LineStream, &str),
    ) -> Result<std::process::ExitStatus, ScrapmfError> {
        let abort = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _signals = super::cancellation::CancellationSignals::register(abort.clone())?;
        let on_line = std::cell::RefCell::new(on_line);
        Self::run_streaming_with_limits(
            binary,
            args,
            &abort,
            limits,
            &mut |line| on_line.borrow_mut()(LineStream::Stdout, line),
            &mut |line| on_line.borrow_mut()(LineStream::Stderr, line),
        )
    }

    /// Run with stdout/stderr CAPTURED and streamed line-by-line to callbacks.
    ///
    /// - `on_stdout`: one call per line (gallery-dl prints one line per
    ///   downloaded/skipped file) — used to drive progress counters.
    /// - `on_stderr`: one call per line (warnings/errors like JS challenges).
    ///
    /// A tail of the last ~40 stderr lines is kept for error reporting.
    /// stderr is drained on a separate thread to avoid pipe deadlocks.
    ///
    /// `abort`: when set to true between reads, the child process is killed
    /// and [`ScrapmfError::Aborted`] is returned.
    pub fn run_streaming(
        binary: &str,
        args: &[OsString],
        abort: &std::sync::atomic::AtomicBool,
        on_stdout_line: &mut dyn FnMut(&str),
        on_stderr_line: &mut dyn FnMut(&str),
    ) -> Result<std::process::ExitStatus, ScrapmfError> {
        Self::run_streaming_with_limits(
            binary,
            args,
            abort,
            super::ProcessLimits::streaming(),
            on_stdout_line,
            on_stderr_line,
        )
    }

    /// Stop and kill the child when the stderr callback marks a site
    /// restriction, without setting the user's cancellation flag.
    pub fn run_streaming_stopping_on(
        binary: &str,
        args: &[OsString],
        abort: &std::sync::atomic::AtomicBool,
        stop: &std::sync::atomic::AtomicBool,
        on_stdout_line: &mut dyn FnMut(&str),
        on_stderr_line: &mut dyn FnMut(&str),
    ) -> Result<std::process::ExitStatus, ScrapmfError> {
        Self::run_streaming_impl(
            binary,
            args,
            abort,
            Some(stop),
            super::ProcessLimits::streaming(),
            on_stdout_line,
            on_stderr_line,
        )
    }

    pub fn run_streaming_with_limits(
        binary: &str,
        args: &[OsString],
        abort: &std::sync::atomic::AtomicBool,
        limits: super::ProcessLimits,
        on_stdout_line: &mut dyn FnMut(&str),
        on_stderr_line: &mut dyn FnMut(&str),
    ) -> Result<std::process::ExitStatus, ScrapmfError> {
        Self::run_streaming_impl(
            binary,
            args,
            abort,
            None,
            limits,
            on_stdout_line,
            on_stderr_line,
        )
    }

    fn run_streaming_impl(
        binary: &str,
        args: &[OsString],
        abort: &std::sync::atomic::AtomicBool,
        stop: Option<&std::sync::atomic::AtomicBool>,
        limits: super::ProcessLimits,
        on_stdout_line: &mut dyn FnMut(&str),
        on_stderr_line: &mut dyn FnMut(&str),
    ) -> Result<std::process::ExitStatus, ScrapmfError> {
        use super::bounded::{Lines, Stream};
        let mut stdout = Lines::default();
        let mut stderr = Lines::default();
        let mut stderr_tail = std::collections::VecDeque::with_capacity(40);
        let mut command = Command::new(binary);
        command.args(args);
        apply_managed_path(&mut command);
        let status =
            super::bounded::execute(
                &mut command,
                limits,
                abort,
                &mut |source, bytes| match source {
                    Stream::Stdout => {
                        stdout.consume(bytes, limits.max_line_bytes, binary, &mut |line| {
                            if !line.is_empty() {
                                on_stdout_line(line);
                            }
                        })
                    }
                    Stream::Stderr => {
                        stderr.consume(bytes, limits.max_line_bytes, binary, &mut |line| {
                            on_stderr_line(line);
                            if stderr_tail.len() == 40 {
                                stderr_tail.pop_front();
                            }
                            stderr_tail.push_back(line.to_string());
                        })?;
                        if stop.is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Relaxed))
                        {
                            return Err(ScrapmfError::SiteRestricted);
                        }
                        Ok(())
                    }
                },
            )?;
        if !status.success() {
            tracing::error!(binary = %binary, code = %crate::error::exit_code_label(status.code()), "backend failed");
            let tail = stderr_tail
                .iter()
                .map(|l| l.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let stderr_summary = if tail.trim().is_empty() {
                NO_STDERR.to_string()
            } else {
                tail
            };
            return Err(ScrapmfError::BackendFailed {
                name: binary.to_string(),
                code: status.code(),
                stderr: stderr_summary,
            });
        }
        Ok(status)
    }

    /// Run capturing output for --version etc., with truncating stderr.
    pub fn run_capturing(binary: &str, args: &[OsString]) -> Result<Output, ScrapmfError> {
        let mut command = Command::new(binary);
        command.args(args);
        Self::capture_command(&mut command)
    }

    pub fn capture_command(command: &mut Command) -> Result<Output, ScrapmfError> {
        Self::capture_with_policy(command, super::ProcessLimits::default())
    }

    pub fn capture_with_policy(
        command: &mut Command,
        limits: super::ProcessLimits,
    ) -> Result<Output, ScrapmfError> {
        let output = Self::capture_status(command, limits)?;
        Self::check_output(command, output)
    }

    /// A keyring lookup may miss before another candidate succeeds. Never log
    /// its arguments or output, even when diagnostic logging is enabled.
    pub(crate) fn probe_keyring(command: &mut Command) -> Result<Output, ScrapmfError> {
        let output = Self::capture_status(command, super::ProcessLimits::probe())?;
        if !output.status.success() {
            tracing::debug!(
                binary = %command.get_program().to_string_lossy(),
                code = %crate::error::exit_code_label(output.status.code()),
                "keyring lookup unsuccessful"
            );
        }
        Ok(output)
    }

    fn capture_status(
        command: &mut Command,
        limits: super::ProcessLimits,
    ) -> Result<Output, ScrapmfError> {
        let abort = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _signals = super::cancellation::CancellationSignals::register(abort.clone())?;
        if super::cancellation::received_signal() {
            abort.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Self::collect_output(command, limits, &abort)
    }

    pub fn capture_command_with_limits(
        command: &mut Command,
        limits: super::ProcessLimits,
        abort: &std::sync::atomic::AtomicBool,
    ) -> Result<Output, ScrapmfError> {
        let output = Self::collect_output(command, limits, abort)?;
        Self::check_output(command, output)
    }

    fn collect_output(
        command: &mut Command,
        limits: super::ProcessLimits,
        abort: &std::sync::atomic::AtomicBool,
    ) -> Result<Output, ScrapmfError> {
        use super::bounded::Stream;
        apply_managed_path(command);
        command.stdin(std::process::Stdio::null());
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = super::bounded::execute(command, limits, abort, &mut |source, bytes| {
            match source {
                Stream::Stdout => stdout.extend_from_slice(bytes),
                Stream::Stderr => stderr.extend_from_slice(bytes),
            }
            Ok(())
        })?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }

    fn check_output(command: &Command, output: Output) -> Result<Output, ScrapmfError> {
        if !output.status.success() {
            let binary = command.get_program().to_string_lossy();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            let truncated = stderr
                .lines()
                .rev()
                .take(20)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            tracing::error!(binary = %binary, code = %crate::error::exit_code_label(output.status.code()), stderr = %truncated, "backend failed");
            let stderr = if truncated.trim().is_empty() {
                NO_STDERR.to_string()
            } else {
                truncated
            };
            return Err(ScrapmfError::BackendFailed {
                name: binary.to_string(),
                code: output.status.code(),
                stderr,
            });
        }
        Ok(output)
    }

    pub fn python_executable() -> anyhow::Result<std::path::PathBuf> {
        let names = if cfg!(windows) {
            ["python", "python3"]
        } else {
            ["python3", "python"]
        };
        names
            .into_iter()
            .find_map(Self::find_binary)
            .ok_or_else(|| anyhow::anyhow!("Python is not installed; install Python 3 and retry"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::Executor;
    use std::ffi::OsString;

    #[cfg(unix)]
    #[test]
    fn keyring_misses_do_not_emit_backend_errors_or_expose_output() {
        use std::process::Command;
        // Isolate tracing's process-wide interest cache from concurrent tests
        // which initialize the same callsites without a subscriber.
        const CHILD: &str = "SCRAPMF_TEST_KEYRING_LOG";
        if std::env::var_os(CHILD).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .arg("keyring_misses_do_not_emit_backend_errors_or_expose_output")
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            return;
        }
        let log = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(log.reopen().unwrap())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            for code in [1, 4] {
                let output = Executor::probe_keyring(
                    Command::new("sh")
                        .args(["-c", &format!("echo private-marker >&2; exit {code}")]),
                )
                .unwrap();
                assert_eq!(output.status.code(), Some(code));
            }
            let output =
                Executor::probe_keyring(Command::new("sh").args(["-c", "printf private-marker"]))
                    .unwrap();
            assert_eq!(output.stdout, b"private-marker");
        });
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(text.contains("keyring lookup unsuccessful"));
        assert!(
            !text.contains("ERROR") && !text.contains("private-marker"),
            "{text}"
        );
        assert!(matches!(
            Executor::run_capturing("sh", &["-c".into(), "exit 4".into()]),
            Err(crate::error::ScrapmfError::BackendFailed { code: Some(4), .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn streaming_rejects_an_oversized_line_without_a_newline() {
        let abort = std::sync::atomic::AtomicBool::new(false);
        let result = Executor::run_streaming(
            "sh",
            &["-c".into(), "printf '%070000d' 0".into()],
            &abort,
            &mut |_| {},
            &mut |_| {},
        );
        assert!(result.is_err(), "a line above 64 KiB must be rejected");
    }

    #[cfg(unix)]
    #[test]
    fn captured_output_has_a_byte_limit_before_allocation_grows_unbounded() {
        let result = Executor::run_capturing("sh", &["-c".into(), "printf '%018000000d' 0".into()]);
        assert!(
            result.is_err(),
            "captured output above 16 MiB must be rejected"
        );
    }

    #[test]
    fn already_cancelled_streaming_does_not_resolve_or_spawn_a_backend() {
        let abort = std::sync::atomic::AtomicBool::new(true);
        let result = Executor::run_streaming(
            "definitely-not-a-binary-12345",
            &[],
            &abort,
            &mut |_| {},
            &mut |_| {},
        );
        assert!(matches!(result, Err(crate::error::ScrapmfError::Aborted)));
    }

    #[test]
    fn find_binary_existing() {
        // Should find sh which exists on Linux
        assert!(Executor::find_binary("sh").is_some());
    }

    #[test]
    fn find_binary_not_found() {
        assert!(Executor::find_binary("definitely-not-a-binary-12345").is_none());
    }

    #[test]
    fn run_capturing_not_found() {
        let res = Executor::run_capturing("definitely-not-a-binary-12345", &[]);
        assert!(res.is_err());
        let err = format!("{}", res.unwrap_err());
        assert!(err.contains("not found") || err.contains("no encontrado"));
    }

    #[test]
    fn run_inherited_checked_not_found() {
        let never = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let res = Executor::run_streaming(
            "definitely-not-a-binary-12345",
            &[],
            &never,
            &mut |_| {},
            &mut |_| {},
        );
        assert!(res.is_err());
    }

    fn write_script(dir: &tempfile::TempDir, name: &str, body: &str) -> OsString {
        let path = dir.path().join(name);
        std::fs::write(&path, body).expect("write script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perm = std::fs::metadata(&path).expect("meta").permissions();
            perm.set_mode(0o755);
            std::fs::set_permissions(&path, perm).expect("chmod");
        }
        path.into_os_string()
    }

    #[test]
    fn run_streaming_forwards_stdout_and_stderr_lines() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let bin = write_script(
            &dir,
            "fake_ok",
            "#!/bin/sh\necho file1.jpg\necho file2.jpg\necho warn-abc >&2\necho warn-def >&2\n",
        );
        let mut stdout_lines = Vec::new();
        let mut stderr_lines = Vec::new();
        let never = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let status = Executor::run_streaming(
            bin.to_str().unwrap(),
            &[],
            &never,
            &mut |l: &str| stdout_lines.push(l.to_string()),
            &mut |l: &str| stderr_lines.push(l.to_string()),
        )
        .expect("ok status");
        assert!(status.success());
        assert_eq!(stdout_lines, vec!["file1.jpg", "file2.jpg"]);
        assert_eq!(stderr_lines, vec!["warn-abc", "warn-def"]);
    }

    #[test]
    fn run_checked_streaming_tags_both_pipes() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let bin = write_script(
            &dir,
            "fake_tagged",
            "#!/bin/sh\necho collect >&1\necho warn >&2\n",
        );
        let mut lines = Vec::new();
        let status = Executor::run_checked_streaming(
            bin.to_str().unwrap(),
            &[],
            crate::process::ProcessLimits::streaming(),
            &mut |stream, line| {
                let tag = match stream {
                    super::LineStream::Stdout => "out",
                    super::LineStream::Stderr => "err",
                };
                lines.push(format!("{tag}:{line}"));
            },
        )
        .expect("ok status");
        assert!(status.success());
        lines.sort();
        assert_eq!(lines, vec!["err:warn", "out:collect"]);
    }

    #[test]
    fn run_streaming_failed_binary_reports_stderr_tail() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let bin = write_script(
            &dir,
            "fake_fail",
            "#!/bin/sh\necho boom-detail >&2\nexit 3\n",
        );
        let never = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let res =
            Executor::run_streaming(bin.to_str().unwrap(), &[], &never, &mut |_| {}, &mut |_| {});
        let err = res.expect_err("should fail");
        let msg = err.to_string();
        assert!(msg.contains("boom-detail"), "stderr tail missing: {msg}");
    }

    /// Regression test: Ctrl+C (abort flag) must stop the run even while the
    /// backend is silent mid-download (gallery-dl prints a stdout line only
    /// per COMPLETED file). The abort must land in seconds, not after the
    /// current download finishes.
    #[test]
    fn run_streaming_abort_is_responsive_during_silent_download() {
        use crate::error::ScrapmfError;
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        let dir = tempfile::TempDir::new().expect("tempdir");
        // Prints one line (file done), then stays silent 30s (next big video
        // downloading). With the old blocking read_line, abort was only
        // evaluated after these 30s.
        let bin = write_script(
            &dir,
            "fake_slow_download",
            "#!/bin/sh\necho first-file.mp4\nsleep 30\n",
        );
        let abort = Arc::new(AtomicBool::new(false));
        let abort2 = abort.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            abort2.store(true, std::sync::atomic::Ordering::Relaxed);
        });

        let started = Instant::now();
        let res = Executor::run_streaming(
            bin.to_str().unwrap(),
            &[],
            &abort,
            &mut |line| assert_eq!(line, "first-file.mp4"),
            &mut |_| {},
        );
        let _ = setter.join();
        let elapsed = started.elapsed();

        match res {
            Err(ScrapmfError::Aborted) => {}
            other => panic!("expected Aborted, got: {:?}", other.map(|_| ())),
        }
        assert!(
            elapsed < Duration::from_secs(5),
            "abort took {elapsed:?} — stdout handling became blocking again"
        );
    }

    #[test]
    fn mock_path_with_temp_binary_no_env() {
        // Test that find_binary works without env mutation: create fake binary and check direct which
        let dir = tempfile::TempDir::new().expect("tempdir");
        let fake_bin = dir.path().join("fake-gallery-dl-test");
        std::fs::write(&fake_bin, "#!/bin/sh\necho 1.32.17\n").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perm = std::fs::metadata(&fake_bin).expect("meta").permissions();
            perm.set_mode(0o755);
            std::fs::set_permissions(&fake_bin, perm).expect("chmod");
        }
        // Verify file exists and is executable, but not via PATH
        assert!(fake_bin.is_file());
        // find_binary should not find it without PATH modification, which is correct
        // This test just verifies no panic on temp binary creation
        let _ = Executor::find_binary("fake-gallery-dl-test");
    }

    #[test]
    fn truncates_stderr() {
        // Simulate stderr with 30 lines, ensure truncation logic would keep 20
        let stderr = (0..30)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let truncated = stderr
            .lines()
            .rev()
            .take(20)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(truncated.lines().count(), 20);
        assert!(truncated.contains("line 29"));
        assert!(!truncated.contains("line 0"));
    }
}
