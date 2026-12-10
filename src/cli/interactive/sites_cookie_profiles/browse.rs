
use super::super::super::{select_menu, select_menu_with_details};
use super::super::notice;

pub(super) fn browse_profiles_menu() {
    use crate::config::cookies;
    loop {
        let names = cookies::list_profiles();
        if names.is_empty() {
            notice(&[crate::i18n::t("no_profiles_yet_create_import")]);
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
                notice(&lines);
            }
            "Refresh — re-capture from browser" => {
                let result = cookies::refresh_profile(name);
                match result {
                    Ok(cookies::Refresh::Done { path, count }) => notice(&[
                        format!("✔ refreshed {count} cookie(s) → {}", path.display()),
                        "✔ accounts using this profile need no changes".to_string(),
                    ]),
                    Ok(cookies::Refresh::ManualImportRequired) => notice(&[
                        "ℹ This profile was imported manually — it has no browser to re-capture from."
                            .to_string(),
                        "  Re-export with 'Get cookies.txt LOCALLY' while logged in, then use"
                            .to_string(),
                        "  Import profile → From file / Paste.".to_string(),
                    ]),
                    Err(e) => notice(&[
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
                    notice(&[format!("kept '{name}' — nothing was deleted")]);
                    continue;
                }
                match cookies::delete_profile(name) {
                    Ok(true) => {
                        notice(&[format!("✔ deleted '{name}'")]);
                        return;
                    }
                    Ok(false) => {
                        notice(&[
                            format!("✖ '{name}' no longer exists"),
                            "  it may have been deleted from another screen".to_string(),
                        ]);
                    }
                    Err(e) => {
                        notice(&[format!("✖ delete failed: {e}")]);
                    }
                }
            }
            _ => return,
        }
    }
}
