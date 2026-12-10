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

        let cfg = config::load().unwrap_or_default();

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

/// One job per pasted URL, auto-matched against sites/*.toml.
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
                cookies_from_browser: site.cookies_from_browser.clone(),
                cookies_file: site.cookies.clone(),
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
            jobs.push((
                req,
                site_key.clone(),
                format!("{site_key}:{label}"),
                "direct link".to_string(),
            ));
        } else {
            println!(
                "{}",
                crate::i18n::tf("no_site_match_using_general", &[("url", url)])
            );
            jobs.push((
                ScrapeRequest {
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
                },
                "general".to_string(),
                format!("general:{label}"),
                "direct link".to_string(),
            ));
        }
    }
    jobs
}
