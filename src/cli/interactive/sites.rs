#[path = "sites_cookie_profiles/mod.rs"]
mod cookie_profiles;
pub(super) fn manage_profiles() {
    cookie_profiles::manage_profiles();
}

use super::{clear_screen, edit_with_editor, select_menu};
use std::path::Path;

use inquire::Text;

/// Show a result inside the Browser chrome and wait for acknowledgement.
///
/// The menus here draw on the alternate screen, so a `println!` issued between
/// two of them was covered the moment the next box appeared — the action
/// looked like it had done nothing. This renders in the same chrome as every
/// other prompt.
pub(super) fn notice(lines: &[String]) {
    crate::cli::interactive::menu::notice(&crate::i18n::t("cookie_profiles"), lines);
}

/// As [`notice`], for the settings and site menus.
pub(super) fn notice_in(context: &str, lines: &[String]) {
    crate::cli::interactive::menu::notice(context, lines);
}

pub(super) fn configuration_submenu() {
    use crate::cli::interactive::browser::{Browser, Outcome};

    // Live data for the right pane
    let sites: Vec<String> = crate::config::sites_dir()
        .and_then(|dir| std::fs::read_dir(&dir).ok())
        .map(|rd| {
            let mut v: Vec<String> = rd
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
                .filter_map(|e| {
                    e.path()
                        .file_stem()
                        .and_then(|n| n.to_str())
                        .map(String::from)
                })
                .collect();
            // plugin gating mirrors the menus that consume these entries
            if !crate::plugins::threads_enabled() {
                v.retain(|n| n != "threads");
            }
            v.sort();
            v
        })
        .unwrap_or_default();
    let profiles_count = crate::config::profiles_dir()
        .and_then(|dir| std::fs::read_dir(&dir).ok())
        .map(|rd| rd.flatten().count())
        .unwrap_or(0);
    let cfg = crate::config::load().unwrap_or_default();

    loop {
        let outcome = Browser::new(crate::i18n::t("configuration"))
            .entry(
                crate::i18n::t("cookie_profiles"),
                vec![
                    crate::i18n::t("named_cookie_sets_captured"),
                    crate::i18n::t("used_by_accounts_private_content"),
                ],
            )
            .entry(crate::i18n::t("manage_sites"), {
                let mut d = vec![crate::i18n::t("site_configs_editable_editor")];
                if sites.is_empty() {
                    d.push(crate::i18n::t("none_found_indented"));
                }
                d.extend(sites.iter().map(|s| format!("  · {s}")));
                d
            })
            .entry(
                crate::i18n::t("manage_profiles"),
                vec![crate::i18n::tf(
                    "saved_scraping_profiles_count",
                    &[("count", &profiles_count.to_string())],
                )],
            )
            .entry(
                crate::i18n::t("general_settings"),
                vec![
                    crate::i18n::tf(
                        "output_dir_colon",
                        &[(
                            "path",
                            &crate::config::expand_output_dir(&cfg.general.output_dir)
                                .display()
                                .to_string(),
                        )],
                    ),
                    {
                        let st = if cfg.general.archive {
                            crate::i18n::t("on")
                        } else {
                            crate::i18n::t("off")
                        };
                        crate::i18n::tf("archive_colon", &[("state", &st)])
                    },
                ],
            )
            .entry(
                crate::i18n::t("back"),
                vec![crate::i18n::t("return_to_main_menu").to_string()],
            )
            .run();

        let choice = match outcome {
            Outcome::Picked(i) => i,
            _ => {
                clear_screen();
                return;
            }
        };
        match choice {
            0 => {
                cookie_profiles::cookie_profiles_menu();
                clear_screen();
            }
            1 => {
                manage_sites();
                clear_screen();
            }
            2 => {
                manage_profiles();
                clear_screen();
            }
            3 => {
                general_settings_menu();
                clear_screen();
            }
            _ => {
                clear_screen();
                return;
            }
        }
    }
}

