use std::ffi::OsString;
use std::path::PathBuf;

use super::{Provider, ScrapeRequest};

/// Provider for TikTok via the `tikstractormf` Python package.
pub struct Tikstractormf;

impl Tikstractormf {
    pub fn binary() -> anyhow::Result<PathBuf> {
        crate::plugins::resolve_tiktok_binary()
    }
}

impl Provider for Tikstractormf {
    fn name(&self) -> &str {
        "tikstractormf"
    }

    fn is_available(&self) -> bool {
        crate::plugins::tiktok_enabled() && Self::binary().is_ok()
    }

    fn version(&self) -> anyhow::Result<String> {
        let bin = Self::binary()?;
        let out = crate::process::Executor::run_capturing(
            &bin.to_string_lossy(),
            &[OsString::from("--version")],
        )?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn build_args(&self, req: &ScrapeRequest) -> anyhow::Result<Vec<OsString>> {
        let mut args = Vec::with_capacity(16);

        if let Some(ref file) = req.cookies_file {
            args.push(OsString::from("--cookies"));
            args.push(file.as_os_str().to_owned());
        }
        // Flatpak browsers cannot be read by browser-cookie3 (the plugin's
        // --cookies-from-browser): their runtime Python is not visible to the
        // host. scrapmf captures their cookies into a file upstream and clears
        // cookies_from_browser, so only forward this when it is NOT a Flatpak.
        if let Some(ref browser) = req.cookies_from_browser
            && !crate::config::cookies::is_flatpak_browser(browser)
        {
            args.push(OsString::from("--cookies-from-browser"));
            args.push(OsString::from(browser));
        }

        if req.profile_pic_only {
            args.push(OsString::from("--profile-pic-only"));
        }

        // Stories URL → only stories.
        if req.url.contains("/stories") {
            args.push(OsString::from("--stories-only"));
        }

        if req.archive.is_some() && !req.no_archive {
            args.push(OsString::from("--archive"));
        }

        if let Some(ref rl) = req.rate_limit {
            if let Some(ref s) = rl.sleep
                && let Some(ms) = parse_sleep_to_ms(s)
            {
                args.push(OsString::from("--cooldown"));
                args.push(OsString::from(ms.to_string()));
            }
            if let Some(ref sr) = rl.sleep_request
                && let Some(ms) = parse_sleep_to_ms(sr)
            {
                let rps = if ms > 0 { 1000.0 / ms as f64 } else { 0.5 };
                args.push(OsString::from("--rps"));
                args.push(OsString::from(format!("{rps:.2}")));
            }
            if let Some(s429) = rl.sleep_429 {
                let ms = s429 as u64 * 1000;
                args.push(OsString::from("--batch-cooldown"));
                args.push(OsString::from(ms.to_string()));
            }
        }

        if let Some(out) = &req.output {
            let expanded = crate::config::expand_output_dir(out);
            args.push(OsString::from("--dest"));
            args.push(expanded.as_os_str().to_owned());
        }

        // Templates: resolve {scrapmf_root}.
        let resolved_root = req
            .profile_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| {
                crate::application::archive::site_account_from_url(&req.url).map(|(_, a)| a)
            });

        if let Some(ref tmpl) = req.filename_template {
            args.push(OsString::from("--filename-template"));
            args.push(OsString::from(tmpl));
        }
        if let Some(ref dirs) = req.directory_template {
            let joined = dirs
                .iter()
                .map(|s| match s.as_str() {
                    "{scrapmf_root}" | "{scarpmf_root}" => resolved_root
                        .clone()
                        .unwrap_or_else(|| "default".to_string()),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join("/");
            args.push(OsString::from("--directory-template"));
            args.push(OsString::from(joined));
        }

        // Pass through validated extra args, dropping flags the tiktok plugin
        // does not understand (they come from gallery-dl site configs and
        // would otherwise abort the run with "No such option").
        let mut skip_next = false;
        for extra in &req.extra_args {
            if skip_next {
                skip_next = false;
                continue;
            }
            if extra == "--restrict-filenames"
                || extra == "--retries"
                || extra == "--http-timeout"
                || extra == "--force-ipv4"
                || extra == "--proxy"
                || extra == "--user-agent"
                || extra == "--sleep"
                || extra == "--sleep-request"
                || extra == "--sleep-429"
                || extra == "--limit-rate"
                || extra == "--destination"
                || extra == "--get-urls"
                || extra == "--only-stories"
                || extra == "--stories-only"
            {
                if extra != "--force-ipv4"
                    && extra != "--get-urls"
                    && extra != "--only-stories"
                    && extra != "--stories-only"
                {
                    skip_next = true;
                }
                continue;
            }
            args.push(OsString::from(extra));
        }

        args.push(OsString::from("--stop-on-restriction"));
        args.push(OsString::from(&req.url));
        Ok(args)
    }
}

fn parse_sleep_to_ms(s: &str) -> Option<u64> {
    let first = s.split('-').next()?.trim();
    let secs: f64 = first.parse().ok()?;
    Some((secs * 1000.0) as u64)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::Tikstractormf;
    use crate::config::model::RateLimit;
    use crate::providers::{Provider, ScrapeRequest};
    use std::ffi::OsString;

    fn request(url: &str) -> ScrapeRequest {
        ScrapeRequest {
            require_http_guard: false,
            url: url.into(),
            output: None,
            preset: None,
            extra_args: Vec::new(),
            cookies_from_browser: None,
            cookies_file: None,
            archive: None,
            rate_limit: None,
            extractor_options: Default::default(),
            filename_template: None,
            directory_template: None,
            extra_urls: Vec::new(),
            profile_name: None,
            extra_extractor_opts: Vec::new(),
            no_archive: false,
            profile_pic_only: false,
        }
    }

    fn strings(args: Vec<OsString>) -> Vec<String> {
        args.into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn stories_url_uses_pinned_cli_flag_once_for_current_and_legacy_flags() {
        for flag in ["--stories-only", "--only-stories"] {
            let mut req = request("https://www.tiktok.com/@person/stories");
            req.extra_args = vec![flag.into()];
            let args = strings(Tikstractormf.build_args(&req).unwrap());
            assert_eq!(
                args.iter().filter(|arg| *arg == "--stories-only").count(),
                1,
                "{flag}: {args:?}"
            );
            assert!(!args.iter().any(|arg| arg == "--only-stories"));
        }
    }

    #[test]
    fn native_all_omits_content_flags_and_keeps_operational_options() {
        let mut req = request("https://www.tiktok.com/@person/posts");
        req.profile_name = Some("saved-task".into());
        req.output = Some("/tmp/media".into());
        req.cookies_file = Some("/tmp/cookies.txt".into());
        req.cookies_from_browser = Some("firefox".into());
        req.filename_template = Some("{post_id}.{extension}".into());
        req.directory_template = Some(vec![
            "{scrapmf_root}".into(),
            "{category}".into(),
            "{username}".into(),
            "{subcategory}".into(),
        ]);
        req.rate_limit = Some(RateLimit {
            sleep: Some("3".into()),
            sleep_request: Some("4".into()),
            sleep_429: Some(60),
            limit_rate: None,
        });
        let args = strings(Tikstractormf.build_args(&req).unwrap());
        for forbidden in [
            "--photos-only",
            "--videos-only",
            "--stories-only",
            "--profile-pic-only",
            "--include",
        ] {
            assert!(!args.iter().any(|arg| arg == forbidden), "{args:?}");
        }
        for expected in [
            "--cookies",
            "/tmp/cookies.txt",
            "--cookies-from-browser",
            "firefox",
            "--dest",
            "/tmp/media",
            "--filename-template",
            "--directory-template",
            "saved-task/{category}/{username}/{subcategory}",
            "--cooldown",
            "3000",
            "--rps",
            "0.25",
            "--batch-cooldown",
            "60000",
            "--stop-on-restriction",
            "https://www.tiktok.com/@person/posts",
        ] {
            assert!(
                args.iter().any(|arg| arg == expected),
                "missing {expected}: {args:?}"
            );
        }
    }

    #[test]
    fn every_constructed_option_exists_in_pinned_tikstractormf_cli() {
        // The managed CLI must include the restriction control.
        const CLI_OPTIONS: &[&str] = &[
            "--cookies",
            "--cookies-from-browser",
            "--dest",
            "--profile-pic-only",
            "--stories-only",
            "--videos-only",
            "--photos-only",
            "--archive",
            "--cooldown",
            "--rps",
            "--batch-cooldown",
            "--filename-template",
            "--directory-template",
            "--stop-on-restriction",
        ];
        let mut req = request("https://www.tiktok.com/@person/stories");
        req.cookies_file = Some("/tmp/cookies.txt".into());
        req.cookies_from_browser = Some("firefox".into());
        req.output = Some("/tmp/media".into());
        req.profile_pic_only = true;
        req.archive = Some("/tmp/archive.sqlite".into());
        req.rate_limit = Some(RateLimit {
            sleep: Some("2".into()),
            sleep_request: Some("4".into()),
            sleep_429: Some(60),
            limit_rate: None,
        });
        req.filename_template = Some("{post_id}.{extension}".into());
        req.directory_template = Some(vec!["{username}".into()]);
        let args = strings(Tikstractormf.build_args(&req).unwrap());
        for arg in args.iter().filter(|arg| arg.starts_with("--")) {
            assert!(
                CLI_OPTIONS.contains(&arg.as_str()),
                "unsupported option emitted for the Tikstractor CLI contract: {arg}"
            );
        }
    }
}
