//! Scrape orchestration and backend execution.
use super::diagnostics::{classify_failure, is_threads_url, is_tiktok_url, sub_url_label};
use super::finalization;
use super::models::{ScrapeOutcome, ScrapeRequest};
pub(super) use super::service_helpers::apply_sub_url_overrides;
use super::service_helpers::{
    annotate_not_found, ensure_success, record_failure, resolve_instagram_id,
};
#[cfg(test)]
pub(super) use super::session_diagnostics::session_hint;
pub(super) use super::validation::{
    validate_cookies_browser, validate_cookies_file, validate_output_path,
};
use super::validation::{validate_extra_args, validate_url};
use crate::error::ScrapmfError;
use anyhow::Context;

/// Optional UI hooks so the presentation layer (indicatif/log panel) can
/// observe progress without application knowing about any UI crate.
type PlanFn<'a> = dyn FnMut(Vec<String>) + 'a;

pub struct ScrapeHooks<'a> {
    /// Called once per downloaded/skipped media file with its stdout line
    /// (the file path printed by gallery-dl).
    pub on_file: Box<dyn FnMut(&str) + 'a>,
    /// Called per gallery-dl stderr line (warnings, errors, notices).
    pub on_log: Box<dyn FnMut(&str) + 'a>,
    /// Called once per job with the full sub-extractor plan (labels in run
    /// order) — drives the dashboard's checklist.
    pub on_steps_plan: Option<Box<PlanFn<'a>>>,
    /// Called before each sub-extractor URL runs (1-based index).
    pub on_step: Option<Box<dyn FnMut(usize) + 'a>>,
}

/// The value of the `{scrapmf_root}` keyword for this request.
///
/// Shared with [`crate::providers::gallery_dl`]: anything that has to land
/// beside the media gallery-dl writes has to resolve the root exactly the way
/// gallery-dl does, and two copies of this rule would eventually disagree
/// about where a file belongs.
pub fn scrapmf_root(req: &ScrapeRequest) -> String {
    // Sanitize so the value is safe both as a gallery-dl keyword (no spaces,
    // quotes, '=' or control chars that would break `-o key=value` parsing)
    // and as a single path segment in directory templates.
    let raw = req
        .profile_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            crate::application::archive::site_account_from_url(&req.url).map(|(_, account)| account)
        })
        .unwrap_or_else(|| "default".to_string());
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "default".to_string()
    } else {
        cleaned
    }
}

pub fn scrape(req: &ScrapeRequest, dry_run: bool) -> anyhow::Result<ScrapeOutcome> {
    let abort = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _signals = crate::process::cancellation::CancellationSignals::register(abort.clone())?;
    scrape_with_hooks(req, dry_run, None, &abort)
}

