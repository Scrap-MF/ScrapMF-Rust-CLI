//! Ranger/yazi-style home screen built on the shared [`crate::cli::interact
//! ive::browser`] — left pane = navigation, right pane = live details of the
//! highlighted entry.
//!
//! Navigation shares the interactive session's alternate screen. No mouse
//! capture — text selection stays available.

use crate::cli::interactive::browser::{Browser, Mode, Outcome};

/// Top-level entries of the home browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Scrape,
    Configuration,
    Plugins,
    Setup,
    Doctor,
    Watch,
    Exit,
}

fn entries() -> Vec<(Action, String)> {
    entries_for(crate::commands::setup::setup_needed())
}

fn entries_for(show_setup: bool) -> Vec<(Action, String)> {
    let mut items = vec![
        (Action::Scrape, crate::i18n::t("download_content")),
        (Action::Configuration, crate::i18n::t("configuration")),
        (Action::Plugins, crate::i18n::t("plugins")),
    ];
    if show_setup {
        items.push((Action::Setup, crate::i18n::t("setup_menu")));
    }
    items.push((Action::Doctor, crate::i18n::t("doctor")));
    items.push((Action::Watch, "Watch".into()));
    items.push((Action::Exit, crate::i18n::t("exit")));
    items
}

fn action_of_for(entries: &[(Action, String)], idx: usize) -> Action {
    entries[idx.min(entries.len() - 1)].0
}

/// Detail lines for the right pane. Live data where it is cheap.
fn detail_lines(action: Action) -> Vec<String> {
    match action {
        Action::Scrape => {
            let sites = super::scrape_flow::site_options_with_fallbacks(&[]);
            let mut lines = vec![
                crate::i18n::t("run_scrapes").to_string(),
                String::new(),
                crate::i18n::t("detected_sites").to_string(),
            ];
            lines.extend(sites.iter().map(|s| format!("  · {s}")));
            lines
        }
        Action::Configuration => {
            let cfg = crate::config::load().unwrap_or_default();
            vec![
                crate::i18n::t("edit_how").to_string(),
                String::new(),
                crate::i18n::t("output_dir_label").replace(
                    "{}",
                    &crate::config::expand_output_dir(&cfg.general.output_dir)
                        .display()
                        .to_string(),
                ),
                format!(
                    "archive    : {}",
                    if cfg.general.archive {
                        crate::i18n::t("on")
                    } else {
                        crate::i18n::t("off")
                    }
                ),
                format!(
                    "plugins    : threads {}",
                    match crate::plugins::threads_state() {
                        crate::plugins::PluginState::Enabled(v) => format!("enabled ({v})"),
                        crate::plugins::PluginState::Disabled =>
                            crate::i18n::t("disabled").to_string(),
                        crate::plugins::PluginState::NotInstalled =>
                            crate::i18n::t("not_installed").to_string(),
                    }
                ),
                String::new(),
                crate::i18n::t("sites_profiles_managed").to_string(),
            ]
        }
        Action::Plugins => {
            let mut lines = vec![
                crate::i18n::t("optional_site_providers").to_string(),
                crate::i18n::t("own_managed_env").to_string(),
                String::new(),
            ];
            for def in crate::plugins::REGISTRY {
                let status = match def.id {
                    "threads" => match crate::plugins::threads_state() {
                        crate::plugins::PluginState::Enabled(v) => format!("enabled ({v})"),
                        crate::plugins::PluginState::Disabled => {
                            crate::i18n::t("disabled_files_kept").to_string()
                        }
                        crate::plugins::PluginState::NotInstalled => {
                            crate::i18n::t("not_installed").to_string()
                        }
                    },
                    "termux-scan" => match crate::plugins::termux_scan_state() {
                        crate::plugins::PluginState::Enabled(v) => format!("enabled ({v})"),
                        crate::plugins::PluginState::Disabled => {
                            crate::i18n::t("disabled").to_string()
                        }
                        crate::plugins::PluginState::NotInstalled => {
                            crate::i18n::t("not_installed").to_string()
                        }
                    },
                    _ => crate::i18n::t("not_installed").to_string(),
                };
                lines.push(format!("  · {} by {}: {}", def.title, def.vendor, status));
            }
            lines
        }
        Action::Setup => vec![
            crate::i18n::t("setup_menu_detail").to_string(),
            String::new(),
            crate::i18n::t("setup_welcome_detail").to_string(),
        ],
        Action::Doctor => vec![
            crate::i18n::t("health_check").to_string(),
            String::new(),
            crate::i18n::t("doctor_detail_backend").to_string(),
            crate::i18n::t("doctor_detail_plugins").to_string(),
            crate::i18n::t("doctor_detail_browsers").to_string(),
            crate::i18n::t("doctor_detail_archive").to_string(),
            crate::i18n::t("doctor_detail_tempdir").to_string(),
        ],
        Action::Watch => vec![crate::i18n::t("watch_detail")],
        Action::Exit => vec![crate::i18n::t("leave_scrapmf").to_string()],
    }
}

/// Open the home browser. Returns the chosen action, or `None` when the user
/// quits (`q`/`Esc`/Ctrl-C).
pub(crate) fn pick() -> Option<Action> {
    let title = format!("SCRAPMF v{}", env!("CARGO_PKG_VERSION"));
    let mut b = Browser::new(title).mode(Mode::Single);
    // Setup availability may change while the user is choosing an action.
    let displayed = entries();
    for (action, label) in &displayed {
        b = b.entry(label, detail_lines(*action));
    }
    match b.run() {
        Outcome::Picked(i) => Some(action_of_for(&displayed, i)),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_stable_and_complete() {
        let e = entries_for(true);
        assert_eq!(e.len(), 7);
        assert_eq!(e[0].1, crate::i18n::t("download_content"));
        assert_eq!(e[3].1, crate::i18n::t("setup_menu"));
        assert_eq!(e.last().unwrap().1, crate::i18n::t("exit"));

        let ready = entries_for(false);
        assert_eq!(ready.len(), 6);
        assert!(ready.iter().all(|(a, _)| *a != Action::Setup));
        assert_eq!(ready.last().unwrap().1, crate::i18n::t("exit"));
    }

    #[test]
    fn action_of_clamps_index() {
        let e = entries_for(false);
        assert_eq!(action_of_for(&e, 0), Action::Scrape);
        assert_eq!(action_of_for(&e, 99), Action::Exit);
    }

    #[test]
    fn details_never_empty_for_any_action() {
        for a in [
            Action::Scrape,
            Action::Configuration,
            Action::Plugins,
            Action::Setup,
            Action::Doctor,
            Action::Watch,
            Action::Exit,
        ] {
            assert!(!detail_lines(a).is_empty());
        }
    }

    #[test]
    fn pick_maps_index_to_action() {
        // pick() itself needs a TTY; verify the mapping helper instead.
        let e = entries_for(true);
        assert_eq!(action_of_for(&e, 1), Action::Configuration);
        assert_eq!(action_of_for(&e, 3), Action::Setup);
        assert_eq!(action_of_for(&e, 4), Action::Doctor);

        let ready = entries_for(false);
        assert_eq!(action_of_for(&ready, 3), Action::Doctor);
    }
}