/// `YYYY-MM-DD` for a file's modification time, or an empty string.
///
/// The date matters here more than usual: Chrome-family channels each use their
/// own profile directory, so a machine with two installs of the same browser can
/// show an untouched-but-present database next to the live one. The size alone
/// does not reveal which is current.
fn cookie_db_mtime(path: &std::path::Path) -> String {
    let Ok(md) = std::fs::metadata(path) else {
        return String::new();
    };
    let Ok(mtime) = md.modified() else {
        return String::new();
    };
    let secs = mtime
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // civil_from_days, same algorithm the run-log stamp uses.
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Pick the one browser every site takes its session from.
///
/// Reuses the same channel list and menu shape as the cookie-capture wizard, so
/// it is the same gesture in the same place — but it also shows each cookie
/// database's size and modification date. That date is the whole point: two
/// installs of the same browser each keep their own profile directory, and a
/// stale one still looks perfectly valid on disk.
fn browser_cookies_menu(current: Option<&str>) {
    let detected = crate::providers::browser::detect_available_browsers();
    // Usable channels first; the rest stay listed but flagged, so a browser
    // that is installed in an unusual way is still selectable.
    let ready: Vec<_> = detected.iter().filter(|b| b.available).collect();

    let none_label = crate::i18n::t("none_no_browser_cookies");
    let mut opts: Vec<(String, Vec<String>)> = Vec::new();
    let mut ids: Vec<Option<String>> = Vec::new();

    for b in &ready {
        let mut detail = vec![crate::i18n::tf("id_colon", &[("id", b.id)])];
        if let Some(db) = &b.cookie_db {
            let size = std::fs::metadata(db).map(|m| m.len() / 1024).unwrap_or(0);
            let mtime = cookie_db_mtime(db);
            if mtime.is_empty() {
                detail.push(crate::i18n::tf(
                    "cookie_db_kb",
                    &[("size", &size.to_string())],
                ));
            } else {
                detail.push(crate::i18n::tf(
                    "cookie_db_kb_updated",
                    &[("size", &size.to_string()), ("mtime", &mtime)],
                ));
            }
        }
        if let Some(p) = &b.profile {
            detail.push(crate::i18n::tf("profile_colon", &[("profile", p)]));
        }
        // Instagram account hint intentionally omitted here: it only made
        // sense for Instagram runs and leaked the session's account id into
        // the browser-selection UI. The hint still surfaces on a failing
        // Instagram scrape via session_hint().
        if current == Some(b.id) {
            detail.push(crate::i18n::t("currently_selected_arrow"));
        }
        opts.push((b.display.clone(), detail));
        ids.push(Some(b.id.to_string()));
    }
    opts.push((
        none_label.clone(),
        vec![crate::i18n::t("scrape_anonymously_no_session")],
    ));
    ids.push(None);

    let idx = match crate::cli::interactive::menu::pick_single(
        &crate::i18n::t("config_browser_cookies"),
        opts,
    ) {
        crate::cli::interactive::menu::Step::Value(i) => i,
        _ => return,
    };
    let Some(chosen) = ids.get(idx).cloned() else {
        return;
    };

    let mut cfg = crate::config::load().unwrap_or_default();
    cfg.general.cookies_from_browser = chosen.clone();
    let cfg_path = crate::config::config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    match crate::config::save(&cfg) {
        Ok(()) => {
            let label = chosen
                .clone()
                .unwrap_or_else(|| crate::i18n::t("none_anonymous"));
            notice_in(
                &crate::i18n::t("config_general_settings"),
                &[crate::i18n::tf(
                    "browser_cookies_saved",
                    &[("label", &label), ("path", &cfg_path)],
                )],
            );
        }
        Err(e) => notice_in(
            &crate::i18n::t("config_general_settings"),
            &[format!("✖ save failed: {e}")],
        ),
    }
}

fn general_settings_menu() {
    loop {
        let cfg = crate::config::load().unwrap_or_default();
        let cfg_path = crate::config::config_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let archive_label = if cfg.general.archive {
            crate::i18n::t("enabled")
        } else {
            crate::i18n::t("disabled")
        };
        let browser_label = match cfg.general.cookies_from_browser.as_deref() {
            Some(id) => crate::browsers::resolve_channel(id)
                .map(|c| c.display.to_string())
                .unwrap_or_else(|| crate::i18n::tf("not_installed_paren", &[("id", id)])),
            None => crate::i18n::t("not_set_anonymous"),
        };
        let options: Vec<String> = vec![
            format!(
                "{}: {}",
                crate::i18n::t("output_directory"),
                cfg.general.output_dir.display()
            ),
            format!("{}: {browser_label}", crate::i18n::t("browser_cookies")),
            format!("{}: {archive_label}", crate::i18n::t("download_archive")),
            format!("{}: {}", crate::i18n::t("language"), cfg.general.language),
            crate::i18n::t("show_config_path").to_string(),
            crate::i18n::t("edit_raw_config").to_string(),
            crate::i18n::t("back").to_string(),
        ];
        let opts: Vec<(String, Vec<String>)> = options
            .iter()
            .map(|o| {
                let details = if o.starts_with(&format!("{}:", crate::i18n::t("output_directory")))
                {
                    vec![crate::i18n::tf(
                        "current_colon",
                        &[("value", &cfg.general.output_dir.display().to_string())],
                    )]
                } else if o.starts_with(&format!("{}:", crate::i18n::t("browser_cookies"))) {
                    vec![match cfg.general.cookies_from_browser.as_deref() {
                        Some(id) => crate::i18n::tf("currently_used_every_site", &[("id", id)]),
                        None => crate::i18n::t("currently_none_anonymous"),
                    }]
                } else if o.starts_with(&format!("{}:", crate::i18n::t("download_archive"))) {
                    vec![crate::i18n::tf("archive_is", &[("label", &archive_label)])]
                } else if o.starts_with(&format!("{}:", crate::i18n::t("language"))) {
                    vec![crate::i18n::t("en_or_es")]
                } else {
                    Vec::new()
                };
                (o.clone(), details)
            })
            .collect();
        let idx = match crate::cli::interactive::menu::pick_single(
            &crate::i18n::t("config_general_settings"),
            opts,
        ) {
            crate::cli::interactive::menu::Step::Value(i) => i,
            _ => return,
        };
        let choice = options[idx].clone();
        if choice.starts_with(&format!("{}:", crate::i18n::t("output_directory"))) {
            let current = cfg.general.output_dir.display().to_string();
            let Ok(new_val) = Text::new(&crate::i18n::t("output_directory"))
                .with_default(&current)
                .with_help_message(&crate::i18n::t("help_output_dir_example"))
                .prompt()
            else {
                continue;
            };
            let new_val = new_val.trim().to_string();
            if new_val.is_empty() || new_val == current {
                continue;
            }
            let new_path = std::path::PathBuf::from(&new_val);
            if let Err(e) = crate::application::scraper::validate_output_path(&new_path) {
                notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::tf("invalid_path_x", &[("e", &e.to_string())])],
                );
                continue;
            }
            let expanded = crate::config::expand_output_dir(&new_path);
            if let Some(home) = dirs::home_dir()
                && expanded == home
            {
                notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::t("output_dir_cannot_be_home")],
                );
                continue;
            }
            let mut new_cfg = cfg.clone();
            new_cfg.general.output_dir = new_path;
            match crate::config::save(&new_cfg) {
                Ok(()) => notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::tf("saved_to_path", &[("path", &cfg_path)])],
                ),
                Err(e) => notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::tf("save_failed_x", &[("e", &e.to_string())])],
                ),
            }
        } else if choice.starts_with(&format!("{}:", crate::i18n::t("browser_cookies"))) {
            browser_cookies_menu(cfg.general.cookies_from_browser.as_deref());
        } else if choice.starts_with(&format!("{}:", crate::i18n::t("download_archive"))) {
            let new_val = !cfg.general.archive;
            let label = if new_val {
                crate::i18n::t("enabled")
            } else {
                crate::i18n::t("disabled")
            };
            let prompt = crate::i18n::tf("turn_download_archive", &[("label", &label)]);
            let ok = crate::cli::interactive::menu::confirm_back(
                &crate::i18n::t("config_general_settings"),
                &prompt,
                true,
                false,
            )
            .value()
            .unwrap_or(false);
            if !ok {
                continue;
            }
            let mut new_cfg = cfg.clone();
            new_cfg.general.archive = new_val;
            match crate::config::save(&new_cfg) {
                Ok(()) => notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::tf(
                        "archive_saved",
                        &[("label", &label), ("path", &cfg_path)],
                    )],
                ),
                Err(e) => notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::tf("save_failed_x", &[("e", &e.to_string())])],
                ),
            }
        } else if choice.starts_with(&format!("{}:", crate::i18n::t("language"))) {
            let langs = ["en".to_string(), "es".to_string()];
            let idx = match crate::cli::interactive::menu::pick_single(
                &crate::i18n::t("config_general_settings_language"),
                langs
                    .iter()
                    .map(|l| {
                        (
                            l.clone(),
                            vec![crate::i18n::tf("set_language_to", &[("lang", l)])],
                        )
                    })
                    .collect(),
            ) {
                crate::cli::interactive::menu::Step::Value(i) => i,
                _ => continue,
            };
            let new_lang = langs[idx].clone();
            let mut new_cfg = cfg.clone();
            new_cfg.general.language = new_lang.clone();
            match crate::config::save(&new_cfg) {
                Ok(()) => notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::tf(
                        "language_saved",
                        &[("lang", &new_lang), ("path", &cfg_path)],
                    )],
                ),
                Err(e) => notice_in(
                    &crate::i18n::t("config_general_settings"),
                    &[crate::i18n::tf("save_failed_x", &[("e", &e.to_string())])],
                ),
            }
        } else if choice == crate::i18n::t("show_config_path") {
            notice_in(
                &crate::i18n::t("config_general_settings"),
                std::slice::from_ref(&cfg_path),
            );
        } else if choice == crate::i18n::t("edit_raw_config") {
            if let Some(p) = crate::config::config_path() {
                // Ensure file exists before opening editor
                let _ = crate::config::ensure_default_config();
                edit_with_editor(&p);
            }
        } else {
            return;
        }
    }
}

