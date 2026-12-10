//! Scrape orchestration and backend execution.
use super::diagnostics::{
    FailureKind, MAX_RATE_LIMIT_RETRIES, classify_failure, is_challenge_exhausted_line,
    is_cookie_noise, is_edge_block, is_instagram_posts_pass, is_threads_url,
    rate_limit_backoff_secs, sub_url_label,
};
use super::finalization;
use super::models::{ScrapeOutcome, ScrapeRequest};
use super::session_diagnostics::{is_not_found, session_hint};
use super::validation::{validate_extra_args, validate_url};
use crate::error::ScrapmfError;
use crate::ports::Extractor as Provider;

/// System directory trees that must never be used as scrape output.
/// Matched as component-prefixes, so `/etc` also rejects `/etc/anything`.
/// `/opt` is deliberately NOT protected (legitimate content location).
const PROTECTED_ROOTS: &[&str] = &[
    "/", "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/proc", "/root", "/run",
    "/sbin", "/sys", "/usr", "/var",
];

/// Validate output path: reject empty, protected system trees (including any
/// path inside them), and ParentDir `..`.
pub fn validate_output_path(path: &std::path::Path) -> anyhow::Result<()> {
    use std::path::{Component, Path};
    if path.as_os_str().is_empty() {
        anyhow::bail!("{}", crate::i18n::t("scraper_output_path_empty"));
    }
    // Expanded through the shared helper, not an inline copy: validating the
    // raw string would let `$HOME/etc` pass the `/etc` protection below, since
    // the literal string never starts with a protected root.
    let expanded = crate::util::expand_tilde(path);
    // Prefix match on components: `/etc` protects `/etc/passwd_backup` too.
    // The bare filesystem root `/` is special-cased: it only rejects the root
    // itself, since every absolute path technically starts with it.
    for root in PROTECTED_ROOTS {
        let protected = if *root == "/" {
            expanded == Path::new("/")
        } else {
            expanded.starts_with(root)
        };
        if protected {
            anyhow::bail!(
                "{}",
                crate::i18n::tf(
                    "scraper_output_path_protected",
                    &[("path", &path.display().to_string()), ("root", root)],
                )
            );
        }
    }
    if expanded
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        anyhow::bail!(
            "output path '{}' contains '..' (directory traversal not allowed)",
            path.display()
        );
    }
    // Resolve symlinks (best-effort) so a path that escapes via a symlink to a
    // protected root is still rejected. Canonicalize the path if it exists, or
    // its nearest existing ancestor otherwise.
    let to_check = if expanded.exists() {
        std::fs::canonicalize(&expanded).unwrap_or_else(|_| expanded.clone())
    } else {
        // Walk up to find an existing ancestor to canonicalize.
        let mut cur = expanded.clone();
        while !cur.exists() {
            match cur.parent() {
                Some(p) => cur = p.to_path_buf(),
                None => break,
            }
        }
        if cur.exists() {
            let canon = std::fs::canonicalize(&cur).unwrap_or_else(|_| cur.clone());
            // Re-append the non-existing tail.
            let tail = expanded.strip_prefix(&cur).unwrap_or(&expanded);
            canon.join(tail)
        } else {
            expanded.clone()
        }
    };
    for root in PROTECTED_ROOTS {
        let protected = if *root == "/" {
            to_check == std::path::Path::new("/")
        } else {
            to_check.starts_with(root)
        };
        if protected {
            anyhow::bail!(
                "{}",
                crate::i18n::tf(
                    "scraper_output_path_protected",
                    &[("path", &path.display().to_string()), ("root", root)],
                )
            );
        }
    }
    Ok(())
}

pub fn validate_cookies_file(path: &std::path::Path) -> anyhow::Result<()> {
    if !path.is_file() {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_cookies_file_not_found",
                &[("path", &path.display().to_string())]
            )
        );
    }
    // Cookies files are credentials: tighten permissions to owner-only on Unix
    // (best-effort) so a world-readable cookies.txt is not left behind.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    let md = std::fs::metadata(path)?;
    if md.len() == 0 {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_cookies_file_empty",
                &[("path", &path.display().to_string())]
            )
        );
    }
    Ok(())
}

