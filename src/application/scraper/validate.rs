use url::Url;

use crate::error::ScrapmfError;

/// Validate URL: trim, length ≤2048, Url::parse, allow only http/https.
pub fn validate_url(raw: &str) -> Result<Url, ScrapmfError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(ScrapmfError::InvalidUrl {
            url: "URL is empty".to_string(),
        });
    }
    if s.len() > 2048 {
        return Err(ScrapmfError::InvalidUrl {
            url: format!(
                "URL too long ({} > 2048): {}",
                s.len(),
                &s[..s.len().min(50)]
            ),
        });
    }
    let url = Url::parse(s).map_err(|_| ScrapmfError::InvalidUrl { url: s.to_string() })?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => Err(ScrapmfError::InvalidUrl {
            url: format!("unsupported scheme '{}': {}", other, s),
        }),
    }
}

/// Validate output path: reject empty, protected system trees (including any
/// path inside them), and ParentDir `..`.
pub fn validate_output_path(path: &std::path::Path) -> anyhow::Result<()> {
    use std::path::{Component, Path};
    if path.as_os_str().is_empty() {
        anyhow::bail!("{}", crate::i18n::t("scraper_output_path_empty"));
    }
    // Expanded through the shared helper, not an inline copy: validating the
    // raw string would let `$HOME/etc` pass the `/etc` protection below, since
    // the literal string never starts with a protected root.
    let expanded = crate::util::expand_tilde(path);
    // Prefix match on components: `/etc` protects `/etc/passwd_backup` too.
    // The bare filesystem root `/` is special-cased: it only rejects the root
    // itself, since every absolute path technically starts with it.
    for root in PROTECTED_ROOTS {
        let protected = if *root == "/" {
            expanded == Path::new("/")
        } else {
            expanded.starts_with(root)
        };
        if protected {
            anyhow::bail!(
                "{}",
                crate::i18n::tf(
                    "scraper_output_path_protected",
                    &[("path", &path.display().to_string()), ("root", root)],
                )
            );
        }
    }
    if expanded
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        anyhow::bail!(
            "output path '{}' contains '..' (directory traversal not allowed)",
            path.display()
        );
    }
    // Resolve symlinks (best-effort) so a path that escapes via a symlink to a
    // protected root is still rejected. Canonicalize the path if it exists, or
    // its nearest existing ancestor otherwise.
    let to_check = if expanded.exists() {
        std::fs::canonicalize(&expanded).unwrap_or_else(|_| expanded.clone())
    } else {
        // Walk up to find an existing ancestor to canonicalize.
        let mut cur = expanded.clone();
        while !cur.exists() {
            match cur.parent() {
                Some(p) => cur = p.to_path_buf(),
                None => break,
            }
        }
        if cur.exists() {
            let canon = std::fs::canonicalize(&cur).unwrap_or_else(|_| cur.clone());
            // Re-append the non-existing tail.
            let tail = expanded.strip_prefix(&cur).unwrap_or(&expanded);
            canon.join(tail)
        } else {
            expanded.clone()
        }
    };
    for root in PROTECTED_ROOTS {
        let protected = if *root == "/" {
            to_check == std::path::Path::new("/")
        } else {
            to_check.starts_with(root)
        };
        if protected {
            anyhow::bail!(
                "{}",
                crate::i18n::tf(
                    "scraper_output_path_protected",
                    &[("path", &path.display().to_string()), ("root", root)],
                )
            );
        }
    }
    Ok(())
}

pub fn validate_extra_args(args: &[String]) -> anyhow::Result<()> {
    for arg in args {
        if arg.contains([';', '|', '&', '$', '>', '<', '`']) {
            anyhow::bail!(
                "{}",
                crate::i18n::tf("scraper_extra_args_forbidden_chars", &[("arg", arg)])
            );
        }
        if arg == "--exec" || arg.starts_with("--exec=") {
            anyhow::bail!("{}", crate::i18n::t("scraper_extra_args_exec_forbidden"));
        }
        if arg.starts_with("--") {
            let allowed = ALLOW_LIST
                .iter()
                .any(|allow| arg == *allow || arg.starts_with(&format!("{allow}=")));
            if !allowed {
                anyhow::bail!(
                    "{}",
                    crate::i18n::tf(
                        "scraper_extra_args_forbidden_flag",
                        &[("arg", arg), ("allowed", &ALLOW_LIST.join(", "))],
                    )
                );
            }
        }
    }
    Ok(())
}

pub fn validate_cookies_file(path: &std::path::Path) -> anyhow::Result<()> {
    if !path.is_file() {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_cookies_file_not_found",
                &[("path", &path.display().to_string())]
            )
        );
    }
    // Cookies files are credentials: tighten permissions to owner-only on Unix
    // (best-effort) so a world-readable cookies.txt is not left behind.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    let md = std::fs::metadata(path)?;
    if md.len() == 0 {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_cookies_file_empty",
                &[("path", &path.display().to_string())]
            )
        );
    }
    Ok(())
}

pub fn validate_cookies_browser(browser: &str) -> anyhow::Result<()> {
    let id = browser.split(':').next().unwrap_or(browser);
    // Derived from CHANNELS so a channel that exists can be requested. This
    // used to be a second hand-written list, which silently omitted every
    // Brave variant (`brave-origin`, `brave-beta`, …) — they were in
    // CHANNELS and readable by the capture path, but no request could name
    // them, so a user whose session lives in Brave Origin could only ask for
    // Brave-Browser and got the wrong profile. `whale` was listed here with
    // no channel behind it and no reader for it; it was dead weight.
    let allowed: Vec<&str> = crate::browsers::CHANNELS.iter().map(|c| c.id).collect();
    if !allowed.contains(&id) {
        anyhow::bail!(
            "{}",
            crate::i18n::tf(
                "scraper_unsupported_browser",
                &[("id", id), ("allowed", &allowed.join(", "))],
            )
        );
    }
    Ok(())
}

/// True when a gallery-dl stderr line reports a post whose rehydration data
/// could NOT be retrieved after exhausting all attempts — e.g.
/// `@user: Failed to retrieve rehydration data (10/10)`.
/// That post is lost for this run; the usual cause is an expired/flagged
/// browser session being JavaScript-challenged on every request.

/// System directory trees that must never be used as scrape output.
/// Matched as component-prefixes, so `/etc` also rejects `/etc/anything`.
/// `/opt` is deliberately NOT protected (legitimate content location).
const PROTECTED_ROOTS: &[&str] = &[
    "/", "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/proc", "/root", "/run",
    "/sbin", "/sys", "/usr", "/var",
];

/// Validate output path: reject empty, protected system trees (including any
/// path inside them), and ParentDir `..`.

const ALLOW_LIST: &[&str] = &[
    "--proxy",
    "--user-agent",
    "--sleep",
    "--sleep-request",
    "--sleep-429",
    "--limit-rate",
    "--cookies",
    "--cookies-from-browser",
    "--restrict-filenames",
    "--destination",
    "--get-urls",
    "--photos-only",
    "--videos-only",
    "--only-stories",
    "--profile-pic-only",
    "--get-urls",
    "--archive",
    // Download robustness (flaky CDNs, large videos): retry/timeout tuning
    "--retries",
    "--http-timeout",
    "--force-ipv4",
];
