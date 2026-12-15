use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::application::scraper::{ScrapeRequest, validate_output_path, validate_url};
use crate::config;
mod report;
use report::ScrapeReport;

/// CLI options for `scrapmf scrape`.
pub struct ScrapeArgs {
    pub url: String,
    pub output: Option<PathBuf>,
    pub preset: Option<String>,
    pub cookies: Option<PathBuf>,
    pub cookies_from_browser: Option<String>,
    pub dry_run: bool,
    pub no_archive: bool,
    pub profile_pic_only: bool,
    pub verbose: u8,
    pub json: bool,
}

/// Handle `scrapmf scrape` command — Phase 2-4: validate, resolve preset, execute.
pub fn run(args: ScrapeArgs) -> Result<()> {
    let json = args.json;
    let mut report = ScrapeReport::new(args.dry_run);
    let result = run_with_report(args, &mut report);
    report.finish(&result);
    if json {
        report.emit()?;
    } else if result.as_ref().is_err_and(crate::error::is_aborted) {
        crate::output::print_note(&crate::i18n::t("cancelled_by_user"));
    }
    result
}

fn run_with_report(args: ScrapeArgs, report: &mut ScrapeReport) -> Result<()> {
    let ScrapeArgs {
        url,
        output,
        preset,
        cookies,
        cookies_from_browser,
        dry_run,
        no_archive,
        profile_pic_only,
        verbose,
        json,
    } = args;
    let _ = verbose;
    // 1. Validate URL (trim, 2048, http/https)
    let validated = validate_url(&url)?;

    tracing::debug!(
        url = validated.as_str(),
        output = ?output,
        preset = ?preset,
        cookies = ?cookies,
        cookies_from_browser = ?cookies_from_browser,
        dry_run = dry_run,
        "scrape request"
    );

    // 2. Validate output path if provided
    if let Some(ref out) = output {
        validate_output_path(out).context("invalid output path")?;
    }
    // Validate cookies if provided
    if let Some(ref c) = cookies {
        crate::application::scraper::validate_cookies_file(c).context("invalid cookies file")?;
    }
    if let Some(ref b) = cookies_from_browser {
        crate::application::scraper::validate_cookies_browser(b)
            .context("invalid cookies browser")?;
    }

    // 3. Load config and resolve preset
    let cfg = config::load().context("load scrape configuration")?;
    report.diagnostics = cfg.diagnostics.clone();
    cfg.validate_selection(preset.as_deref())?;
    if let Some(name) = &preset {
        anyhow::ensure!(
            cfg.presets.contains_key(name) || cfg.sites.contains_key(name),
            "unknown preset or site '{name}'"
        );
    }
    let resolved_preset = config::resolve_preset(validated.as_str(), preset.as_deref(), &cfg);
    if let Some(ref p) = resolved_preset {
        tracing::debug!(pattern = ?p.pattern, "resolved preset");
    }

    // 4. Build effective output (CLI > preset > general)
    let effective_output = output
        .clone()
        .or_else(|| resolved_preset.as_ref().and_then(|p| p.output_dir.clone()))
        .or_else(|| Some(config::expand_output_dir(&cfg.general.output_dir)));

    // Validate effective output if present
    if let Some(ref out) = effective_output {
        validate_output_path(out).context("invalid output path")?;
    }

    // 4b. Resolve site (for instagram structure) to get archive/rate_limit/templates
    let resolved_site = config::resolve_site(validated.as_str(), preset.as_deref(), &cfg);
    // 4c. Session precedence lives in one place, shared with the interactive
    // paths: explicit flag > named profile > cookies file > the global browser
    // choice > a site file that still carries the deprecated field.
    let (cookies_file, cookies_from_browser) = crate::config::cookies::resolve_session(
        resolved_site
            .as_ref()
            .and_then(|(_, s)| s.cookie_profile.as_deref()),
        cookies.clone(),
        cookies_from_browser.clone(),
        cfg.general.cookies_from_browser.clone(),
        resolved_site.as_ref().map(|(_, s)| &**s),
    )
    .context("resolve scrape session")?;

    // 4d. Build ScrapeRequest DTO (site > preset > CLI)
    let req = ScrapeRequest {
        url: validated.as_str().to_string(),
        output: effective_output.clone(),
        preset: preset
            .clone()
            .or_else(|| resolved_site.as_ref().map(|(k, _)| (*k).clone())),
        extra_args: resolved_site
            .as_ref()
            .map(|(_, s)| s.extra_args.clone())
            .or_else(|| resolved_preset.as_ref().map(|p| p.extra_args.clone()))
            .unwrap_or_default(),
        cookies_from_browser: cookies_from_browser.clone(),
        cookies_file,
        archive: resolved_site.as_ref().and_then(|(_, s)| s.archive.clone()),
        rate_limit: resolved_site
            .as_ref()
            .and_then(|(_, s)| s.rate_limit.clone()),
        extractor_options: resolved_site
            .as_ref()
            .map(|(_, s)| s.extractor.clone())
            .unwrap_or_default(),
        filename_template: resolved_site
            .as_ref()
            .and_then(|(_, s)| s.filename_template.clone()),
        directory_template: resolved_site
            .as_ref()
            .and_then(|(_, s)| s.directory_template.clone()),
        extra_urls: Vec::new(),
        profile_name: None,
        extra_extractor_opts: Vec::new(),
        no_archive,
        profile_pic_only,
    };

    // 5. Provider args (gallery-dl, or the threads plugin for threads URLs)
    let provider = crate::application::scraper::provider_for_url(&req.url);
    let args = provider
        .build_args(&req)
        .context("failed to build provider args")?;

    // Request summary only when useful: dry-run or verbose.
    // Cookie file paths are never printed without explicit verbosity.
    if (dry_run || verbose > 0) && !json {
        crate::output::print_info(&crate::i18n::tf(
            "scrape_would_scrape",
            &[("url", &req.url)],
        ));
        if let Some(out) = effective_output.clone() {
            crate::output::print_info(&crate::i18n::tf(
                "scrape_output",
                &[("path", &out.display().to_string())],
            ));
        }
        if let Some(p) = preset.clone() {
            crate::output::print_info(&crate::i18n::tf("scrape_preset", &[("p", &p)]));
        }
        if verbose > 0 {
            if let Some(ref c) = cookies {
                crate::output::print_info(&crate::i18n::tf(
                    "scrape_cookies",
                    &[("path", &c.display().to_string())],
                ));
            }
            if let Some(ref b) = cookies_from_browser {
                crate::output::print_info(&crate::i18n::tf(
                    "scrape_cookies_from_browser",
                    &[("b", b)],
                ));
            }
        }
        tracing::debug!(args = ?args, "provider args");
        if verbose > 1 {
            crate::output::print_info(&crate::i18n::tf(
                "scrape_args_preview",
                &[("args", &format!("{:?}", args))],
            ));
        }
        if dry_run {
            crate::output::print_note(&crate::i18n::t("dry_run_no_download"));
        }
    }

    if !json {
        let status = if provider.is_available() {
            crate::i18n::t("available")
        } else {
            crate::i18n::t("not_available")
        };
        crate::output::print_info(&crate::i18n::tf(
            "scrape_provider",
            &[("name", provider.name()), ("status", &status)],
        ));
    }

    // 6. Execute real (Phase 4)
    let site_label = format!(
        "{}:{}",
        req.preset.as_deref().unwrap_or("gallery-dl"),
        validated.host_str().unwrap_or("site")
    );
    if !json {
        if dry_run {
            // For dry-run, add --get-urls and execute to list URLs
            println!("{}", crate::i18n::t("scrape_executing_dry_run"));
        } else {
            println!("{}", crate::i18n::t("scrape_executing_gallery_dl"));
        }
    }

    let downloaded: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let execution = run_scrape(&req, dry_run, &site_label, &downloaded, json);
    report.files = downloaded.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let outcome = match execution {
        Ok(outcome) => outcome,
        Err(e) => {
            if let Some(failure) = e.downcast_ref::<crate::application::scraper::ScrapeFailure>() {
                report.outcome = failure.outcome.clone();
            }
            return Err(e).context(crate::i18n::t("scrape_failed"));
        }
    };
    report.outcome = outcome.clone();

    if !dry_run {
        // Post-scrape integrity check: truncated videos / .part leftovers.
        let paths = downloaded.lock().unwrap_or_else(|p| p.into_inner());
        let (checked, issues) =
            crate::application::integrity::verify_run(&paths, effective_output.as_deref());
        report.integrity.set(checked, &issues);
        // Quality audit: resolution + codec of every verified media file
        if !json && let Some(summary) = crate::application::integrity::quality_summary(&paths) {
            crate::output::print_info(&summary);
        }
        if !json {
            report_integrity(checked, &issues);
        }
        // Termux MediaScan — one scan per finished download (best-effort),
        // narrowed to the tree this run wrote. Runs before the ledger is
        // dropped, since the paths are what makes the narrowing possible.
        if let Some(dir) = effective_output.as_deref() {
            let _ = crate::application::media_scan::maybe_scan(dir, Some(&paths));
        } else if let Some(dir) = crate::config::load()
            .ok()
            .map(|c| crate::config::expand_output_dir(&c.general.output_dir))
        {
            let _ = crate::application::media_scan::maybe_scan(&dir, Some(&paths));
        }
        drop(paths);
    }

    if !json {
        if !outcome.skipped.is_empty() {
            crate::output::print_note(&crate::i18n::tf(
                "scrape_subextractors_skipped",
                &[("n", &outcome.skipped.len().to_string())],
            ));
            for s in &outcome.skipped {
                println!("  - {s}");
            }
        }
        if !outcome.failed.is_empty() {
            crate::output::print_error(&crate::i18n::tf(
                "scrape_subextractors_failed",
                &[("n", &outcome.failed.len().to_string())],
            ));
            for f in &outcome.failed {
                println!("  - {f}");
            }
        }
        if outcome.status() == crate::application::scraper::OutcomeStatus::Success
            && !report.integrity.has_failures()
        {
            crate::output::print_success(&crate::i18n::tf(
                "scrape_done_subextractors",
                &[("n", &outcome.success_count.to_string())],
            ));
        }

        // Actionable hint when posts were lost to anti-bot challenges
        if outcome.challenge_failures > 0 {
            crate::output::print_note(&crate::i18n::tf(
                "scrape_tiktok_challenge_failures",
                &[("n", &outcome.challenge_failures.to_string())],
            ));
        }
    }

    if report.integrity.has_failures() {
        anyhow::bail!("download completed with integrity issues; inspect the integrity report");
    }
    if outcome.status() != crate::application::scraper::OutcomeStatus::Success {
        anyhow::bail!("download completed with partial failures (see report above)");
    }
    Ok(())
}

