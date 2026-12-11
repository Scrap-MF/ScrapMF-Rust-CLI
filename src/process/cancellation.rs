//! Scoped signal-to-cancellation adapters. Handlers only set atomic flags.
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::{SigId, flag, low_level};

const SIGNALS: [i32; 2] = [SIGINT, SIGTERM];

struct State {
    inactive: Arc<AtomicBool>,
    received: Arc<AtomicBool>,
    users: usize,
}

impl State {
    fn new() -> io::Result<Self> {
        let inactive = Arc::new(AtomicBool::new(true));
        let received = Arc::new(AtomicBool::new(false));
        let mut installed = Vec::new();
        for signal in SIGNALS {
            let result = (|| {
                installed.push(flag::register_conditional_default(
                    signal,
                    inactive.clone(),
                )?);
                installed.push(flag::register(signal, received.clone())?);
                Ok(())
            })();
            if let Err(error) = result {
                for id in installed {
                    low_level::unregister(id);
                }
                return Err(error);
            }
        }
        // signal-hook keeps the OS handler installed after unregistering an
        // action. Keep a permanent default action for periods between jobs,
        // otherwise menus could silently swallow Ctrl+C after the first run.
        Ok(Self {
            inactive,
            received,
            users: 0,
        })
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub(crate) struct CancellationSignals {
    registrations: Vec<SigId>,
}

impl CancellationSignals {
    pub(crate) fn register(abort: Arc<AtomicBool>) -> io::Result<Self> {
        let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
        if state.is_none() {
            *state = Some(State::new()?);
        }
        let state = state
            .as_mut()
            .ok_or_else(|| io::Error::other("signal state missing"))?;
        let mut registrations = Vec::new();
        for signal in SIGNALS {
            match flag::register(signal, abort.clone()) {
                Ok(id) => registrations.push(id),
                Err(error) => {
                    for id in registrations {
                        low_level::unregister(id);
                    }
                    return Err(error);
                }
            }
        }
        if state.users == 0 {
            state.received.store(false, Ordering::SeqCst);
        }
        state.users += 1;
        state.inactive.store(false, Ordering::SeqCst);
        Ok(Self { registrations })
    }
}

impl Drop for CancellationSignals {
    fn drop(&mut self) {
        let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
        for id in self.registrations.drain(..) {
            low_level::unregister(id);
        }
        if let Some(state) = state.as_mut() {
            state.users -= 1;
            if state.users == 0 {
                state.inactive.store(true, Ordering::SeqCst);
            }
        }
    }
}

/// OS signals leave the finished dashboard without requiring keyboard input.
/// Raw-mode Ctrl+C still uses the dashboard's existing inspect/confirm flow.
pub(crate) fn received_signal() -> bool {
    STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .is_some_and(|state| state.received.load(Ordering::SeqCst))
}

#[cfg(all(test, unix))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn scoped_handlers_cancel_active_jobs_and_restore_default_between_runs() {
        const CHILD: &str = "SCRAPMF_TEST_SIGNAL_SCOPE";
        if std::env::var_os(CHILD).is_some() {
            let first = Arc::new(AtomicBool::new(false));
            let second = Arc::new(AtomicBool::new(false));
            let first_guard = CancellationSignals::register(first.clone()).expect("first guard");
            let second_guard = CancellationSignals::register(second.clone()).expect("second guard");
            low_level::raise(SIGINT).expect("raise interrupt");
            assert!(first.load(Ordering::SeqCst));
            assert!(second.load(Ordering::SeqCst));
            drop(first_guard);
            second.store(false, Ordering::SeqCst);
            low_level::raise(SIGINT).expect("remaining guard");
            assert!(second.load(Ordering::SeqCst));
            drop(second_guard);
            let flag = Arc::new(AtomicBool::new(false));
            let guard = CancellationSignals::register(flag).expect("next job");
            assert!(
                !received_signal(),
                "next run must not inherit the previous signal"
            );
            drop(guard);
            low_level::raise(SIGTERM).expect("default termination");
            panic!("SIGTERM was swallowed after cancellation guards were dropped");
        }
        let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "process::cancellation::tests::scoped_handlers_cancel_active_jobs_and_restore_default_between_runs",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .expect("isolated signal test");
        assert_eq!(
            output.status.signal(),
            Some(SIGTERM),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
