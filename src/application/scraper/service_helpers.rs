use super::ScrapeHooks;
use super::diagnostics::{FailureKind, is_instagram_posts_pass};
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

pub(super) fn record_failure(
    outcome: &mut ScrapeOutcome,
    kind: FailureKind,
    sub_url: &str,
    msg: &str,
    e: &anyhow::Error,
) {
    match kind {
        FailureKind::RateLimited => {
            outcome
                .failed
                .push(format!("[rate limited] {sub_url}: {msg}"));
            tracing::warn!(
                url = %sub_url,
                "rate limited; stopping this run without retry"
            );
        }
        FailureKind::Unauthorized
        | FailureKind::AccessDenied
        | FailureKind::ChallengeRequired
        | FailureKind::AccountRestricted => {
            outcome
                .failed
                .push(format!("[access restriction] {sub_url}: {msg}"));
            tracing::warn!(url = %sub_url, error = %e, "access restricted; stopping this run");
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
