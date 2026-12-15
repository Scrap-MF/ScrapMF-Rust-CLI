//! Bounded byte transport shared by captured commands and line streaming.
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use crate::error::ScrapmfError;

/// Per-command resource policy. Downloads have no overall deadline; probes
/// and installations do. Byte limits cover stdout and stderr together.
#[derive(Clone, Copy, Debug)]
pub struct ProcessLimits {
    pub timeout: Option<Duration>,
    pub max_output_bytes: Option<usize>,
    pub max_line_bytes: usize,
}

impl Default for ProcessLimits {
    fn default() -> Self {
        Self {
            timeout: Some(Duration::from_secs(30)),
            max_output_bytes: Some(16 * 1024 * 1024),
            max_line_bytes: 64 * 1024,
        }
    }
}

impl ProcessLimits {
    pub fn streaming() -> Self {
        Self {
            timeout: None,
            max_output_bytes: None,
            ..Self::default()
        }
    }

    pub fn installation() -> Self {
        Self {
            timeout: Some(Duration::from_secs(15 * 60)),
            ..Self::default()
        }
    }

    pub fn probe() -> Self {
        Self {
            timeout: Some(Duration::from_secs(5)),
            max_output_bytes: Some(256 * 1024),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Stream {
    Stdout,
    Stderr,
}

enum Event {
    Data(Stream, Vec<u8>),
    End(Stream),
    Error(std::io::Error),
}

type Consumer<'a> = dyn FnMut(Stream, &[u8]) -> Result<(), ScrapmfError> + 'a;

fn pump(stream: impl Read + Send + 'static, source: Stream, sender: SyncSender<Event>) {
    std::thread::spawn(move || {
        let mut stream = stream;
        let mut bytes = [0; 8192];
        loop {
            match stream.read(&mut bytes) {
                Ok(0) => {
                    let _ = sender.send(Event::End(source));
                    break;
                }
                Ok(count) => {
                    if sender
                        .send(Event::Data(source, bytes[..count].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    let _ = sender.send(Event::Error(error));
                    break;
                }
            }
        }
    });
}

struct ChildGuard {
    child: Child,
    complete: bool,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.complete {
            super::executor::terminate_tree(&mut self.child);
        }
    }
}

pub(super) fn execute(
    command: &mut Command,
    limits: ProcessLimits,
    abort: &AtomicBool,
    consume: &mut Consumer<'_>,
) -> Result<ExitStatus, ScrapmfError> {
    if abort.load(Ordering::Relaxed) {
        return Err(ScrapmfError::Aborted);
    }
    let name = command.get_program().to_string_lossy().into_owned();
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let started = Instant::now();
    let child = super::executor::spawn_with_retry(command).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ScrapmfError::BackendNotFound { name: name.clone() }
        } else {
            ScrapmfError::Io(error)
        }
    })?;
    let mut guard = ChildGuard {
        child,
        complete: false,
    };
    let stdout = guard
        .child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("stdout was not captured"))?;
    let stderr = guard
        .child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("stderr was not captured"))?;
    // 32 chunks of at most 8 KiB, not an unbounded collection of lines.
    let (sender, receiver) = mpsc::sync_channel(32);
    pump(stdout, Stream::Stdout, sender.clone());
    pump(stderr, Stream::Stderr, sender);
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut status = None;
    let mut last_data = Instant::now();
    let mut exited_at = None;
    let mut total = 0usize;
    loop {
        if abort.load(Ordering::Relaxed) {
            return Err(ScrapmfError::Aborted);
        }
        if limits
            .timeout
            .is_some_and(|timeout| started.elapsed() >= timeout)
        {
            return Err(ScrapmfError::ProcessTimeout {
                name,
                timeout_ms: limits.timeout.map_or(0, |timeout| timeout.as_millis()),
            });
        }
        if status.is_none() {
            status = guard.child.try_wait()?;
            if status.is_some() {
                exited_at = Some(Instant::now());
            }
        }
        if stdout_done
            && stderr_done
            && let Some(status) = status
        {
            guard.complete = true;
            return Ok(status);
        }
        // A finished parent must not leave us waiting indefinitely for a
        // descendant that inherited its pipes. Normal buffered data resets
        // this inactivity deadline while it is being consumed.
        if let Some(exited) = exited_at
            && exited.elapsed() > Duration::from_secs(1)
            && last_data.elapsed() > Duration::from_secs(1)
            && !(stdout_done && stderr_done)
        {
            return Err(ScrapmfError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "backend exited but its output pipes remain open",
            )));
        }
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(Event::Data(source, bytes)) => {
                last_data = Instant::now();
                if let Some(limit) = limits.max_output_bytes {
                    if bytes.len() > limit.saturating_sub(total) {
                        return Err(ScrapmfError::OutputLimitExceeded { name, limit });
                    }
                    total += bytes.len();
                }
                consume(source, &bytes)?;
            }
            Ok(Event::End(source)) => {
                consume(source, &[])?;
                match source {
                    Stream::Stdout => stdout_done = true,
                    Stream::Stderr => stderr_done = true,
                }
            }
            Ok(Event::Error(error)) => return Err(error.into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) if stdout_done && stderr_done => {
                // Both streams are closed but the command may still be alive.
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(
                    std::io::Error::other("backend output reader stopped unexpectedly").into(),
                );
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Lines {
    pending: Vec<u8>,
}

impl Lines {
    pub fn consume(
        &mut self,
        mut bytes: &[u8],
        limit: usize,
        name: &str,
        emit: &mut dyn FnMut(&str),
    ) -> Result<(), ScrapmfError> {
        if bytes.is_empty() && !self.pending.is_empty() {
            self.emit(emit);
        }
        while !bytes.is_empty() {
            let newline = bytes.iter().position(|byte| *byte == b'\n');
            let count = newline.unwrap_or(bytes.len());
            if count > limit.saturating_sub(self.pending.len()) {
                return Err(ScrapmfError::LineLimitExceeded {
                    name: name.into(),
                    limit,
                });
            }
            self.pending.extend_from_slice(&bytes[..count]);
            if newline.is_some() {
                self.emit(emit);
                bytes = &bytes[count + 1..];
            } else {
                break;
            }
        }
        Ok(())
    }

    fn emit(&mut self, emit: &mut dyn FnMut(&str)) {
        let text = String::from_utf8_lossy(&self.pending);
        emit(text.trim_end_matches('\r'));
        self.pending.clear();
    }
}
