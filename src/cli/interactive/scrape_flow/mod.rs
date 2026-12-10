//! Interactive scraping: presentation over shared preparation and execution.
use std::path::PathBuf;
use std::sync::Arc;

use inquire::Text;

#[cfg(test)]
use crate::application::layout::flatten_for_quick;
#[cfg(test)]
pub(super) use crate::application::layout::{apply_quick_override, flatten_quick_dirs};
use crate::application::scraper::{ScrapeRequest, validate_url};
use crate::config;
mod preview;
pub(super) use preview::preview_and_execute;

use super::content::{ContentKind, build_tagged_urls, prompt_content_kinds};
use super::menu::Step;

/// A job as the preview and the dashboard pass it around:
/// `(request, site key, label shown in the UI, content description)`.
pub(super) use crate::application::planner::{AccountCtx, ScrapeJob, jobs_for_account};

/// The session chosen for this run, and whether the question was shown at all.
///
/// `asked` exists because this question is conditional: with no stored
/// profiles there is nothing to ask, so a step back aimed at it would be a
/// no-op that lands the user on the same preview they just left.
pub(super) struct CookiePick {
    /// The chosen cookie profile, or `None` to keep the site defaults.
    pub file: Option<PathBuf>,
    /// False when the question was skipped, so there is nothing to go back to.
    pub asked: bool,
}

impl CookiePick {
    fn skipped() -> Self {
        Self {
            file: None,
            asked: false,
        }
    }
}

/// Whether the cookie question has to be shown.
///
/// Both conditions matter. Without a TTY there is nobody to answer, and
/// without a stored profile there is nothing to choose between the defaults
/// and.
fn should_ask_cookies(is_tty: bool, profile_count: usize) -> bool {
    is_tty && profile_count > 0
}

/// Decide which cookie source a run should use, after the user has chosen what
/// to scrape.
///
/// `sites` are the site keys this run touches, used to rank the stored cookie
/// profiles. Passing the real keys matters: the previous call site for direct
/// URLs passed `""`, and `domains_for_site("")` returns no domains, so the
/// filter silently matched every profile and the question was meaningless.
///
/// Behaviour:
///
/// * **not a TTY, or no stored profiles** — do not prompt, so a first-time
///   user goes straight to the site defaults with no extra keystroke;
/// * **at least one stored profile** — always ask, offering the site default
///   alongside the created profiles, so the choice is always explicit.
///
/// `Step::Back` on Esc returns to the previous question of the flow, and
/// `Step::Cancel` on Ctrl+C leaves the run. "Use the site default" stays a
/// single keystroke: it is the first option, which Enter selects.
pub(super) fn prompt_cookie_override(sites: &[String]) -> Step<CookiePick> {
    use crate::config::cookies;

    // The TTY check lives here rather than at each call site: `asked` has to be
    // authoritative, and a caller that forgets the guard would otherwise claim
    // the user saw a question they never did.
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return Step::Value(CookiePick::skipped());
    }

    let profiles = cookies::list_profiles();
    if !should_ask_cookies(true, profiles.len()) {
        return Step::Value(CookiePick::skipped());
    }

    // Rank profiles that actually carry cookies for these sites first. When no
    // profile matches, every profile is still offered — the user may know
    // better than the filter, and silently hiding their profile is worse than
    // showing a mismatch hint.
    let mut ranked: Vec<(bool, String)> = profiles
        .into_iter()
        .map(|name| {
            let matches = cookies::has_cookies_for(&name, sites);
            (matches, name)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let any_match = ranked.iter().any(|(m, _)| *m);
    let mut opts = vec![DEFAULT_COOKIE_CHOICE.to_string()];
    for (matches, name) in &ranked {
        let summary = cookies::profile_summary(name).unwrap_or_default();
        // The label is only a display string; the key is recovered by index
        // below, never by re-parsing the text.
        opts.push(format!(
            "{name}{}  — {summary}",
            if *matches {
                ""
            } else {
                "  (no cookies for this site)"
            }
        ));
    }

    let title = if any_match {
        "Cookies for this run? (Enter = site default)"
    } else {
        "No stored profile has cookies for this site. Cookies for this run?"
    };
    // Index 0 is the site default; the rest are the ranked profiles.
    let entries: Vec<(String, Vec<String>)> = opts
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let details = if i == 0 {
                vec!["keep whatever sites/*.toml configures".to_string()]
            } else {
                Vec::new()
            };
            (label.clone(), details)
        })
        .collect();
    let index = match crate::cli::interactive::menu::pick_single_back(title, entries) {
        Step::Value(i) => i,
        step => return step.map(|_| CookiePick::skipped()),
    };
    // Index 0 is the site default, which is an explicit answer, not a skip.
    let file = if index == 0 {
        None
    } else {
        ranked
            .get(index - 1)
            .map(|(_, name)| name)
            .and_then(|name| cookies::profile_path(name))
            .filter(|p| p.exists())
    };
    Step::Value(CookiePick { file, asked: true })
}

