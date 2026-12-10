use std::path::Path;

use inquire::Text;

use super::super::profiles::{edit_profile_menu, prompt_new_profile_accounts};
use super::super::{
    ask_nonempty, clear_screen, edit_with_editor, select_menu, select_menu_with_details,
    theme::render_config,
};

pub(super) fn capture_browser_options() -> Vec<String> {
    let present: Vec<&crate::browsers::BrowserChannel> = crate::browsers::CHANNELS
        .iter()
        .filter(|c| {
            crate::browsers::binary_for(c).is_some()
                || crate::browsers::find_cookie_db(c, "Cookies").is_some()
                || crate::browsers::find_cookie_db(c, "cookies.sqlite").is_some()
        })
        .collect();
    // Only offer browsers that are actually present on this machine; never
    // fall back to the full channel list, which made every browser look
    // selectable even when it was not installed.
    present.iter().map(|c| c.display.to_string()).collect()
}

/// Wizard: pick browser + networks, capture their session cookies into a
/// new named profile. Firefox uses direct SQLite reads; Chromium-family
/// browsers (Brave/Chrome/…) use keyring-based decryption.
pub(super) fn create_profile_wizard() {
    use crate::config::cookies;
    let browsers = capture_browser_options();
    if browsers.is_empty() {
        println!("{}", crate::i18n::t("no_browsers_detected"));
        return;
    }
    let b_idx = match crate::cli::interactive::menu::pick_single(
        &crate::i18n::t("config_cookie_capture_browser"),
        browsers
            .iter()
            .map(|b| {
                (
                    b.clone(),
                    vec![crate::i18n::tf("capture_from", &[("browser", b)])],
                )
            })
            .collect(),
    ) {
        crate::cli::interactive::menu::Step::Value(i) => i,
        _ => return,
    };
    let browser = browsers[b_idx].clone();

    // Network multi-select with an "All" shortcut. Plugin-backed networks
    // (threads) only appear while their plugin is enabled.
    let mut networks: Vec<&str> = vec![
        "instagram",
        "tiktok",
        "twitter",
        "vsco",
        // Facebook was missing here even though `domains_for_site` supports it,
        // so its cookies were unreachable from the wizard.
        "facebook",
    ];
    if crate::plugins::threads_enabled() {
        networks.push("threads");
    }
    let net_opts: Vec<(String, Vec<String>)> = {
        let mut v = vec![(
            crate::i18n::t("all_networks"),
            vec![crate::i18n::t("select_all")],
        )];
        v.extend(networks.iter().map(|s| {
            (
                super::super::theme::brand_site_label(s),
                vec![crate::i18n::tf("domain_colon", &[("domain", s)])],
            )
        }));
        v
    };
    let picked_idxs = match crate::cli::interactive::menu::pick_multi(
        &crate::i18n::t("config_cookie_capture_networks"),
        net_opts.clone(),
        &[],
    ) {
        crate::cli::interactive::menu::Step::Value(v) => v,
        _ => return,
    };
    let picked_raw: Vec<String> = picked_idxs
        .into_iter()
        .filter_map(|i| net_opts.get(i).map(|(l, _)| l.clone()))
        .collect();
    if picked_raw.is_empty() {
        super::notice(&[crate::i18n::t("no_networks_selected")]);
        return;
    }
    // Labels carry ANSI; map back to clean keys via brand_site_label output.
    let mut sites: Vec<String> = Vec::new();
    for picked in &picked_raw {
        if *picked == crate::i18n::t("all_networks") {
            sites.extend(networks.iter().map(|site| (*site).to_string()));
            continue;
        }
        for net in &networks {
            if super::super::theme::brand_site_label(net) == *picked {
                sites.push((*net).to_string());
                break;
            }
        }
    }
    sites.sort();
    sites.dedup();

    let suggested = format!("{}-{}", browser.to_lowercase(), sites.join("-"));
    let Some(name) = Text::new(&crate::i18n::t("profile_name"))
        .with_default(&suggested)
        .prompt()
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return;
    };

    let result = if browser.eq_ignore_ascii_case("firefox") {
        cookies::capture_firefox(&sites, &name)
    } else {
        cookies::capture_chromium(&browser, &sites, &name)
    };
    match result {
        Ok((path, count)) => super::notice(&[
            crate::i18n::tf(
                "cookies_captured_count",
                &[
                    ("count", &count.to_string()),
                    ("path", &path.display().to_string()),
                ],
            ),
            crate::i18n::t("cookie_files_grant_access_warning"),
        ]),
        Err(e) => super::notice(&[crate::i18n::tf("error_x", &[("e", &e.to_string())])]),
    }
}

