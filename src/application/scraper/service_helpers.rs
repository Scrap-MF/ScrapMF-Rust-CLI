use super::ScrapeHooks;
use super::diagnostics::{
    FailureKind, MAX_RATE_LIMIT_RETRIES, is_instagram_posts_pass, rate_limit_backoff_secs,
};
use super::models::{ScrapeOutcome, ScrapeRequest};
use super::session_diagnostics::{is_not_found, session_hint};

pub(super) fn resolve_instagram_id(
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

pub(super) fn annotate_not_found(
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

pub(super) fn wait_for_retry(abort: &std::sync::atomic::AtomicBool, wait_secs: u64) -> bool {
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

pub(super) enum RateLimitAction {
    Retried,
    Aborted,
    Exhausted,
}

pub(super) fn maybe_retry_rate_limit(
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

pub(super) fn record_failure(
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

pub(super) fn ensure_success(outcome: &ScrapeOutcome) -> anyhow::Result<()> {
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
    Err(super::models::ScrapeFailure {
        outcome: outcome.clone(),
        message: crate::i18n::tf("scraper_scrape_failed", &[("details", &details)]),
    }
    .into())
}