/// Label for the "keep whatever the site config says" option.
const DEFAULT_COOKIE_CHOICE: &str = "Default (from site config)";

/// Human description of the session a job will use, for the pre-flight preview.
#[allow(dead_code)]
pub(super) fn describe_cookie_source(req: &ScrapeRequest) -> String {
    if let Some(file) = req.cookies_file.as_ref() {
        // Show the profile name, not the full path, when the file is one of ours.
        if let Some(dir) = crate::config::cookies::cookies_dir()
            && file.parent() == Some(dir.as_path())
            && let Some(stem) = file.file_stem()
        {
            return format!("cookie profile '{}'", stem.to_string_lossy());
        }
        return format!("cookies {}", file.display());
    }
    if let Some(browser) = req.cookies_from_browser.as_ref() {
        return format!("browser cookies ({browser})");
    }
    "site defaults (no session)".to_string()
}

/// Whether a stored profile holds at least one cookie for any of `sites`.
/// Apply a chosen cookie file to a job, only when that job's site is one the
/// file was chosen for.
///
/// The previous version applied one override to every job in the batch, so in
/// a mixed run a TikTok profile was handed to the Instagram job too — the
/// exact kind of cross-session contamination this feature must never cause.
/// Distinct site keys carried by these jobs, sorted. Used to offer only the
/// cookie profiles that can actually authenticate the batch.
fn distinct_sites(jobs: &[ScrapeJob]) -> Vec<String> {
    let mut v: Vec<String> = jobs.iter().map(|(_, site, ..)| site.clone()).collect();
    v.sort();
    v.dedup();
    v
}

pub(super) fn apply_cookie_file_to_site(
    jobs: &mut [ScrapeJob],
    file: &std::path::Path,
    sites: &[String],
) {
    apply_cookie_file_where(jobs, file, |_, site| sites.iter().any(|s| s == site));
}

/// Apply a cookie file only to the jobs `wants` selects.
///
/// Filtering by site is not enough once an account can carry its own session:
/// two instagram accounts in one batch may need different identities, and a
/// per-site filter would hand both of them the same one.
pub(super) fn apply_cookie_file_where<F>(jobs: &mut [ScrapeJob], file: &std::path::Path, wants: F)
where
    F: Fn(usize, &str) -> bool,
{
    for (i, (req, site, ..)) in jobs.iter_mut().enumerate() {
        if wants(i, site) {
            req.cookies_file = Some(file.to_path_buf());
            req.cookies_from_browser = None;
        }
    }
}

/// Execute saved choices without authentication or confirmation prompts.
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
        let abort = Arc::new(std::sync::atomic::AtomicBool::new(false));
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
        let result = crate::application::scraper::scrape(&req, false);
        report_job_outcome(&result, &site, &username);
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

