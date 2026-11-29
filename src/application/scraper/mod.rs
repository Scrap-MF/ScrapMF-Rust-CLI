mod classify;
pub use classify::*;
pub(crate) use classify::{is_not_found, rate_limit_backoff_secs, MAX_RATE_LIMIT_RETRIES};

mod session;
#[allow(unused_imports)]
pub(crate) use session::session_hint;

mod overrides;
#[allow(unused_imports)]
pub(crate) use overrides::{apply_sub_url_overrides, resolve_cookie_browser, gallery_dl_cookie_spec, gallery_dl_cookie_spec_uncached};

mod run_one;
pub use run_one::{is_threads_url, is_tiktok_url};
#[allow(unused_imports)]
pub(crate) use run_one::{is_edge_block, run_one_sub_scrape, run_one_sub_scrape_impl};

mod validate;
pub use validate::*;



#[derive(Clone, Debug, Default)]
pub struct ScrapeOutcome {
    pub success_count: usize,
    pub failed: Vec<String>,
    pub skipped: Vec<String>,
    /// Posts lost to anti-bot JavaScript challenges (rehydration attempts
    /// exhausted). Usually means the browser session is stale — the user
    /// should refresh it before re-running.
    pub challenge_failures: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ScrapeRequest {
    pub url: String,
    pub output: Option<std::path::PathBuf>,
    pub preset: Option<String>,
    pub extra_args: Vec<String>,
    pub cookies_from_browser: Option<String>,
    pub cookies_file: Option<std::path::PathBuf>,
    /// Explicit archive override. When `None`, the automatic per-account
    /// archive (see `crate::application::archive`) kicks in unless
    /// [`Self::no_archive`] is set.
    pub archive: Option<std::path::PathBuf>,
    /// Disable dedup entirely for this request (CLI `--no-archive`).
    pub no_archive: bool,
    /// Threads: download only profile picture (avatar)
    pub profile_pic_only: bool,
    pub rate_limit: Option<crate::config::RateLimit>,
    pub extractor_options: std::collections::HashMap<String, toml::Value>,
    pub filename_template: Option<String>,
    pub directory_template: Option<Vec<String>>,
    pub extra_urls: Vec<String>,
    /// Profile name (person) — injected as `scrapmf_root` gallery-dl keyword so
    /// directory templates can start with {scrapmf_root} (profile/network/account/content).
    pub profile_name: Option<String>,
    /// Additional raw `-o key=value` pairs appended AFTER site extractor
    /// options (so they win). Used e.g. for the twitter two-pass photos/videos
    /// split (static directory override + file-filter per pass).
    pub extra_extractor_opts: Vec<(String, String)>,
}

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

/// Short process name for a sub-extractor URL — dashboard progress label.
pub fn sub_url_label(url: &str) -> &'static str {
    // Checked first: `/stories/USER/` contains no other marker, but the id
    // view is `/USER/info/` and must not fall through to "posts".
    if crate::application::instagram_id::is_info_url(url) {
        return "Instagram_id";
    }
    if url.contains("/stories") {
        return "stories";
    }
    if url.contains("/highlights/") {
        return "highlights";
    }
    if url.contains("/reels/") {
        return "reels";
    }
    if url.contains("/photos_albums") {
        return "albums";
    }
    if url.contains("/photos") {
        return "photos";
    }
    if url.contains("/videos") {
        return "videos";
    }
    if url.contains("/avatar") {
        return "profile";
    }
    // Profile root passes and threads base URLs download the media feed.
    "posts"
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
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let perm = std::fs::Permissions::from_mode(0o755);
                let _ = std::fs::set_permissions(&expanded, perm);
            }
        }
    }

    // ── Download archive (dedup) ────────────────────────────────────────────
    // Canonical store is ours (JSONL per site/account). gallery-dl reads a
    // disposable sqlite cache seeded from it and drained back afterwards;
    // threads keeps its own ledger beside the media, so ours is bridged into
    // it directly instead. Both end up in the same JSONL.
    let mut req = req.clone();

    // Windows capture-first: gallery-dl cannot read a live browser cookie DB
    // (DPAPI + file locks). Resolve the browser source to a captured profile
    // before building args; if capture fails, drop the browser source so we do
    // not hand gallery-dl a source it cannot use.
    #[cfg(windows)]
    if req.cookies_file.is_none()
        && let Some(browser) = req.cookies_from_browser.clone()
    {
        let site_key = crate::application::archive::site_account_from_url(&req.url)
            .map(|(s, _)| s)
            .unwrap_or_else(|| "instagram".to_string());
        match crate::config::cookies::capture_chromium(&browser, &[site_key], "scrapmf") {
            Ok((path, _)) => {
                req.cookies_file = Some(path);
                req.cookies_from_browser = None;
            }
            Err(e) => {
                tracing::warn!(error = %e, "cookie capture failed on Windows");
                req.cookies_from_browser = None;
                return Err(anyhow::anyhow!(e));
            }
        }
    }

    // Flatpak capture-first: browsers installed as Flatpaks (e.g. brave-origin
    // on Arch/Garuda) cannot be read by browser-cookie3 (the plugin's
    // --cookies-from-browser) because their runtime Python is not visible to
    // the host. Capture their cookies directly into a Netscape file, like the
    // Windows path, so gallery-dl / the plugins never see a source they cannot
    // use.
    if req.cookies_file.is_none()
        && let Some(browser) = req.cookies_from_browser.clone()
        && crate::config::cookies::is_flatpak_browser(&browser)
    {
        let site_key = crate::application::archive::site_account_from_url(&req.url)
            .map(|(s, _)| s)
            .unwrap_or_else(|| "instagram".to_string());
        match crate::config::cookies::capture_chromium(&browser, &[site_key], "scrapmf") {
            Ok((path, _)) => {
                req.cookies_file = Some(path);
                req.cookies_from_browser = None;
            }
            Err(e) => {
                tracing::warn!(error = %e, "cookie capture failed for Flatpak browser");
                req.cookies_from_browser = None;
                return Err(anyhow::anyhow!(
                    "could not read cookies from Flatpak browser '{browser}': {e}. \
                     Export a cookies.txt manually (ElDevoraCucas) and pass --cookies."
                ));
            }
        }
    }

    let mut archive_keys: std::collections::HashSet<String> = Default::default();
    // (our entries JSONL, the store this provider was actually given)
    let mut archive_files: Option<(std::path::PathBuf, std::path::PathBuf)> = None;
    let mut threads_ledger: Option<std::path::PathBuf> = None;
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
            } else if let Some(cache) = archive::cache_path(&site, &account) {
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
    for (i, sub_url) in urls.into_iter().enumerate() {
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
            match run_one_sub_scrape(&req, sub_url, dry_run, hooks.as_deref_mut(), abort) {
                Ok(challenge_failures) => {
                    outcome.success_count += 1;
                    outcome.challenge_failures += challenge_failures;
                    break;
                }
                Err(e) => {
                    let msg = e.to_string();
                    let kind = classify_failure(&msg);
                    // "Not found" with no explanation is the least useful
                    // message scrapmf can print: Instagram returns it for a
                    // profile that does not exist, one that is private and not
                    // followed by the session's account, and one whose session
                    // the site refused outright. It cannot be told apart from
                    // the wording, so say which account was sent instead — that
                    // is what the reader can act on.
                    let msg = if kind == FailureKind::Unknown && is_not_found(&msg) {
                        match session_hint(&req, sub_url, outcome.success_count > 0) {
                            Some(h) => format!("{msg}\n  note: {h}"),
                            None => msg,
                        }
                    } else {
                        msg
                    };
                    if kind == FailureKind::RateLimited
                        && attempt < MAX_RATE_LIMIT_RETRIES
                        && !abort.load(std::sync::atomic::Ordering::Relaxed)
                    {
                        let wait = rate_limit_backoff_secs(attempt);
                        tracing::warn!(
                            url = %sub_url,
                            attempt = attempt + 1,
                            wait_secs = wait,
                            "rate limited; backing off before retry"
                        );
                        if let Some(hooks) = hooks.as_deref_mut() {
                            let f = &mut hooks.on_log;
                            f(&format!(
                                "[rate limited] {sub_url}: site throttled this request \
                                 (HTTP 429); retrying in {wait}s (attempt {}/{})",
                                attempt + 1,
                                MAX_RATE_LIMIT_RETRIES + 1
                            ));
                        }
                        // Sleep in slices so Ctrl+C stays responsive; a single
                        // multi-minute sleep would make the run look hung and
                        // would ignore the abort flag until it finished.
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(wait);
                        loop {
                            if abort.load(std::sync::atomic::Ordering::Relaxed) {
                                break;
                            }
                            let left =
                                deadline.saturating_duration_since(std::time::Instant::now());
                            if left.is_zero() {
                                break;
                            }
                            std::thread::sleep(left.min(std::time::Duration::from_secs(1)));
                        }
                        if abort.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        attempt += 1;
                        continue;
                    }
                    match kind {
                        FailureKind::RateLimited => {
                            // Out of retries: report it as the throttle it is,
                            // not as the privacy verdict gallery-dl guessed.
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
                            tracing::warn!(
                                url = %sub_url,
                                error = %e,
                                "sub-extractor skipped (auth required)"
                            );
                        }
                        FailureKind::Unsupported => {
                            outcome
                                .skipped
                                .push(format!("[unsupported] {sub_url}: {msg}"));
                            tracing::warn!(
                                url = %sub_url,
                                error = %e,
                                "sub-extractor skipped (unsupported URL)"
                            );
                        }
                        FailureKind::Unknown => {
                            outcome.failed.push(format!("{sub_url}: {msg}"));
                            tracing::debug!(url = %sub_url, error = %e, "sub-extractor failed");
                        }
                    }
                    break;
                }
            }
        }
    }
    if outcome.success_count == 0 && outcome.failed.is_empty() && outcome.skipped.is_empty() {
        // No sub-url succeeded and none reported — treat as overall failure
        anyhow::bail!("{}", crate::i18n::t("scraper_all_subextractors_failed"));
    }
    // If at least one succeeded, return outcome even if some failed/skipped
    if outcome.success_count == 0 && !outcome.failed.is_empty() {
        // All failed (no skipped) → propagate error
        let details = outcome.failed.join("; ");
        anyhow::bail!(
            "{}",
            crate::i18n::tf("scraper_scrape_failed", &[("details", &details)])
        );
    }

    // Drain the store the provider actually wrote: keys gallery-dl inserted
    // this run become permanent JSONL entries, and for threads the plugin's
    // ledger is read back the same way. Best-effort — a failure here must not
    // fail the scrape.
    if let Some((entries, store)) = archive_files {
        let drained = if threads_ledger.is_some() {
            crate::application::threads_archive::drain(&store).map_err(anyhow::Error::from)
        } else {
            crate::application::archive::drain_cache(&store)
        };
        match drained {
            Ok(all) => {
                match crate::application::archive::append_entries(&entries, &archive_keys, all) {
                    Ok(n) if n > 0 => {
                        tracing::info!(new_entries = n, "download archive updated");
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "could not append archive entries"),
                }
            }
            Err(e) => {
                if threads_ledger.is_some() {
                    tracing::warn!(error = %e, "could not read the threads ledger");
                } else {
                    tracing::warn!(error = %e, "could not read download archive cache");
                }
            }
        }
    }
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

pub fn is_instagram_posts_pass(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let Some(path) = rest.strip_prefix("instagram.com/") else {
        return false;
    };
    // Drop query string / fragment, then require exactly one path segment
    // (the username), optional trailing slash. Sub-pages like USER/reels/,
    // USER/avatar or stories/USER/ contain '/'.
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let seg = path.trim_end_matches('/');
    !seg.is_empty() && !seg.contains('/')
}

