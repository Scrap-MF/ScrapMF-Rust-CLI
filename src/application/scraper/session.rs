//! Platform-specific browser resolution with private per-run cookie snapshots.
use super::ScrapeRequest;

pub(super) fn needs_capture(windows: bool, flatpak: bool, family: &str) -> bool {
    flatpak || (windows && family != "firefox")
}

/// Keep the returned directory alive until all backend processes have finished.
pub(super) fn prepare_browser_session(
    req: &mut ScrapeRequest,
    abort: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<Option<tempfile::TempDir>> {
    if req.cookies_file.is_some() {
        req.cookies_from_browser = None;
        return Ok(None);
    }
    let Some(browser) = req.cookies_from_browser.as_deref() else {
        return Ok(None);
    };
    let family = browser.split(':').next().unwrap_or(browser);
    let flatpak = crate::config::cookies::is_flatpak_browser(family);
    let native = !browser.contains(':')
        && crate::sites::registry::find_by_url(&req.url).is_some()
        && crate::browsers::resolve_channel(browser).is_some();
    if !native && !needs_capture(cfg!(windows), flatpak, family) {
        return Ok(None);
    }
    anyhow::ensure!(
        !browser.contains(':'),
        "automatic capture of explicit browser profiles is unavailable; use --cookies instead"
    );
    let mut networks: Vec<String> = std::iter::once(&req.url)
        .chain(&req.extra_urls)
        .filter_map(|url| crate::sites::registry::find_by_url(url).map(|site| site.id.to_string()))
        .collect();
    networks.sort();
    networks.dedup();
    anyhow::ensure!(
        !networks.is_empty(),
        "cannot determine cookie domains for browser capture; use --cookies"
    );
    let work = tempfile::TempDir::new()?;
    let name = format!(
        "{}{}-{}",
        crate::config::cookies::AUTO_PROFILE_PREFIX,
        std::process::id(),
        work.path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    let captured = if family == "firefox" {
        crate::config::cookies::capture_firefox_with_cancel(&networks, &name, abort)
    } else {
        crate::config::cookies::capture_chromium(browser, &networks, &name)
    }
    .map_err(|error| {
        if abort.load(std::sync::atomic::Ordering::Relaxed) {
            crate::error::ScrapmfError::Aborted.into()
        } else {
            anyhow::Error::msg(error)
        }
    })?;
    let destination = work.path().join("cookies.txt");
    // Copy rather than rename: the config and temp directories may be on
    // different filesystems. Both directories are private before any write.
    let copy = std::fs::copy(&captured.0, &destination);
    std::fs::remove_file(captured.0)?;
    copy?;
    crate::config::restrict_perms(&destination, false);
    req.cookies_file = Some(destination);
    req.cookies_from_browser = None;
    Ok(Some(work))
}

/// Translate a browser selection into the exact spec gallery-dl reads directly.
pub(super) fn resolve_cookie_browser(req: &mut ScrapeRequest) {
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

pub(super) fn gallery_dl_cookie_spec(browser: &str) -> Option<String> {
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

fn gallery_dl_cookie_spec_uncached(browser: &str) -> Option<String> {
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
            None => name.to_string(),
        },
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn firefox_on_windows_does_not_require_chromium_capture() {
        assert!(!super::needs_capture(true, false, "firefox"));
        assert!(super::needs_capture(true, false, "chrome"));
        assert!(super::needs_capture(false, true, "brave-origin"));
        assert!(!super::needs_capture(false, false, "brave"));
    }
}