/// Manage named cookie profiles: capture from Firefox, import pasted
/// Netscape text, list with live summaries, delete.
/// Browser labels offered by the capture wizard, most relevant first.
///
/// Only channels that are actually installed *or* have a cookie database on
/// this machine are listed, so a Brave Origin user is offered "Brave Origin"
/// instead of a list dominated by browsers they do not use. The previous
/// version hardcoded seven labels and omitted every Brave channel except
/// stable, which is why an Origin user could only ever be pointed at the
/// abandoned `Brave-Browser` profile.
pub(super) fn site_submenu(name: &str, dir: &Path) {
    let path = dir.join(format!("{name}.toml"));
    loop {
        clear_screen();
        let options: Vec<String> = vec![
            "Edit".to_string(),
            "Delete site".to_string(),
            crate::i18n::t("back").to_string(),
        ];
        let choice = match select_menu(&format!("Site: {name}"), options).prompt() {
            Ok(c) => c,
            Err(_) => return,
        };
        if choice == "Edit" {
            if path.exists() {
                edit_with_editor(&path);
            } else {
                eprintln!("error: {name}.toml no longer exists");
                return;
            }
        } else if choice == "Delete site" {
            // Destructive: Enter keeps the file, `y` deletes it.
            if crate::cli::interactive::menu::confirm_back(
                &crate::i18n::t("manage_sites"),
                &format!("Delete {name}.toml?"),
                false,
                true,
            )
            .value()
            .unwrap_or(false)
            {
                let _ = std::fs::remove_file(&path);
                notice_in("Sites", &[format!("✔ Deleted {name}")]);
                return;
            }
        } else {
            return;
        }
    }
}

pub(super) fn manage_sites() {
    let dir = match crate::config::sites_dir() {
        Some(d) => d,
        None => {
            eprintln!("error: cannot determine sites dir");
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
        // Plugin gating: plugin-backed sites only show when enabled.
        if !crate::plugins::threads_enabled() {
            entries.retain(|n| n != "threads");
        }
        use crate::cli::interactive::theme::SiteItem;
        let mut options: Vec<SiteItem> = entries.iter().map(|e| SiteItem::new(e.clone())).collect();
        options.push(SiteItem::new(crate::i18n::t("back")));

        let choice = match select_menu(&crate::i18n::t("manage_sites"), options).prompt() {
            Ok(c) => c.key(),
            Err(_) => return,
        };
        if choice == crate::i18n::t("back") {
            return;
        }
        if entries.contains(&choice) {
            // Selected an existing site — open its submenu
            site_submenu(&choice, &dir);
        }
    }
}