pub fn validate_cookies_browser(browser: &str) -> anyhow::Result<()> {
    let id = browser.split(':').next().unwrap_or(browser);
    // Derived from CHANNELS so a channel that exists can be requested. This
    // used to be a second hand-written list, which silently omitted every
    // Brave variant (`brave-origin`, `brave-beta`, …) — they were in
    // CHANNELS and readable by the capture path, but no request could name
    // them, so a user whose session lives in Brave Origin could only ask for
    // Brave-Browser and got the wrong profile. `whale` was listed here with
    // no channel behind it and no reader for it; it was dead weight.
    let allowed: Vec<&str> = crate::browsers::CHANNELS.iter().map(|c| c.id).collect();
    if !allowed.contains(&id) {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_unsupported_browser",
                &[("id", id), ("allowed", &allowed.join(", "))],
            )
        );
    }
    Ok(())
}

/// True when a gallery-dl stderr line reports a post whose rehydration data
/// could NOT be retrieved after exhausting all attempts — e.g.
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
    let never = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    scrape_with_hooks(req, dry_run, None, &never)
}

pub fn scrape_with_hooks(
    req: &ScrapeRequest,
    dry_run: bool,
    mut hooks: Option<&mut ScrapeHooks>,
    abort: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<ScrapeOutcome> {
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
    let mut req = req.clone();
    validate_url(&req.url)?;
    for url in &req.extra_urls {
        validate_url(url)?;
    }
    if req.no_archive {
        req.archive = None;
        req.extra_args.retain(|arg| arg != "--archive");
    }

    let _captured_session = super::session::prepare_browser_session(&mut req)?;

    let mut archive_keys: std::collections::HashSet<String> = Default::default();
    // (our entries JSONL, the store this provider was actually given)
    let mut archive_files: Option<(std::path::PathBuf, std::path::PathBuf)> = None;
    let mut threads_ledger: Option<std::path::PathBuf> = None;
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
            archive_keys = archive::load_keys(&entries).unwrap_or_default();
            if is_threads_url(&req.url) {
                // The plugin resolves its ledger from `--dest`, so the dest has
                // to be derived exactly as the provider derives it. Without an
                // explicit output the plugin falls back to `dl` in the cwd,
                // which is not a path worth guessing at.
                if let Some(out) = &req.output {
                    let dest = crate::config::expand_output_dir(out);
                    let ledger = crate::application::threads_archive::ledger_path(&dest);
                    match crate::application::threads_archive::inject(&ledger, &archive_keys) {
                        Ok(n) => tracing::debug!(
                            site = %site, account = %account,
                            keys = archive_keys.len(), injected = n,
                            "threads ledger seeded from archive"
                        ),
                        Err(e) => tracing::warn!(
                            error = %e,
                            "could not seed the threads ledger — proceeding without dedup"
                        ),
                    }
                    // Its presence is what makes the provider pass `--archive`.
                    req.archive = Some(ledger.clone());
                    archive_files = Some((entries, ledger.clone()));
                    threads_ledger = Some(ledger);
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
                }
            }
            continue;
        }
        // A throttled sub-extractor is retried rather than accepted: the site
        // asked us to slow down, which is a wait-and-continue, not a failure.
        // gallery-dl does not retry a 429 itself (its `retry-codes` is empty
        // for Instagram), so without this a single throttle silently costs the
        // whole run and reports itself as a privacy problem.
        let mut attempt = 0u32;
        loop {
            match super::runner::run_one_sub_scrape(
                &req,
                sub_url,
                dry_run,
                hooks.as_deref_mut(),
                abort,
            ) {
                Ok(challenge_failures) => {
                    outcome.success_count += 1;
                    outcome.challenge_failures += challenge_failures;
                    break;
                }
                Err(e) => {
                    if crate::error::is_aborted(&e) {
                        cancelled = true;
                        break 'subextractors;
                    }
                    let msg = e.to_string();
                    let kind = classify_failure(&msg);
                    // "Not found" with no explanation is the least useful message
                    // scrapmf can print. Name the sent account instead.
                    let msg =
                        annotate_not_found(&req, sub_url, msg, outcome.success_count > 0, kind);
                    if kind == FailureKind::RateLimited {
                        match maybe_retry_rate_limit(abort, hooks.as_deref_mut(), sub_url, attempt)
                        {
                            RateLimitAction::Retried => {
                                attempt += 1;
                                continue;
                            }
                            RateLimitAction::Aborted => {
                                cancelled = true;
                                break 'subextractors;
                            }
                            RateLimitAction::Exhausted => {}
                        }
                    }
                    record_failure(&mut outcome, kind, sub_url, &msg, attempt, &e);
                    break;
                }
            }
        }
    }
    // Drain the store the provider actually wrote: keys gallery-dl inserted
    // this run become permanent JSONL entries, and for threads the plugin's
    // ledger is read back the same way. Best-effort — a failure here must not
    // fail the scrape.
    if let Some((entries, store)) = archive_files {
        finalization::persist_archive(&entries, &store, &archive_keys, threads_ledger.is_some());
    }
    // Finalization runs on success, failure and cancellation alike.
    if cancelled {
        return Err(ScrapmfError::Aborted.into());
    }
    ensure_success(&outcome)?;
    Ok(outcome)
}