pub(super) fn cookie_profiles_menu() {
    use crate::config::cookies;
    loop {
        clear_screen();
        let count = cookies::list_profiles().len();
        let browse_label = if count == 0 {
            crate::i18n::t("browse_profiles")
        } else {
            crate::i18n::tf("browse_profiles_count", &[("count", &count.to_string())])
        };
        let choices: Vec<String> = vec![
            browse_label,
            crate::i18n::t("create_profile_capture_browser"),
            crate::i18n::t("import_profile_from_file_paste"),
            crate::i18n::t("back"),
        ];
        let choice = match select_menu(&crate::i18n::t("cookie_profiles"), choices).prompt() {
            Ok(c) => c,
            Err(_) => return,
        };
        if choice.starts_with(&crate::i18n::t("browse_profiles")) {
            browse_profiles_menu();
        } else if choice.starts_with(&crate::i18n::t("create_profile_capture_browser")) {
            create_profile_wizard();
        } else if choice.starts_with(&crate::i18n::t("import_profile_from_file_paste")) {
            import_profile_submenu();
        } else {
            return;
        }
    }
}

fn browse_profiles_menu() {
    use crate::config::cookies;
    loop {
        let names = cookies::list_profiles();
        if names.is_empty() {
            super::notice(&[crate::i18n::t("no_profiles_yet_create_import")]);
            return;
        }
        let rows: Vec<String> = names
            .iter()
            .map(|name| match cookies::profile_summary(name) {
                Ok(summary) => format!("{name}  — {summary}"),
                Err(e) => format!("{name}  — ⚠ {e}"),
            })
            .collect();
        let Ok(picked_row) =
            select_menu(&crate::i18n::t("browse_profiles_select_one"), rows).prompt()
        else {
            return;
        };
        let name = picked_row.split("  — ").next().unwrap_or("").to_string();
        if !name.is_empty() {
            profile_detail_menu(&name);
        }
    }
}

fn profile_detail_menu(name: &str) {
    use crate::config::cookies;
    loop {
        // Header rendered inside the chrome: printed with `println!` it was
        // covered by the menu that opened next, so the summary and path of
        // the selected profile were never actually shown.
        let summary = match cookies::profile_summary(name) {
            Ok(s) => s,
            Err(e) => format!("⚠ {e}"),
        };
        let path = cookies::profile_path(name)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let choices: Vec<String> = vec![
            "View details".into(),
            "Refresh — re-capture from browser".into(),
            "Delete profile".into(),
            crate::i18n::t("back"),
        ];
        let choice = match select_menu_with_details(
            &format!("Profile: {name}"),
            vec![summary.clone(), path.clone()],
            choices,
        )
        .prompt()
        {
            Ok(c) => c,
            Err(_) => return,
        };
        match choice.as_str() {
            "View details" => {
                let mut lines = vec![summary.to_string(), format!("File: {path}")];
                if let Some(p) = cookies::profile_path(name)
                    && let Ok(content) = std::fs::read_to_string(p)
                {
                    match cookies::parse_source_metadata(&content) {
                        Some(meta) => lines.push(format!(
                            "Source: {} — networks: {}",
                            meta.browser,
                            meta.networks.join(", ")
                        )),
                        None => {
                            lines.push("Source: manual import (no browser metadata)".to_string());
                        }
                    }
                }
                super::notice(&lines);
            }
            "Refresh — re-capture from browser" => {
                let result = cookies::refresh_profile(name);
                match result {
                    Ok(cookies::Refresh::Done { path, count }) => super::notice(&[
                        format!("✔ refreshed {count} cookie(s) → {}", path.display()),
                        "✔ accounts using this profile need no changes".to_string(),
                    ]),
                    Ok(cookies::Refresh::ManualImportRequired) => super::notice(&[
                        "ℹ This profile was imported manually — it has no browser to re-capture from."
                            .to_string(),
                        "  Re-export with 'Get cookies.txt LOCALLY' while logged in, then use"
                            .to_string(),
                        "  Import profile → From file / Paste.".to_string(),
                    ]),
                    Err(e) => super::notice(&[
                        format!("✖ refresh failed: {e}"),
                        "  tip: is the browser closed? Try again, or re-create with Create profile"
                            .to_string(),
                    ]),
                }
            }
            "Delete profile" => {
                // Destructive: Enter keeps the profile, `y` deletes it.
                let ok = crate::cli::interactive::menu::confirm_back(
                    &crate::i18n::t("cookie_profiles"),
                    &format!("Delete profile '{name}'?"),
                    false,
                    true,
                )
                .value()
                .unwrap_or(false);
                if !ok {
                    // Previously nothing was printed here and the menu simply
                    // redrew, so declining a destructive action looked exactly
                    // like the button being dead.
                    super::notice(&[format!("kept '{name}' — nothing was deleted")]);
                    continue;
                }
                match cookies::delete_profile(name) {
                    Ok(true) => {
                        super::notice(&[format!("✔ deleted '{name}'")]);
                        return;
                    }
                    Ok(false) => {
                        super::notice(&[
                            format!("✖ '{name}' no longer exists"),
                            "  it may have been deleted from another screen".to_string(),
                        ]);
                    }
                    Err(e) => {
                        super::notice(&[format!("✖ delete failed: {e}")]);
                    }
                }
            }
            _ => return,
        }
    }
}

