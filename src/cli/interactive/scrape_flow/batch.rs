use std::sync::Arc;

use crate::application::planner::ScrapeJob;
use crate::config;

use super::Step;
use super::report::{format_job_outcome, integrity_report_lines, report_job_outcome};

pub(super) fn execute_batch(requests: Vec<ScrapeJob>, cfg: &config::Config) -> Step<()> {
    if requests.is_empty() {
        return Step::Value(());
    }
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdout());
    // Reject only affected jobs; an unavailable plugin must not block healthy
    // accounts on other sites. Use the same router as the command preview.
    let mut requests = requests;
    requests.retain(|(request, site, user, _)| {
        let missing = std::iter::once(&request.url)
            .chain(&request.extra_urls)
            .map(|url| crate::application::scraper::provider_for_url(url))
            .find(|provider| !provider.is_available());
        if let Some(provider) = missing {
            crate::output::print_error(&crate::i18n::tf(
                "batch_provider_unavailable",
                &[
                    ("site", site),
                    ("username", user),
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
        let labels = requests
            .iter()
            .map(|(req, site, username, _)| {
                // Sub-process names are NOT baked into the header — the
                // dashboard renders them as a per-job checklist.
                let _ = (&req.url, &req.extra_urls);
                format!("{site}:{username}")
            })
            .collect::<Vec<_>>();
        let state = Arc::new(std::sync::Mutex::new(crate::ui::DashboardState::new(
            labels,
        )));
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
            for (i, (req, site, username, _desc)) in requests.iter().enumerate() {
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
                let result = crate::application::scraper::scrape_with_hooks(
                    req,
                    false,
                    Some(&mut hooks),
                    &abort,
                );
                let mut failed = false;
                {
                    let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
                    match &result {
                        Ok(_) => st.finish_ok(i),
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
                // Taken once and reused: the scan needs the same paths, and
                // locking the job's list twice risks seeing it mid-write.
                let job_paths = downloaded_by_job[i]
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                // Post-run integrity: only meaningful when the scrape actually
                // succeeded, and never on a cancelled run — a half-finished
                // download would report every remaining file as truncated.
                if result.is_ok() && !was_cancelled {
                    let paths = &job_paths;
                    let out_dir = crate::config::expand_output_dir(
                        req.output.as_ref().unwrap_or(&cfg.general.output_dir),
                    );
                    let (checked, issues) =
                        crate::application::integrity::verify_run(paths, Some(&out_dir));
                    if let Some(summary) = crate::application::integrity::quality_summary(paths) {
                        rep.push((false, format!("quality: {summary}")));
                    }
                    for (error, text) in integrity_report_lines(checked, &issues) {
                        rep.push((error, text));
                    }
                }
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

        if was_cancelled {
            println!("{}", crate::i18n::t("canceled_warning"));
        }
        for rep in &job_reports {
            for (stderr, line) in rep {
                if *stderr {
                    eprintln!("{line}");
                } else {
                    println!("{line}");
                }
            }
        }
        return Step::Value(());
    }

    // Non-TTY (CI/pipes): raw inherited output as before
    for (i, (req, site, username, _desc)) in requests.into_iter().enumerate() {
        println!(
            "→ [{}/{}] Scraping {}:{} — {}",
            i + 1,
            total,
            site,
            username,
            req.url
        );
        let result = crate::application::scraper::scrape_with_hooks(&req, false, None, &abort);
        report_job_outcome(&result, &site, &username);
        if result.as_ref().is_err_and(crate::error::is_aborted) {
            return Step::Cancel;
        }
        if result.is_ok() {
            let dir = crate::config::expand_output_dir(
                req.output.as_ref().unwrap_or(&cfg.general.output_dir),
            );
            // No per-file ledger on this path, so the whole output dir is the
            // honest answer.
            let _ = crate::application::media_scan::maybe_scan(&dir, None);
        }
    }
    Step::Value(())
}
