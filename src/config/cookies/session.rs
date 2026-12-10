//! Legacy tuple-based session resolver. Saved tasks use strict application
//! resolution instead; explicit CLI sources remain exclusive.
use std::path::PathBuf;

pub fn resolve_session(
    cookie_profile: Option<&str>,
    cookies_file: Option<PathBuf>,
    cookies_browser: Option<String>,
    global_browser: Option<String>,
    site_cfg: Option<&crate::config::Site>,
) -> (Option<PathBuf>, Option<String>) {
    if let Some(file) = cookies_file {
        return (Some(file), None);
    }
    if let Some(browser) = cookies_browser {
        return (None, Some(browser));
    }
    if let Some(name) = cookie_profile {
        if let Some(path) = super::profile_path(name).filter(|path| path.is_file()) {
            return (Some(path), None);
        }
        tracing::warn!("named cookie profile unavailable; using legacy session defaults");
    }
    if let Some(file) = site_cfg.and_then(|site| site.cookies.clone()) {
        return (Some(file), None);
    }
    let browser =
        global_browser.or_else(|| site_cfg.and_then(|site| site.cookies_from_browser.clone()));
    (None, browser)
}
