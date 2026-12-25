use super::{
    ScrapeRequest, apply_sub_url_overrides, validate_cookies_browser, validate_cookies_file,
    validate_extra_args, validate_output_path, validate_url,
};
use crate::application::scraper::diagnostics::{
    FailureKind, classify_failure, is_instagram_posts_pass, sub_url_label,
};
use std::io::Write;

/// A request carrying a real Instagram session on disk, so `ds_user_id`
/// can actually be read the way it is in production.
fn req_with_instagram_session() -> (ScrapeRequest, tempfile::TempDir) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let p = dir.path().join("session.txt");
    std::fs::write(
        &p,
        "# Netscape HTTP Cookie File\n\
             .instagram.com\tTRUE\t/\tTRUE\t1800000000\tds_user_id\t76493942756\n\
             .instagram.com\tTRUE\t/\tTRUE\t1800000000\tsessionid\tabc\n",
    )
    .expect("seed");
    let mut req = base_req();
    req.cookies_file = Some(p);
    (req, dir)
}

/// The regression this rewrite exists for. The note used to assert that a
/// not-found meant the site had refused the session — but gallery-dl
/// v1.32.16 raised that same `NotFoundError` from its own user lookup
/// without asking Instagram at all. The note pointed at the session, the
/// bug was in the pinned backend, and a day of debugging went with it.
#[test]
fn not_found_never_blames_the_session() {
    let (req, _dir) = req_with_instagram_session();
    let hint = super::session_hint(
        &req,
        "https://www.instagram.com/stories/demo_account/",
        false,
    )
    .expect("a known session always yields a hint");
    assert!(!hint.contains("refused that session"), "{hint}");
    assert!(!hint.contains("not that the account is missing"), "{hint}");
    assert!(hint.contains("76493942756"), "{hint}");
    assert!(hint.contains("stories"), "{hint}");
}

/// When an earlier URL in the same run already worked on this session, the
/// site is demonstrably accepting it. That is the one fact that can clear
/// the session, and it is what pointed at the backend in this case.
#[test]
fn an_earlier_success_clears_the_session() {
    let (req, _dir) = req_with_instagram_session();
    let hint =
        super::session_hint(&req, "https://www.instagram.com/demo_account/", true).expect("hint");
    assert!(
        hint.contains("an earlier URL in this run succeeded"),
        "{hint}"
    );
    assert!(hint.contains("not the session"), "{hint}");
    assert!(
        !hint.contains("next: retry this URL on its own"),
        "with the session already cleared, 'try another session' is wrong: {hint}"
    );
}

#[test]
fn the_first_url_of_a_run_makes_no_such_claim() {
    let (req, _dir) = req_with_instagram_session();
    let hint =
        super::session_hint(&req, "https://www.instagram.com/demo_account/", false).expect("hint");
    assert!(!hint.contains("an earlier URL in this run"), "{hint}");
    assert!(hint.contains("next: retry this URL on its own"), "{hint}");
}

#[test]
fn an_anonymous_run_says_so() {
    let req = base_req();
    let hint = super::session_hint(&req, "https://www.instagram.com/demo_account/", false)
        .expect("an anonymous run gets a note too");
    assert!(hint.contains("no session was sent"), "{hint}");
}

/// The pin and the installed binary drift apart silently, because only
/// `scrapmf setup` reinstalls. That drift is precisely why a bug already
/// fixed upstream kept reproducing here.
#[test]
fn backend_drift_is_never_silent_in_the_hint() {
    let (req, _dir) = req_with_instagram_session();
    let hint =
        super::session_hint(&req, "https://www.instagram.com/demo_account/", false).expect("hint");
    assert_eq!(
        crate::application::backend::pin_drift_notice().is_some(),
        hint.contains("scrapmf setup"),
        "the hint and the drift helper must agree; hint was: {hint}"
    );
}

#[test]
fn sub_url_labels_by_path() {
    assert_eq!(
        sub_url_label("https://www.instagram.com/stories/example_user/"),
        "stories"
    );
    assert_eq!(
        sub_url_label("https://www.instagram.com/example_user/highlights/"),
        "highlights"
    );
    assert_eq!(
        sub_url_label("https://www.instagram.com/reels/example_user/"),
        "reels"
    );
    // profile root pass downloads the feed
    assert_eq!(
        sub_url_label("https://www.instagram.com/example_user/"),
        "posts"
    );
    // `/USER/info/` must not be mistaken for the posts pass, or the
    // dashboard would report a media step that writes no media.
    assert_eq!(
        sub_url_label("https://www.instagram.com/example_user/info/"),
        "Instagram_id"
    );
    assert_eq!(
        sub_url_label("https://www.threads.com/@example_user"),
        "posts"
    );
}