/// Run the scrape, attaching the dashboard + integrity path collection when
/// running on a TTY (dashboard mode), or plain inherited output otherwise.
fn run_scrape(
    req: &ScrapeRequest,
    dry_run: bool,
    site_label: &str,
    downloaded: &Arc<std::sync::Mutex<Vec<String>>>,
    json: bool,
) -> anyhow::Result<crate::application::scraper::ScrapeOutcome> {
    let abort = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _signals = crate::process::cancellation::CancellationSignals::register(abort.clone())
        .context("install scrape cancellation handlers")?;
    if !json && !dry_run && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        // TTY: dashboard, single job, NO log panel per design. gallery-dl
        // lines are mirrored into a persistent run log instead — the
        // alternate screen cannot be copied from.
        let state = Arc::new(std::sync::Mutex::new(crate::ui::DashboardState::new(vec![
            site_label.to_string(),
        ])));
        let state2 = state.clone();
        let downloaded2 = downloaded.clone();
        let (user, site) = match site_label.split_once(':') {
            Some((s, u)) => (u.to_string(), s.to_string()),
            None => (site_label.to_string(), String::from("gallery-dl")),
        };
        let runlog = std::rc::Rc::new(std::cell::RefCell::new(
            crate::application::runlog::RunLog::open(&site, &user),
        ));
        let rl_out = runlog.clone();
        let mut hooks = crate::application::scraper::ScrapeHooks {
            on_steps_plan: None,
            on_step: None,
            on_file: Box::new(move |path: &str| {
                rl_out.borrow_mut().line(path);
                let mut st = state2.lock().unwrap_or_else(|p| p.into_inner());
                st.add_file(0);
                let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                st.add_bytes(0, size);
                drop(st);
                // Collect reported paths for the post-run integrity check
                downloaded2
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(path.to_string());
            }),
            on_log: Box::new({
                let rl = runlog.clone();
                move |line: &str| {
                    // No dashboard log feed by design; keep the persistent file
                    rl.borrow_mut().line(line);
                }
            }),
        };
        let result = crate::ui::run_dashboard(state.clone(), abort.clone(), false, || {
            state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .set_running(0);
            let result = crate::application::scraper::scrape_with_hooks(
                req,
                dry_run,
                Some(&mut hooks),
                &abort,
            );
            let mut state = state.lock().unwrap_or_else(|p| p.into_inner());
            match &result {
                Ok(_) => state.finish_ok(0),
                Err(error) if crate::error::is_aborted(error) => state.cancel_from(0),
                Err(error) => state.finish_failed(0, error.to_string()),
            }
            result
        });
        let failed = result.is_err();
        let status = crate::application::runlog::status_line(&result);
        runlog.borrow_mut().finish(&status);
        if failed {
            eprintln!(
                "{}",
                crate::i18n::tf(
                    "scrape_log_path",
                    &[("path", &runlog.borrow().path.display().to_string())]
                )
            );
        }
        result
    } else {
        // Non-interactive path: still collect reported paths so the post-run
        // integrity check and MediaScan narrowing have something to work on.
        // stdout/stderr are mirrored to the console to preserve the
        // inherited-output UX the old `scrape()` path provided.
        let downloaded2 = downloaded.clone();
        let mut hooks = crate::application::scraper::ScrapeHooks {
            on_steps_plan: None,
            on_step: None,
            on_file: Box::new(move |path: &str| {
                if !json {
                    println!("{path}");
                }
                downloaded2
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(path.to_string());
            }),
            on_log: Box::new(move |line: &str| {
                if !json {
                    eprintln!("{line}");
                }
            }),
        };
        crate::application::scraper::scrape_with_hooks(req, dry_run, Some(&mut hooks), &abort)
    }
}

