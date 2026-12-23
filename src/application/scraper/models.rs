//! Application DTOs: backend options intentionally do not belong in the domain.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ScrapeOutcome {
    pub success_count: usize,
    pub failed: Vec<String>,
    pub skipped: Vec<String>,
    pub challenge_failures: usize,
}

/// Retain completed work and per-extractor failures on an unsuccessful return.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ScrapeFailure {
    pub outcome: ScrapeOutcome,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutcomeStatus {
    Success,
    Partial,
    Failed,
}

impl ScrapeOutcome {
    pub fn status(&self) -> OutcomeStatus {
        if self.success_count == 0 {
            OutcomeStatus::Failed
        } else if !self.failed.is_empty() || !self.skipped.is_empty() || self.challenge_failures > 0
        {
            OutcomeStatus::Partial
        } else {
            OutcomeStatus::Success
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScrapeRequest {
    /// Unattended runs require access to the provider's HTTP responses.
    pub require_http_guard: bool,
    pub url: String,
    pub output: Option<std::path::PathBuf>,
    pub preset: Option<String>,
    pub extra_args: Vec<String>,
    pub cookies_from_browser: Option<String>,
    pub cookies_file: Option<std::path::PathBuf>,
    /// Explicit archive override, unless `no_archive` is set.
    pub archive: Option<std::path::PathBuf>,
    pub no_archive: bool,
    pub profile_pic_only: bool,
    pub rate_limit: Option<crate::config::RateLimit>,
    pub extractor_options: std::collections::HashMap<String, toml::Value>,
    pub filename_template: Option<String>,
    pub directory_template: Option<Vec<String>>,
    pub extra_urls: Vec<String>,
    /// Injected as the `scrapmf_root` keyword in backend directory templates.
    pub profile_name: Option<String>,
    /// Overrides emitted after site options, so these win.
    pub extra_extractor_opts: Vec<(String, String)>,
}
