use std::sync::Arc;

use crate::application::planner::ScrapeJob;
use crate::config;

use super::Step;
use super::report::{
    format_job_outcome, integrity_report_lines, record_integrity_failures, report_job_outcome,
};

/// A site restriction applies to every job using this session on that site,
/// not just to the sub-extractor that happened to report it. Never fingerprint
/// or store cookie values here; only the explicitly selected source is used.
fn session_key(req: &crate::application::scraper::ScrapeRequest) -> (String, String) {
    let site = crate::sites::registry::find_by_url(&req.url)
        .map(|s| s.id.to_string())
        .unwrap_or_else(|| {
            url::Url::parse(&req.url)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_default()
        });
    let source = match (&req.cookies_file, &req.cookies_from_browser) {
        (Some(path), _) => {
            let path = path.canonicalize().unwrap_or_else(|_| path.clone());
            format!("file:{}", path.display())
        }
        (None, Some(browser)) => format!("browser:{browser}"),
        (None, None) => "anonymous".to_string(),
    };
    (site, source)
}

fn restriction_in_result(
    result: &anyhow::Result<crate::application::scraper::ScrapeOutcome>,
) -> bool {
    use crate::application::scraper::classify_failure;
    let restricted = |message: &str| classify_failure(message).stops_run();
    match result {
        Ok(outcome) => outcome.failed.iter().any(|msg| restricted(msg)),
        Err(error) => {
            error
                .downcast_ref::<crate::application::scraper::ScrapeFailure>()
                .is_some_and(|failure| failure.outcome.failed.iter().any(|msg| restricted(msg)))
                || restricted(&format!("{error:#}"))
        }
    }
}

