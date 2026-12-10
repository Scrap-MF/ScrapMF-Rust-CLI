use std::path::PathBuf;

use super::{AUTO_PROFILE_PREFIX, load_profile, now_secs, parse_netscape};

pub fn domains_for_site(site_key: &str) -> &'static [&'static str] {
    crate::sites::registry::domains_for_site(site_key)
}

const SOURCE_PREFIX: &str = "# scrapmf-source: ";

#[derive(Debug, Clone, PartialEq)]
pub struct SourceMeta {
    pub browser: String,
    pub networks: Vec<String>,
}

/// Read embedded origin metadata ("# scrapmf-source: browser=X networks=a,b").
/// None when the profile was created by manual paste/import.
pub fn parse_source_metadata(content: &str) -> Option<SourceMeta> {
    let line = content.lines().find(|l| l.starts_with(SOURCE_PREFIX))?;
    let mut browser = None;
    let mut networks = Vec::new();
    for part in line.strip_prefix(SOURCE_PREFIX)?.split_whitespace() {
        if let Some(v) = part.strip_prefix("browser=") {
            browser = Some(v.to_string());
        } else if let Some(v) = part.strip_prefix("networks=") {
            networks = v.split(',').map(String::from).collect();
        }
    }
    Some(SourceMeta {
        browser: browser?,
        networks,
    })
}

pub fn source_metadata_line(browser: &str, networks: &[String]) -> String {
    format!(
        "{SOURCE_PREFIX}browser={browser} networks={}\n",
        networks.join(",")
    )
}

// ─── Profile CRUD ───────────────────────────────────────────────────────────

/// True when the browser's cookie database was written after `capture`.
///
/// Browsers rotate the session cookie on their own — Instagram refreshed one
/// within the minute while this was being written — and a site then refuses the
/// stale value immediately, which looks exactly like a missing account rather
/// than an outdated session. Comparing against the browser's own database is
/// exact, where a fixed age threshold would only guess.
///
/// Returns false when anything is unresolvable: an unreadable path is not
/// evidence that a capture is current, and neither is it evidence that it is
/// stale. Guessing would either re-capture on every sub-extractor, or never.
pub fn capture_predates_browser(capture: &std::path::Path, channel: &str) -> bool {
    let Some(ch) = crate::browsers::resolve_channel(channel) else {
        return false;
    };
    let db_name = crate::browsers::cookie_db_filename(ch);
    let Some(db) = crate::browsers::find_cookie_db(ch, db_name) else {
        return false;
    };
    let (Ok(cap_meta), Ok(db_meta)) = (std::fs::metadata(capture), std::fs::metadata(&db.path))
    else {
        return false;
    };
    match (cap_meta.modified(), db_meta.modified()) {
        (Ok(cap), Ok(db)) => db > cap,
        _ => false,
    }
}

/// Instagram account that a stored profile belongs to, if it can be told.
///
/// `ds_user_id` is the account's numeric id and is already decrypted in the
/// profile — it was never surfaced. For private content it is the only detail
/// that decides anything: Instagram serves a private profile to a session whose
/// account follows it, so two browsers logged into two accounts behave
/// completely differently and nothing in the interface said which one was in use.
///
/// Returns `None` when the profile has not been captured yet, or holds no
/// Instagram session. Reading it is a local file parse — no keyring round trip,
/// no network.
pub fn instagram_account_hint(profile: &str) -> Option<String> {
    let cookies = load_profile(profile).ok()?;
    cookies
        .iter()
        .find(|c| c.name == "ds_user_id" && c.domain.contains("instagram"))
        .map(|c| c.value.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Instagram account inside an arbitrary Netscape cookie file.
///
/// Takes a path rather than a profile name so a run can name the account it is
/// actually sending, whichever way that session was configured.
pub fn instagram_account_hint_file(path: &std::path::Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let cookies = parse_netscape(&content).ok()?;
    cookies
        .iter()
        .find(|c| c.name == "ds_user_id" && c.domain.contains("instagram"))
        .map(|c| c.value.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Like [`instagram_account_hint`], but for the auto profile a browser channel
/// captures into (`scrapmf-auto-<channel>`).
pub fn instagram_account_for_channel(channel: &str) -> Option<String> {
    // A profile suffix ("brave:Profile 2") is meaningless here: the capture
    // always reads the default profile, so reporting the default's account
    // would name an account that is not the one being used.
    if channel.contains(':') {
        return None;
    }
    instagram_account_hint(&format!("{AUTO_PROFILE_PREFIX}{channel}"))
}

/// `AUTO_PROFILE_PREFIX` plus a channel id, matching what the capture writes.
pub fn auto_profile_name(channel: &str) -> String {
    format!("{AUTO_PROFILE_PREFIX}{channel}")
}

/// Whether a stored profile actually carries cookies for any of `sites`.
///
/// Used to rank stored profiles so the ones that can authenticate a batch come
/// first. Lives here rather than in a flow because every cookie picker needs it.
pub fn has_cookies_for(name: &str, sites: &[String]) -> bool {
    if sites.is_empty() {
        return true;
    }
    let Ok(cookies) = load_profile(name) else {
        return false;
    };
    sites.iter().any(|site| {
        let domains = domains_for_site(site);
        !domains.is_empty()
            && cookies.iter().any(|c| {
                domains
                    .iter()
                    .any(|d| c.domain == *d || c.domain.ends_with(&format!(".{d}")))
            })
    })
}

/// Human summary of a profile: total/expired cookies and domains covered.
/// Domains beyond 2 are collapsed to keep the line within the menu width.
pub fn profile_summary(name: &str) -> Result<String, String> {
    let cookies = load_profile(name)?;
    let now = now_secs();
    let total = cookies.len();
    let expired = cookies
        .iter()
        .filter(|c| c.expires != 0 && c.expires <= now)
        .count();
    let mut domains: Vec<&str> = cookies.iter().map(|c| c.domain.as_str()).collect();
    domains.sort_unstable();
    domains.dedup();
    let domains_str = if domains.len() <= 2 {
        domains.join(", ")
    } else {
        format!("{}, +{} more", domains[..2].join(", "), domains.len() - 2)
    };
    Ok(format!(
        "{total} cookie(s), {expired} expired — domains: {domains_str}"
    ))
}
