use std::path::Path;

use inquire::Text;

use super::super::super::{ask_nonempty, clear_screen, edit_with_editor, select_menu};
use super::super::{notice, notice_in};

pub(super) fn import_profile_submenu() {
    import_profile_submenu_prefilled("")
}

pub(super) fn import_profile_submenu_prefilled(default_name: &str) {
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
            notice_in(
                &crate::i18n::t("cookie_profiles"),
                &[format!("✖ cannot read {}: {e}", src_expanded.display())],
            );
            return;
        }
    };
    match cookies::save_profile(&name, &content) {
        Ok(path) => {
            let count = cookies::load_profile(&name).map(|v| v.len()).unwrap_or(0);
            notice(&[format!("✔ imported {count} cookie(s) → {}", path.display())]);
        }
        Err(e) => notice(&[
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
        Ok(list) => notice_in("Profiles", &[format!("✔ saved {} cookie(s)", list.len())]),
        Err(e) => notice_in(
            "Profiles",
            &[format!("✖ invalid profile ({e}) — delete or fix {path:?}")],
        ),
    }
}
