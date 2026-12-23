//! Instagram ID → username resolver for quick scrape.
//! Only for `site == "instagram"`. Accepts numeric ID (7-19 digits) and
//! returns the canonical `username` via the private IG API using the same
//! cookies the site is configured with (file or browser). No ID is ever
//! logged or persisted; only the resolved username is used for paths.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// True if `raw` looks like a numeric Instagram user ID (only digits, 7-19
/// chars after trimming `@`/`id:`). Usernames contain letters or `.`/`_`.
pub fn is_id_like(raw: &str) -> bool {
    let t = raw
        .trim()
        .trim_start_matches('@')
        .trim_start_matches("id:")
        .trim();
    if t.is_empty() || t.len() < 7 || t.len() > 19 {
        return false;
    }
    t.chars().all(|c| c.is_ascii_digit())
}

/// Normalize raw input: trim, strip leading `@`/`id:`.
pub fn normalize_id(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('@')
        .trim_start_matches("id:")
        .trim()
        .to_string()
}

/// Resolve `id` → `username` for Instagram.
pub fn resolve_instagram_username(
    id: &str,
    cookies_file: Option<&Path>,
    cookies_browser: Option<&str>,
) -> Result<String> {
    let id = normalize_id(id);
    if !is_id_like(&id) {
        anyhow::bail!("not an ID-like value");
    }
    let url = format!("https://www.instagram.com/{id}/");
    let guard_req = crate::application::scraper::ScrapeRequest {
        url: url.clone(),
        cookies_file: cookies_file.map(Path::to_path_buf),
        cookies_from_browser: cookies_browser.map(str::to_string),
        ..Default::default()
    };
    let captured = cookies_browser
        .filter(|_| cookies_file.is_none())
        .map(|browser| capture_browser(browser, "instagram"))
        .transpose()?;
    let snapshot = captured.as_ref().map(|c| c.path.as_path());
    let guards = crate::application::scraper::guard::SessionGuards::acquire(&guard_req, snapshot)?;
    let result = resolve_with_session(&id, cookies_file.or(snapshot));
    if let Err(error) = &result {
        let kind = crate::application::scraper::classify_failure(&error.to_string());
        if kind.stops_run() {
            guards.block(&url, kind, &error.to_string())?;
        }
    }
    result
}

fn resolve_with_session(id: &str, cookies_file: Option<&Path>) -> Result<String> {
    match resolve_via_ig_api(id, cookies_file) {
        Ok(username) => return Ok(username),
        Err(error)
            if crate::application::scraper::classify_failure(&error.to_string()).stops_run()
                || error.to_string().contains("401 Unauthorized")
                || error.to_string().contains("site restriction") =>
        {
            return Err(error);
        }
        Err(_) => {}
    }
    resolve_via_gallery_dl(id, cookies_file)
}

// Only this owner may remove a captured profile. User-supplied paths never
// enter this type, regardless of their name or location.
pub(super) struct CapturedCookies {
    pub(super) path: PathBuf,
    _unique: tempfile::TempDir,
}

