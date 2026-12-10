mod browse;
mod capture;
mod import;

use inquire::Text;

use super::super::profiles::{edit_profile_menu, prompt_new_profile_accounts};
use super::super::{clear_screen, select_menu, theme::render_config};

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
            browse::browse_profiles_menu();
        } else if choice.starts_with(&crate::i18n::t("create_profile_capture_browser")) {
            capture::create_profile_wizard();
        } else if choice.starts_with(&crate::i18n::t("import_profile_from_file_paste")) {
            import::import_profile_submenu();
        } else {
            return;
        }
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
