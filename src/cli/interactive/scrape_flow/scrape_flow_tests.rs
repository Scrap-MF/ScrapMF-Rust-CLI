#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod integrity_report_tests {
    use super::integrity_report_lines;
    use crate::application::integrity::IntegrityIssue;
    use std::path::PathBuf;

    fn entry(name: &str, issue: IntegrityIssue) -> (PathBuf, IntegrityIssue) {
        (PathBuf::from(name), issue)
    }

    fn text(lines: &[(bool, String)]) -> String {
        lines
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn nothing_to_say_returns_no_lines() {
        assert!(integrity_report_lines(5, &[]).is_empty());
    }

    /// The regression that motivated this: a complete HEVC download must not
    /// be listed among files to delete, and must not carry delete advice.
    #[test]
    fn hevc_never_gets_delete_advice() {
        let out = integrity_report_lines(1, &[entry("clip.mp4", IntegrityIssue::HevcCodec)]);
        let joined = text(&out);
        assert!(
            !joined.contains(&crate::i18n::t("delete_files_rerun_advice")),
            "complete HEVC file must not be told to delete itself:\n{joined}"
        );
        assert!(
            joined.contains(&crate::i18n::t("complete_downloads_leave_vlc_ffmpeg")),
            "must say the download is fine:\n{joined}"
        );
    }

    #[test]
    fn truncated_files_do_get_delete_advice() {
        let out = integrity_report_lines(
            3,
            &[
                entry("a.part", IntegrityIssue::PartialFile),
                entry("b.mp4", IntegrityIssue::MissingMoov),
                entry("c.mp4", IntegrityIssue::Empty),
            ],
        );
        let joined = text(&out);
        assert!(
            joined.contains(&crate::i18n::t("delete_files_rerun_advice")),
            "{joined}"
        );
        assert!(joined.contains("a.part") && joined.contains("b.mp4"));
    }

    #[test]
    fn unreadable_files_get_their_own_advice() {
        let out = integrity_report_lines(1, &[entry("locked.mp4", IntegrityIssue::Unreadable)]);
        let joined = text(&out);
        assert!(
            joined.contains(&crate::i18n::tf("files_could_not_be_read", &[("n", "1")])),
            "{joined}"
        );
        assert!(
            joined.contains(&crate::i18n::t("completeness_unknown_advice")),
            "must say completeness is unknown:\n{joined}"
        );
        assert!(
            !joined.contains(&crate::i18n::t("delete_files_rerun_advice")),
            "an unreadable file is not a reason to delete:\n{joined}"
        );
    }

    #[test]
    fn mixed_run_prints_all_three_groups_separately() {
        let out = integrity_report_lines(
            4,
            &[
                entry("cut.mp4", IntegrityIssue::MissingMoov),
                entry("hevc.mp4", IntegrityIssue::HevcCodec),
                entry("locked.mp4", IntegrityIssue::Unreadable),
            ],
        );
        let joined = text(&out);
        assert!(
            joined.contains(&crate::i18n::tf("files_look_incomplete", &[("n", "1")])),
            "{joined}"
        );
        assert!(joined.contains("H.265/HEVC"), "{joined}");
        assert!(
            joined.contains(&crate::i18n::tf("files_could_not_be_read", &[("n", "1")])),
            "{joined}"
        );
        // The delete advice must be attached to the incomplete list only.
        let delete_line = out
            .iter()
            .find(|(_, t)| t.contains(&crate::i18n::t("delete_files_rerun_advice")))
            .map(|(e, _)| *e);
        assert_eq!(delete_line, Some(true), "delete advice goes to stderr");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod quick_flatten_tests {
    use super::{auto_match_site_key, flatten_quick_dirs, parse_pasted_urls};
    use crate::config::{Config, Site};
    use toml::Value;

    fn site_with_pattern(pattern: &str) -> Site {
        Site {
            pattern: Some(pattern.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn parse_pasted_urls_splits_separators_and_dedupes() {
        let raw = "https://a.com/1, https://b.com/2\nhttps://c.com/3\thttps://a.com/1";
        let (valid, errors) = parse_pasted_urls(raw);
        assert_eq!(
            valid,
            vec![
                "https://a.com/1".to_string(),
                "https://b.com/2".to_string(),
                "https://c.com/3".to_string(),
            ],
            "order preserved, duplicates dropped"
        );
        assert!(errors.is_empty());
    }

    #[test]
    fn parse_pasted_urls_reports_invalid_tokens() {
        let (valid, errors) = parse_pasted_urls("https://ok.com/x notaurl ftp://bad.com/y");
        assert_eq!(valid, vec!["https://ok.com/x".to_string()]);
        assert_eq!(errors.len(), 2, "invalid scheme and garbage are reported");
    }

    #[test]
    fn auto_match_picks_longest_matching_pattern() {
        let mut cfg = Config::default();
        cfg.sites
            .insert("tiktok".to_string(), site_with_pattern("tiktok.com"));
        cfg.sites
            .insert("tiktok-wide".to_string(), site_with_pattern("tiktokv.com"));
        cfg.sites
            .insert("instagram".to_string(), site_with_pattern("instagram.com"));

        let (key, _) = auto_match_site_key(&cfg, "https://www.tiktok.com/@user/video/123")
            .expect("must match");
        assert_eq!(key, "tiktok");

        let (key, _) = auto_match_site_key(&cfg, "https://www.tiktokv.com/@user/video/123")
            .expect("must match");
        assert_eq!(key, "tiktok-wide", "longest matching pattern wins");

        assert!(
            auto_match_site_key(&cfg, "https://example.com/x").is_none(),
            "no matching pattern → caller falls back to general config"
        );
    }

    fn arr(items: &[&str]) -> Value {
        Value::Array(items.iter().map(|s| Value::String(s.to_string())).collect())
    }

    #[test]
    fn plain_array_strips_identity_and_bakes_root() {
        let v = arr(&["{scrapmf_root}", "{category}", "{user}", "stories"]);
        let out = flatten_quick_dirs(
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect(),
            "profile_user",
        );
        assert_eq!(out, vec!["profile_user", "stories"]);
    }

    #[test]
    fn conditional_table_tiktok_posts_both_branches() {
        // Structure identical to the TikTok posts template
        let mut dir_table = toml::map::Map::new();
        dir_table.insert(
            "post_type == 'image'".to_string(),
            arr(&["{scrapmf_root}", "{category}", "{user}", "photos"]),
        );
        dir_table.insert(
            String::new(),
            arr(&["{scrapmf_root}", "{category}", "{user}", "videos"]),
        );
        let mut extractor = toml::map::Map::new();
        extractor.insert("directory".to_string(), Value::Table(dir_table));
        let mut top = toml::map::Map::new();
        top.insert("tiktok:posts".to_string(), Value::Table(extractor));

        let mut v = Value::Table(top);
        super::flatten_for_quick(&mut v, "profile_user");

        println!("DEBUG v = {}", v);
        let posts = &v["tiktok:posts"]["directory"];
        assert_eq!(
            posts["post_type == 'image'"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["profile_user", "photos"]
        );
        assert_eq!(
            posts[""]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["profile_user", "videos"]
        );
    }

    #[test]
    fn array_without_identity_segments_untouched_except_root() {
        let out = flatten_quick_dirs(vec!["{date:%Y}".into(), "media".into()], "root");
        assert_eq!(out, vec!["{date:%Y}", "media"]);
    }

    #[test]
    fn all_identity_array_keeps_original_rather_than_empty() {
        let out = flatten_quick_dirs(vec!["{user}".into(), "{category}".into()], "root");
        assert_eq!(out, vec!["{user}", "{category}"]);
    }

    /// Regression: instagram quick scrape must route the flattened directory
    /// through the request-level `directory_template`, NOT the twitter-only
    /// `extractor.twitter.media` hack (which gallery-dl ignores for
    /// instagram — posts fell back to `{category}/{username}` and created a
    /// second tree root).
    #[test]
    fn quick_override_instagram_uses_request_level_directory() {
        use super::apply_quick_override;

        let mut opts = std::collections::HashMap::new();
        let mut dir_tmpl = None;
        apply_quick_override(
            &mut opts,
            &mut dir_tmpl,
            "instagram",
            Some(vec!["sample_user".to_string(), "{subcategory}".to_string()]),
            Vec::new(),
        );
        assert_eq!(
            dir_tmpl,
            Some(vec!["sample_user".to_string(), "{subcategory}".to_string()]),
            "instagram override must land in directory_template"
        );
        assert!(
            !opts.contains_key("twitter:media"),
            "instagram quick scrape must not pollute twitter:media options"
        );
    }

    #[test]
    fn quick_override_twitter_keeps_media_scoped_options() {
        use super::apply_quick_override;

        let mut opts = std::collections::HashMap::new();
        let mut dir_tmpl = None;
        apply_quick_override(
            &mut opts,
            &mut dir_tmpl,
            "twitter",
            Some(vec!["user".to_string(), "photos".to_string()]),
            vec![("file-filter".to_string(), "type == 'photo'".to_string())],
        );
        assert_eq!(dir_tmpl, None, "twitter keeps using extractor options");
        let media = opts.get("twitter:media").expect("twitter:media table");
        match media {
            toml::Value::Table(map) => {
                assert_eq!(
                    map.get("directory").and_then(|v| v.as_array()),
                    Some(&vec![
                        toml::Value::String("user".into()),
                        toml::Value::String("photos".into())
                    ])
                );
                assert_eq!(
                    map.get("file-filter").and_then(|v| v.as_str()),
                    Some("type == 'photo'")
                );
            }
            other => panic!("expected table, got {other:?}"),
        }
    }

    // ─── Cookie session selection ──────────────────────────────────────────

    fn req_with(
        cookies_file: Option<&str>,
        cookies_from_browser: Option<&str>,
    ) -> crate::application::ScrapeRequest {
        crate::application::ScrapeRequest {
            cookies_file: cookies_file.map(std::path::PathBuf::from),
            cookies_from_browser: cookies_from_browser.map(str::to_string),
            ..Default::default()
        }
    }

    /// The preview must name the session each job will use, so a wrong cookie
    /// profile is caught before the download rather than after it.
    #[test]
    fn cookie_source_preview_covers_every_case() {
        assert_eq!(
            super::describe_cookie_source(&req_with(None, None)),
            "site defaults (no session)"
        );
        assert_eq!(
            super::describe_cookie_source(&req_with(None, Some("brave"))),
            "browser cookies (brave)"
        );
        assert!(
            super::describe_cookie_source(&req_with(Some("/tmp/elsewhere.txt"), None))
                .contains("/tmp/elsewhere.txt"),
            "an external cookie path must be shown verbatim"
        );
    }

    #[test]
    fn cookie_source_preview_names_stored_profiles() {
        // Point the profile directory at a temp tree holding one profile, so
        // the label resolves to the friendly profile name.
        let dir = tempfile::TempDir::new().expect("tempdir");
        let profile = dir.path().join("brave-instagram.txt");
        std::fs::write(
            &profile,
            b"# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tTRUE\t0\tk\tv\n",
        )
        .expect("write");
        let shown = super::describe_cookie_source(&req_with(
            Some(profile.to_str().expect("utf8 path")),
            None,
        ));
        assert!(
            shown.contains("brave-instagram"),
            "expected the profile name in {shown:?}"
        );
    }

    /// A single-site override must not leak into another site's job. Handing a
    /// TikTok profile to the Instagram job is exactly the cross-session
    /// contamination this guard exists to prevent.
    #[test]
    fn cookie_override_only_touches_jobs_of_the_chosen_site() {
        let file = std::path::Path::new("/tmp/tiktok-profile.txt");
        let mut jobs: Vec<(crate::application::ScrapeRequest, String, String, String)> = vec![
            (
                req_with(Some("/site/tiktok.txt"), None),
                "tiktok".to_string(),
                "tiktok:user".to_string(),
                "videos".to_string(),
            ),
            (
                req_with(Some("/site/instagram.txt"), None),
                "instagram".to_string(),
                "instagram:user".to_string(),
                "posts".to_string(),
            ),
        ];
        super::apply_cookie_file_to_site(&mut jobs, file, &["tiktok".to_string()]);
        assert_eq!(
            jobs[0].0.cookies_file.as_deref(),
            Some(file),
            "the chosen site must adopt the profile"
        );
        assert_eq!(
            jobs[1].0.cookies_file.as_deref(),
            Some(std::path::Path::new("/site/instagram.txt")),
            "another site must keep its own cookies"
        );
    }

    /// Choosing a profile must clear any browser-cookie source, otherwise the
    /// backend receives both and the browser session silently wins.
    #[test]
    fn cookie_override_clears_browser_cookies() {
        let mut jobs: Vec<(crate::application::ScrapeRequest, String, String, String)> = vec![(
            req_with(None, Some("brave")),
            "tiktok".to_string(),
            "tiktok:user".to_string(),
            "videos".to_string(),
        )];
        super::apply_cookie_file_to_site(
            &mut jobs,
            std::path::Path::new("/tmp/p.txt"),
            &["tiktok".to_string()],
        );
        assert_eq!(jobs[0].0.cookies_from_browser, None);
        assert!(jobs[0].0.cookies_file.is_some());
    }

    /// An unknown site key must not be treated as "matches everything": that is
    /// what made the direct-URL flow, which passed `""`, offer every profile
    /// regardless of relevance.
    #[test]
    fn unknown_site_does_not_match_profiles() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let cookies_dir = dir.path().join("cookies");
        std::fs::create_dir_all(&cookies_dir).expect("mkdir");
        std::fs::write(
            cookies_dir.join("p.txt"),
            b"# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tTRUE\t0\tk\tv\n",
        )
        .expect("write");
        // `has_cookies_for` consults the real profile store, so only assert the
        // domain-matching contract through the helper's own inputs.
        let unknown_domains = crate::config::cookies::domains_for_site("");
        assert!(
            unknown_domains.is_empty(),
            "an empty site key must resolve to no domains, not all domains"
        );
    }

    // ─── Username normalisation ─────────────────────────────────────────────

    /// The typed value round-trips apart from surrounding whitespace. Keeping
    /// the `@` matters: it is stripped where the URL is built, and stripping
    /// it here changed the text under the user on a revisit.
    #[test]
    fn username_keeps_the_at_sign_the_user_typed() {
        use super::username_prompt_value;
        assert_eq!(username_prompt_value("@user"), "@user");
        assert_eq!(username_prompt_value("  @user  "), "@user");
        assert_eq!(username_prompt_value("user"), "user");
    }

    /// A lone `@` must not collapse to "no answer", or a single stray
    /// character would eject the user from the flow.
    #[test]
    fn a_lone_at_sign_is_not_an_empty_answer() {
        use super::username_prompt_value;
        assert!(!username_prompt_value("@").is_empty());
        assert!(!username_prompt_value("   @   ").is_empty());
        assert!(username_prompt_value("   ").is_empty());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod back_chain_tests {
    use super::{direct_url_jobs, distinct_sites};
    use crate::application::scraper::ScrapeRequest;
    use crate::config::Config;

    fn job(site: &str) -> super::ScrapeJob {
        (
            ScrapeRequest::default(),
            site.to_string(),
            format!("{site}:someone"),
            "posts".to_string(),
        )
    }

    #[test]
    fn distinct_sites_sorts_and_dedupes() {
        // The cookie filter is only useful if a site appears once, otherwise
        // the same profile is offered twice in the ranking.
        let sites = distinct_sites(&[job("tiktok"), job("instagram"), job("tiktok")]);
        assert_eq!(sites, vec!["instagram".to_string(), "tiktok".to_string()]);
    }

    #[test]
    fn the_cookie_question_only_exists_when_it_was_shown() {
        use super::should_ask_cookies;
        // Without a TTY there is nobody to answer, and with no stored profile
        // there is nothing to choose. A step back aimed at a question that was
        // never shown lands on the same preview, which is the bug this guards.
        assert!(!should_ask_cookies(false, 0), "no TTY, no profiles");
        assert!(
            !should_ask_cookies(true, 0),
            "no profiles means nothing to ask about"
        );
        assert!(!should_ask_cookies(false, 3), "a pipe cannot answer");
        assert!(should_ask_cookies(true, 1), "a TTY with a profile asks");
    }

    #[test]
    fn direct_url_jobs_keeps_every_pasted_url() {
        // The batch is rebuilt on every pass of the cookie/preview loop, so
        // losing a URL here would silently drop downloads after a step back.
        let cfg = Config::default();
        let urls = vec![
            "https://www.tiktok.com/@user/video/1".to_string(),
            "https://www.instagram.com/reel/abc/".to_string(),
        ];
        let jobs = direct_url_jobs(&urls, &cfg);
        assert_eq!(jobs.len(), 2);
        let rebuilt = direct_url_jobs(&urls, &cfg);
        assert_eq!(
            rebuilt
                .iter()
                .map(|(_, s, ..)| s.clone())
                .collect::<Vec<_>>(),
            jobs.iter().map(|(_, s, ..)| s.clone()).collect::<Vec<_>>(),
            "rebuilding after a step back must yield the same batch"
        );
    }
}