/// Resolve the account id behind an `/info/` URL and write `Instagram_id.txt`.
///
/// On a dry run the lookup still happens — it is a read, not a download — and
/// the destination is printed instead of the file being created, so `--dry-run`
/// shows where the id would land.
fn resolve_instagram_id(
    req: &ScrapeRequest,
    url: &str,
    dry_run: bool,
    hooks: Option<&mut ScrapeHooks>,
) -> anyhow::Result<()> {
    let account = crate::application::instagram_id::account_from_info_url(url).unwrap_or_default();
    let path = crate::application::instagram_id::target_path(req, &account);
    let id = crate::application::instagram_id::resolve(req, url)?;

    if dry_run {
        tracing::info!(url = %url, id = %id, path = %path.display(), "would write the account id");
        if let Some(hooks) = hooks {
            let f = &mut hooks.on_log;
            f(&format!(
                "Instagram_id: {id} -> would write {}",
                path.display()
            ));
        }
        return Ok(());
    }

    crate::application::instagram_id::write_id(&path, &id)?;
    tracing::info!(url = %url, id = %id, path = %path.display(), "account id written");
    if let Some(hooks) = hooks {
        let f = &mut hooks.on_log;
        f(&format!("Instagram_id: {id} → {}", path.display()));
    }
    Ok(())
}

/// Per-sub-url overrides applied right before building argv.
///
/// Instagram dedup (always on): scope a post-filter to the
/// `instagram.posts` sub-extractor only. Posts carrying metadata
/// `type == "reel"` are skipped here; they download exactly once, from the
/// dedicated `/USER/reels/` pass. The filter is scoped per-subcategory so a
/// queued dispatch inside the same run cannot suppress the other extractors,
/// and missing `type` (e.g. GraphQL path) evaluates to keep — fail-open: worst
/// case is a duplicate download, never lost content.
pub(super) fn apply_sub_url_overrides(req: &mut ScrapeRequest, url: &str) {
    if is_instagram_posts_pass(url) {
        req.extra_extractor_opts.push((
            "extractor.instagram.posts.post-filter".to_string(),
            "type != 'reel'".to_string(),
        ));
    }
}

fn annotate_not_found(
    req: &ScrapeRequest,
    sub_url: &str,
    msg: String,
    had_success: bool,
    kind: FailureKind,
) -> String {
    if kind == FailureKind::Unknown && is_not_found(&msg) {
        match session_hint(req, sub_url, had_success) {
            Some(h) => format!("{msg}\n  note: {h}"),
            None => msg,
        }
    } else {
        msg
    }
}

