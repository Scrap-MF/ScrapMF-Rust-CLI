//! Session precedence with strict named-profile references.
use crate::domain::SessionSelection;
use std::path::PathBuf;

pub(crate) fn site_session(
    site: Option<&crate::config::Site>,
    global_browser: Option<String>,
) -> SessionSelection {
    if let Some(name) = site.and_then(|s| s.cookie_profile.as_ref()) {
        SessionSelection::Profile(name.clone())
    } else if let Some(file) = site.and_then(|s| s.cookies.as_ref()) {
        SessionSelection::File(file.clone())
    } else if let Some(browser) =
        global_browser.or_else(|| site.and_then(|s| s.cookies_from_browser.clone()))
    {
        SessionSelection::Browser(browser)
    } else {
        SessionSelection::Anonymous
    }
}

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
    let selected = cookie_profile
        .map(|name| SessionSelection::Profile(name.to_owned()))
        .unwrap_or_else(|| site_session(site_cfg, global_browser));
    match selected {
        SessionSelection::Profile(name) => {
            let path = super::profile_path(&name)
                .ok_or_else(|| anyhow::anyhow!("cookie profile '{name}' is unavailable"))?;
            let content = std::fs::read_to_string(&path)
                .map_err(|error| anyhow::anyhow!("cannot read cookie profile '{name}': {error}"))?;
            super::parse_netscape(&content)
                .map_err(|error| anyhow::anyhow!("invalid cookie profile '{name}': {error}"))?;
            Ok((Some(path), None))
        }
        SessionSelection::File(file) => Ok((Some(file), None)),
        SessionSelection::Browser(browser) => Ok((None, Some(browser))),
        SessionSelection::Anonymous => Ok((None, None)),
        SessionSelection::Inherit => anyhow::bail!("unresolved session"),
    }
}
