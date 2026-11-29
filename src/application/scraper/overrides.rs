use super::ScrapeRequest;

/// Per-sub-url overrides applied right before building argv.
///
/// Instagram dedup (always on): scope a post-filter to the
/// `instagram.posts` sub-extractor only. Posts carrying metadata
/// `type == "reel"` are skipped here; they download exactly once, from the
/// dedicated `/USER/reels/` pass. The filter is scoped per-subcategory so a
/// queued dispatch inside the same run cannot suppress the other extractors,
/// and missing `type` (e.g. GraphQL path) evaluates to keep — fail-open: worst
/// case is a duplicate download, never lost content.
pub(crate) fn apply_sub_url_overrides(req: &mut ScrapeRequest, url: &str) {
    if super::is_instagram_posts_pass(url) {
        req.extra_extractor_opts.push((
            "extractor.instagram.posts.post-filter".to_string(),
            "type != 'reel'".to_string(),
        ));
    }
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
/// exactly the database scrapmf selected. No cookies are captured, filtered or
/// written — gallery-dl loads the browser session directly and filters per
/// request, which works for every extractor rather than one site.
///
/// A `browser:profile` request keeps the user's profile untouched; only the
/// family name is translated. An unknown browser is left as-is: validation
/// already rejected it, and rewriting it would only hide the mistake.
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
/// exactly the database scrapmf selected. No cookies are captured, filtered or
/// written — gallery-dl loads the browser session directly and filters per
/// request, which works for every extractor rather than one site.
///
/// A `browser:profile` request keeps the user's profile untouched; only the
/// family name is translated. An unknown browser is left as-is: validation
/// already rejected it, and rewriting it would only hide the mistake.
pub(crate) fn resolve_cookie_browser(req: &mut ScrapeRequest) {
    if req.cookies_file.is_some() {
        return;
    }
    let Some(browser) = req.cookies_from_browser.clone() else {
        return;
    };
    let Some(spec) = gallery_dl_cookie_spec(&browser) else {
        return;
    };
    if spec != browser {
        tracing::debug!(from = %browser, to = %spec, "gallery-dl cookie browser spec");
    }
    req.cookies_from_browser = Some(spec);
}

/// Translate `browser[:profile]` into `family[:profile-or-resolved-dir]`.
pub(crate) fn gallery_dl_cookie_spec(browser: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
    if let Ok(guard) = CACHE.lock()
        && let Some(map) = guard.as_ref()
        && let Some(v) = map.get(browser)
    {
        return v.clone();
    }
    let result = gallery_dl_cookie_spec_uncached(browser);
    if let Ok(mut guard) = CACHE.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        map.insert(browser.to_string(), result.clone());
    }
    result
}

pub(crate) fn gallery_dl_cookie_spec_uncached(browser: &str) -> Option<String> {
    let (label, profile) = match browser.split_once(':') {
        Some((label, profile)) => (label, Some(profile)),
        None => (browser, None),
    };
    let ch = crate::browsers::resolve_channel(label)?;
    let name = crate::browsers::gallery_dl_browser_name(ch)?;
    if let Some(profile) = profile {
        return Some(format!("{name}:{profile}"));
    }
    let db = crate::browsers::find_cookie_db(ch, crate::browsers::cookie_db_filename(ch));
    // The database's parent is the profile directory (or the channel root for
    // Opera, which keeps its database at the root). gallery-dl accepts either:
    // it looks for the database directly under the path it is given.
    // Chromium recently stores the database under a `Network` subdirectory, so
    // step up one level there; otherwise gallery-dl cannot find `Local State`.
    Some(
        match db.and_then(|db| {
            let parent = db.path.parent()?;
            let profile_dir = if parent.file_name().map(|n| n == "Network").unwrap_or(false) {
                parent.parent()?
            } else {
                parent
            };
            Some(profile_dir.display().to_string())
        }) {
            Some(dir) => format!("{name}:{dir}"),
            // Nothing found on disk: let gallery-dl use its own roots. The family
            // name alone still beats a channel id it rejects.
            None => name.to_string(),
        },
    )
}
