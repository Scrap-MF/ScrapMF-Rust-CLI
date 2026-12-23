//! Create and edit saved profiles and their account selections.
use crate::cli::interactive::{
    self, ask_nonempty, content::account_labels, edit_with_editor, menu::Step,
    scrape_flow::site_options_with_fallbacks, select_menu, theme::brand_account_label,
};
use crate::config;
use inquire::Text;
use std::path::Path;
pub(in crate::cli::interactive) fn prompt_new_profile_accounts(
    name: &str,
) -> crate::config::Profile {
    // Site options: configured sites first, then fallbacks, sorted
    let site_opts = site_options_with_fallbacks(&["instagram", "tiktok", "facebook"]);

    // NOTE: no cookie prompt here — cookies source lives in sites/*.toml
    // (cookies_from_browser) and is inherited via account > site precedence.

    let mut accounts: std::collections::HashMap<String, Vec<crate::config::Account>> =
        std::collections::HashMap::new();
    loop {
        let items: Vec<crate::cli::interactive::theme::SiteItem> = site_opts
            .iter()
            .cloned()
            .map(crate::cli::interactive::theme::SiteItem::new)
            .collect();
        let Ok(site) = select_menu(&crate::i18n::t("add_account_for_site"), items)
            .prompt()
            .map(|s| s.key())
        else {
            break;
        };
        let Some(username) = ask_nonempty(&crate::i18n::t("username")) else {
            break;
        };

        accounts
            .entry(site.clone())
            .or_default()
            .push(crate::config::Account {
                username: Some(username),
                display_name: None,
                cookies: None,
                cookies_from_browser: None,
                cookie_profile: None,
                output_dir: None,
                extra_args: Vec::new(),
            });

        let more = crate::cli::interactive::menu::confirm_back(
            &crate::i18n::t("profile_add_account"),
            crate::i18n::t("add_another_account").as_str(),
            false,
            false,
        )
        .value()
        .unwrap_or(false);
        if !more {
            break;
        }
    }

    crate::config::Profile {
        profile: Some(name.to_string()),
        display_name: Some(name.to_string()),
        sites: Vec::new(),
        accounts,
        output_dir: None,
        cookies: None,
        cookies_from_browser: None,
        cookie_profile: None,
        overrides: std::collections::HashMap::new(),
    }
}

fn prompt_cookies_choice(account: &config::Account) -> Option<config::Account> {
    use crate::i18n::{t, tf};
    let profiles = config::cookies::list_profiles();
    let current = account
        .cookie_profile
        .clone()
        .or_else(|| {
            account
                .cookies
                .as_ref()
                .map(|file| file.display().to_string())
        })
        .or_else(|| account.cookies_from_browser.clone());
    let mut entries = vec![
        (t("default_from_site_config"), vec![]),
        (t("profile_custom_file_path"), vec![]),
    ];
    entries.extend(profiles.iter().map(|name| {
        (
            name.clone(),
            vec![config::cookies::profile_summary(name).unwrap_or_default()],
        )
    }));
    let initial = if let Some(label) = current {
        entries.push((tf("keep_current", &[("current", &label)]), vec![]));
        entries.len() - 1
    } else {
        0
    };
    let choice =
        interactive::menu::pick_single_back_at(&t("cookies_source"), entries, initial).value()?;
    let mut updated = account.clone();
    updated.cookie_profile = None;
    updated.cookies = None;
    updated.cookies_from_browser = None;
    match choice {
        0 => {}
        1 => {
            let file = interactive::menu::input_text_back(
                &t("cookies_source"),
                &t("cookies_file_path_netscape"),
                "",
                "",
                "",
            )
            .value()?;
            updated.cookies = Some(file.into());
        }
        idx => match profiles.get(idx - 2) {
            Some(name) => updated.cookie_profile = Some(name.clone()),
            None => return Some(account.clone()),
        },
    }
    Some(updated)
}