fn import_profile_submenu() {
    import_profile_submenu_prefilled("")
}

fn import_profile_submenu_prefilled(default_name: &str) {
    loop {
        clear_screen();
        let choices: Vec<String> = vec![
            "Import from file — select cookies.txt".into(),
            "Import from paste — open $EDITOR".into(),
            crate::i18n::t("back"),
        ];
        let choice = match select_menu("Import profile", choices).prompt() {
            Ok(c) => c,
            Err(_) => return,
        };
        match choice.as_str() {
            "Import from file — select cookies.txt" => {
                import_from_file_flow(default_name);
            }
            "Import from paste — open $EDITOR" => {
                import_from_paste_flow(default_name);
            }
            _ => return,
        }
    }
}

fn import_from_file_flow(default_name: &str) {
    use crate::config::cookies;
    let Some(name) = (if default_name.is_empty() {
        ask_nonempty("Profile name:")
    } else {
        let input = Text::new("Profile name:")
            .with_default(default_name)
            .prompt()
            .ok()
            .map(|s| s.trim().to_string());
        input.filter(|s| !s.is_empty())
    }) else {
        return;
    };
    let Some(src) = Text::new("Path to cookies.txt file:")
        .with_help_message("e.g. /tmp/cookies.txt or ~/Downloads/cookies.txt")
        .prompt()
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let src_path = Path::new(&src);
    let src_expanded = crate::util::expand_tilde(src_path);
    let content = match std::fs::read_to_string(&src_expanded) {
        Ok(c) => c,
        Err(e) => {
            super::notice_in(
                &crate::i18n::t("cookie_profiles"),
                &[format!("✖ cannot read {}: {e}", src_expanded.display())],
            );
            return;
        }
    };
    match cookies::save_profile(&name, &content) {
        Ok(path) => {
            let count = cookies::load_profile(&name).map(|v| v.len()).unwrap_or(0);
            super::notice(&[format!("✔ imported {count} cookie(s) → {}", path.display())]);
        }
        Err(e) => super::notice(&[
            format!("✖ invalid cookies file: {e}"),
            "  Expected Netscape format (7 tab-separated fields).".to_string(),
        ]),
    }
}