/// Render the integrity report as `(to_stderr, text)` lines.
///
/// Mirrors the grouping used by the CLI path: an HEVC video is a complete
/// download that this toolchain will not play, so it must not inherit the
/// "delete and re-run" advice. A file that could not be read is a third case —
/// completeness is simply unknown.
///
/// Returns an empty vec when there is nothing to say.
pub(super) fn integrity_report_lines(
    checked: usize,
    issues: &[(
        std::path::PathBuf,
        crate::application::integrity::IntegrityIssue,
    )],
) -> Vec<(bool, String)> {
    if issues.is_empty() {
        if checked > 0 {
            tracing::debug!(checked, "{}", crate::i18n::t("integrity_ok"));
        }
        return Vec::new();
    }
    let (delete, leave, unknown) = crate::application::integrity::partition_by_remedy(issues);
    let mut out = Vec::new();

    if !delete.is_empty() {
        out.push((
            true,
            crate::i18n::tf("files_look_incomplete", &[("n", &delete.len().to_string())]),
        ));
        for (path, issue) in &delete {
            out.push((
                true,
                format!("    - {} ({})", path.display(), issue.description()),
            ));
        }
        out.push((true, crate::i18n::t("delete_files_rerun_advice")));
    }

    if !leave.is_empty() {
        // Not a failure: these downloaded correctly.
        out.push((
            false,
            crate::i18n::tf("files_downloaded_hevc", &[("n", &leave.len().to_string())]),
        ));
        for (path, issue) in &leave {
            out.push((
                false,
                format!("    - {} ({})", path.display(), issue.description()),
            ));
        }
        out.push((false, crate::i18n::t("complete_downloads_leave_vlc_ffmpeg")));
    }

    if !unknown.is_empty() {
        out.push((
            true,
            crate::i18n::tf(
                "files_could_not_be_read",
                &[("n", &unknown.len().to_string())],
            ),
        ));
        for (path, issue) in &unknown {
            out.push((
                true,
                format!("    - {} ({})", path.display(), issue.description()),
            ));
        }
        out.push((true, crate::i18n::t("completeness_unknown_advice")));
    }
    out
}

/// Format per-job outcome summary lines (shared TTY/non-TTY).
/// Each entry is `(to_stderr, text)` so callers keep stream semantics.
pub(super) fn format_job_outcome(
    result: &anyhow::Result<crate::application::scraper::ScrapeOutcome>,
    site: &str,
    username: &str,
) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut push = |stderr: bool, msg: String| out.push((stderr, msg));
    match result {
        Ok(outcome) => {
            if outcome.success_count > 0 {
                push(
                    false,
                    format!(
                        "✔ {site}:{username} done ({} sub-extractors)",
                        outcome.success_count
                    ),
                );
            }
            if !outcome.skipped.is_empty() {
                push(
                    false,
                    format!(
                        "⚠ {site}:{username} — {} sub-extractor(s) skipped (auth/unsupported):",
                        outcome.skipped.len()
                    ),
                );
                for s in &outcome.skipped {
                    push(false, format!("    - {s}"));
                }
            }
            if !outcome.failed.is_empty() {
                push(
                    true,
                    format!(
                        "✖ {site}:{username} — {} sub-extractor(s) failed:",
                        outcome.failed.len()
                    ),
                );
                for f in &outcome.failed {
                    push(true, format!("    - {f}"));
                }
            }
            if outcome.challenge_failures > 0 {
                push(
                    false,
                    format!(
                        "⚠ {site}:{username} — {} post(s) lost to JavaScript challenges. \
                         Refresh your browser session on the site, then re-run",
                        outcome.challenge_failures
                    ),
                );
            }
        }
        Err(e) => {
            let short = e.to_string().lines().next().unwrap_or("error").to_string();
            tracing::debug!(error = %e, "scrape job failed");
            push(true, format!("✖ {site}:{username} — {short}"));
        }
    }
    out
}

