pub fn is_challenge_exhausted_line(line: &str) -> bool {
    let Some((_, tail)) = line.split_once("Failed to retrieve rehydration data") else {
        return false;
    };
    // Look for "(N/M)" anywhere after the message; exhausted iff N == M > 0.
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
/// True for gallery-dl cookie-extraction noise that adds no value to the
/// user: secretstorage missing, individual AES-CBC decrypt failures, and
/// the extraction summary. These are expected and harmless.

/// True for gallery-dl cookie-extraction noise that adds no value to the
/// user: secretstorage missing, individual AES-CBC decrypt failures, and
/// the extraction summary. These are expected and harmless.
pub fn is_cookie_noise(line: &str) -> bool {
    let l = line.to_lowercase();
    l.contains("secretstorage")
        || l.contains("failed to decrypt cookie")
        || (l.contains("extracted") && l.contains("cookies from"))
        || (l.contains("could not be decrypted"))
}

/// Optional UI hooks so the presentation layer (indicatif/log panel) can
/// observe progress without application knowing about any UI crate.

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

/// True when gallery-dl reported that the requested resource does not exist.

/// True when gallery-dl reported that the requested resource does not exist.
pub(crate) fn is_not_found(msg: &str) -> bool {
    msg.contains("NotFoundError") || msg.contains("could not be found")
}

/// What session this run puts on the wire, and which Instagram account it
/// belongs to.
///
/// `(origin, account)`. `origin` is empty for an anonymous run. `account` is
/// `None` when the session carries no `ds_user_id` — genuinely unknown, which
/// is different from "no session" and must not be rendered as the same thing.

/// True when a gallery-dl message shows the site throttled the request.
///
/// This exists because gallery-dl misreports a 429 as a privacy problem. Its
/// Instagram lookup asks for `followed_by_viewer` and `friendship_status`; when
/// the API answers 429 those fields never arrive, and gallery-dl reads their
/// absence as "you do not follow this account" and logs `posts are private`:
///
/// ```python
/// if check_private and user.get("is_private") and (
///         not user.get("followed_by_viewer", True) or ...)
/// ```
///
/// The two situations print the same line and need opposite responses — wait,
/// versus go follow someone — so the distinction has to be made before the
/// message reaches the user. The 429 itself is what separates them.
pub fn is_rate_limited(msg: &str) -> bool {
    // Match the status code only where it reads as an HTTP status: "429" on its
    // own also occurs inside signed CDN URLs (an `oe=`/`_nc_` parameter), so a
    // bare substring test would fire on a perfectly healthy download.
    msg.contains("429 Too Many Requests")
        || msg.contains("HTTP Error 429")
        || msg.contains("HTTP error 429")
        || msg.contains("Error 429")
        || msg.contains("Too Many Requests")
}

/// True when gallery-dl logged the Instagram "posts are private" warning.

/// True when gallery-dl logged the Instagram "posts are private" warning.
pub fn is_private_warning(msg: &str) -> bool {
    msg.contains("posts are private")
}

/// Retry budget per sub-extractor after a 429.
///
/// Two retries at 60s and 120s. Beyond that a run would spend minutes asleep
/// and the throttle is more likely to be an account-level block that waiting
/// out does not clear, so it is better to stop and say so.

/// Backoff before retrying a throttled sub-extractor, in seconds.
///
/// Instagram's limit is per-account and recovers on the order of minutes, so
/// a retry that fires in seconds would just earn a second 429 and deepen the
/// throttle. Doubling from 60s gives two chances inside a couple of minutes
/// without hammering.
pub(crate) fn rate_limit_backoff_secs(attempt: u32) -> u64 {
    const BASE: u64 = 60;
    BASE.saturating_mul(1u64 << attempt.min(4)).min(15 * 60)
}

/// Classify a sub-extractor error message using gallery-dl's real failure
/// signatures. Conservative: only well-known patterns map to the benign
/// Classify a sub-extractor error message using gallery-dl's real failure
/// signatures. Conservative: only well-known patterns map to the benign
/// categories; everything else is treated as a hard failure.
pub fn classify_failure(msg: &str) -> FailureKind {
    // Checked before auth: a throttled run also tends to contain 403s and
    // "private" wording, and telling the user to fix their session when the
    // site simply asked them to slow down sends them to the wrong remedy.
    if is_rate_limited(msg) {
        return FailureKind::RateLimited;
    }
    // gallery-dl raises its own AuthRequired exception for these cases.
    if msg.contains("AuthRequired")
        || msg.contains("401 Unauthorized")
        || msg.contains("403 Forbidden")
        || msg.contains("login required")
        // TikTok private profiles: webapp.user-detail returns statusCode
        // 10222 and gallery-dl logs this exact sentence (the profile-page
        // fetch fails even for accounts your session follows — the story
        // list extractor needs the authorId from that page). Direct
        // /video/<id> URLs still work; surface as auth-skip, not a crash.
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
///
/// gallery-dl maps this URL to the dispatching user extractor, whose primary
/// sub-extractor (`instagram.posts`) reads the feed endpoint. Instagram mixes
/// reels into that feed, so without a filter every reel downloads twice:
/// once into `posts/` here and again into `reels/` in the dedicated pass
/// (different directories defeat gallery-dl's existing-file skip).

/// Retry budget per sub-extractor after a 429.
///
/// Two retries at 60s and 120s. Beyond that a run would spend minutes asleep
/// and the throttle is more likely to be an account-level block that waiting
/// out does not clear, so it is better to stop and say so.
pub(crate) const MAX_RATE_LIMIT_RETRIES: u32 = 2;
