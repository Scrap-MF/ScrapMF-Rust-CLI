//! Session precedence with strict named-profile references.
use std::path::PathBuf;

pub fn resolve_session(
    cookie_profile: Option<&str>,
    cookies_file: Option<PathBuf>,
    cookies_browser: Option<String>,
    global_browser: Option<String>,
    site_cfg: Option<&crate::config::Site>,
) -> anyhow::Result<(Option<PathBuf>, Option<String>)> {
    if let Some(file) = cookies_file {
        return Ok((Some(file), None));
    }
    if let Some(browser) = cookies_browser {
        return Ok((None, Some(browser)));
    }
    if let Some(name) = cookie_profile {
        let path = super::profile_path(name)
            .ok_or_else(|| anyhow::anyhow!("cookie profile '{name}' is unavailable"))?;
        let content = std::fs::read_to_string(&path)
            .map_err(|error| anyhow::anyhow!("cannot read cookie profile '{name}': {error}"))?;
        super::parse_netscape(&content)
            .map_err(|error| anyhow::anyhow!("invalid cookie profile '{name}': {error}"))?;
        return Ok((Some(path), None));
    }
    if let Some(file) = site_cfg.and_then(|site| site.cookies.clone()) {
        return Ok((Some(file), None));
    }
    let browser =
        global_browser.or_else(|| site_cfg.and_then(|site| site.cookies_from_browser.clone()));
    Ok((None, browser))
}