/// TikTok private-but-followed profiles: the story list extractor dies
/// fetching webapp.user-detail (statusCode 10222) even though the session
/// is valid — direct /video/<id> URLs work. Must surface as an auth skip,
/// not a hard failure.
#[test]
fn classifies_tiktok_private_profile_login_wall_as_auth() {
    let msg = "scrape failed: https://www.tiktok.com/@demo_user/stories: \
    backend '/home/tester/.local/share/scrapmf/bin/gallery-dl.bin' failed with exit code Some(4)\n  \
stderr: [tiktok][error] https://www.tiktok.com/@demo_user: Login required to access this \
profile, or this profile has no videos posted";
    assert!(matches!(classify_failure(msg), FailureKind::AuthRequired));
}

#[test]
fn instagram_posts_pass_matches_profile_root() {
    assert!(is_instagram_posts_pass("https://www.instagram.com/user/"));
    assert!(is_instagram_posts_pass("https://instagram.com/user/"));
    assert!(is_instagram_posts_pass("https://www.instagram.com/user"));
    assert!(is_instagram_posts_pass("http://www.instagram.com/user/"));
    // query string still identifies the profile-root pass
    assert!(is_instagram_posts_pass(
        "https://www.instagram.com/user/?hl=en"
    ));
}

#[test]
fn instagram_posts_pass_rejects_subpages_and_other_sites() {
    // dedicated passes must NOT get the posts filter
    assert!(!is_instagram_posts_pass(
        "https://www.instagram.com/user/reels/"
    ));
    assert!(!is_instagram_posts_pass(
        "https://www.instagram.com/user/highlights/"
    ));
    assert!(!is_instagram_posts_pass(
        "https://www.instagram.com/user/avatar"
    ));
    assert!(!is_instagram_posts_pass(
        "https://www.instagram.com/stories/user/"
    ));
    assert!(!is_instagram_posts_pass(
        "https://www.instagram.com/p/Cxyz123/"
    ));
    // other sites / schemes
    assert!(!is_instagram_posts_pass(
        "https://www.tiktok.com/@user/posts"
    ));
    assert!(!is_instagram_posts_pass("ftp://instagram.com/user/"));
    assert!(!is_instagram_posts_pass("not a url"));
}

fn base_req() -> ScrapeRequest {
    ScrapeRequest {
        require_http_guard: false,
        no_archive: false,
        profile_pic_only: false,
        url: String::new(),
        output: None,
        preset: Some("instagram".to_string()),
        extra_args: vec![],
        cookies_from_browser: None,
        cookies_file: None,
        archive: None,
        rate_limit: None,
        extractor_options: Default::default(),
        filename_template: None,
        directory_template: None,
        extra_urls: vec![],
        profile_name: None,
        extra_extractor_opts: vec![],
    }
}

#[test]
fn sub_url_overrides_inject_dedup_filter_only_for_posts_pass() {
    let mut req = base_req();

    apply_sub_url_overrides(&mut req, "https://www.instagram.com/user/");
    assert_eq!(
        req.extra_extractor_opts,
        vec![(
            "extractor.instagram.posts.post-filter".to_string(),
            "type != 'reel'".to_string()
        )],
        "posts pass must carry the dedup post-filter"
    );

    for url in [
        "https://www.instagram.com/user/reels/",
        "https://www.instagram.com/user/highlights/",
        "https://www.instagram.com/stories/user/",
    ] {
        let mut r = base_req();
        apply_sub_url_overrides(&mut r, url);
        assert!(
            r.extra_extractor_opts.is_empty(),
            "{url} must not get the posts dedup filter"
        );
    }
}

#[test]
fn dedup_filter_lands_in_built_args() {
    use crate::providers::Provider;
    use crate::providers::gallery_dl::GalleryDl;

    let mut req = base_req();
    req.url = "https://www.instagram.com/user/".to_string();
    let url = req.url.clone();
    apply_sub_url_overrides(&mut req, &url);

    let args = GalleryDl.build_args(&req).unwrap();
    let strs: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(
        strs.contains(&"-o".to_string()),
        "-o flag missing in {strs:?}"
    );
    assert!(
        strs.iter()
            .any(|a| a == "extractor.instagram.posts.post-filter=type != 'reel'"),
        "scoped post-filter missing in {strs:?}"
    );
}

