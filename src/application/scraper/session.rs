use super::ScrapeRequest;

fn is_instagram_request(req: &ScrapeRequest) -> bool {
    req.preset.as_deref() == Some("instagram")
        || req.url.contains("instagram.com")
        || req.extra_urls.iter().any(|u| u.contains("instagram.com"))
}

fn session_identity(req: &ScrapeRequest) -> (String, Option<String>) {
    // The account hint is only meaningful for Instagram; showing an Instagram
    // account on a TikTok/Threads run is noise, not information.
    if !is_instagram_request(req) {
        return match (&req.cookies_file, &req.cookies_from_browser) {
            (Some(file), _) => (format!("cookie file {}", file.display()), None),
            (None, Some(browser)) => (format!("browser {browser}"), None),
            (None, None) => (String::new(), None),
        };
    }
    match (&req.cookies_file, &req.cookies_from_browser) {
        (Some(file), _) => (
            format!("cookie file {}", file.display()),
            crate::config::cookies::instagram_account_hint_file(file),
        ),
        (None, Some(browser)) => (
            format!("browser {browser}"),
            crate::config::cookies::instagram_account_for_channel(browser),
        ),
        (None, None) => (String::new(), None),
    }
}

// One line naming the session, printed before any sub-extractor runs.
//
// Until v1.11.2 the only place scrapmf ever named the Instagram account was
// inside an error message, so choosing the wrong profile was something you
// could only discover by failing. Switching accounts in the browser also used
// to be invisible: the capture was replayed until it covered the target, and
// the previous account kept answering for the new one. Naming it up front
// costs one line and removes both blind spots.
// session_banner removed: the session line is no longer printed into the log
// panel (see the suppression note at the call site). session_identity() is
// retained for session_hint() which still names the account on failure.

/// Report what is *known* about an unclassifiable "not found", and nothing more.
///
/// gallery-dl prints one sentence for at least four unrelated situations and
/// names none of them:
///
/// * the account does not exist
/// * it exists, is private, and this session does not follow it
/// * the site refused this session outright
/// * gallery-dl's own user lookup failed — before v1.32.17 the Instagram stories
///   path raised `NotFoundError` without ever asking Instagram
///
/// A previous version of this note asserted the third was the only possibility.
/// That was wrong, and it pointed a whole debugging session at the session
/// while the real cause was the pinned backend being a release behind. So the
/// rule here is: state the session, the account, the sub-extractor and the
/// backend version, list the causes without ranking them, and let the reader
/// decide.
/// Report what is *known* about an unclassifiable "not found", and nothing more.
///
/// gallery-dl prints one sentence for at least four unrelated situations and
/// names none of them:
///
/// * the account does not exist
/// * it exists, is private, and this session does not follow it
/// * the site refused this session outright
/// * gallery-dl's own user lookup failed — before v1.32.17 the Instagram stories
///   path raised `NotFoundError` without ever asking Instagram
///
/// A previous version of this note asserted the third was the only possibility.
/// That was wrong, and it pointed a whole debugging session at the session
/// while the real cause was the pinned backend being a release behind. So the
/// rule here is: state the session, the account, the sub-extractor and the
/// backend version, list the causes without ranking them, and let the reader
/// decide.
///
/// `ran_before` says an earlier URL in this same run already succeeded on this
/// same session, which is the one piece of evidence that can actually clear the
/// session of suspicion.
pub(crate) fn session_hint(req: &ScrapeRequest, sub_url: &str, ran_before: bool) -> Option<String> {
    let kind = super::sub_url_label(sub_url);
    let (origin, account) = session_identity(req);

    // Anonymous: the one case where the cause really is knowable, because
    // without a session nothing private or follower-gated is reachable at all.
    if origin.is_empty() {
        let account_word = if is_instagram_request(req) {
            "logged-in Instagram account"
        } else {
            "logged-in account"
        };
        return Some(format!(
            "no session was sent, so only public content is reachable — \
             the {kind} pass on this URL needs a {account_word}"
        ));
    }

    let head = if is_instagram_request(req) {
        match &account {
            Some(a) => format!("sent Instagram account {a} via {origin}"),
            None => format!("sent {origin} (no Instagram account id in it)"),
        }
    } else {
        format!("sent {origin}")
    };
    use crate::error_report::ErrorReport;

    let mut report = ErrorReport::new(format!("\"{kind}\" reported not-found"))
        .context("session", &head);
    if let Some(v) = crate::application::backend::installed_version() {
        report = report.context("gallery-dl", v);
    }
    if is_instagram_request(req) {
        if let Some(a) = &account {
            report = report.context("instagram_account", a);
        }
    }

    if ran_before {
        report = report.cause(format!(
            "an earlier URL in this run succeeded on this same session, so the site is \
             accepting it — this is the {kind} extractor failing, not the session"
        ));
    }

    report = report.cause(
        "account missing / private and not followed by this session / session refused / \
         gallery-dl's own user lookup failed (same sentence for all four)"
            .to_string(),
    );

    if !ran_before {
        report = report.step(
            "next: retry this URL on its own, then with another session \
             (Configuration → Cookie profiles, or --cookies <file>)",
        );
    }

    if let Some(drift) = crate::application::backend::pin_drift_notice() {
        report = report.note(drift);
    }

    Some(report.to_string())
}
