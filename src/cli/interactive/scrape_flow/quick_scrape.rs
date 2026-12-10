use inquire::Text;

use crate::application::planner::AccountCtx;
use crate::cli::interactive::content::{ContentKind, build_tagged_urls, prompt_content_kinds};
use crate::cli::interactive::menu::Step;
use crate::config;

use super::cookie_flow::prompt_cookie_override;
use super::jobs_for_account;
use super::preview_and_execute;

pub(super) fn site_options_with_fallbacks(fallbacks: &[&str]) -> Vec<String> {
    let mut opts: Vec<String> = Vec::new();
    if let Some(dir) = crate::config::sites_dir()
        && let Ok(rd) = std::fs::read_dir(&dir)
    {
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "toml")
                && let Some(stem) = e.path().file_stem().and_then(|n| n.to_str())
            {
                opts.push(stem.to_string());
            }
        }
    }
    // Ensure registry sites appear even without a file yet (e.g. threads before install)
    for spec in crate::sites::registry::all_specs() {
        if !opts.iter().any(|s| s == spec.id) {
            opts.push(spec.id.to_string());
        }
    }
    for fb in fallbacks {
        if !opts.iter().any(|s| s == fb) {
            opts.push((*fb).to_string());
        }
    }
    // Plugin gating: sites backed by an optional provider only appear when
    // the plugin is installed and enabled (threads → threadstractormf,
    // tiktok → tikstractormf).
    if !crate::plugins::threads_enabled() {
        opts.retain(|s| s != "threads");
    }
    if !crate::plugins::tiktok_enabled() {
        opts.retain(|s| s != "tiktok");
    }
    opts.sort();
    opts
}

/// Normalise what the user typed for a username: trim surrounding whitespace
/// and nothing else.
///
/// A leading `@` is deliberately kept. It is stripped later, where the value is
/// turned into a URL, and stripping it here made the text change under the user
/// when a question was revisited — and reduced a lone `@` to an empty string,
/// which the caller could not tell apart from no answer at all.
pub(crate) fn username_prompt_value(raw: &str) -> String {
    raw.trim().to_string()
}

/// Ask for the account to scrape. Returns `None` when the user steps back, in
/// which case the caller shows the previous question again; `initial` carries
/// whatever was typed before so only the wrong part has to be corrected.
fn username_prompt(site: &str, initial: &str) -> Option<String> {
    let prompt = if site == "facebook" {
        "Profile ID or URL (e.g. 123..., https://www.facebook.com/profile.php?id=...):"
    } else if site == "instagram" {
        "Username or ID (without @):"
    } else {
        "Username (without @):"
    };
    match crate::cli::interactive::menu::input_text_back(
        &crate::i18n::tf("download_content_site", &[("site", site)]),
        prompt,
        "someuser",
        "",
        initial,
    ) {
        Step::Value(v) => Some(username_prompt_value(&v)),
        Step::Back | Step::Cancel => None,
    }
}

