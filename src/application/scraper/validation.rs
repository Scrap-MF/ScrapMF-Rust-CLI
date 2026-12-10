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
    "--cookies",
    "--cookies-from-browser",
    "--restrict-filenames",
    "--get-urls",
    "--photos-only",
    "--videos-only",
    "--only-stories",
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