fn import_from_paste_flow(default_name: &str) {
    use crate::config::cookies;
    let Some(name) = (if default_name.is_empty() {
        ask_nonempty("Profile name:")
    } else {
        let input = Text::new("Profile name:")
            .with_default(default_name)
            .prompt()
            .ok()
            .map(|s| s.trim().to_string());
        input.filter(|s| !s.is_empty())
    }) else {
        return;
    };
    let path = match cookies::profile_path(&name) {
        Some(p) => p,
        None => return,
    };
    let template = "# Netscape HTTP Cookie File\n# Paste your exported cookies below.\n# Get them with the 'Get cookies.txt LOCALLY' extension while logged in.\n# 1. Install the extension in your browser\n# 2. Log in to the site (instagram.com, tiktok.com, etc.)\n# 3. Click the extension → Export → Copy\n# 4. Paste below this header, save and close the editor.\n\n";
    // Only write template if file doesn't exist, to avoid overwriting existing profile
    if !path.exists() {
        let _ = std::fs::write(&path, template);
    } else {
        // Ensure header exists for guidance
        if let Ok(existing) = std::fs::read_to_string(&path)
            && !existing.contains("Netscape HTTP Cookie File")
        {
            let _ = std::fs::write(&path, format!("{template}{existing}"));
        }
    }
    edit_with_editor(&path);
    match cookies::load_profile(&name) {
        Ok(list) => super::notice_in("Profiles", &[format!("✔ saved {} cookie(s)", list.len())]),
        Err(e) => super::notice_in(
            "Profiles",
            &[format!("✖ invalid profile ({e}) — delete or fix {path:?}")],
        ),
    }
}

pub(super) fn manage_profiles() {
    let dir = match crate::config::profiles_dir() {
        Some(d) => d,
        None => {
            eprintln!("error: cannot determine profiles dir");
            return;
        }
    };
    let _ = std::fs::create_dir_all(&dir);
    loop {
        clear_screen();
        let mut entries: Vec<String> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if let Some(name) = e.path().file_stem().and_then(|n| n.to_str())
                    && e.path().extension().is_some_and(|ext| ext == "toml")
                {
                    entries.push(name.to_string());
                }
            }
        }
        entries.sort();
        let mut options: Vec<String> = Vec::new();
        options.push("Create new profile".to_string());
        // Entries show account counts inline (replaces the old "List all")
        for n in &entries {
            let p = dir.join(format!("{n}.toml"));
            let suffix = match std::fs::read_to_string(&p)
                .ok()
                .and_then(|s| toml::from_str::<crate::config::Profile>(&s).ok())
            {
                Some(prof) => {
                    let total: usize = prof.accounts.values().map(|v| v.len()).sum();
                    format!(" — {} site(s), {} account(s)", prof.accounts.len(), total)
                }
                None => " — parse error".to_string(),
            };
            options.push(format!("{n}{suffix}"));
        }
        options.push(crate::i18n::t("back").to_string());

        // Strip the count suffix so a bare entry name can be matched
        let selected = match select_menu(&crate::i18n::t("manage_profiles"), options).prompt() {
            Ok(c) => c.split(" — ").next().unwrap_or(&c).to_string(),
            Err(_) => return,
        };
        if selected == crate::i18n::t("back") {
            return;
        }
        if selected == "Create new profile" {
            let name = match Text::new("Profile id (filename without .toml):")
                .with_render_config(render_config())
                .with_placeholder("example_person")
                .prompt()
            {
                Ok(s) => s.trim().to_string(),
                Err(_) => continue,
            };
            if name.is_empty() || name.contains('/') || name.contains('.') {
                eprintln!("error: invalid name");
                continue;
            }
            let path = dir.join(format!("{name}.toml"));
            if path.exists() {
                eprintln!("error: {name}.toml already exists, choose Edit");
                continue;
            }
            // Guided account creation — TOML pre-filled with real values
            let profile = prompt_new_profile_accounts(&name);
            match crate::config::write_profile_file(&path, &profile) {
                Ok(()) => super::notice_in("Profiles", &[format!("✔ Created {}", path.display())]),
                Err(e) => {
                    super::notice_in("Profiles", &[format!("✖ write profile: {e}")]);
                    continue;
                }
            }
            // Continue with the menu-driven edit flow
            edit_profile_menu(&name, &path);
        } else if entries.contains(&selected) {
            // Selected an existing profile — open its submenu
            let path = dir.join(format!("{selected}.toml"));
            edit_profile_menu(&selected, &path);
        }
    }
}