#[test]
fn validate_url_accepts_https() {
    assert!(validate_url("https://example.com").is_ok());
    assert!(validate_url("https://example.com/gallery/123").is_ok());
    assert!(validate_url("  https://example.com  ").is_ok());
}

#[test]
fn validate_url_accepts_http() {
    assert!(validate_url("http://example.com").is_ok());
}

#[test]
fn validate_url_rejects_javascript() {
    assert!(validate_url("javascript:alert(1)").is_err());
}

#[test]
fn validate_url_rejects_file_scheme() {
    assert!(validate_url("file:///etc/passwd").is_err());
}

#[test]
fn validate_url_rejects_empty() {
    assert!(validate_url("").is_err());
    assert!(validate_url("   ").is_err());
}

#[test]
fn validate_url_rejects_too_long() {
    let long = format!("https://example.com/{}", "a".repeat(2048));
    assert!(validate_url(&long).is_err());
}

#[test]
fn validate_url_rejects_invalid() {
    assert!(validate_url("not a url").is_err());
}

#[test]
fn validate_extra_args_allows_valid() {
    assert!(validate_extra_args(&["--proxy".to_string(), "http://a.com".to_string()]).is_ok());
    assert!(validate_extra_args(&["--sleep".to_string(), "1".to_string()]).is_ok());
    assert!(validate_extra_args(&["--cookies".to_string()]).is_err());
    // Existing TikTok configurations include --retries. gallery-dl overrides
    // it to zero; the plugin already drops it.
    assert!(validate_extra_args(&["--retries".into(), "10".into()]).is_ok());
    for flag in ["--cookies", "--cookies-from-browser"] {
        assert!(
            validate_extra_args(&[flag.to_string(), "10".to_string()]).is_err(),
            "{flag} would bypass the safety guard"
        );
    }
    assert!(
        validate_extra_args(&["--http-timeout".to_string(), "120".to_string()]).is_ok(),
        "--http-timeout must be allowed"
    );
    assert!(validate_extra_args(&["--force-ipv4".to_string()]).is_ok());
    for flag in [
        "--photos-only",
        "--videos-only",
        "--only-stories",
        "--stories-only",
        "--profile-pic-only",
    ] {
        assert!(
            validate_extra_args(&[flag.to_string()]).is_ok(),
            "{flag} must be allowed as a content-selection flag"
        );
    }
    assert!(validate_extra_args(&[]).is_ok());
}

#[test]
fn validate_extra_args_rejects_exec() {
    assert!(validate_extra_args(&["--exec".to_string()]).is_err());
    assert!(validate_extra_args(&["--exec=rm -rf".to_string()]).is_err());
}

#[test]
fn validate_extra_args_rejects_forbidden_flag() {
    assert!(validate_extra_args(&["--unknown-flag".to_string()]).is_err());
    assert!(validate_extra_args(&["--proxy; rm".to_string()]).is_err());
}

#[test]
fn validate_extra_args_rejects_forbidden_chars() {
    assert!(validate_extra_args(&["--proxy; rm -rf".to_string()]).is_err());
    assert!(validate_extra_args(&["--user-agent | cat".to_string()]).is_err());
}

#[test]
fn validate_cookies_browser_accepts() {
    assert!(validate_cookies_browser("firefox").is_ok());
    assert!(validate_cookies_browser("firefox:profile").is_ok());
    assert!(validate_cookies_browser("brave").is_ok());
    assert!(validate_cookies_browser("chrome:Default").is_ok());
}

#[test]
fn validate_cookies_browser_rejects() {
    assert!(validate_cookies_browser("invalidbrowser").is_err());
    assert!(validate_cookies_browser("firefox; rm").is_err());
}

/// Every channel scrapmf can read must be nameable in a request.
///
/// The allowlist used to be a separate hand-written array, so the Brave
/// variants were readable but unreachable: a user whose Instagram session
/// lived in Brave Origin had no way to ask for it and silently got
/// Brave-Browser instead.
#[test]
fn validate_cookies_browser_accepts_every_readable_channel() {
    for ch in crate::browsers::CHANNELS {
        assert!(
            validate_cookies_browser(ch.id).is_ok(),
            "channel '{}' can be read but cannot be requested",
            ch.id
        );
    }
}

