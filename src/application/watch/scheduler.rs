//! Coordinate concurrent cycles, cancellation and desktop notifications.
use super::{cycle::run_cycle, notifications, storage};
use crate::config;
use anyhow::{Result, ensure};
use rusqlite::Connection;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub fn run(db: &Connection, once: bool) -> Result<()> {
    let general = config::load()?.general;
    let limit = usize::from(general.watch_max_concurrent);
    ensure!(
        (1..=32).contains(&limit),
        "general.watch_max_concurrent must be between 1 and 32"
    );
    let _lock = storage::scheduler_lock()?;
    let abort = Arc::new(AtomicBool::new(false));
    let _signals = crate::process::cancellation::CancellationSignals::register(abort.clone())?;
    storage::initialize_schedule(db, once)?;
    let mut errors = false;
    std::thread::scope(|scope| -> Result<()> {
        let (send, recv) = std::sync::mpsc::channel();
        let (notices, pending) = std::sync::mpsc::sync_channel(16);
        let shutdown = abort.clone();
        scope.spawn(move || notifications::deliver(pending, &shutdown));
        let mut running = std::collections::HashMap::<i64, Arc<AtomicBool>>::new();
        let mut next_cleanup = std::time::Instant::now();
        loop {
            if abort.load(Ordering::Relaxed) {
                for cancel in running.values() {
                    cancel.store(true, Ordering::Relaxed);
                }
            } else if !running.is_empty() {
                for id in storage::paused_ids(db)? {
                    if let Some(cancel) = running.get(&id) {
                        cancel.store(true, Ordering::Relaxed);
                    }
                }
            }
            if general.watch_history_days > 0
                && std::time::Instant::now() >= next_cleanup
                && !abort.load(Ordering::Relaxed)
            {
                if let Err(error) = storage::prune(db, general.watch_history_days) {
                    tracing::warn!(%error, "Watch history cleanup failed");
                }
                next_cleanup = std::time::Instant::now() + std::time::Duration::from_secs(86400);
            }
            if running.len() < limit && !abort.load(Ordering::Relaxed) {
                for m in storage::claim_due(db, once, limit - running.len())? {
                    let send = send.clone();
                    let abort = Arc::new(AtomicBool::new(false));
                    running.insert(m.id, abort.clone());
                    scope.spawn(move || {
                        let row = run_cycle(&m, &abort);
                        let _ = send.send((m, row));
                    });
                }
            }
            if running.is_empty() && (once || abort.load(Ordering::Relaxed)) {
                break;
            }
            if let Ok((m, row)) = recv.recv_timeout(std::time::Duration::from_secs(1)) {
                running.remove(&m.id);
                storage::finish(db, m.id, &row)?;
                errors |= row.status != "ok";
                let message = format!(
                    "{}: {} (ok={}, failed={}, files={}) {}",
                    m.name, row.status, row.completed, row.failed, row.files, row.reason
                );
                println!("{message}");
                if m.notify.accepts(row.files, row.status) && notices.try_send(message).is_err() {
                    tracing::warn!("Watch notification queue unavailable; skipped notice");
                }
            }
        }
        Ok(())
    })?;
    ensure!(
        !once || !errors,
        "some watch cycles did not complete successfully"
    );
    Ok(())
}
