//! Watch uses the same boxed prompts and per-selection details as Tasks.
mod service;
mod wizard;

use super::menu::{self, Step};
use crate::{
    application::{scraper::guard, watch},
    i18n::t,
};
use rusqlite::Connection;

type Entry = (String, Vec<String>);

fn option(key: &str, detail: &str) -> Entry {
    (t(key), vec![t(detail)])
}

fn error(err: &anyhow::Error) {
    menu::notice(
        "Watch",
        &format!("{err:#}")
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    );
}

fn history(db: &Connection, name: Option<&str>) -> anyhow::Result<()> {
    let lines = watch::history(db, name)?;
    if lines.is_empty() {
        menu::notice(&t("watch_history"), &[t("watch_empty")]);
        return Ok(());
    }
    let mut entries: Vec<_> = lines
        .into_iter()
        .map(|line| (line.clone(), vec![line, t("watch_history_help")]))
        .collect();
    let count = entries.len();
    if name.is_none() {
        entries.push(option("watch_archived", "watch_archived_help"));
        entries.push(option("watch_prune", "watch_prune_help"));
    }
    entries.push(option("back", "watch_detail"));
    loop {
        match menu::pick_single_back(&t("watch_history"), entries.clone()) {
            Step::Value(i) if i < count => continue,
            Step::Value(i) if name.is_none() && i == count => {
                let archived = watch::archived_history(db, None)?;
                if archived.is_empty() {
                    menu::notice(&t("watch_archived"), &[t("watch_empty")]);
                } else {
                    let mut lines: Vec<_> = archived
                        .into_iter()
                        .map(|line| (line.clone(), vec![line, t("watch_archived_help")]))
                        .collect();
                    lines.push(option("back", "watch_detail"));
                    let _ = menu::pick_single_back(&t("watch_archived"), lines);
                }
            }
            Step::Value(i) if name.is_none() && i == count + 1 => {
                if matches!(
                    menu::confirm_back("Watch", &t("watch_prune"), false, true),
                    Step::Value(true)
                ) {
                    watch::prune(db, 30)?;
                }
                break;
            }
            _ => break,
        }
    }
    Ok(())
}

struct Monitor {
    name: String,
    source: String,
    enabled: bool,
    interval: u32,
    notify: watch::Notification,
    next: String,
    last: String,
}

impl Monitor {
    fn entry(&self) -> Entry {
        let interval = wizard::duration(self.interval);
        let state = if self.enabled {
            &self.next
        } else {
            &t("watch_paused")
        };
        (
            format!("{} · {interval} · {state}", self.name),
            vec![
                self.source.clone(),
                format!("{}: {interval}", t("watch_interval")),
                format!(
                    "{}: {}",
                    t("watch_notify"),
                    wizard::notification_label(self.notify)
                ),
                format!("{}: {}", t("watch_last"), self.last),
                format!("{}: {state}", t("watch_next")),
            ],
        )
    }
    fn actions(&self, db: &Connection) -> anyhow::Result<()> {
        let toggle = if self.enabled {
            "watch_pause"
        } else {
            "watch_resume"
        };
        let mut entries = vec![
            option(toggle, "watch_toggle_help"),
            option("watch_edit", "watch_interval_help"),
            option("watch_history", "watch_history_help"),
            option("watch_remove", "watch_remove_help"),
        ];
        let custom = self.source.starts_with("custom:");
        if custom {
            entries.push(option("watch_edit_accounts", "watch_account_help"));
        }
        entries.push(option("back", "watch_detail"));
        match menu::pick_single_back(&self.name, entries) {
            Step::Value(0) => watch::set_enabled(db, &self.name, !self.enabled)?,
            Step::Value(1) => {
                let mut seconds = self.interval;
                while let Step::Value(value) = wizard::interval(seconds) {
                    seconds = value;
                    match wizard::notifications(self.notify) {
                        Step::Value(n) => {
                            watch::schedule(db, &self.name, seconds, n)?;
                            break;
                        }
                        Step::Back => continue,
                        Step::Cancel => break,
                    }
                }
            }
            Step::Value(2) => history(db, Some(&self.name))?,
            Step::Value(3)
                if matches!(
                    menu::confirm_back(&self.name, &t("watch_remove"), false, true),
                    Step::Value(true)
                ) =>
            {
                watch::remove(db, &self.name)?
            }
            Step::Value(4) if custom => wizard::edit_accounts(db, &self.name, &self.source)?,
            _ => {}
        }
        Ok(())
    }
}

fn monitors(db: &Connection) -> anyhow::Result<Vec<Monitor>> {
    let mut stmt = db.prepare(
        "SELECT name,source,enabled,interval_s,notify,started IS NOT NULL,
        CASE WHEN due>unixepoch() THEN datetime(due,'unixepoch','localtime') END,
        (SELECT datetime(finished,'unixepoch','localtime') || ' · ' || status FROM history
        WHERE history.monitor_id=monitors.id ORDER BY finished DESC,rowid DESC LIMIT 1)
        FROM monitors ORDER BY name",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Monitor {
            name: r.get(0)?,
            source: r.get(1)?,
            enabled: r.get(2)?,
            interval: r.get(3)?,
            notify: watch::Notification::from_code(r.get(4)?),
            next: if r.get(5)? {
                t("watch_running")
            } else {
                r.get::<_, Option<String>>(6)?
                    .unwrap_or_else(|| t("watch_due"))
            },
            last: r.get::<_, Option<String>>(7)?.unwrap_or_else(|| "—".into()),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn menu() -> anyhow::Result<()> {
    let db = watch::open()?;
    loop {
        let monitors = monitors(&db)?;
        let pauses = guard::list()?;
        let mut entries = vec![
            option("watch_add", "watch_add_help"),
            option("watch_history", "watch_history_help"),
        ];
        if cfg!(target_os = "linux") {
            entries.push(option("watch_service", "watch_service_help"));
        }
        let start = entries.len();
        entries.extend(monitors.iter().map(Monitor::entry));
        entries.extend(pauses.iter().map(|p| {
            (
                format!("⏸ {} · {}", p.site, p.reason),
                vec![t("watch_unlock"), p.id.clone()],
            )
        }));
        entries.push(option("back", "watch_detail"));
        let Step::Value(i) = menu::pick_single_back("Watch", entries) else {
            return Ok(());
        };
        let result = match i {
            0 => wizard::add(&db),
            1 => history(&db, None),
            2 if start == 3 => service::show(&monitors),
            _ if i < start + monitors.len() => monitors[i - start].actions(&db),
            _ => {
                let Some(p) = pauses.get(i - start - monitors.len()) else {
                    return Ok(());
                };
                if !matches!(
                    menu::confirm_back("Watch", &t("watch_unlock"), false, true),
                    Step::Value(true)
                ) {
                    continue;
                }
                guard::resume(&p.id).map(|_| ())
            }
        };
        if let Err(err) = result {
            error(&err);
        }
    }
}