pub fn scrape_with_hooks(
    req: &ScrapeRequest,
    dry_run: bool,
    hooks: Option<&mut ScrapeHooks>,
    abort: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<ScrapeOutcome> {
    run(req, dry_run, hooks, abort, false)
}

/// Tasks, profiles and scheduled work wait their turn instead of racing a
/// manual scrape. Restrictions are checked again once the session is ours.
pub fn scrape_queued(
    req: &ScrapeRequest,
    dry_run: bool,
    hooks: Option<&mut ScrapeHooks>,
    abort: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<ScrapeOutcome> {
    run(req, dry_run, hooks, abort, true)
}

fn run(
    req: &ScrapeRequest,
    dry_run: bool,
    mut hooks: Option<&mut ScrapeHooks>,
    abort: &std::sync::atomic::AtomicBool,
    queued: bool,
) -> anyhow::Result<ScrapeOutcome> {
    let config = crate::config::load()?;
    config.validate_selection(req.preset.as_deref())?;
    validate_extra_args(&req.extra_args)?;
    if let Some(ref f) = req.cookies_file {
        validate_cookies_file(f)?;
    }
    if let Some(ref b) = req.cookies_from_browser {
        validate_cookies_browser(b)?;
    }
    if let Some(ref out) = req.output {
        validate_output_path(out)?;
        if !dry_run {
            let expanded = crate::config::expand_output_dir(out);
            std::fs::create_dir_all(&expanded)?;
        }
    }

    // ── Download archive (dedup) ────────────────────────────────────────────
    // Canonical store is ours (JSONL per site/account). gallery-dl reads a
    // disposable sqlite cache seeded from it and drained back afterwards;
    // threads keeps its own ledger beside the media, so ours is bridged into
    // it directly instead. Both end up in the same JSONL.
    let original = req;
    let mut req = original.clone();
    validate_url(&req.url)?;
    for url in &req.extra_urls {
        validate_url(url)?;
    }
    // Capture locally once. Lock both the browser source and the identities
    // in the exact snapshot passed to the provider, before network access.
    let _captured_session = super::session::prepare_browser_session(&mut req, abort)?;
    let guards = super::guard::SessionGuards::coordinate(
        original,
        queued,
        abort,
        config.general.session_interval_seconds,
        req.cookies_file.as_deref(),
    )?;
    if req.no_archive {
        req.archive = None;
        req.extra_args.retain(|arg| arg != "--archive");
    }

    if abort.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(ScrapmfError::Aborted.into());
    }

    let mut archive_keys: std::collections::HashSet<String> = Default::default();
    // (our entries JSONL, the store this provider was actually given)
    let mut archive_files: Option<(std::path::PathBuf, std::path::PathBuf)> = None;
    // Native plugin ledger (threads/tiktok): (category, ledger path).
    let mut plugin_ledger: Option<(&'static str, std::path::PathBuf)> = None;
    // Private per-run caches cannot be unlinked/reseeded by another scrape.
    let archive_work = tempfile::TempDir::new()?;
    if !req.no_archive && req.archive.is_none() && !dry_run {
        use crate::application::archive;
        let enabled = crate::config::load()
            .map(|c| c.general.archive)
            .unwrap_or(true);
        if enabled
            && let Some((site, account)) = archive::site_account_from_url(&req.url)
            && let Some(entries) = archive::entries_path(&site, &account)
        {
            archive_keys = archive::load_keys(&entries)
                .with_context(|| format!("read download archive {}", entries.display()))?;
            let plugin_category = if is_threads_url(&req.url) {
                Some("threads")
            } else if is_tiktok_url(&req.url) {
                Some("tiktok")
            } else {
                None
            };
            if let Some(category) = plugin_category {
                // The plugin resolves its ledger from `--dest`, so the dest has
                // to be derived exactly as the provider derives it. Without an
                // explicit output the plugin falls back to `dl` in the cwd,
                // which is not a path worth guessing at.
                if let Some(out) = &req.output {
                    let dest = crate::config::expand_output_dir(out);
                    let ledger = crate::application::threads_archive::ledger_path(&dest);
                    match crate::application::threads_archive::inject(
                        category,
                        &ledger,
                        &archive_keys,
                    ) {
                        Ok(n) => tracing::debug!(
                            site = %site, account = %account, category,
                            keys = archive_keys.len(), injected = n,
                            "plugin ledger seeded from archive"
                        ),
                        Err(e) => tracing::warn!(
                            error = %e, category,
                            "could not seed the plugin ledger — proceeding without dedup"
                        ),
                    }
                    // Its presence is what makes the provider pass `--archive`.
                    req.archive = Some(ledger.clone());
                    archive_files = Some((entries, ledger.clone()));
                    plugin_ledger = Some((category, ledger));
                }
            } else {
                let cache = archive_work.path().join("archive.sqlite");
                match archive::seed_cache(&cache, &archive_keys) {
                    Ok(()) => {
                        tracing::debug!(
                            site = %site, account = %account,
                            keys = archive_keys.len(),
                            "archive cache seeded"
                        );
                        req.archive = Some(cache.clone());
                        archive_files = Some((entries, cache));
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "could not seed download archive — proceeding without dedup");
                    }
                }
            }
        }
    }

    let mut outcome = ScrapeOutcome::default();
    let mut cancelled = false;
    let mut safety_error = None;
    let urls: Vec<&String> = std::iter::once(&req.url)
        .chain(req.extra_urls.iter())
        .collect();
    if let Some(hooks) = hooks.as_deref_mut()
        && let Some(f) = hooks.on_steps_plan.as_mut()
    {
        f(urls.iter().map(|u| sub_url_label(u).to_string()).collect());
    }
    // Session banner intentionally suppressed: the account/origin used to be
    // printed into the log panel on every run, but that line is noise for the
    // user and leaked session details into screenshots. The information is
    // still available via `session_hint` when a scrape actually fails.
    'subextractors: for (i, sub_url) in urls.into_iter().enumerate() {
        if abort.load(std::sync::atomic::Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        if let Some(hooks) = hooks.as_deref_mut()
            && let Some(f) = hooks.on_step.as_mut()
        {
            f(i + 1);
        }
        // `/info/` is not a media extractor — gallery-dl resolves the account
        // and emits a directory message, downloading nothing while still
        // reporting success. Handled here so the id lands in a file instead.
        if crate::application::instagram_id::is_info_url(sub_url) {
            match resolve_instagram_id(&req, sub_url, dry_run, hooks.as_deref_mut()) {
                Ok(()) => {
                    outcome.success_count += 1;
                }
                Err(e) => {
                    if crate::error::is_aborted(&e) {
                        cancelled = true;
                        break 'subextractors;
                    }
                    tracing::warn!(url = %sub_url, error = %e, "could not resolve the account id");
                    if let Some(hooks) = hooks.as_deref_mut() {
                        let f = &mut hooks.on_log;
                        f(&format!("Instagram_id: {e}"));
                    }
                    outcome.failed.push(format!("{sub_url}: {e}"));
                    let kind = classify_failure(&e.to_string());
                    if kind.stops_run() {
                        if let Err(error) = guards.block(sub_url, kind, &e.to_string()) {
                            safety_error = Some(error);
                        }
                        break 'subextractors;
                    }
                }
            }
            continue;
        }
        match super::runner::run_one_sub_scrape(&req, sub_url, dry_run, hooks.as_deref_mut(), abort)
        {
            Ok(challenge_failures) => {
                outcome.success_count += 1;
                outcome.challenge_failures += challenge_failures;
            }
            Err(e) => {
                if crate::error::is_aborted(&e) {
                    cancelled = true;
                    break 'subextractors;
                }
                let msg = e.to_string();
                let kind = classify_failure(&msg);
                let msg = annotate_not_found(&req, sub_url, msg, outcome.success_count > 0, kind);
                record_failure(&mut outcome, kind, sub_url, &msg, &e);
                if kind.stops_run() {
                    if let Err(error) = guards.block(sub_url, kind, &msg) {
                        safety_error = Some(error);
                    }
                    break 'subextractors;
                }
            }
        }
    }
    // Drain the store the provider actually wrote: keys gallery-dl inserted
    // this run become permanent JSONL entries, and for threads the plugin's
    // ledger is read back the same way. Failed merges retain a recovery store
    // and must not be presented as a completely successful archive.
    let mut archive_error = None;
    if let Some((entries, store)) = archive_files
        && let Err(error) = finalization::persist_archive(
            &entries,
            &store,
            &archive_keys,
            plugin_ledger.as_ref().map(|(category, _)| *category),
        )
    {
        let recovery = if plugin_ledger.is_some() {
            store
        } else {
            finalization::preserve_work(archive_work, &entries)
        };
        let message = format!(
            "could not finalize download archive {}; recovery store retained at {}",
            entries.display(),
            recovery.display()
        );
        // Cancellation callers keep exit code 130, so report the recovery
        // location here as well as carrying it in the returned error.
        tracing::error!(error = %error, recovery = %recovery.display(), "{message}");
        archive_error = Some(error.context(message));
    }
    // Finalization runs on success, failure and cancellation alike.
    if cancelled {
        let error = anyhow::Error::new(ScrapmfError::Aborted);
        return Err(match archive_error {
            Some(archive_error) => error.context(format!("{archive_error:#}")),
            None => error,
        }
        .context(super::models::ScrapeFailure {
            outcome,
            message: "download cancelled".into(),
        }));
    }
    if let Some(error) = safety_error {
        return Err(error.context(super::models::ScrapeFailure {
            outcome,
            message: "site restriction detected but could not persist session pause".into(),
        }));
    }
    if let Some(error) = archive_error {
        return Err(error.context(super::models::ScrapeFailure {
            outcome,
            message: "download archive finalization failed".into(),
        }));
    }
    ensure_success(&outcome)?;
    Ok(outcome)
}

/// Resolve the account id behind an `/info/` URL and write `Instagram_id.txt`.
///
/// On a dry run the lookup still happens — it is a read, not a download — and
/// the destination is printed instead of the file being created, so `--dry-run`
/// shows where the id would land.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "service_tests.rs"]
mod tests;
