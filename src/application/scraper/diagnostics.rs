//! Failure classification and URL-shape diagnostics for scraper execution.

/// Why a sub-extractor run did not produce downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// gallery-dl needs a valid session (cookies expired / private content).
    AuthRequired,
    /// No extractor can handle the URL — retrying with cookies won't help.
    Unsupported,
    /// The site throttled the request (HTTP 429). Distinct from auth: the
    /// session is fine and the content may be reachable later, so this is the
    /// one kind worth waiting out and retrying.
    RateLimited,
    /// Anything else: network errors, extractor bugs, unexpected output.
    Unknown,
}

/// True when a gallery-dl message shows the site throttled the request.
pub fn is_rate_limited(msg: &str) -> bool {
    msg.contains("429 Too Many Requests")
        || msg.contains("HTTP Error 429")
        || msg.contains("HTTP error 429")
        || msg.contains("Error 429")
        || msg.contains("Too Many Requests")
}

/// True when gallery-dl logged the Instagram "posts are private" warning.
pub fn is_private_warning(msg: &str) -> bool {
    msg.contains("posts are private")
}

/// Retry budget per sub-extractor after a 429.
pub(crate) const MAX_RATE_LIMIT_RETRIES: u32 = 2;

/// Backoff before retrying a throttled sub-extractor, in seconds.
pub(crate) fn rate_limit_backoff_secs(attempt: u32) -> u64 {
    const BASE: u64 = 60;
    BASE.saturating_mul(1u64 << attempt.min(4)).min(15 * 60)
}

/// Classify a sub-extractor error message using gallery-dl's real failure signatures.
pub fn classify_failure(msg: &str) -> FailureKind {
    if is_rate_limited(msg) {
        return FailureKind::RateLimited;
    }
    if msg.contains("AuthRequired")
        || msg.contains("401 Unauthorized")
        || msg.contains("403 Forbidden")
        || msg.contains("login required")
        || msg.contains("Login required to access this profile")
        || msg.contains("private account")
        || is_private_warning(msg)
        || msg.contains("authentication required")
    {
        return FailureKind::AuthRequired;
    }
    if msg.contains("Unsupported URL") || msg.contains("no suitable extractor") {
        return FailureKind::Unsupported;
    }
    FailureKind::Unknown
}

/// True when `url` is the Instagram profile root — the "posts" pass.
pub fn is_instagram_posts_pass(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let Some(path) = rest.strip_prefix("instagram.com/") else {
        return false;
    };
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let seg = path.trim_end_matches('/');
    !seg.is_empty() && !seg.contains('/')
}

pub fn is_edge_block(msg: &str) -> bool {
    msg.contains("403 Forbidden") || msg.contains("HttpError: '403")
}

/// True when a gallery-dl rehydration run is definitively exhausted.
pub fn is_challenge_exhausted_line(line: &str) -> bool {
    let Some((_, tail)) = line.split_once("Failed to retrieve rehydration data") else {
        return false;
    };
    let bytes = tail.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] == b'('
            && let Some(close) = tail[i..].find(')')
        {
            let inner = &tail[i + 1..i + close];
            if let Some((cur, max)) = inner.split_once('/')
                && let (Ok(c), Ok(m)) = (cur.trim().parse::<u32>(), max.trim().parse::<u32>())
            {
                return c == m && c > 0;
            }
        }
    }
    false
}

/// True for gallery-dl cookie-extraction noise that adds no value to the user.
pub fn is_cookie_noise(line: &str) -> bool {
    let l = line.to_lowercase();
    l.contains("secretstorage")
        || l.contains("failed to decrypt cookie")
        || (l.contains("extracted") && l.contains("cookies from"))
        || (l.contains("could not be decrypted"))
}

pub fn is_threads_url(url: &str) -> bool {
    super::routing::backend_for_url(url) == crate::sites::registry::BackendKind::Threadstractor
}

pub fn is_tiktok_url(url: &str) -> bool {
    super::routing::backend_for_url(url) == crate::sites::registry::BackendKind::Tikstractormf
}

/// Short process name for a sub-extractor URL — dashboard progress label.
pub fn sub_url_label(url: &str) -> &'static str {
    if crate::application::instagram_id::is_info_url(url) {
        return "Instagram_id";
    }
    if url.contains("/stories") {
        return "stories";
    }
    if url.contains("/highlights/") {
        return "highlights";
    }
    if url.contains("/reels/") {
        return "reels";
    }
    if url.contains("/photos_albums") {
        return "albums";
    }
    if url.contains("/photos") {
        return "photos";
    }
    if url.contains("/videos") {
        return "videos";
    }
    if url.contains("/avatar") {
        return "profile";
    }
    "posts"
}