/// A channel scrapmf cannot resolve must stay rejected, otherwise the
/// derived allowlist would drift the other way and accept a browser that
/// silently yields no cookies.
#[test]
fn validate_cookies_browser_rejects_unknown_channels() {
    assert!(validate_cookies_browser("definitely-not-a-browser").is_err());
    assert!(validate_cookies_browser("").is_err());
}

// ─── Rate limiting (HTTP 429) ───────────────────────────────────────────

#[test]
fn rate_limit_is_recognised_across_gallery_dl_phrasings() {
    for msg in [
        "HttpError: '429 Too Many Requests' for 'https://www.instagram.com/api/v1/feed/'",
        "[instagram][error] HTTP Error 429",
        "HTTP error 429: Too Many Requests",
        "Error 429",
    ] {
        assert!(
            crate::application::scraper::diagnostics::is_rate_limited(msg),
            "missed a 429 phrasing: {msg}"
        );
    }
}

/// A signed CDN URL carries a hex `oe=` / `_nc_` parameter that can hold
/// the digits 429. Matching the bare number would classify a perfectly
/// healthy download as throttled and send the run into a minutes-long
/// retry loop over a failure that needs no waiting at all.
#[test]
fn digits_inside_a_cdn_url_are_not_a_rate_limit() {
    let msg = "[downloader.http][warning] '403 Forbidden' for \
'https://instagram.fna.fbcdn.net/v/t51.1/763379249_n.jpg?efg=eyJm&oe=6A916429\
&_nc_sid=4291d3b'";
    assert!(
        !crate::application::scraper::diagnostics::is_rate_limited(msg),
        "a 429 inside a CDN URL must not read as throttling"
    );
}

/// The whole point: gallery-dl reports a throttled request with the same
/// "posts are private" line it uses for a genuinely private account.
/// Telling the user to check their follow when the site asked them to slow
/// down sends them to the wrong remedy, and retrying nothing loses the run.
#[test]
fn a_throttled_private_warning_is_not_classified_as_auth() {
    let msg = "backend failed with exit code Some(4)\n  stderr: \
[instagram][warning] demo_account's posts are private\n\
[instagram][error] HttpError: '429 Too Many Requests' for \
'https://www.instagram.com/api/v1/feed/user/45710848586/'";
    assert_eq!(
        crate::application::scraper::diagnostics::classify_failure(msg),
        FailureKind::RateLimited,
        "a 429 must win over the private-account wording it drags along"
    );
}

/// Without the 429 the same warning means what it says. The TikTok and
/// Instagram private-profile paths depend on this and must not regress
/// into "wait and retry".
#[test]
fn private_warning_alone_stays_auth_required() {
    let msg = "[instagram][warning] someone's posts are private";
    assert_eq!(
        crate::application::scraper::diagnostics::classify_failure(msg),
        FailureKind::AuthRequired
    );
    assert!(crate::application::scraper::diagnostics::is_private_warning(msg));
}

#[test]
fn access_restrictions_stop_the_run_without_retries() {
    for (msg, expected) in [
        ("403 Forbidden", FailureKind::AccessDenied),
        ("HTTP Error 403", FailureKind::AccessDenied),
        ("401 Unauthorized", FailureKind::Unauthorized),
        ("login_required", FailureKind::Unauthorized),
        ("challenge_required", FailureKind::ChallengeRequired),
        ("checkpoint_required", FailureKind::AccountRestricted),
        ("feedback_required", FailureKind::AccountRestricted),
    ] {
        assert_eq!(classify_failure(msg), expected);
        assert!(expected.stops_run());
    }
    assert!(FailureKind::RateLimited.stops_run());
    assert!(!FailureKind::AuthRequired.stops_run());
}

/// A request that already carries an explicit cookie file must not be
/// rewritten: the file is the more specific instruction.
#[test]
fn browser_resolution_never_overrides_an_explicit_cookie_file() {
    let mut req = base_req();
    req.cookies_file = Some(std::path::PathBuf::from("/tmp/explicit.txt"));
    req.cookies_from_browser = Some("brave".to_string());
    crate::application::scraper::session::resolve_cookie_browser(&mut req);
    assert_eq!(
        req.cookies_file.as_deref(),
        Some(std::path::Path::new("/tmp/explicit.txt")),
        "an explicit cookie file must win over any browser spec"
    );
}