/// Print the post-scrape integrity summary (truncated media, .part leftovers).
///
/// Three separate lists, because the remedy differs. An HEVC video is a
/// complete download that this toolchain will not play — telling the user to
/// delete it and re-run only destroys a good file and re-downloads identical
/// bytes. A file we could not read is a third case again: we know nothing
/// about it, so neither "delete" nor "you're fine" is true.
fn report_integrity(
    checked: usize,
    issues: &[(
        std::path::PathBuf,
        crate::application::integrity::IntegrityIssue,
    )],
) {
    if issues.is_empty() {
        if checked > 0 {
            tracing::debug!(checked = checked, "{}", crate::i18n::t("integrity_ok"));
        }
        return;
    }
    let (delete, leave, unknown) = crate::application::integrity::partition_by_remedy(issues);

    if !delete.is_empty() {
        crate::output::print_error(&crate::i18n::tf(
            "scrape_downloaded_incomplete",
            &[("n", &delete.len().to_string())],
        ));
        for (path, issue) in &delete {
            println!("  - {} ({})", path.display(), issue.description());
        }
        crate::output::print_note(&crate::i18n::t("scrape_delete_and_rerun"));
    }

    if !leave.is_empty() {
        // Info, not error: nothing is wrong with these files.
        crate::output::print_info(&crate::i18n::tf(
            "scrape_downloaded_uncommon_codec",
            &[("n", &leave.len().to_string())],
        ));
        for (path, issue) in &leave {
            println!("  - {} ({})", path.display(), issue.description());
        }
        crate::output::print_note(&crate::i18n::t("scrape_complete_leave_as_is"));
    }

    if !unknown.is_empty() {
        crate::output::print_error(&crate::i18n::tf(
            "scrape_files_could_not_be_read",
            &[("n", &unknown.len().to_string())],
        ));
        for (path, issue) in &unknown {
            println!("  - {} ({})", path.display(), issue.description());
        }
        crate::output::print_note(&crate::i18n::t("scrape_completeness_unknown"));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::application::scraper::validate_output_path;
    use std::path::PathBuf;

    #[test]
    fn rejects_root() {
        assert!(validate_output_path(&PathBuf::from("/")).is_err());
        assert!(validate_output_path(&PathBuf::from("/etc")).is_err());
    }

    #[test]
    fn rejects_parent_dir() {
        assert!(validate_output_path(&PathBuf::from("../out")).is_err());
        assert!(validate_output_path(&PathBuf::from("a/../b")).is_err());
    }

    #[test]
    fn accepts_normal() {
        assert!(validate_output_path(&PathBuf::from("./downloads")).is_ok());
        assert!(validate_output_path(&PathBuf::from("/tmp/out")).is_ok());
        assert!(validate_output_path(&PathBuf::from("~/Pictures/scrapmf")).is_ok());
    }
}
