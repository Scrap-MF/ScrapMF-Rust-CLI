//! Run one monitor until its jobs finish or its session is cancelled.
use super::{CycleFailure, Monitor, ResultRow, prepare, storage};
use crate::application::scraper;
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
impl ResultRow {
    fn error(reason: &'static str) -> Self {
        Self {
            status: "error",
            files: 0,
            reason: reason.into(),
            completed: 0,
            failed: 1,
        }
    }
}

pub(super) fn run_cycle(m: &Monitor, abort: &AtomicBool) -> ResultRow {
    match std::panic::catch_unwind(|| cycle(m, abort)) {
        Ok(Ok(row)) => row,
        Ok(Err(error)) => {
            let reason = if let Some(failure) = error.downcast_ref::<CycleFailure>() {
                failure.0
            } else if error.is::<rusqlite::Error>() {
                "watch database error"
            } else {
                "invalid source, account or session"
            };
            ResultRow::error(reason)
        }
        Err(_) => ResultRow::error("internal cycle failure"),
    }
}

fn cycle(m: &Monitor, abort: &AtomicBool) -> Result<ResultRow> {
    let kinds = m
        .kinds
        .split(',')
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let plan = prepare(&m.source, &kinds)?;
    let mut failed = plan.rejected.len();
    let mut completed = 0;
    let mut paths = std::collections::HashSet::new();
    let mut reasons = std::collections::BTreeSet::new();
    if failed > 0 {
        reasons.insert("invalid account".to_owned());
    }
    let db = storage::open()?;
    for job in plan.jobs {
        let req = job.request;
        let enabled = storage::is_enabled(&db, m.id)?;
        if !enabled || abort.load(Ordering::Relaxed) {
            return Ok(ResultRow {
                status: "interrupted",
                files: paths.len(),
                reason: "cancelled".into(),
                completed,
                failed,
            });
        }
        let mut hooks = scraper::ScrapeHooks {
            on_file: Box::new(|line| {
                let line = line.trim();
                if line.starts_with('#') {
                    return;
                }
                let path = line.split_once(" -> ").map_or(line, |(_, path)| path);
                if std::path::Path::new(path).is_file() {
                    paths.insert(path.to_owned());
                }
            }),
            on_log: Box::new(|_| {}),
            on_steps_plan: None,
            on_step: None,
        };
        let result = scraper::scrape_queued(&req, false, Some(&mut hooks), abort);
        drop(hooks);
        match result {
            Ok(out) if out.status() == scraper::OutcomeStatus::Success => completed += 1,
            _ if abort.load(Ordering::Relaxed) => {
                return Ok(ResultRow {
                    status: "interrupted",
                    files: paths.len(),
                    reason: "cancelled".into(),
                    completed,
                    failed,
                });
            }
            result => {
                failed += 1;
                let reason = match result {
                    Err(e) => {
                        let message = e.to_string();
                        if message.contains("requires guarded gallery-dl") {
                            "requires guarded gallery-dl".into()
                        } else if message.contains("session paused") {
                            "session paused".into()
                        } else {
                            format!("{:?}", scraper::classify_failure(&message))
                        }
                    }
                    Ok(_) => "incomplete".into(),
                };
                reasons.insert(format!(
                    "{}: {reason}",
                    req.preset.as_deref().unwrap_or("provider")
                ));
            }
        }
    }
    let status = match (completed, failed) {
        (_, 0) => "ok",
        (0, _) => "failed",
        _ => "partial",
    };
    Ok(ResultRow {
        status,
        files: paths.len(),
        reason: reasons.into_iter().collect::<Vec<_>>().join(", "),
        completed,
        failed,
    })
}