/// The regression that produced the VSCO 403: `brave-origin` is a scrapmf
/// channel, not a gallery-dl browser. gallery-dl rejected it with
/// `Unsupported browser` and continued without cookies.
#[test]
fn brave_channels_are_translated_to_the_family_gallery_dl_accepts() {
    for channel in [
        "brave",
        "brave-origin",
        "brave-beta",
        "brave-nightly",
        "brave-origin-beta",
        "brave-origin-nightly",
    ] {
        let spec = crate::application::scraper::session::gallery_dl_cookie_spec(channel)
            .expect("known channel");
        assert_eq!(
            spec.split(':').next(),
            Some("brave"),
            "{channel} must reach gallery-dl as 'brave', got {spec:?}"
        );
    }
}

/// A profile-qualified request keeps the user's profile; only the family
/// name is translated.
#[test]
fn browser_resolution_keeps_an_explicit_profile_suffix() {
    let mut req = base_req();
    req.url = "https://www.instagram.com/user/".to_string();
    req.cookies_from_browser = Some("brave-origin:Profile 2".to_string());
    crate::application::scraper::session::resolve_cookie_browser(&mut req);
    assert_eq!(
        req.cookies_from_browser.as_deref(),
        Some("brave:Profile 2"),
        "the profile must survive the family translation"
    );
    assert!(req.cookies_file.is_none());
}

/// Firefox and the Chromium family keep their own names.
#[test]
fn browser_families_keep_their_gallery_dl_name() {
    for (channel, expected) in [
        ("firefox", "firefox"),
        ("chrome", "chrome"),
        ("chromium", "chromium"),
        ("edge", "edge"),
        ("vivaldi", "vivaldi"),
        ("opera", "opera"),
    ] {
        let spec = crate::application::scraper::session::gallery_dl_cookie_spec(channel)
            .expect("known channel");
        assert_eq!(spec.split(':').next(), Some(expected), "{channel}: {spec}");
    }
}

/// The URL is irrelevant now: every gallery-dl run gets the same exact
/// browser spec, so VSCO and any other extractor reuse the session instead
/// of only the site whose domains happened to be captured.
#[test]
fn browser_resolution_does_not_depend_on_the_site() {
    let mut req = base_req();
    req.url = "https://vsco.co/someone".to_string();
    req.cookies_from_browser = Some("brave-origin".to_string());
    crate::application::scraper::session::resolve_cookie_browser(&mut req);
    let spec = req
        .cookies_from_browser
        .as_deref()
        .expect("the session must survive");
    assert_eq!(spec.split(':').next(), Some("brave"));
    assert!(
        req.cookies_file.is_none(),
        "no site-filtered capture may be produced"
    );
}

/// Whatever the resolution decides, argv must still carry a session — and
/// an unknown browser must be left untouched rather than silently dropped.
#[test]
fn browser_resolution_never_leaves_the_request_without_a_session() {
    let mut req = base_req();
    req.url = "https://www.instagram.com/user/".to_string();
    req.cookies_from_browser = Some("definitely-not-a-browser".to_string());
    crate::application::scraper::session::resolve_cookie_browser(&mut req);
    assert_eq!(
        req.cookies_from_browser.as_deref(),
        Some("definitely-not-a-browser"),
        "an unknown browser is a validation error, not something to rewrite"
    );
    assert!(req.cookies_file.is_none());
}

#[test]
#[allow(clippy::expect_used)]
fn validate_cookies_file_accepts() {
    let mut tmp = tempfile::NamedTempFile::new().expect("tempfile");
    let _ = writeln!(tmp, "# Netscape HTTP Cookie File");
    assert!(validate_cookies_file(tmp.path()).is_ok());
}

#[test]
fn validate_cookies_file_rejects_missing() {
    assert!(validate_cookies_file(std::path::Path::new("/tmp/fake_cookies_12345.txt")).is_err());
}