/// Print per-job outcome summary lines (shared TTY/non-TTY).
pub(super) fn report_job_outcome(
    result: &anyhow::Result<crate::application::scraper::ScrapeOutcome>,
    site: &str,
    username: &str,
) {
    for (stderr, line) in format_job_outcome(result, site, username) {
        if stderr {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    }
}

/// Parse a pasted blob of URLs (separators: spaces, commas, tabs, newlines).
/// Returns `(valid_urls, error_lines)`; order preserved, duplicates dropped.
pub(super) fn parse_pasted_urls(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    for token in raw.split([',', ' ', '\t', '\n', '\r']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        match validate_url(token) {
            Ok(_) => {
                if !valid.iter().any(|u| u == token) {
                    valid.push(token.to_string());
                }
            }
            Err(e) => errors.push(format!("{token}: {e}")),
        }
    }
    (valid, errors)
}

/// Auto-match a sites/*.toml entry whose `pattern` appears in `url`.
pub(super) fn auto_match_site_key(
    cfg: &config::Config,
    url: &str,
) -> Option<(String, crate::config::Site)> {
    // Longest matching pattern wins across BOTH config fields (pattern and
    // patterns[]), mirroring config::site_matches semantics.
    let mut best: Option<(usize, &String, &crate::config::Site)> = None;
    for (key, site) in cfg.sites.iter() {
        let candidates = site
            .pattern
            .iter()
            .map(String::as_str)
            .chain(site.patterns.iter().map(String::as_str));
        for pat in candidates {
            if url.contains(pat) && best.as_ref().is_none_or(|(len, _, _)| pat.len() > *len) {
                best = Some((pat.len(), key, site));
            }
        }
    }
    best.map(|(_, k, s)| (k.clone(), s.clone()))
}

/// Interactive flow: paste MULTIPLE direct URLs (e.g. private-account story
/// links copied while viewing them, individual post links), auto-match each
/// against sites/*.toml, and batch-run them.
///
/// Motivation (re-verified against gallery-dl v1.32.17, whose set of
/// `Tiktok*Extractor` class names and whose `_check_status_code` are
/// byte-identical to v1.32.16): TikTok private-but-followed accounts fail the
/// /@USER/stories LIST path (profile page statusCode 10222), but their direct
/// /video/<id> story links extract perfectly — so pasting links is the
/// reliable route. Every TikTok change in 1.32.9..1.32.17 randomizes headers
/// to dodge 403s, or is cosmetic (`isinstance()` -> `__class__ is`,
/// `binascii` -> `util.b64decode`); none moves a semantic 10222.
pub(super) fn prompt_scrape_direct_urls() {
    // Re-ask with the previous text pre-filled: one bad URL in a batch should
    // mean fixing that one, not starting over.
    let mut previous = String::new();
    'urls: loop {
        let (urls, _errors) = loop {
            let raw = match crate::cli::interactive::menu::input_text_back(
                &crate::i18n::t("download_content_urls"),
                "Paste URL(s) — separate with spaces or commas:",
                "https://www.tiktok.com/@user/video/123 https://www.instagram.com/reel/xyz/",
                "each URL is matched against your sites/*.toml patterns",
                &previous,
            ) {
                Step::Value(v) => v,
                // First question of this flow: Esc leaves.
                Step::Back | Step::Cancel => {
                    println!("{}", crate::i18n::t("canceled"));
                    return;
                }
            };
            let (urls, errors) = parse_pasted_urls(&raw);
            for e in &errors {
                println!("⚠ skipped invalid URL — {e}");
            }
            // Keep the text even on success: coming back from the cookie question
            // or the preview re-fills the box instead of losing the batch.
            previous = raw;
            if urls.is_empty() {
                println!("{}", crate::i18n::t("no_valid_urls_esc_cancel"));
                continue;
            }
            break (urls, errors);
        };

        let cfg = config::load().unwrap_or_default();

        loop {
            // Rebuilt every pass: `preview_and_execute` consumes the batch, so a
            // new cookie choice has to start from the URLs again.
            let mut jobs = direct_url_jobs(&urls, &cfg);

            // Per-run cookie override (named profile instead of site defaults).
            // The sites are derived from the resolved jobs, not guessed, so the
            // profile filter actually has domains to work with.
            let job_sites = distinct_sites(&jobs);
            let pick = match prompt_cookie_override(&job_sites) {
                Step::Value(p) => p,
                // Esc on cookies returns to the URL box, still holding the text.
                Step::Back => continue 'urls,
                Step::Cancel => return,
            };
            if let Some(ref file) = pick.file {
                apply_cookie_file_to_site(&mut jobs, file, &job_sites);
            }

            match preview_and_execute(jobs, &cfg) {
                Step::Value(()) | Step::Cancel => return,
                Step::Back => {
                    // Go back to the cookie question only if it was actually
                    // shown. Without stored profiles it never was, so aiming
                    // at it here would land on this same preview forever.
                    if !pick.asked {
                        continue 'urls;
                    }
                }
            }
        }
    }
}

