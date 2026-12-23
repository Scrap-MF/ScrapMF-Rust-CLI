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
    /// The site explicitly rejected authentication (HTTP 401).
    Unauthorized,
    /// Access was rejected; a 403 is not proof of an expired login or an edge block.
    AccessDenied,
    /// The site requires a security verification by the account holder.
    ChallengeRequired,
    /// The account requires a checkpoint or has been restricted.
    AccountRestricted,
    /// Anything else: network errors, extractor bugs, unexpected output.
    Unknown,
}

impl FailureKind {
    /// Never continue to the next sub-URL after an access or safety restriction.
    pub fn stops_run(self) -> bool {
        matches!(
            self,
            Self::RateLimited
                | Self::Unauthorized
                | Self::AccessDenied
                | Self::ChallengeRequired
                | Self::AccountRestricted
        )
    }
}

/// True when a gallery-dl message shows the site throttled the request.
pub fn is_rate_limited(msg: &str) -> bool {
    msg.to_ascii_lowercase().contains("rate limit exceeded")
        || (msg.contains("HTTP Error 503") && msg.to_ascii_lowercase().contains("retry-after:"))
        || msg.contains("429 Too Many Requests")
        || msg.contains("HTTP Error 429")
        || msg.contains("HTTP error 429")
        || msg.contains("Error 429")
        || msg.contains("Too Many Requests")
}

/// True when gallery-dl logged the Instagram "posts are private" warning.
pub fn is_private_warning(msg: &str) -> bool {
    msg.contains("posts are private")
}

/// Classify a sub-extractor error message using gallery-dl's real failure signatures.
pub fn classify_failure(msg: &str) -> FailureKind {
    if is_rate_limited(msg) {
        return FailureKind::RateLimited;
    }
    let lower = msg.to_ascii_lowercase();
    if lower.contains("checkpoint_required")
        || lower.contains("temporarily blocked from viewing images")
        || lower.contains("account is temporarily locked")
        || lower.contains("account temporarily locked")
        || lower.contains("account suspended")
        || lower.contains("account disabled")
        || lower.contains("feedback_required")
    {
        return FailureKind::AccountRestricted;
    }
    if lower.contains("challenge_required")
        || lower.contains("http redirect to challenge page")
        || lower.contains("verify you are human")
        || lower.contains("challenge required")
        || lower.contains("verification required")
    {
        return FailureKind::ChallengeRequired;
    }
    if lower.contains("403 forbidden") || lower.contains("http error 403") {
        return FailureKind::AccessDenied;
    }
    if lower.contains("401 unauthorized")
        || lower.contains("http error 401")
        || lower.contains("http redirect to login page")
        || lower.contains("you must be logged in to continue viewing images")
        || lower.contains("could not authenticate you")
        || lower.contains("login_required")
    {
        return FailureKind::Unauthorized;
    }
    if msg.contains("AuthRequired")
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
