//! Stable scraping facade. Callers do not depend on the internal module layout.
mod diagnostics;
mod finalization;
pub mod guard;
mod models;
mod routing;
mod runner;
mod service;
mod service_helpers;
mod session;
mod session_diagnostics;
mod validation;

pub use diagnostics::{
    FailureKind, classify_failure, is_challenge_exhausted_line, is_cookie_noise,
    is_instagram_posts_pass, is_private_warning, is_rate_limited, is_threads_url, is_tiktok_url,
    sub_url_label,
};
pub use models::{OutcomeStatus, ScrapeFailure, ScrapeOutcome, ScrapeRequest};
pub use routing::provider_for_url;
pub use service::{ScrapeHooks, scrape, scrape_queued, scrape_with_hooks, scrapmf_root};
pub use validation::{
    validate_cookies_browser, validate_cookies_file, validate_extra_args, validate_output_path,
    validate_url,
};