pub(super) fn execute_batch(requests: Vec<ScrapeJob>, cfg: &config::Config) -> Step<()> {
    if requests.is_empty() {
        return Step::Value(());
    }
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdout());
    // Reject only affected jobs; an unavailable plugin must not block healthy
    // accounts on other sites. Use the same router as the command preview.
    let mut requests = requests;
    requests.retain(|job| {
        let request = &job.request;
        if let Err(error) = cfg.validate_selection(request.preset.as_deref()) {
            crate::output::print_error(&error.to_string());
            return false;
        }
        let missing = std::iter::once(&request.url)
            .chain(&request.extra_urls)
            .map(|url| crate::application::scraper::provider_for_url(url))
            .find(|provider| !provider.is_available());
        if let Some(provider) = missing {
            crate::output::print_error(&crate::i18n::tf(
                "batch_provider_unavailable",
                &[
                    ("site", &job.site),
                    ("username", job.display_account()),
                    ("provider", provider.name()),
                ],
            ));
            false
        } else {
            true
        }
    });
    if requests.is_empty() {
        return Step::Value(());
    }

    let total = requests.len();
    let mut blocked_sessions = std::collections::HashSet::new();
    let abort = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _signals = match crate::process::cancellation::CancellationSignals::register(abort.clone())
    {
        Ok(signals) => signals,
        Err(error) => {
            crate::output::print_error(&format!("cannot install cancellation handlers: {error}"));
            return Step::Cancel;
        }
    };

    // TTY: batch runs inside the ratatui dashboard (alternate screen).
    if tty {
        let rows = requests
            .iter()
            .map(|job| (job.display_path(), job.display_leaf()))
            .collect::<Vec<_>>();
        let state = Arc::new(std::sync::Mutex::new(
            crate::ui::DashboardState::new_with_paths(rows),
        ));
        let mut was_cancelled = false;
        // Reports are collected during the run and printed AFTER the
        // dashboard closes: the alternate screen cannot be copied from, and
        // previously failed jobs vanished with it (regression fixed here).
        let mut job_reports: Vec<Vec<(bool, String)>> = Vec::with_capacity(requests.len());
        // Paths gallery-dl reported downloading, per job, for the post-run
        // integrity check. The interactive path never ran one, so truncated
        // videos and stray .part files were invisible here — the one place a
        // user is most likely to look after a run.
        let downloaded_by_job: Vec<Arc<std::sync::Mutex<Vec<String>>>> = requests
            .iter()
            .map(|_| Arc::new(std::sync::Mutex::new(Vec::new())))
            .collect();

        crate::ui::run_dashboard(state.clone(), abort.clone(), true, || {
            for (i, job) in requests.iter().enumerate() {
                let req = &job.request;
                let site = job.site.as_str();
                let username = job.display_account();
                let key = session_key(req);
                if blocked_sessions.contains(&key) {
                    state
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .finish_failed(i, "session paused after a site restriction");
                    job_reports.push(vec![(
                        true,
                        format!(
                            "⚠ {site}:{username} skipped: session paused after a site restriction"
                        ),
                    )]);
                    continue;
                }
                {
                    let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
                    st.set_running(i);
                }
                // Persistent copyable log of every gallery-dl line this job
                // produces (best-effort; disabled if the state dir fails).
                let runlog = std::rc::Rc::new(std::cell::RefCell::new(
                    crate::application::runlog::RunLog::open(site, username),
                ));
                let mut hooks = crate::application::scraper::ScrapeHooks {
                    on_steps_plan: Some(Box::new({
                        let st = state.clone();
                        move |names: Vec<String>| {
                            st.lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .set_steps(i, names);
                        }
                    })),
                    on_step: Some(Box::new({
                        let st = state.clone();
                        move |cur: usize| {
                            st.lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .set_step(i, cur);
                        }
                    })),
                    on_file: Box::new({
                        let st = state.clone();
                        let rl = runlog.clone();
                        let paths = downloaded_by_job[i].clone();
                        move |path: &str| {
                            // Skip plugin noise lines (summary/note) that are not files.
                            let trimmed = path.trim();
                            if trimmed.contains("summary —")
                                || trimmed.contains("note —")
                                || trimmed.starts_with("posts:")
                                || trimmed.starts_with("media:")
                            {
                                rl.borrow_mut().line(path);
                                return;
                            }
                            rl.borrow_mut().line(path);
                            paths
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .push(path.to_string());
                            let mut st = st.lock().unwrap_or_else(|p| p.into_inner());
                            st.add_file(i);
                            // Log panel reassurance: show the downloaded file
                            let name = path.rsplit('/').next().unwrap_or(path);
                            st.push_log(format!("✔ {name}"));
                        }
                    }),
                    on_log: Box::new({
                        let st = state.clone();
                        let rl = runlog.clone();
                        move |line: &str| {
                            rl.borrow_mut().line(line);
                            // Hide noisy threadstractormf header lines from dashboard (keep in runlog)
                            if line.contains("cookies-from-browser=")
                                || line.contains("threadstractormf @")
                                || line.contains("threadstractor @")
                                || line.contains("rate_limit=")
                                || line.trim() == "posts"
                                || line.contains("summary —")
                                || line.contains("note —")
                            {
                                return;
                            }
                            st.lock().unwrap_or_else(|p| p.into_inner()).push_log(line);
                        }
                    }),
                };
                let mut result = crate::application::scraper::scrape_queued(
                    req,
                    false,
                    Some(&mut hooks),
                    &abort,
                );
                if restriction_in_result(&result) {
                    blocked_sessions.insert(key);
                }
                drop(hooks);
                let job_paths = downloaded_by_job[i]
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let mut integrity_lines = Vec::new();
                if result.is_ok() {
                    let out_dir = crate::config::expand_output_dir(
                        req.output.as_ref().unwrap_or(&cfg.general.output_dir),
                    );
                    let (checked, issues) =
                        crate::application::integrity::verify_run(&job_paths, Some(&out_dir));
                    record_integrity_failures(&mut result, &issues);
                    if let Some(summary) =
                        crate::application::integrity::quality_summary(&job_paths)
                    {
                        integrity_lines.push((false, summary));
                    }
                    integrity_lines.extend(integrity_report_lines(checked, &issues));
                }
                let mut failed = false;
                {
                    let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
                    match &result {
                        Ok(outcome)
                            if outcome.status()
                                == crate::application::scraper::OutcomeStatus::Success =>
                        {
                            st.finish_ok(i)
                        }
                        Ok(_) => {
                            st.finish_failed(i, "download completed with partial failures");
                            failed = true;
                        }
                        Err(e) => {
                            if crate::error::is_aborted(e) {
                                st.cancel_from(i);
                                was_cancelled = true;
                                failed = true;
                            } else {
                                st.finish_failed(i, e.to_string());
                                failed = true;
                            }
                        }
                    }
                }
                {
                    let mut rl = runlog.borrow_mut();
                    let status = crate::application::runlog::status_line(&result);
                    rl.finish(&status);
                }
                let lines = format_job_outcome(&result, site, username);
                let log_path = runlog.borrow().path.display().to_string();
                drop(runlog);
                let mut rep = lines;
                rep.extend(integrity_lines);
                // Termux MediaScan — one scan per finished download, narrowed to
                // the tree this job actually wrote (quick/saved/url)
                if result.is_ok() {
                    let dir = crate::config::expand_output_dir(
                        req.output.as_ref().unwrap_or(&cfg.general.output_dir),
                    );
                    let _ = crate::application::media_scan::maybe_scan(&dir, Some(&job_paths));
                }
                if failed && !log_path.is_empty() {
                    rep.push((true, format!("log: {log_path}")));
                }
                job_reports.push(rep);
                if was_cancelled {
                    break;
                }
            }
        });

        let mut lines: Vec<String> = Vec::new();
        if was_cancelled {
            lines.push(crate::i18n::t("canceled_warning"));
        }
        for rep in &job_reports {
            for (_stderr, line) in rep {
                // The dashboard already shows per-job success; keep only actionable details.
                if line.starts_with("✔ ") && line.contains(" done ") {
                    continue;
                }
                lines.push(line.clone());
            }
        }
        if !lines.is_empty() {
            crate::cli::interactive::menu::notice(&crate::i18n::t("download_content"), &lines);
        }
        return Step::Value(());
    }

    // Non-TTY (CI/pipes): raw inherited output as before
    for (i, job) in requests.into_iter().enumerate() {
        let site = job.site.clone();
        let username = job.display_account().to_owned();
        let req = job.request;
        let key = session_key(&req);
        if blocked_sessions.contains(&key) {
            eprintln!("⚠ {site}:{username} skipped: session paused after a site restriction");
            continue;
        }
        println!(
            "→ [{}/{}] Scraping {}:{} — {}",
            i + 1,
            total,
            site,
            username,
            req.url
        );
        let mut paths = Vec::new();
        let mut hooks = crate::application::scraper::ScrapeHooks {
            on_steps_plan: None,
            on_step: None,
            on_file: Box::new(|line| {
                println!("{line}");
                paths.push(line.to_string());
            }),
            on_log: Box::new(|line| eprintln!("{line}")),
        };
        let mut result =
            crate::application::scraper::scrape_queued(&req, false, Some(&mut hooks), &abort);
        if restriction_in_result(&result) {
            blocked_sessions.insert(key);
        }
        drop(hooks);
        if result.is_ok() {
            let dir = crate::config::expand_output_dir(
                req.output.as_ref().unwrap_or(&cfg.general.output_dir),
            );
            let (checked, issues) = crate::application::integrity::verify_run(&paths, Some(&dir));
            record_integrity_failures(&mut result, &issues);
            for (stderr, line) in integrity_report_lines(checked, &issues) {
                if stderr {
                    eprintln!("{line}");
                } else {
                    println!("{line}");
                }
            }
        }
        report_job_outcome(&result, &site, &username);
        if result.as_ref().is_err_and(crate::error::is_aborted) {
            return Step::Cancel;
        }
        if result.is_ok() {
            let dir = crate::config::expand_output_dir(
                req.output.as_ref().unwrap_or(&cfg.general.output_dir),
            );
            let _ = crate::application::media_scan::maybe_scan(&dir, Some(&paths));
        }
    }
    Step::Value(())
}

#[cfg(test)]
mod tests {
    use super::{restriction_in_result, session_key};
    use crate::application::scraper::{ScrapeOutcome, ScrapeRequest};

    #[test]
    fn restrictions_in_partially_successful_jobs_pause_the_same_session() {
        let mut outcome = ScrapeOutcome {
            success_count: 1,
            ..Default::default()
        };
        outcome.failed.push("[rate limited] HTTP Error 429".into());
        assert!(restriction_in_result(&Ok(outcome)));
        assert!(!restriction_in_result(&Ok(ScrapeOutcome::default())));
    }

    #[test]
    fn distinct_sites_and_sessions_are_not_confused() {
        let a = ScrapeRequest {
            url: "https://www.instagram.com/person/".into(),
            cookies_from_browser: Some("firefox".into()),
            ..Default::default()
        };
        let mut b = a.clone();
        b.url = "https://www.instagram.com/other/".into();
        assert_eq!(session_key(&a), session_key(&b));
        b.cookies_from_browser = Some("brave".into());
        assert_ne!(session_key(&a), session_key(&b));
        b.url = "https://www.tiktok.com/@other".into();
        b.cookies_from_browser = Some("firefox".into());
        assert_ne!(session_key(&a), session_key(&b));
    }
}