/// Interactive edit menu for a single profile. Every action persists
/// immediately via write_profile_file; canceling a prompt only skips that change.
pub(in crate::cli::interactive) fn edit_profile_menu(name: &str, path: &Path) {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "{}",
                crate::i18n::tf("error_read_profile", &[("e", &e.to_string())])
            );
            return;
        }
    };
    let mut profile: crate::config::Profile = match toml::from_str(&raw) {
        Ok(p) => p,
        Err(e) => {
            let lines = [
                crate::i18n::tf("error_profile_toml_parse", &[("e", e.message())]),
                crate::i18n::t("help_advanced_editor"),
            ];
            if matches!(
                interactive::menu::confirm_box(
                    &crate::i18n::t("manage_profiles"),
                    &crate::i18n::t("open_in_editor_now"),
                    &lines,
                    true,
                    false,
                ),
                Step::Value(true)
            ) {
                edit_with_editor(path);
            }
            return;
        }
    };

    fn save(path: &Path, profile: &crate::config::Profile) -> bool {
        match crate::config::write_profile_file(path, profile) {
            Ok(()) => true,
            Err(e) => {
                eprintln!(
                    "{}",
                    crate::i18n::tf("error_save_profile", &[("e", &e.to_string())])
                );
                false
            }
        }
    }

    loop {
        // Rebuild account options each iteration (labels depend on contents)
        let mut flat: Vec<(String, usize)> = Vec::new(); // (site, idx within site vec)
        let mut account_options: Vec<String> = Vec::new();
        let mut sites_sorted: Vec<&String> = profile.accounts.keys().collect();
        sites_sorted.sort();
        for site in sites_sorted {
            let list = &profile.accounts[site];
            for (i, label) in account_labels(site, list).into_iter().enumerate() {
                flat.push((site.clone(), i));
                account_options.push(brand_account_label(&label));
            }
        }

        let header = crate::i18n::tf(
            "profile_header",
            &[
                ("name", name),
                ("count", &account_options.len().to_string()),
            ],
        );
        let delete_label = crate::i18n::t("delete_profile");
        let options = vec![
            crate::i18n::t("profile_add_account"),
            crate::i18n::t("profile_edit_account"),
            crate::i18n::t("profile_remove_account"),
            crate::i18n::t("profile_rename_display_name"),
            crate::i18n::t("profile_show_summary"),
            crate::i18n::t("advanced_open_editor").to_string(),
            delete_label.clone(),
            crate::i18n::t("back").to_string(),
        ];
        let choice = match interactive::select_menu_with_details(
            &crate::i18n::t("profile_menu"),
            vec![header],
            options,
        )
        .prompt()
        {
            Ok(c) => c,
            Err(_) => return,
        };
        match choice.as_str() {
            s if s == crate::i18n::t("back") => return,
            s if s == crate::i18n::t("delete_profile") => {
                // Destructive: Enter keeps the profile, `y` deletes it.
                if crate::cli::interactive::menu::confirm_back(
                    crate::i18n::t("manage_profiles").as_str(),
                    &crate::i18n::tf("delete_profile_confirm", &[("name", name)]),
                    false,
                    true,
                )
                .value()
                .unwrap_or(false)
                {
                    let _ = std::fs::remove_file(path);
                    println!("{}", crate::i18n::tf("profile_deleted", &[("name", name)]));
                    return;
                }
            }
            s if s == crate::i18n::t("profile_add_account") => {
                let site_opts = site_options_with_fallbacks(&["instagram", "tiktok", "facebook"]);
                let items: Vec<crate::cli::interactive::theme::SiteItem> = site_opts
                    .into_iter()
                    .map(crate::cli::interactive::theme::SiteItem::new)
                    .collect();
                let Ok(site) = select_menu(&crate::i18n::t("add_account_for_site"), items)
                    .prompt()
                    .map(|s| s.key())
                else {
                    continue;
                };
                let Some(username) = ask_nonempty(&crate::i18n::t("username")) else {
                    continue;
                };
                profile
                    .accounts
                    .entry(site)
                    .or_default()
                    .push(crate::config::Account {
                        username: Some(username),
                        ..Default::default()
                    });
                if save(path, &profile) {
                    println!("{}", crate::i18n::t("account_added"));
                }
            }
            s if s == crate::i18n::t("profile_edit_account") => {
                if account_options.is_empty() {
                    println!("{}", crate::i18n::t("no_accounts_to_edit"));
                    continue;
                }
                let picked = match select_menu(
                    &crate::i18n::t("edit_which_account"),
                    account_options.clone(),
                )
                .prompt()
                {
                    Ok(c) => c,
                    Err(_) => continue,
                };
                let Some(pos) = account_options.iter().position(|o| *o == picked) else {
                    continue;
                };
                let Some((site, idx)) = flat.get(pos) else {
                    continue;
                };
                let Some(acc) = profile
                    .accounts
                    .get_mut(site.as_str())
                    .and_then(|l| l.get_mut(*idx))
                else {
                    continue;
                };
                // Username with current as default
                let new_username = Text::new(&crate::i18n::t("username"))
                    .with_default(acc.username.as_deref().unwrap_or(""))
                    .prompt()
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let Some(username) = new_username else {
                    continue;
                };
                let Some(mut updated) = prompt_cookies_choice(acc) else {
                    continue;
                };
                updated.username = Some(username);
                *acc = updated;
                if save(path, &profile) {
                    println!("{}", crate::i18n::t("account_updated"));
                }
            }
            s if s == crate::i18n::t("profile_remove_account") => {
                if account_options.is_empty() {
                    println!("{}", crate::i18n::t("no_accounts_to_remove"));
                    continue;
                }
                let picked = match select_menu(
                    &crate::i18n::t("remove_which_account"),
                    account_options.clone(),
                )
                .prompt()
                {
                    Ok(c) => c,
                    Err(_) => continue,
                };
                // Destructive: Enter keeps the account, `y` removes it.
                if !crate::cli::interactive::menu::confirm_back(
                    crate::i18n::t("manage_profiles").as_str(),
                    &crate::i18n::tf("remove_account_confirm", &[("account", &picked)]),
                    false,
                    true,
                )
                .value()
                .unwrap_or(false)
                {
                    continue;
                }
                let Some(pos) = account_options.iter().position(|o| *o == picked) else {
                    continue;
                };
                let Some((site, idx)) = flat.get(pos) else {
                    continue;
                };
                if let Some(list) = profile.accounts.get_mut(site.as_str()) {
                    list.remove(*idx);
                    if list.is_empty() {
                        profile.accounts.remove(site.as_str());
                    }
                }
                if save(path, &profile) {
                    println!("{}", crate::i18n::t("account_removed"));
                }
            }
            s if s == crate::i18n::t("profile_rename_display_name") => {
                let current = profile.display_name.as_deref().unwrap_or("");
                match Text::new(&crate::i18n::t("display_name"))
                    .with_default(current)
                    .prompt()
                {
                    Ok(s) => {
                        let trimmed = s.trim().to_string();
                        profile.display_name = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        };
                        if save(path, &profile) {
                            println!("{}", crate::i18n::t("display_name_updated"));
                        }
                    }
                    Err(_) => continue,
                }
            }
            s if s == crate::i18n::t("profile_show_summary") => {
                println!(
                    "{}",
                    crate::i18n::tf(
                        "profile_id_label",
                        &[("id", profile.profile.as_deref().unwrap_or("?"))]
                    )
                );
                if let Some(ref dn) = profile.display_name {
                    println!("{}", crate::i18n::tf("display_label", &[("name", dn)]));
                }
                let mut sites_now: Vec<&String> = profile.accounts.keys().collect();
                sites_now.sort();
                for site in sites_now {
                    if let Some(list) = profile.accounts.get(site.as_str()) {
                        for acc in list.iter() {
                            let acc = crate::application::authentication::profile_account(
                                acc.clone(),
                                &profile,
                            );
                            println!(
                                "{}",
                                crate::i18n::tf(
                                    "account_cookies_line",
                                    &[
                                        ("site", site),
                                        (
                                            "username",
                                            acc.username.as_deref().unwrap_or(&crate::i18n::t(
                                                "no_username_placeholder"
                                            ))
                                        ),
                                        (
                                            "cookies",
                                            &acc.cookie_profile
                                                .clone()
                                                .or_else(|| acc
                                                    .cookies
                                                    .as_ref()
                                                    .map(|c| c.display().to_string()))
                                                .or(acc.cookies_from_browser.clone())
                                                .unwrap_or_else(|| crate::i18n::t("default"))
                                        ),
                                    ]
                                )
                            );
                        }
                    }
                }
            }
            s if s == crate::i18n::t("advanced_open_editor") => {
                edit_with_editor(path);
                // Reload after possible external edits
                if let Ok(s) = std::fs::read_to_string(path) {
                    if let Ok(p) = toml::from_str::<crate::config::Profile>(&s) {
                        profile = p;
                    } else {
                        eprintln!("{}", crate::i18n::t("warn_toml_invalid_reload_skipped"));
                    }
                }
            }
            _ => return,
        }
    }
}
