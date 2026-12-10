//! Interactive scraping: presentation over shared preparation and execution.
use std::path::PathBuf;

#[cfg(test)]
use crate::application::layout::flatten_for_quick;
#[cfg(test)]
pub(super) use crate::application::layout::{apply_quick_override, flatten_quick_dirs};
use crate::application::scraper::validate_url;
use crate::config;
mod batch;
mod cookie_flow;
mod direct_urls;
mod preview;
mod quick_scrape;
mod report;
#[cfg(test)]
use cookie_flow::{apply_cookie_file_to_site, distinct_sites};
#[cfg(test)]
use cookie_flow::{describe_cookie_source, should_ask_cookies};
pub(super) use preview::preview_and_execute;
#[cfg(test)]
use report::integrity_report_lines;
pub(super) fn prompt_quick_scrape() {
    quick_scrape::prompt_quick_scrape();
}
pub(super) fn site_options_with_fallbacks(fallbacks: &[&str]) -> Vec<String> {
    quick_scrape::site_options_with_fallbacks(fallbacks)
}
#[cfg(test)]
pub(super) fn username_prompt_value(raw: &str) -> String {
    quick_scrape::username_prompt_value(raw)
}

pub(super) fn prompt_scrape_direct_urls() {
    direct_urls::prompt_scrape_direct_urls();
}
#[cfg(test)]
pub(super) fn direct_url_jobs(urls: &[String], cfg: &config::Config) -> Vec<ScrapeJob> {
    direct_urls::direct_url_jobs(urls, cfg)
}

use super::menu::Step;

/// A job as the preview and the dashboard pass it around:
/// `(request, site key, label shown in the UI, content description)`.
pub(super) use crate::application::planner::{ScrapeJob, jobs_for_account};

/// The session chosen for this run, and whether the question was shown at all.
///
/// `asked` exists because this question is conditional: with no stored
/// profiles there is nothing to ask, so a step back aimed at it would be a
/// no-op that lands the user on the same preview they just left.
pub(super) struct CookiePick {
    /// The chosen cookie profile, or `None` to keep the site defaults.
    pub file: Option<PathBuf>,
    /// False when the question was skipped, so there is nothing to go back to.
    pub asked: bool,
}

impl CookiePick {
    pub(super) fn skipped() -> Self {
        Self {
            file: None,
            asked: false,
        }
    }
}

pub(super) fn execute_batch(requests: Vec<ScrapeJob>, cfg: &config::Config) -> Step<()> {
    batch::execute_batch(requests, cfg)
}

/// Parse a pasted blob of URLs (separators: spaces, commas, tabs, newlines).
/// Returns `(valid_urls, error_lines)`; order preserved, duplicates dropped.
pub(super) fn parse_pasted_urls(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    for token in raw.split([',', ' ', '\t', '\n', '\r']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        match validate_url(token) {
            Ok(_) => {
                if !valid.iter().any(|u| u == token) {
                    valid.push(token.to_string());
                }
            }
            Err(e) => errors.push(format!("{token}: {e}")),
        }
    }
    (valid, errors)
}

/// Auto-match a sites/*.toml entry whose `pattern` appears in `url`.
pub(super) fn auto_match_site_key(
    cfg: &config::Config,
    url: &str,
) -> Option<(String, crate::config::Site)> {
    // Longest matching pattern wins across BOTH config fields (pattern and
    // patterns[]), mirroring config::site_matches semantics.
    let mut best: Option<(usize, &String, &crate::config::Site)> = None;
    for (key, site) in cfg.sites.iter() {
        let candidates = site
            .pattern
            .iter()
            .map(String::as_str)
            .chain(site.patterns.iter().map(String::as_str));
        for pat in candidates {
            if url.contains(pat) && best.as_ref().is_none_or(|(len, _, _)| pat.len() > *len) {
                best = Some((pat.len(), key, site));
            }
        }
    }
    best.map(|(_, k, s)| (k.clone(), s.clone()))
}

#[cfg(test)]
include!("scrape_flow_tests.rs");
