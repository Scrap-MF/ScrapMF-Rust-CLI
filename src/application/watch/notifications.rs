//! Desktop notifications are best-effort and never own scheduler state.
use crate::process::{Executor, ProcessLimits};
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
};
use std::time::Duration;

pub(super) fn deliver(pending: Receiver<String>, shutdown: &AtomicBool) {
    let limits = ProcessLimits {
        timeout: Some(Duration::from_secs(2)),
        ..ProcessLimits::probe()
    };
    for message in &pending {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let mut command = Command::new("notify-send");
        command.args(["--", "ScrapMF Watch", &message]);
        if Executor::capture_command_with_limits(&mut command, limits, shutdown).is_err()
            && !shutdown.load(Ordering::Relaxed)
        {
            // Don't serially wait out a full queue when the desktop is down.
            let skipped = pending.try_iter().count();
            tracing::warn!(
                skipped,
                "Watch notification failed; cycle results are saved"
            );
        }
    }
}