pub(super) fn prompt_quick_scrape() {
    let cfg = config::load().unwrap_or_default();

    // Site selection from sites/*.toml (+ fallbacks)
    let mut fallbacks = vec!["instagram", "twitter", "vsco", "facebook"];
    if crate::plugins::tiktok_enabled() {
        fallbacks.insert(1, "tiktok");
    }
    let site_opts = site_options_with_fallbacks(&fallbacks);

    // Decorated Browser with fixed chrome `╭ SCRAPMF v1.7.0 ─ Download content ─╮`
    // Rebuilt whenever the flow returns to this question.
    let site_opts_ui = |site_opts: &[String]| -> Vec<(String, Vec<String>)> {
        site_opts
            .iter()
            .map(|k| {
                let spec = crate::sites::registry::find_by_id(k);
                let details = if let Some(s) = spec {
                    // TikTok's backend is the tikstractormf plugin when it is
                    // enabled, falling back to gallery-dl otherwise — reflect the
                    // effective backend instead of the static registry value.
                    let backend = if s.id == "tiktok" && crate::plugins::tiktok_enabled() {
                        "Tikstractormf (plugin)".to_string()
                    } else {
                        format!("{:?}", s.backend)
                    };
                    vec![
                        format!("pattern: {}", s.patterns.join(", ")),
                        format!("backend: {backend}"),
                        format!("kinds: {}", s.content_kinds.join(", ")),
                    ]
                } else {
                    vec!["custom site (sites/*.toml)".to_string()]
                };
                (crate::cli::interactive::theme::brand_site_label(k), details)
            })
            .collect()
    };

    // site ⇄ username ⇄ content. Esc steps back one question instead of
    // discarding the run, and the username is kept so a typo is corrected in
    // place rather than retyped.
    let mut username_answer = String::new();
    // Labelled at both levels so Esc can walk back through the whole flow:
    // preview → cookies → content → username → site.
    'wizard: loop {
        let site_name = loop {
            // Rebuilt each time so a step back re-renders the full list.
            let site_list = site_opts_ui(&site_opts);
            let idx = match crate::cli::interactive::menu::pick_single(
                &crate::i18n::t("download_content"),
                site_list,
            ) {
                Step::Value(i) => i,
                // First question of the flow: Esc leaves.
                Step::Back | Step::Cancel => return,
            };
            let site = site_opts[idx].clone();
            // Re-ask rather than treat a bare "@" as no answer: previously an
            // input that normalised to empty looked like a step back, so the
            // user was thrown out of the flow for a typo instead of fixing it.
            let typed = loop {
                match username_prompt(&site, &username_answer) {
                    Some(t) if t.is_empty() => {
                        println!("⚠ Enter a username");
                        continue;
                    }
                    Some(t) => break t,
                    None => break String::new(),
                }
            };
            if typed.is_empty() {
                // Esc at the username returns to the site list.
                continue;
            }
            username_answer = typed;
            break site;
        };

        let raw_input = username_answer.clone();
        // Labelled so Esc on the cookie question re-asks this content list.
        'kinds: loop {
            let kinds = match prompt_content_kinds(
                &site_name,
                &crate::cli::interactive::theme::brand_account_label(&format!(
                    "{site_name}:{raw_input}"
                )),
            ) {
                Step::Value(k) if k.is_empty() => {
                    println!("{}", crate::i18n::t("no_content_selected"));
                    return;
                }
                Step::Value(k) => k,
                // Esc at content returns to the username, keeping its text.
                Step::Back => {
                    match username_prompt(&site_name, &username_answer) {
                        Some(typed) => username_answer = typed,
                        // Esc again steps back to the site list, which is what
                        // the outer label is for.
                        None => continue 'wizard,
                    }
                    // The username changed, so the content list is asked again.
                    continue 'kinds;
                }
                Step::Cancel => return,
            };
            // Facebook: accept ID or full profile URL (profile.php?id=, people/Name/ID, fb.com, etc.)
            // Instagram: accept ID (7-19 digits) as before. Both resolve ID → username.
            let (raw_is_id, raw_id, display_for_menu) = if site_name == "instagram"
                && crate::application::instagram_resolver::is_id_like(&raw_input)
            {
                let id = crate::application::instagram_resolver::normalize_id(&raw_input);
                (true, id.clone(), id)
            } else if site_name == "facebook" {
                if let Some(extracted) =
                    crate::application::facebook_resolver::extract_identifier(&raw_input)
                {
                    let is_id = crate::application::facebook_resolver::is_id_like(&extracted);
                    if is_id {
                        let nid = crate::application::facebook_resolver::normalize_id(&extracted);
                        (true, nid.clone(), nid)
                    } else {
                        (false, String::new(), extracted)
                    }
                } else {
                    (
                        false,
                        String::new(),
                        raw_input.trim().trim_start_matches('@').to_string(),
                    )
                }
            } else {
                (
                    false,
                    String::new(),
                    raw_input.trim().trim_start_matches('@').to_string(),
                )
            };
            // Keep original ID for facebook URL building (pages use profile.php?id=ID, not sanitized title)
            let facebook_id_for_url: Option<String> = if site_name == "facebook" && raw_is_id {
                Some(raw_id.clone())
            } else {
                None
            };

            // Content menu — same cycle as username (choose content before cookies/resolve)

            // Site config (raw, not yet baked with username)
            let site_cfg = cfg.sites.get(site_name.as_str()).cloned();
            let extractor_options_raw = site_cfg
                .as_ref()
                .map(|s| s.extractor.clone())
                .unwrap_or_default();
            let directory_template_raw =
                site_cfg.as_ref().and_then(|s| s.directory_template.clone());
            // Session precedence is resolved once, by the shared helper, so the
            // wizard cannot drift from the CLI, profiles and tasks: a per-run
            // pick > a named profile > the site's cookies file > the single
            // global browser choice > a deprecated per-site field.
            let (site_cookies_file, site_cookies_browser) = crate::config::cookies::resolve_session(
                site_cfg.as_ref().and_then(|s| s.cookie_profile.as_deref()),
                None,
                None,
                cfg.general.cookies_from_browser.clone(),
                site_cfg.as_ref(),
            );
            let rate_limit = site_cfg.as_ref().and_then(|s| s.rate_limit.clone());
            let archive = site_cfg.as_ref().and_then(|s| s.archive.clone());
            let extra_args = site_cfg
                .as_ref()
                .map(|s| s.extra_args.clone())
                .unwrap_or_default();
            let filename_template = site_cfg.as_ref().and_then(|s| s.filename_template.clone());

            // Everything from here to the preview is re-runnable, because Esc on the
            // preview comes back to the cookie question and the batch is rebuilt from
            // the URLs with the new session.
            loop {
                // Per-run cookie override comes BEFORE ID resolution so resolver uses
                // the same session that will be used for downloading (same cycle as username).
                let pick = match prompt_cookie_override(std::slice::from_ref(&site_name)) {
                    Step::Value(p) => p,
                    // Esc on cookies goes back to the content list; the site and the
                    // username typed so far are kept.
                    Step::Back => continue 'kinds,
                    Step::Cancel => return,
                };
                let cookie_override = pick.file.clone();
                let (cookies_file_for_resolve, cookies_browser_for_resolve) =
                    if let Some(ref ov) = cookie_override {
                        (Some(ov.as_path()), None)
                    } else {
                        (
                            site_cookies_file.as_deref(),
                            site_cookies_browser.as_deref(),
                        )
                    };

                // Now resolve ID → username if needed, using the final cookies
                let username = if raw_is_id {
                    let res = if site_name == "instagram" {
                        crate::application::instagram_resolver::resolve_instagram_username(
                            &raw_id,
                            cookies_file_for_resolve,
                            cookies_browser_for_resolve,
                        )
                    } else if site_name == "facebook" {
                        crate::application::facebook_resolver::resolve_facebook_id_to_username(
                            &raw_id,
                            cookies_file_for_resolve,
                            cookies_browser_for_resolve,
                        )
                    } else {
                        Err(anyhow::anyhow!("unsupported site for ID"))
                    };
                    match res {
                        Ok(u) => {
                            println!("→ {} → @{} (resolved)", raw_id, u);
                            u
                        }
                        Err(e) => {
                            let site_label = if site_name == "facebook" { "FB" } else { "IG" };
                            crate::output::print_error(&crate::i18n::tf(
                                "could_not_resolve_id",
                                &[("e", &e.to_string()), ("site", site_label)],
                            ));
                            crate::output::print_help(&crate::i18n::t("error_stays_visible"));
                            let _ = Text::new(&crate::i18n::t("press_enter_to_go_back"))
                                .with_render_config(crate::cli::interactive::theme::render_config())
                                .prompt();
                            return;
                        }
                    }
                } else {
                    display_for_menu.clone()
                };

                let tagged = if site_name == "facebook"
                    && let Some(id) = &facebook_id_for_url
                {
                    vec![
                        (
                            ContentKind::Posts,
                            format!("https://www.facebook.com/profile.php?id={id}/photos"),
                        ),
                        (
                            ContentKind::Albums,
                            format!("https://www.facebook.com/profile.php?id={id}/photos_albums"),
                        ),
                        (
                            ContentKind::Videos,
                            format!("https://www.facebook.com/profile.php?id={id}/videos/"),
                        ),
                    ]
                } else {
                    build_tagged_urls(&site_name, &username)
                };
                // Final cookies for the jobs: override wins over site config.
                let (cookies_file, cookies_from_browser) = if let Some(ref ov) = pick.file {
                    (Some(ov.clone()), None)
                } else {
                    (site_cookies_file.clone(), site_cookies_browser.clone())
                };
                let account = AccountCtx {
                    site: site_name.clone(),
                    username: username.clone(),
                    kinds: kinds.clone(),
                    tagged,
                    directory_template: directory_template_raw.clone(),
                    extractor_options: extractor_options_raw.clone(),
                    extra_args: extra_args.clone(),
                    cookies_file,
                    cookies_from_browser,
                    archive: archive.clone(),
                    rate_limit: rate_limit.clone(),
                    filename_template: filename_template.clone(),
                    profile_name: username.clone(),
                    output_dir: cfg.general.output_dir.clone(),
                };
                let jobs = match jobs_for_account(&account) {
                    Ok(j) => j,
                    Err(reason) => {
                        println!("⚠ {username} — {reason}");
                        continue 'kinds;
                    }
                };
                match preview_and_execute(jobs, &cfg) {
                    Step::Value(()) | Step::Cancel => return,
                    Step::Back => {
                        if !pick.asked {
                            continue 'kinds;
                        }
                    }
                }
            }
        }
    }
}