/// One job per pasted URL, auto-matched against sites/*.toml.
fn direct_url_jobs(urls: &[String], cfg: &config::Config) -> Vec<ScrapeJob> {
    let mut jobs = Vec::new();
    for url in urls {
        let label = url
            .trim_end_matches('/')
            .rsplit('/')
            .find(|seg| !seg.is_empty())
            .unwrap_or(url)
            .to_string();

        // Auto-match site config by pattern; URLs from unconfigured sites
        // still scrape with general defaults (gallery-dl supports hundreds
        // of extractors natively — inherits the old "(no site)" behavior).
        if let Some((site_key, site)) = auto_match_site_key(cfg, url) {
            let output = Some(match &site.output_dir {
                Some(o) => crate::config::expand_output_dir(o),
                None => crate::config::expand_output_dir(&cfg.general.output_dir),
            });
            let req = ScrapeRequest {
                url: url.clone(),
                output,
                preset: Some(site_key.clone()),
                extra_args: site.extra_args.clone(),
                cookies_from_browser: site.cookies_from_browser.clone(),
                cookies_file: site.cookies.clone(),
                archive: site.archive.clone(),
                rate_limit: site.rate_limit.clone(),
                extractor_options: site.extractor.clone(),
                filename_template: site.filename_template.clone(),
                directory_template: site.directory_template.clone(),
                extra_urls: Vec::new(),
                profile_name: None,
                extra_extractor_opts: Vec::new(),

                ..Default::default()
            };
            jobs.push((
                req,
                site_key.clone(),
                format!("{site_key}:{label}"),
                "direct link".to_string(),
            ));
        } else {
            println!(
                "{}",
                crate::i18n::tf("no_site_match_using_general", &[("url", url)])
            );
            jobs.push((
                ScrapeRequest {
                    url: url.clone(),
                    output: Some(crate::config::expand_output_dir(&cfg.general.output_dir)),
                    preset: None,
                    extra_args: vec![],
                    cookies_from_browser: None,
                    cookies_file: None,
                    archive: None,
                    rate_limit: None,
                    extractor_options: Default::default(),
                    filename_template: None,
                    directory_template: None,
                    extra_urls: Vec::new(),
                    profile_name: None,
                    extra_extractor_opts: Vec::new(),

                    ..Default::default()
                },
                "general".to_string(),
                format!("general:{label}"),
                "direct link".to_string(),
            ));
        }
    }
    jobs
}

/// Stems of sites/*.toml files + registry entries, sorted. Registry is the
/// single source of truth — adding a site = one `SiteSpec` entry.
/// Shared by quick scrape and profiles.
pub(super) fn site_options_with_fallbacks(fallbacks: &[&str]) -> Vec<String> {
    let mut opts: Vec<String> = Vec::new();
    if let Some(dir) = crate::config::sites_dir()
        && let Ok(rd) = std::fs::read_dir(&dir)
    {
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "toml")
                && let Some(stem) = e.path().file_stem().and_then(|n| n.to_str())
            {
                opts.push(stem.to_string());
            }
        }
    }
    // Ensure registry sites appear even without a file yet (e.g. threads before install)
    for spec in crate::sites::registry::all_specs() {
        if !opts.iter().any(|s| s == spec.id) {
            opts.push(spec.id.to_string());
        }
    }
    for fb in fallbacks {
        if !opts.iter().any(|s| s == fb) {
            opts.push((*fb).to_string());
        }
    }
    // Plugin gating: sites backed by an optional provider only appear when
    // the plugin is installed and enabled (threads → threadstractormf,
    // tiktok → tikstractormf).
    if !crate::plugins::threads_enabled() {
        opts.retain(|s| s != "threads");
    }
    if !crate::plugins::tiktok_enabled() {
        opts.retain(|s| s != "tiktok");
    }
    opts.sort();
    opts
}