fn wait_for_retry(abort: &std::sync::atomic::AtomicBool, wait_secs: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait_secs);
    loop {
        if abort.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return abort.load(std::sync::atomic::Ordering::Relaxed);
        }
        std::thread::sleep(left.min(std::time::Duration::from_secs(1)));
    }
}

enum RateLimitAction {
    Retried,
    Aborted,
    Exhausted,
}

fn maybe_retry_rate_limit(
    req_abort: &std::sync::atomic::AtomicBool,
    hooks: Option<&mut ScrapeHooks>,
    sub_url: &str,
    attempt: u32,
) -> RateLimitAction {
    if attempt >= MAX_RATE_LIMIT_RETRIES || req_abort.load(std::sync::atomic::Ordering::Relaxed) {
        return RateLimitAction::Exhausted;
    }
    let wait = rate_limit_backoff_secs(attempt);
    tracing::warn!(
        url = %sub_url,
        attempt = attempt + 1,
        wait_secs = wait,
        "rate limited; backing off before retry"
    );
    if let Some(hooks) = hooks {
        let f = &mut hooks.on_log;
        f(&format!(
            "[rate limited] {sub_url}: site throttled this request \
             (HTTP 429); retrying in {wait}s (attempt {}/{})",
            attempt + 1,
            MAX_RATE_LIMIT_RETRIES + 1
        ));
    }
    if wait_for_retry(req_abort, wait) {
        RateLimitAction::Aborted
    } else {
        RateLimitAction::Retried
    }
}

fn record_failure(
    outcome: &mut ScrapeOutcome,
    kind: FailureKind,
    sub_url: &str,
    msg: &str,
    attempt: u32,
    e: &anyhow::Error,
) {
    match kind {
        FailureKind::RateLimited => {
            outcome
                .failed
                .push(format!("[rate limited] {sub_url}: {msg}"));
            tracing::warn!(
                url = %sub_url,
                attempts = attempt + 1,
                "rate limited after retries; giving up"
            );
        }
        FailureKind::AuthRequired => {
            outcome.skipped.push(format!("{sub_url}: {msg}"));
            tracing::warn!(url = %sub_url, error = %e, "sub-extractor skipped (auth required)");
        }
        FailureKind::Unsupported => {
            outcome
                .skipped
                .push(format!("[unsupported] {sub_url}: {msg}"));
            tracing::warn!(url = %sub_url, error = %e, "sub-extractor skipped (unsupported URL)");
        }
        FailureKind::Unknown => {
            outcome.failed.push(format!("{sub_url}: {msg}"));
            tracing::debug!(url = %sub_url, error = %e, "sub-extractor failed");
        }
    }
}

fn ensure_success(outcome: &ScrapeOutcome) -> anyhow::Result<()> {
    if outcome.success_count != 0 {
        return Ok(());
    }
    let details = outcome
        .failed
        .iter()
        .chain(&outcome.skipped)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    anyhow::bail!(
        "{}",
        crate::i18n::tf("scraper_scrape_failed", &[("details", &details)])
    );
}

/// Rewrite a `cookies_from_browser` request into the exact spec gallery-dl
/// accepts, pointing at the profile scrapmf resolved.
///
/// Two failures used to meet here and both ended as an anonymous request:
///
/// * gallery-dl knows browser *families*, not channels. Every Brave build is
///   `brave` to it, so `brave-origin` was discarded with
///   `Unsupported browser 'brave-origin'` and the run continued without
///   cookies.
/// * gallery-dl resolves a profile root itself and picks the newest database.
///   scrapmf preferred `Default`, so the two processes could read different
///   sessions even though both said "Brave Origin".
///
/// Resolving the profile here and handing gallery-dl its directory removes
/// both ambiguities: gallery-dl checks `<dir>/Cookies` first, so it reads

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "service_tests.rs"]
mod tests;
