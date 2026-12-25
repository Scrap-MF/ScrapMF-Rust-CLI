use crate::application::planner::ScrapeJob;
use crate::application::scraper::ScrapeRequest;
use crate::config;

use super::Step;
use super::cookie_flow::{apply_cookie_file_to_site, distinct_sites, prompt_cookie_override};
use super::{auto_match_site_key, parse_pasted_urls, preview_and_execute};

pub(super) fn prompt_scrape_direct_urls() {
    // Re-ask with the previous text pre-filled: one bad URL in a batch should
    // mean fixing that one, not starting over.
    let mut previous = String::new();
    'urls: loop {
        let (urls, _errors) = loop {
            let raw = match crate::cli::interactive::menu::input_text_back(
                &crate::i18n::t("download_content_urls"),
                "Paste URL(s) — separate with spaces or commas:",
                "https://www.tiktok.com/@user/video/123 https://www.instagram.com/reel/xyz/",
                "each URL is matched against your sites/*.toml patterns",
                &previous,
            ) {
                Step::Value(v) => v,
                // First question of this flow: Esc leaves.
                Step::Back | Step::Cancel => {
                    println!("{}", crate::i18n::t("canceled"));
                    return;
                }
            };
            let (urls, errors) = parse_pasted_urls(&raw);
            for e in &errors {
                println!("⚠ skipped invalid URL — {e}");
            }
            // Keep the text even on success: coming back from the cookie question
            // or the preview re-fills the box instead of losing the batch.
            previous = raw;
            if urls.is_empty() {
                println!("{}", crate::i18n::t("no_valid_urls_esc_cancel"));
                continue;
            }
            break (urls, errors);
        };

        let Some(cfg) = super::load_scrape_config() else {
            return;
        };

        loop {
            // Rebuilt every pass: `preview_and_execute` consumes the batch, so a
            // new cookie choice has to start from the URLs again.
            let mut jobs = direct_url_jobs(&urls, &cfg);

            // Per-run cookie override (named profile instead of site defaults).
            // The sites are derived from the resolved jobs, not guessed, so the
            // profile filter actually has domains to work with.
            let job_sites = distinct_sites(&jobs);
            let pick = match prompt_cookie_override(&job_sites) {
                Step::Value(p) => p,
                // Esc on cookies returns to the URL box, still holding the text.
                Step::Back => continue 'urls,
                Step::Cancel => return,
            };
            if let Some(ref file) = pick.file {
                apply_cookie_file_to_site(&mut jobs, file, &job_sites);
            } else if let Err(error) = resolve_defaults(&mut jobs, &cfg) {
                crate::cli::interactive::menu::notice(
                    &crate::i18n::t("download_content_urls"),
                    &[error.to_string()],
                );
                if pick.asked {
                    continue;
                }
                continue 'urls;
            }

            match preview_and_execute(jobs, &cfg) {
                Step::Value(()) | Step::Cancel => return,
                Step::Back => {
                    // Go back to the cookie question only if it was actually
                    // shown. Without stored profiles it never was, so aiming
                    // at it here would land on this same preview forever.
                    if !pick.asked {
                        continue 'urls;
                    }
                }
            }
        }
    }
}

/// Resolve defaults only after the override prompt. Unmatched URLs must
/// not receive the global browser session automatically.
fn resolve_defaults(jobs: &mut [ScrapeJob], cfg: &config::Config) -> anyhow::Result<()> {
    for job in jobs {
        let req = &mut job.request;
        let Some(site) = req.preset.as_ref().and_then(|key| cfg.sites.get(key)) else {
            continue;
        };
        (req.cookies_file, req.cookies_from_browser) = config::cookies::resolve_session(
            None,
            None,
            None,
            cfg.general.cookies_from_browser.clone(),
            Some(site),
        )?;
    }
    Ok(())
}

/// One job per pasted URL, auto-matched before the session is chosen.
pub(super) fn direct_url_jobs(urls: &[String], cfg: &config::Config) -> Vec<ScrapeJob> {
    let mut jobs = Vec::new();
    for url in urls {
        let label = url
            .trim_end_matches('/')
            .rsplit('/')
            .find(|seg| !seg.is_empty())
            .unwrap_or(url)
            .to_string();

        // Auto-match site config by pattern; URLs from unconfigured sites
        // still scrape with general defaults (gallery-dl supports hundreds
        // of extractors natively — inherits the old "(no site)" behavior).
        if let Some((site_key, site)) = auto_match_site_key(cfg, url) {
            let output = Some(match &site.output_dir {
                Some(o) => crate::config::expand_output_dir(o),
                None => crate::config::expand_output_dir(&cfg.general.output_dir),
            });
            let req = ScrapeRequest {
                url: url.clone(),
                output,
                preset: Some(site_key.clone()),
                extra_args: site.extra_args.clone(),
                archive: site.archive.clone(),
                rate_limit: site.rate_limit.clone(),
                extractor_options: site.extractor.clone(),
                filename_template: site.filename_template.clone(),
                directory_template: site.directory_template.clone(),
                extra_urls: Vec::new(),
                profile_name: None,
                extra_extractor_opts: Vec::new(),

                ..Default::default()
            };
            let mut job = ScrapeJob::new(req, site_key.clone(), "", "direct link");
            job.label = Some(label.clone());
            jobs.push(job);
        } else {
            println!(
                "{}",
                crate::i18n::tf("no_site_match_using_general", &[("url", url)])
            );
            let req = ScrapeRequest {
                url: url.clone(),
                output: Some(crate::config::expand_output_dir(&cfg.general.output_dir)),
                preset: None,
                extra_args: vec![],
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

                ..Default::default()
            };
            let mut job = ScrapeJob::new(req, "general", "", "direct link");
            job.label = Some(label.clone());
            jobs.push(job);
        }
    }
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matched_hosts_inherit_the_browser_and_missing_profiles_stop_the_batch() {
        let mut cfg = config::Config::default();
        cfg.general.cookies_from_browser = Some("firefox".into());
        let mut site = config::Site {
            pattern: Some("instagram.com".into()),
            ..Default::default()
        };
        cfg.sites.insert("instagram".into(), site.clone());
        let urls = [
            "https://www.instagram.com/demo/".into(),
            "https://example.org/?next=instagram.com".into(),
            "https://notinstagram.com/demo/".into(),
        ];
        let mut jobs = direct_url_jobs(&urls, &cfg);
        assert!(resolve_defaults(&mut jobs, &cfg).is_ok());
        assert_eq!(
            jobs[0].request.cookies_from_browser.as_deref(),
            Some("firefox")
        );
        assert!(
            jobs[1..]
                .iter()
                .all(|job| job.request.cookies_from_browser.is_none()
                    && job.request.cookies_file.is_none())
        );
        site.cookie_profile = Some("missing-synthetic-8aff043a".into());
        cfg.sites.insert("instagram".into(), site);
        let mut jobs = direct_url_jobs(&urls, &cfg);
        assert!(resolve_defaults(&mut jobs, &cfg).is_err());
        assert!(jobs[0].request.cookies_from_browser.is_none());
    }
}