#[test]
fn failure_classification() {
    // AuthRequired: real gallery-dl signatures
    assert_eq!(
        classify_failure("scrape failed: backend 'gallery-dl' failed ... AuthRequired exception"),
        FailureKind::AuthRequired
    );
    assert_eq!(
        classify_failure("HTTP Error 401 Unauthorized"),
        FailureKind::Unauthorized
    );
    assert_eq!(
        classify_failure("403 Forbidden for url https://x.com/i/1"),
        FailureKind::AccessDenied
    );
    assert_eq!(
        classify_failure("login required to view this profile"),
        FailureKind::AuthRequired
    );
    // Unsupported
    assert_eq!(
        classify_failure("'https://example.com/x': Unsupported URL"),
        FailureKind::Unsupported
    );
    assert_eq!(
        classify_failure("no suitable extractor found"),
        FailureKind::Unsupported
    );
    // Unknown — including the old false positives:
    // a bare "403" inside unrelated text must NOT be auth...
    assert_ne!(
        classify_failure("connection to port 403 failed"),
        FailureKind::AuthRequired
    );
    // ...and 'cookies' mentions in generic network errors are hard failures now.
    assert_eq!(
        classify_failure("error reading cookies jar file: no such file"),
        FailureKind::Unknown
    );
    assert_eq!(
        classify_failure("Connection reset by peer"),
        FailureKind::Unknown
    );
    assert_eq!(classify_failure(""), FailureKind::Unknown);
}

#[test]
fn challenge_exhausted_detection() {
    // Exhausted attempts → true
    assert!(
        crate::application::scraper::diagnostics::is_challenge_exhausted_line(
            "[tiktok][warning] @user: Failed to retrieve rehydration data (10/10)"
        )
    );
    assert!(
        crate::application::scraper::diagnostics::is_challenge_exhausted_line(
            "123: Failed to retrieve rehydration data (4/4)"
        )
    );
    // Still retrying → false
    assert!(
        !crate::application::scraper::diagnostics::is_challenge_exhausted_line(
            "@user: Failed to retrieve rehydration data (1/10)"
        )
    );
    assert!(
        !crate::application::scraper::diagnostics::is_challenge_exhausted_line(
            "@user: Failed to retrieve rehydration data (3/4)"
        )
    );
    // Unrelated lines → false
    assert!(
        !crate::application::scraper::diagnostics::is_challenge_exhausted_line(
            "Failed to solve JavaScript challenge"
        )
    );
    assert!(
        !crate::application::scraper::diagnostics::is_challenge_exhausted_line(
            "[download] file.mp4 done"
        )
    );
    assert!(
        !crate::application::scraper::diagnostics::is_challenge_exhausted_line(
            "Failed to retrieve rehydration data (0/0)"
        )
    );
}

#[test]
fn cookie_noise_detection() {
    assert!(crate::application::scraper::diagnostics::is_cookie_noise(
        "[cookies][error] 'secretstorage' Python package not available"
    ));
    assert!(crate::application::scraper::diagnostics::is_cookie_noise(
        "[cookies][warning] Failed to decrypt cookie (AES-CBC)"
    ));
    assert!(crate::application::scraper::diagnostics::is_cookie_noise(
        "[cookies][info] Extracted 285 cookies from Brave (150 could not be decrypted)"
    ));
    assert!(crate::application::scraper::diagnostics::is_cookie_noise(
        "[cookies][info] Extracted 435 cookies from Brave"
    ));
    // Real errors should NOT be filtered
    assert!(!crate::application::scraper::diagnostics::is_cookie_noise(
        "[vsco][error] HttpError: '403 Forbidden' for 'https://vsco.co/example_user/gallery'"
    ));
    assert!(!crate::application::scraper::diagnostics::is_cookie_noise(
        "[download] file.mp4 done"
    ));
}

#[test]
fn validate_output_path_rejects_forbidden() {
    assert!(validate_output_path(std::path::Path::new("/")).is_err());
    assert!(validate_output_path(std::path::Path::new("/etc")).is_err());
    assert!(validate_output_path(std::path::Path::new("../out")).is_err());
}

#[test]
fn validate_output_path_protects_system_trees_not_just_exact_matches() {
    // Anything INSIDE a protected tree is rejected too
    for p in [
        "/etc/passwd_backup",
        "/var/lib/scrapmf",
        "/usr/local/share/out",
        "/boot/vmlinuz.d",
        "/root/downloads",
        "/proc/self/out",
        "/sys/x",
        "/dev/null-dir",
        "/run/media",
        "/bin/sh-out",
        "/lib64/x",
    ] {
        assert!(
            validate_output_path(std::path::Path::new(p)).is_err(),
            "{p} must be rejected"
        );
    }
}

#[test]
fn validate_output_path_allows_legitimate_locations() {
    for p in [
        "/tmp/scrapmf-out",
        "/opt/data/archives",
        "/home/someone/pics",
        "./downloads",
        "~/Pictures/scrapmf",
        "relative/out",
    ] {
        assert!(
            validate_output_path(std::path::Path::new(p)).is_ok(),
            "{p} must be allowed"
        );
    }
}
