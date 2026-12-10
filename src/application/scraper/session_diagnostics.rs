//! Session identity and not-found diagnostics for scrape execution.

use super::diagnostics::sub_url_label;
use super::models::ScrapeRequest;

/// True when gallery-dl reported that the requested resource does not exist.
pub(crate) fn is_not_found(msg: &str) -> bool {
    msg.contains("NotFoundError") || msg.contains("could not be found")
}

fn is_instagram_request(req: &ScrapeRequest) -> bool {
    req.preset.as_deref() == Some("instagram")
        || req.url.contains("instagram.com")
        || req.extra_urls.iter().any(|u| u.contains("instagram.com"))
}

fn session_identity(req: &ScrapeRequest) -> (String, Option<String>) {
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

pub(crate) fn session_hint(req: &ScrapeRequest, sub_url: &str, ran_before: bool) -> Option<String> {
    let kind = sub_url_label(sub_url);
    let (origin, account) = session_identity(req);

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
    let mut lines = vec![match crate::application::backend::installed_version() {
        Some(v) => format!("{head}, gallery-dl {v}"),
        None => head,
    }];

    if ran_before {
        lines.push(format!(
            "an earlier URL in this run succeeded on this same session, so the site is \
             accepting it — this is the {kind} extractor failing, not the session"
        ));
    }

    lines.push(format!(
        "\"{kind}\" reported not-found, which means one of: account missing / private \
         and not followed by this session / session refused / gallery-dl's own user \
         lookup failed. Same sentence for all four, so it points at none of them"
    ));

    if !ran_before {
        lines.push(
            "next: retry this URL on its own, then with another session \
             (Configuration → Cookie profiles, or --cookies <file>)"
                .to_string(),
        );
    }

    if let Some(drift) = crate::application::backend::pin_drift_notice() {
        lines.insert(0, drift);
    }

    Some(lines.join("\n  "))
}
