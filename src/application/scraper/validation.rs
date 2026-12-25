//! Input validation shared by commands, tasks and application services.
use crate::error::ScrapmfError;
use url::Url;

pub fn validate_url(raw: &str) -> Result<Url, ScrapmfError> {
    let value = raw.trim();
    if value.is_empty() || value.len() > 2048 {
        return Err(ScrapmfError::InvalidUrl {
            url: format!(
                "URL must contain 1..=2048 bytes: {}",
                value.chars().take(50).collect::<String>()
            ),
        });
    }
    let url = Url::parse(value).map_err(|_| ScrapmfError::InvalidUrl { url: value.into() })?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(url)
    } else {
        Err(ScrapmfError::InvalidUrl {
            url: format!("unsupported scheme '{}': {value}", url.scheme()),
        })
    }
}

const ALLOW_LIST: &[&str] = &[
    "--proxy",
    "--user-agent",
    "--sleep",
    "--sleep-request",
    "--sleep-429",
    "--limit-rate",
    "--restrict-filenames",
    "--get-urls",
    "--photos-only",
    "--videos-only",
    "--only-stories",
    "--stories-only",
    "--profile-pic-only",
    "--archive",
    "--retries",
    "--http-timeout",
    "--force-ipv4",
];

/// Parse flags and their arity, not just a list of independent strings.
pub fn validate_extra_args(args: &[String]) -> anyhow::Result<()> {
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg.contains([';', '|', '&', '$', '>', '<', '`']) {
            anyhow::bail!(
                "{}",
                crate::i18n::tf("scraper_extra_args_forbidden_chars", &[("arg", arg)])
            );
        }
        if arg == "--exec" || arg.starts_with("--exec=") {
            anyhow::bail!("{}", crate::i18n::t("scraper_extra_args_exec_forbidden"));
        }
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value)));
        anyhow::ensure!(
            !matches!(flag, "--cookies" | "--cookies-from-browser"),
            "{flag} cannot be set in extra_args: use the managed session selection instead"
        );
        anyhow::ensure!(
            ALLOW_LIST.contains(&flag),
            "{}",
            crate::i18n::tf(
                "scraper_extra_args_forbidden_flag",
                &[("arg", arg), ("allowed", &ALLOW_LIST.join(", "))]
            )
        );
        let takes_value = !matches!(
            flag,
            "--get-urls"
                | "--photos-only"
                | "--videos-only"
                | "--only-stories"
                | "--stories-only"
                | "--profile-pic-only"
                | "--archive"
                | "--force-ipv4"
        );
        if takes_value {
            let value = match inline {
                Some(value) => value,
                None => {
                    index += 1;
                    args.get(index)
                        .map(String::as_str)
                        .ok_or_else(|| anyhow::anyhow!("missing value for {flag}"))?
                }
            };
            anyhow::ensure!(
                !value.is_empty() && !value.starts_with('-'),
                "invalid value for {flag}"
            );
            anyhow::ensure!(
                !value.contains([';', '|', '&', '$', '>', '<', '`']),
                "forbidden characters in argument value"
            );
        } else {
            anyhow::ensure!(inline.is_none(), "{flag} does not accept a value");
        }
        index += 1;
    }
    Ok(())
}

/// System directory trees that must never be used as scrape output.
/// Matched as component-prefixes, so `/etc` also rejects `/etc/anything`.
/// `/opt` is deliberately NOT protected (legitimate content location).
const PROTECTED_ROOTS: &[&str] = &[
    "/", "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/proc", "/root", "/run",
    "/sbin", "/sys", "/usr", "/var",
];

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_long_urls_do_not_panic() {
        assert!(validate_url(&format!("https://example.com/{}", "€".repeat(1000))).is_err());
    }

    #[test]
    fn rejects_short_flags_and_destination_overrides() {
        for args in [
            vec!["-o", "output=x"],
            vec!["-c", "file"],
            vec!["--destination", "/etc"],
            vec!["--sleep", "--exec"],
        ] {
            assert!(
                validate_extra_args(&args.into_iter().map(String::from).collect::<Vec<_>>())
                    .is_err()
            );
        }
    }
}