/// Normalise what the user typed for a username: trim surrounding whitespace
/// and nothing else.
///
/// A leading `@` is deliberately kept. It is stripped later, where the value is
/// turned into a URL, and stripping it here made the text change under the user
/// when a question was revisited — and reduced a lone `@` to an empty string,
/// which the caller could not tell apart from no answer at all.
pub(crate) fn username_prompt_value(raw: &str) -> String {
    raw.trim().to_string()
}

/// Ask for the account to scrape. Returns `None` when the user steps back, in
/// which case the caller shows the previous question again; `initial` carries
/// whatever was typed before so only the wrong part has to be corrected.
fn username_prompt(site: &str, initial: &str) -> Option<String> {
    let prompt = if site == "facebook" {
        "Profile ID or URL (e.g. 123..., https://www.facebook.com/profile.php?id=...):"
    } else if site == "instagram" {
        "Username or ID (without @):"
    } else {
        "Username (without @):"
    };
    match crate::cli::interactive::menu::input_text_back(
        &crate::i18n::tf("download_content_site", &[("site", site)]),
        prompt,
        "someuser",
        "",
        initial,
    ) {
        Step::Value(v) => Some(username_prompt_value(&v)),
        Step::Back | Step::Cancel => None,
    }
}

pub(super) fn prompt_quick_scrape() {
    let cfg = config::load().unwrap_or_default();

    // Site selection from sites/*.toml (+ fallbacks)
    let mut fallbacks = vec!["instagram", "twitter", "vsco", "facebook"];
    if crate::plugins::tiktok_enabled() {
        fallbacks.insert(1, "tiktok");
    }
    let site_opts = site_options_with_fallbacks(&fallbacks);

    // Decorated Browser with fixed chrome `╭ SCRAPMF v1.7.0 ─ Download content ─╮`
    // Rebuilt whenever the flow returns to this question.
    let site_opts_ui = |site_opts: &[String]| -> Vec<(String, Vec<String>)> {
        site_opts
            .iter()
            .map(|k| {
                let spec = crate::sites::registry::find_by_id(k);
                let details = if let Some(s) = spec {
                    // TikTok's backend is the tikstractormf plugin when it is
                    // enabled, falling back to gallery-dl otherwise — reflect the
                    // effective backend instead of the static registry value.
                    let backend = if s.id == "tiktok" && crate::plugins::tiktok_enabled() {
                        "Tikstractormf (plugin)".to_string()
                    } else {
                        format!("{:?}", s.backend)
                    };
                    vec![
                        format!("pattern: {}", s.patterns.join(", ")),
                        format!("backend: {backend}"),
                        format!("kinds: {}", s.content_kinds.join(", ")),
                    ]
                } else {
                    vec!["custom site (sites/*.toml)".to_string()]
                };
                (crate::cli::interactive::theme::brand_site_label(k), details)
            })
            .collect()
    };

    // site ⇄ username ⇄ content. Esc steps back one question instead of
    // discarding the run, and the username is kept so a typo is corrected in
    // place rather than retyped.
    let mut username_answer = String::new();
    // Labelled at both levels so Esc can walk back through the whole flow:
    // preview → cookies → content → username → site.
    'wizard: loop {
        let site_name = loop {
            // Rebuilt each time so a step back re-renders the full list.
            let site_list = site_opts_ui(&site_opts);
            let idx = match crate::cli::interactive::menu::pick_single(
                &crate::i18n::t("download_content"),
                site_list,
            ) {
                Step::Value(i) => i,
                // First question of the flow: Esc leaves.
                Step::Back | Step::Cancel => return,
            };
            let site = site_opts[idx].clone();
            // Re-ask rather than treat a bare "@" as no answer: previously an
            // input that normalised to empty looked like a step back, so the
            // user was thrown out of the flow for a typo instead of fixing it.
            let typed = loop {
                match username_prompt(&site, &username_answer) {
                    Some(t) if t.is_empty() => {
                        println!("⚠ Enter a username");
                        continue;
                    }
                    Some(t) => break t,
                    None => break String::new(),
                }
            };
            if typed.is_empty() {
                // Esc at the username returns to the site list.
                continue;
            }
            username_answer = typed;
            break site;
        };

        let raw_input = username_answer.clone();
        // Labelled so Esc on the cookie question re-asks this content list.
        'kinds: loop {
            let kinds = match prompt_content_kinds(
                &site_name,
                &super::theme::brand_account_label(&format!("{site_name}:{raw_input}")),
            ) {
                Step::Value(k) if k.is_empty() => {
                    println!("{}", crate::i18n::t("no_content_selected"));
                    return;
                }
                Step::Value(k) => k,
                // Esc at content returns to the username, keeping its text.
                Step::Back => {
                    match username_prompt(&site_name, &username_answer) {
                        Some(typed) => username_answer = typed,
                        // Esc again steps back to the site list, which is what
                        // the outer label is for.
                        None => continue 'wizard,
                    }
                    // The username changed, so the content list is asked again.
                    continue 'kinds;
                }
                Step::Cancel => return,
            };
            // Facebook: accept ID or full profile URL (profile.php?id=, people/Name/ID, fb.com, etc.)
            // Instagram: accept ID (7-19 digits) as before. Both resolve ID → username.
            let (raw_is_id, raw_id, display_for_menu) = if site_name == "instagram"
                && crate::application::instagram_resolver::is_id_like(&raw_input)
            {
                let id = crate::application::instagram_resolver::normalize_id(&raw_input);
                (true, id.clone(), id)
            } else if site_name == "facebook" {
                if let Some(extracted) =
                    crate::application::facebook_resolver::extract_identifier(&raw_input)
                {
                    let is_id = crate::application::facebook_resolver::is_id_like(&extracted);
                    if is_id {
                        let nid = crate::application::facebook_resolver::normalize_id(&extracted);
                        (true, nid.clone(), nid)
                    } else {
                        (false, String::new(), extracted)
                    }
                } else {
                    (
                        false,
                        String::new(),
                        raw_input.trim().trim_start_matches('@').to_string(),
                    )
                }
            } else {
                (
                    false,
                    String::new(),
                    raw_input.trim().trim_start_matches('@').to_string(),
                )
            };
            // Keep original ID for facebook URL building (pages use profile.php?id=ID, not sanitized title)
            let facebook_id_for_url: Option<String> = if site_name == "facebook" && raw_is_id {
                Some(raw_id.clone())
            } else {
                None
            };

            // Content menu — same cycle as username (choose content before cookies/resolve)

            // Site config (raw, not yet baked with username)
            let site_cfg = cfg.sites.get(site_name.as_str()).cloned();
            let extractor_options_raw = site_cfg
                .as_ref()
                .map(|s| s.extractor.clone())
                .unwrap_or_default();
            let directory_template_raw =
                site_cfg.as_ref().and_then(|s| s.directory_template.clone());
            // Session precedence is resolved once, by the shared helper, so the
            // wizard cannot drift from the CLI, profiles and tasks: a per-run
            // pick > a named profile > the site's cookies file > the single
            // global browser choice > a deprecated per-site field.
            let (site_cookies_file, site_cookies_browser) = crate::config::cookies::resolve_session(
                site_cfg.as_ref().and_then(|s| s.cookie_profile.as_deref()),
                None,
                None,
                cfg.general.cookies_from_browser.clone(),
                site_cfg.as_ref(),
            );
            let rate_limit = site_cfg.as_ref().and_then(|s| s.rate_limit.clone());
            let archive = site_cfg.as_ref().and_then(|s| s.archive.clone());
            let extra_args = site_cfg
                .as_ref()
                .map(|s| s.extra_args.clone())
                .unwrap_or_default();
            let filename_template = site_cfg.as_ref().and_then(|s| s.filename_template.clone());

            // Everything from here to the preview is re-runnable, because Esc on the
            // preview comes back to the cookie question and the batch is rebuilt from
            // the URLs with the new session.
            loop {
                // Per-run cookie override comes BEFORE ID resolution so resolver uses
                // the same session that will be used for downloading (same cycle as username).
                let pick = match prompt_cookie_override(std::slice::from_ref(&site_name)) {
                    Step::Value(p) => p,
                    // Esc on cookies goes back to the content list; the site and the
                    // username typed so far are kept.
                    Step::Back => continue 'kinds,
                    Step::Cancel => return,
                };
                let cookie_override = pick.file.clone();
                let (cookies_file_for_resolve, cookies_browser_for_resolve) =
                    if let Some(ref ov) = cookie_override {
                        (Some(ov.as_path()), None)
                    } else {
                        (
                            site_cookies_file.as_deref(),
                            site_cookies_browser.as_deref(),
                        )
                    };

                // Now resolve ID → username if needed, using the final cookies
                let username = if raw_is_id {
                    let res = if site_name == "instagram" {
                        crate::application::instagram_resolver::resolve_instagram_username(
                            &raw_id,
                            cookies_file_for_resolve,
                            cookies_browser_for_resolve,
                        )
                    } else if site_name == "facebook" {
                        crate::application::facebook_resolver::resolve_facebook_id_to_username(
                            &raw_id,
                            cookies_file_for_resolve,
                            cookies_browser_for_resolve,
                        )
                    } else {
                        Err(anyhow::anyhow!("unsupported site for ID"))
                    };
                    match res {
                        Ok(u) => {
                            println!("→ {} → @{} (resolved)", raw_id, u);
                            u
                        }
                        Err(e) => {
                            let site_label = if site_name == "facebook" { "FB" } else { "IG" };
                            crate::output::print_error(&crate::i18n::tf(
                                "could_not_resolve_id",
                                &[("e", &e.to_string()), ("site", site_label)],
                            ));
                            crate::output::print_help(&crate::i18n::t("error_stays_visible"));
                            let _ = Text::new(&crate::i18n::t("press_enter_to_go_back"))
                                .with_render_config(super::theme::render_config())
                                .prompt();
                            return;
                        }
                    }
                } else {
                    display_for_menu.clone()
                };

                let tagged = if site_name == "facebook"
                    && let Some(id) = &facebook_id_for_url
                {
                    vec![
                        (
                            ContentKind::Posts,
                            format!("https://www.facebook.com/profile.php?id={id}/photos"),
                        ),
                        (
                            ContentKind::Albums,
                            format!("https://www.facebook.com/profile.php?id={id}/photos_albums"),
                        ),
                        (
                            ContentKind::Videos,
                            format!("https://www.facebook.com/profile.php?id={id}/videos/"),
                        ),
                    ]
                } else {
                    build_tagged_urls(&site_name, &username)
                };
                // Final cookies for the jobs: override wins over site config.
                let (cookies_file, cookies_from_browser) = if let Some(ref ov) = pick.file {
                    (Some(ov.clone()), None)
                } else {
                    (site_cookies_file.clone(), site_cookies_browser.clone())
                };
                let account = AccountCtx {
                    site: site_name.clone(),
                    username: username.clone(),
                    kinds: kinds.clone(),
                    tagged,
                    directory_template: directory_template_raw.clone(),
                    extractor_options: extractor_options_raw.clone(),
                    extra_args: extra_args.clone(),
                    cookies_file,
                    cookies_from_browser,
                    archive: archive.clone(),
                    rate_limit: rate_limit.clone(),
                    filename_template: filename_template.clone(),
                    profile_name: username.clone(),
                    output_dir: cfg.general.output_dir.clone(),
                };
                let jobs = match jobs_for_account(&account) {
                    Ok(j) => j,
                    Err(reason) => {
                        println!("⚠ {username} — {reason}");
                        continue 'kinds;
                    }
                };
                match preview_and_execute(jobs, &cfg) {
                    Step::Value(()) | Step::Cancel => return,
                    Step::Back => {
                        if !pick.asked {
                            continue 'kinds;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
include!("scrape_flow_tests.rs");