impl Drop for CapturedCookies {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(super) fn capture_browser(browser: &str, site: &str) -> Result<CapturedCookies> {
    anyhow::ensure!(
        !browser.contains(':'),
        "automatic capture of explicit browser profiles is unavailable; use a cookies file instead"
    );
    let channel = crate::browsers::resolve_channel(browser)
        .ok_or_else(|| anyhow::anyhow!("unsupported browser; use a cookies file instead"))?;
    let unique = tempfile::TempDir::new().context("create resolver cookie scope")?;
    let name = format!(
        "{}resolver-{}",
        crate::config::cookies::AUTO_PROFILE_PREFIX,
        unique
            .path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    let path = crate::config::cookies::profile_path(&name)
        .context("cannot determine resolver cookie path")?;
    anyhow::ensure!(!path.exists(), "resolver cookie path already exists");
    // Own the generated path before capture, so an error also removes any
    // partially completed snapshot. The random name is never a user profile.
    let captured = CapturedCookies {
        path,
        _unique: unique,
    };
    let sites = [site.to_string()];
    let result = if channel.id == "firefox" {
        crate::config::cookies::capture_firefox(&sites, &name)
    } else {
        crate::config::cookies::capture_chromium(channel.id, &sites, &name)
    };
    result.map_err(anyhow::Error::msg).with_context(|| {
        format!(
            "cannot capture cookies from {}; use a cookies file instead",
            channel.id
        )
    })?;
    Ok(captured)
}

fn resolve_via_ig_api(id: &str, cookies_file: Option<&Path>) -> Result<String> {
    if which::which("curl").is_err() {
        anyhow::bail!("curl not found");
    }
    // Extract csrftoken for X-CSRFToken header if we have a Netscape file
    let csrf_token = cookies_file
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|content| {
            for line in content.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') && !line.starts_with("#HttpOnly_") {
                    continue;
                }
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() == 7 && cols[5] == "csrftoken" {
                    return Some(cols[6].to_string());
                }
            }
            None
        });

    let mut result: Option<String> = None;
    for base in [
        format!("https://i.instagram.com/api/v1/users/{id}/info/"),
        format!("https://www.instagram.com/api/v1/users/{id}/info/"),
    ] {
        let mut cmd = std::process::Command::new("curl");
        cmd.arg("-q")
            .arg("-s")
            .arg("-w")
            .arg("\nRetry-After: %header{retry-after}\n%{http_code}")
            .arg("--max-time")
            .arg("12")
            .arg("-H")
            .arg("User-Agent: Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36")
            .arg("-H")
            .arg("X-IG-App-ID: 936619743392459")
            .arg("-H")
            .arg("Accept: application/json")
            .arg("-H")
            .arg("Referer: https://www.instagram.com/")
            .arg("-H")
            .arg("X-Requested-With: XMLHttpRequest");
        if let Some(ref t) = csrf_token {
            cmd.arg("-H").arg(format!("X-CSRFToken: {t}"));
        }
        cmd.arg(&base);
        if let Some(p) = cookies_file {
            cmd.arg("--cookie").arg(p);
        }
        let out = match crate::process::Executor::capture_command(&mut cmd) {
            Ok(o) => o,
            Err(_) => continue,
        };
        if !out.status.success() {
            continue;
        }
        let response = String::from_utf8_lossy(&out.stdout);
        // `curl` normally exits 0 on HTTP 429/403; preserve the HTTP status
        // instead of trying the second API host and then gallery-dl.
        let (text, status) = match response.rsplit_once('\n') {
            Some((body, status))
                if status.len() == 3 && status.bytes().all(|b| b.is_ascii_digit()) =>
            {
                (body, Some(status))
            }
            _ => (response.as_ref(), None),
        };
        let (text, retry) = text.rsplit_once("\nRetry-After: ").unwrap_or((text, ""));
        let hint = if retry.is_empty() {
            String::new()
        } else {
            format!("; Retry-After: {retry}")
        };
        match status {
            Some("429") => {
                anyhow::bail!("HTTP Error 429: Too Many Requests resolving Instagram ID{hint}")
            }
            Some("403") => anyhow::bail!("403 Forbidden resolving Instagram ID{hint}"),
            Some("401") => anyhow::bail!("401 Unauthorized resolving Instagram ID{hint}"),
            Some("503") if !hint.is_empty() => anyhow::bail!("HTTP Error 503{hint}"),
            _ => {}
        }
        let kind = crate::application::scraper::classify_failure(text);
        if kind.stops_run() {
            use crate::application::scraper::FailureKind;
            let marker = match kind {
                FailureKind::RateLimited => "HTTP Error 429",
                FailureKind::Unauthorized => "login_required",
                FailureKind::AccessDenied => "403 Forbidden",
                FailureKind::ChallengeRequired => "challenge_required",
                FailureKind::AccountRestricted => "checkpoint_required",
                _ => unreachable!("only restricted errors reach this branch"),
            };
            anyhow::bail!("{marker}: site restriction while resolving Instagram ID");
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
            if let Some(u) = v
                .get("user")
                .and_then(|u| u.get("username"))
                .and_then(|s| s.as_str())
            {
                result = Some(u.to_string());
                break;
            }
            if let Some(u) = v.get("username").and_then(|s| s.as_str()) {
                result = Some(u.to_string());
                break;
            }
            if let Some(u) = v
                .get("data")
                .and_then(|d| d.get("user"))
                .and_then(|u| u.get("username"))
                .and_then(|s| s.as_str())
            {
                result = Some(u.to_string());
                break;
            }
        }
    }
    if let Some(u) = result {
        return Ok(u);
    }
    anyhow::bail!("username not found in API response");
}

#[allow(clippy::collapsible_if)]
fn resolve_via_gallery_dl(id: &str, cookies_file: Option<&Path>) -> Result<String> {
    let exe = crate::application::backend::gallery_dl_executable()
        .context("gallery-dl not available for resolver")?;
    let url = format!("https://www.instagram.com/{id}/");
    let mut args: Vec<std::ffi::OsString> = vec![
        "--config-ignore".into(),
        "--retries".into(),
        "0".into(),
        "-K".into(),
    ];
    if let Some(f) = cookies_file {
        args.push(std::ffi::OsString::from("--cookies"));
        args.push(f.as_os_str().to_owned());
    }
    args.push(std::ffi::OsString::from(url));
    let exe = crate::providers::gallery_dl::guarded_command(exe, &mut args, false)?;
    let out = crate::process::Executor::run_capturing(&exe.to_string_lossy(), &args)
        .context("gallery-dl -K failed")?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if crate::application::scraper::classify_failure(&stderr).stops_run() {
        anyhow::bail!("site restriction resolving Instagram ID: {stderr}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines();
    while let Some(line) = lines.next() {
        if line.trim() == "username" {
            if let Some(val) = lines.next() {
                let v = val.trim();
                if !v.is_empty()
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
                {
                    return Ok(v.to_string());
                }
            }
        }
        if line.contains("\"username\"") {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                if let Some(u) = v.get("username").and_then(|s| s.as_str()) {
                    return Ok(u.to_string());
                }
            }
            if let Some(start) = line.find("\"username\"") {
                let rest = &line[start..];
                if let Some(colon) = rest.find(':') {
                    let after = rest[colon + 1..].trim().trim_start_matches('"');
                    let end = after.find('"').unwrap_or(after.len());
                    let candidate = &after[..end];
                    if !candidate.is_empty() {
                        return Ok(candidate.to_string());
                    }
                }
            }
        }
    }
    anyhow::bail!("could not resolve ID via gallery-dl");
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{is_id_like, normalize_id};

    #[test]
    fn detects_id_like() {
        assert!(is_id_like("1234567890"));
        assert!(is_id_like("  1234567  "));
        assert!(is_id_like("@1234567890"));
        assert!(is_id_like("id:1234567890"));
        assert!(!is_id_like("someuser"));
        assert!(!is_id_like("user.name_123"));
        assert!(!is_id_like("12345"));
        assert!(!is_id_like("abc123456"));
    }

    #[test]
    fn normalizes() {
        assert_eq!(normalize_id("@id:1234567890"), "1234567890");
        assert_eq!(normalize_id("  1234567890  "), "1234567890");
    }
}
