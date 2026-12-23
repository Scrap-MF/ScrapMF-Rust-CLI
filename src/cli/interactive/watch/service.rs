use super::{Monitor, Step, menu, t, watch};
use crate::cli::args::WatchService::{self, *};

struct State {
    installed: bool,
    active: bool,
    enabled: bool,
    changing: bool,
    failed: bool,
    result: String,
}

impl State {
    fn parse(raw: &str) -> Self {
        let field = |key: &str| {
            raw.lines()
                .find_map(|line| line.strip_prefix(key))
                .unwrap_or("")
        };
        let active = field("ActiveState=");
        Self {
            installed: !matches!(field("LoadState="), "" | "not-found"),
            active: matches!(active, "active" | "reloading"),
            changing: matches!(active, "activating" | "deactivating" | "reloading"),
            failed: active == "failed",
            enabled: matches!(field("UnitFileState="), "enabled" | "enabled-runtime"),
            result: field("Result=").to_owned(),
        }
    }
    fn actions(&self) -> Vec<(&'static str, WatchService)> {
        if !self.installed {
            return vec![("watch_install", Install)];
        }
        if self.changing {
            return vec![];
        }
        let mut actions = vec![
            if self.active {
                ("watch_stop", Stop)
            } else {
                ("watch_start", Start)
            },
            if self.enabled {
                ("watch_disable", Disable)
            } else {
                ("watch_enable", Enable)
            },
        ];
        if self.active {
            actions.push(("watch_restart", Restart));
        }
        actions.push(("watch_uninstall", Uninstall));
        actions
    }
}

pub(super) fn show(monitors: &[Monitor]) -> anyhow::Result<()> {
    loop {
        let state = State::parse(&watch::service::manage(Status)?);
        let actions = state.actions();
        let status = if !state.installed {
            "watch_missing"
        } else if state.changing {
            "watch_changing"
        } else if state.failed {
            "watch_failed"
        } else if state.active {
            "watch_running"
        } else {
            "watch_stopped"
        };
        let enabled = monitors.iter().filter(|m| m.enabled).count();
        let mut info = vec![
            format!(
                "{}: {} · {}: {}",
                t("watch_service"),
                t(status),
                t("watch_auto"),
                t(if state.enabled { "on" } else { "off" })
            ),
            format!("{}: {enabled}/{}", t("watch_monitors"), monitors.len()),
        ];
        if state.failed {
            info.push(format!(
                "systemctl: {} · journalctl --user -u scrapmf-watch",
                state.result
            ));
        }
        let entry = |key: &str, description: &str| {
            let mut details = info.clone();
            details.push(t(description));
            (t(key), details)
        };
        let mut entries = actions
            .iter()
            .map(|(key, _)| entry(key, &format!("{key}_help")))
            .collect::<Vec<_>>();
        entries.push(entry("watch_refresh", "watch_service_help"));
        entries.push(entry("back", "watch_detail"));
        let Step::Value(i) = menu::pick_single_back(&t("watch_service"), entries) else {
            break;
        };
        if i == actions.len() {
            continue;
        }
        let Some(&(key, action)) = actions.get(i) else {
            break;
        };
        if matches!(
            menu::confirm_box(
                &t("watch_service"),
                &t(key),
                &[t(&format!("{key}_help"))],
                false,
                true
            ),
            Step::Value(true)
        ) && let Err(err) = watch::service::manage(action)
        {
            super::error(&err);
        }
    }
    Ok(())
}

pub(super) fn saved() -> anyhow::Result<()> {
    if cfg!(target_os = "linux")
        && let Ok(raw) = watch::service::manage(Status)
    {
        let state = State::parse(&raw);
        if !state.installed {
            menu::notice("Watch", &[t("watch_saved"), t("watch_missing_help")]);
            return Ok(());
        }
        if !state.active && !state.changing {
            if matches!(
                menu::confirm_box(
                    "Watch",
                    &t("watch_start_question"),
                    &[t("watch_saved"), t("watch_start_help")],
                    false,
                    false
                ),
                Step::Value(true)
            ) {
                watch::service::manage(Start)?;
            }
            return Ok(());
        }
    }
    menu::notice("Watch", &[t("watch_saved")]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actions_follow_runtime_and_autostart_independently() {
        for (runtime, autostart, expected) in [
            (
                "active",
                "enabled",
                vec![
                    "watch_stop",
                    "watch_disable",
                    "watch_restart",
                    "watch_uninstall",
                ],
            ),
            (
                "inactive",
                "enabled",
                vec!["watch_start", "watch_disable", "watch_uninstall"],
            ),
            (
                "active",
                "disabled",
                vec![
                    "watch_stop",
                    "watch_enable",
                    "watch_restart",
                    "watch_uninstall",
                ],
            ),
            (
                "failed",
                "disabled",
                vec!["watch_start", "watch_enable", "watch_uninstall"],
            ),
        ] {
            let state = State::parse(&format!(
                "LoadState=loaded\nActiveState={runtime}\nUnitFileState={autostart}"
            ));
            assert_eq!(
                state.actions().iter().map(|a| a.0).collect::<Vec<_>>(),
                expected
            );
        }
        assert!(matches!(
            State::parse("LoadState=not-found").actions().as_slice(),
            [(_, Install)]
        ));
    }
}
