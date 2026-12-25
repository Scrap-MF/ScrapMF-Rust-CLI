use super::super::{
    scrape_flow,
    tasks::{self, Answer},
};
use super::{Connection, Step, menu, option, t, watch};
use crate::{
    application::content::content_options,
    config::{self, Task, TaskAccount},
    domain::SessionSelection,
};
use watch::Notification;

const PRESETS: [u32; 8] = [900, 1800, 3600, 7200, 14400, 21600, 43200, 86400];

pub(super) fn duration(seconds: u32) -> String {
    [
        (seconds / 86400, "d"),
        (seconds / 3600 % 24, "h"),
        (seconds / 60 % 60, "min"),
        (seconds % 60, "s"),
    ]
    .into_iter()
    .filter(|(n, _)| *n != 0)
    .map(|(n, u)| format!("{n} {u}"))
    .collect::<Vec<_>>()
    .join(" ")
}

fn seconds(fields: [u32; 3]) -> Option<u32> {
    let [days, hours, minutes] = fields;
    if hours > 23 || minutes > 59 {
        return None;
    }
    days.checked_mul(86400)?
        .checked_add(hours * 3600 + minutes * 60)
        .filter(|s| *s >= 60)
}

pub(super) fn interval(previous: u32) -> Step<u32> {
    let mut initial = PRESETS
        .iter()
        .position(|s| *s == previous)
        .unwrap_or(PRESETS.len());
    let mut fields = if initial == PRESETS.len() {
        [previous / 86400, previous / 3600 % 24, previous / 60 % 60]
    } else {
        [0; 3]
    };
    loop {
        let mut entries = PRESETS
            .iter()
            .map(|&s| (duration(s), vec![t("watch_interval_help")]))
            .collect::<Vec<_>>();
        entries.push(option("watch_custom_interval", "watch_units"));
        match menu::pick_single_back_at(&t("watch_interval"), entries, initial) {
            Step::Value(i) if i < PRESETS.len() => return Step::Value(PRESETS[i]),
            Step::Value(i) => initial = i,
            Step::Back => return Step::Back,
            Step::Cancel => return Step::Cancel,
        }
        let mut index = 0;
        let labels = ["watch_days", "watch_hours", "watch_minutes"];
        while index < 3 {
            let value = fields[index].to_string();
            match menu::input_default(
                &t("watch_custom_interval"),
                &t(labels[index]),
                &value,
                &t("watch_units"),
            ) {
                Step::Value(input) => {
                    let parsed = input.parse::<u32>().ok();
                    if let Some(n) = parsed
                        && n <= [u32::MAX / 86400, 23, 59][index]
                    {
                        fields[index] = n;
                        index += 1;
                        if index == 3 {
                            if let Some(s) = seconds(fields) {
                                return Step::Value(s);
                            }
                            index = 2;
                        } else {
                            continue;
                        }
                    }
                    menu::notice("Watch", &[t("watch_units")]);
                }
                Step::Back if index > 0 => index -= 1,
                Step::Back => break,
                Step::Cancel => return Step::Cancel,
            }
        }
    }
}

const MODES: [Notification; 5] = [
    Notification::Off,
    Notification::Content,
    Notification::Errors,
    Notification::Changes,
    Notification::All,
];
pub(super) fn notification_label(mode: Notification) -> String {
    t(match mode {
        Notification::Off => "watch_off",
        Notification::Content => "watch_content",
        Notification::Errors => "watch_errors",
        Notification::Changes => "watch_changes",
        Notification::All => "watch_all",
    })
}

pub(super) fn notifications(previous: Notification) -> Step<Notification> {
    let available = which::which("notify-send").is_ok();
    let entries = MODES
        .iter()
        .map(|&mode| {
            let mut details = vec![t("watch_notify_help")];
            if !available && mode != Notification::Off {
                details.push(t("watch_notify_missing"));
            }
            (notification_label(mode), details)
        })
        .collect();
    let initial = MODES.iter().position(|&m| m == previous).unwrap_or(0);
    menu::pick_single_back_at(&t("watch_notify"), entries, initial).map(|idx| MODES[idx])
}

fn content(sites: &[String], previous: &[String]) -> Step<Vec<String>> {
    let mut labels = vec!["All"];
    for site in sites {
        for label in content_options(site) {
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
    }
    let checked = labels
        .iter()
        .enumerate()
        .filter_map(|(i, k)| previous.iter().any(|s| s == k).then_some(i))
        .collect::<Vec<_>>();
    let options = labels
        .iter()
        .map(|label| {
            let networks = sites
                .iter()
                .filter(|s| content_options(s).contains(label))
                .cloned()
                .collect::<Vec<_>>();
            (
                label.to_string(),
                vec![networks.join(", "), t("watch_kinds_help")],
            )
        })
        .collect();
    menu::pick_multi_back(&t("watch_kinds"), options, &checked).map(|ids| {
        if ids.contains(&0) {
            vec!["All".into()]
        } else {
            ids.into_iter().map(|i| labels[i].to_owned()).collect()
        }
    })
}

fn account(name: &str, mut site: String, mut saved: TaskAccount) -> Step<(String, TaskAccount)> {
    if saved.session.is_none() {
        saved.session = saved
            .account
            .cookie_profile
            .take()
            .map(SessionSelection::Profile)
            .or_else(|| saved.account.cookies.take().map(SessionSelection::File))
            .or_else(|| {
                saved
                    .account
                    .cookies_from_browser
                    .take()
                    .map(SessionSelection::Browser)
            });
    }
    let sites = scrape_flow::site_options_with_fallbacks(&[]);
    let mut page = 0;
    loop {
        match page {
            0 => match tasks::ask_site(&format!("Watch · {name}"), &sites, Some(&site)) {
                Answer::Value(next) => {
                    if next != site {
                        saved.kinds.clear();
                        saved.session = None;
                    }
                    site = next;
                    page = 1;
                }
                Answer::Back => return Step::Back,
                Answer::Abort => return Step::Cancel,
            },
            1 => match menu::input_text_back(
                &format!("Watch · {site}"),
                &t("username"),
                "someone",
                &t("no_at_needed"),
                saved.account.username.as_deref().unwrap_or(""),
            ) {
                Step::Value(input) => {
                    let username = input.trim().trim_start_matches('@').trim();
                    if username.is_empty() || username.contains(['/', '?', '#', '\\']) {
                        menu::notice("Watch", &[t("enter_a_username")]);
                        continue;
                    }
                    saved.account.username = Some(username.to_owned());
                    page = 2;
                }
                Step::Back => page = 0,
                Step::Cancel => return Step::Cancel,
            },
            2 => match content(std::slice::from_ref(&site), &saved.kinds) {
                Step::Value(kinds) => {
                    saved.kinds = kinds;
                    page = 3;
                }
                Step::Back => page = 1,
                Step::Cancel => return Step::Cancel,
            },
            _ => match tasks::choose_session(&site, saved.session.as_ref()) {
                Answer::Value(session) => {
                    saved.session = Some(session);
                    let validation = config::load().and_then(|cfg| {
                        crate::application::authentication::resolve_task_session(
                            &saved, &site, &cfg,
                        )
                    });
                    if let Err(err) = validation {
                        super::error(&err);
                        continue;
                    }
                    return Step::Value((site, saved));
                }
                Answer::Back => page = 2,
                Answer::Abort => return Step::Cancel,
            },
        }
    }
}

type Accounts = Vec<(String, TaskAccount)>;

fn custom(name: &str, accounts: &mut Accounts) -> Step<()> {
    loop {
        let editing = if accounts.is_empty() {
            None
        } else {
            let mut entries = vec![
                option("watch_continue", "watch_continue_help"),
                option("watch_another", "watch_custom_help"),
            ];
            for (site, saved) in accounts.iter() {
                let session = match &saved.session {
                    Some(SessionSelection::Anonymous) => t("task_anonymous"),
                    Some(SessionSelection::Profile(n)) | Some(SessionSelection::Browser(n)) => {
                        n.clone()
                    }
                    Some(SessionSelection::File(_)) => t("watch_file"),
                    _ => t("site_default"),
                };
                entries.push((
                    format!(
                        "{site} · @{}",
                        saved.account.username.as_deref().unwrap_or("")
                    ),
                    vec![saved.kinds.join(", "), session, t("watch_account_help")],
                ));
            }
            match menu::pick_single_back(&format!("Watch · {name}"), entries) {
                Step::Value(0) => return Step::Value(()),
                Step::Value(1) => None,
                Step::Value(i) => {
                    let idx = i - 2;
                    match menu::pick_single_back(
                        name,
                        vec![
                            option("edit", "watch_account_help"),
                            option("watch_delete_account", "watch_delete_help"),
                        ],
                    ) {
                        Step::Value(0) => Some(idx),
                        Step::Value(1) => {
                            accounts.remove(idx);
                            continue;
                        }
                        Step::Cancel => return Step::Cancel,
                        _ => continue,
                    }
                }
                Step::Back => return Step::Back,
                Step::Cancel => return Step::Cancel,
            }
        };
        let (site, draft) = editing.map(|i| accounts[i].clone()).unwrap_or_default();
        match account(name, site, draft) {
            Step::Value(value) => {
                if let Some(i) = editing {
                    accounts[i] = value;
                } else {
                    accounts.push(value);
                }
            }
            Step::Back if accounts.is_empty() => return Step::Back,
            Step::Back => continue,
            Step::Cancel => return Step::Cancel,
        }
    }
}

fn as_task(name: &str, accounts: &Accounts) -> Task {
    let mut task = Task {
        task: Some(name.to_owned()),
        ..Default::default()
    };
    for (site, saved) in accounts {
        task.accounts
            .entry(site.clone())
            .or_default()
            .push(saved.clone());
    }
    task
}

pub(super) fn edit_accounts(db: &Connection, name: &str, source: &str) -> anyhow::Result<()> {
    let mut draft = watch::CustomDraft::load(source)?;
    let mut accounts = std::mem::take(&mut draft.task.accounts)
        .into_iter()
        .flat_map(|(site, items)| items.into_iter().map(move |item| (site.clone(), item)))
        .collect::<Accounts>();
    accounts.sort_by(|a, b| a.0.cmp(&b.0));
    while let Step::Value(()) = custom(name, &mut accounts) {
        draft.task.accounts = as_task(name, &accounts).accounts;
        let summary = accounts
            .iter()
            .map(|(site, item)| {
                format!(
                    "{} · @{} · {}",
                    site,
                    item.account.username.as_deref().unwrap_or(""),
                    item.kinds.join(", ")
                )
            })
            .collect::<Vec<_>>();
        match menu::confirm_box(name, &t("watch_save_accounts"), &summary, false, false) {
            Step::Value(true) => {
                draft.save(db, name)?;
                menu::notice("Watch", &[t("watch_saved")]);
                break;
            }
            Step::Back => continue,
            _ => break,
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Page {
    Name,
    Category,
    Source,
    Configure,
    Interval,
    Notify,
    Preview,
}

pub(super) fn add(db: &Connection) -> anyhow::Result<()> {
    use Page::*;
    let cfg = config::load()?;
    let mut sources = config::load_tasks()
        .into_keys()
        .map(|n| format!("task:{n}"))
        .collect::<Vec<_>>();
    sources.extend(cfg.profiles.keys().map(|n| format!("profile:{n}")));
    sources.sort();
    sources.extend(watch::custom_sources()?);
    let mut category = 0;
    let mut selected = sources.len();
    let mut name = String::new();
    let mut name_help = t("watch_name_help");
    let mut accounts = Accounts::new();
    let mut kinds = Vec::new();
    let mut every = 3600;
    let mut notify = if which::which("notify-send").is_ok() {
        Notification::Changes
    } else {
        Notification::Off
    };
    let mut page = Name;
    loop {
        let source = sources
            .get(selected)
            .cloned()
            .unwrap_or_else(|| watch::custom_source(&name));
        let is_custom = selected == sources.len();
        let title = format!("Watch · {name}");
        page = match page {
            Name => match menu::input_limited(
                &t("watch_add"),
                &t("watch_name"),
                &name_help,
                &name,
                watch::NAME_LIMIT,
            ) {
                Step::Value(input) => {
                    name = input;
                    if !watch::valid_name(&name) {
                        name_help = t("watch_invalid_name");
                        continue;
                    }
                    if db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM monitors WHERE name=?)",
                        [&name],
                        |r| r.get::<_, bool>(0),
                    )? {
                        name_help = t("watch_exists");
                        continue;
                    }
                    name_help = t("watch_name_help");
                    Category
                }
                _ => break,
            },
            Category => {
                let mut options = vec![
                    option("watch_reuse_task", "watch_task_help"),
                    option("watch_reuse_profile", "watch_profile_help"),
                    option("watch_custom", "watch_custom_help"),
                ];
                if sources.iter().any(|s| s.starts_with("custom:")) {
                    options.push(option("watch_reuse_custom", "watch_existing_help"));
                }
                let back = options.len();
                options.push(option("back", "watch_name"));
                match menu::pick_single_back_at(
                    &format!("{title} · {}", t("watch_source")),
                    options,
                    category,
                ) {
                    Step::Value(i) if i < back => {
                        category = i;
                        if i == 2 {
                            selected = sources.len();
                            kinds.clear();
                            Configure
                        } else {
                            Source
                        }
                    }
                    Step::Value(_) | Step::Back => Name,
                    Step::Cancel => break,
                }
            }
            Source => {
                let (prefix, help) = match category {
                    0 => ("task:", "watch_task_help"),
                    1 => ("profile:", "watch_profile_help"),
                    _ => ("custom:", "watch_existing_help"),
                };
                let mut options = Vec::new();
                let mut indices = Vec::new();
                for (index, id) in sources.iter().enumerate() {
                    if let Some(label) = id.strip_prefix(prefix) {
                        indices.push(index);
                        options.push((label.to_owned(), vec![t(help)]));
                    }
                }
                if options.is_empty() {
                    menu::notice(&title, &[t("watch_empty_source")]);
                    page = Category;
                    continue;
                }
                let initial = indices.iter().position(|&i| i == selected).unwrap_or(0);
                options.push(option("back", "watch_source"));
                match menu::pick_single_back_at(&title, options, initial) {
                    Step::Value(i) if i < indices.len() => {
                        if selected != indices[i] {
                            kinds.clear();
                        }
                        selected = indices[i];
                        if category == 1 { Configure } else { Interval }
                    }
                    Step::Value(_) | Step::Back => Category,
                    Step::Cancel => break,
                }
            }
            Configure => {
                let result = if is_custom {
                    custom(&name, &mut accounts)
                } else {
                    let mut sites = cfg.profiles[&source["profile:".len()..]]
                        .accounts
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>();
                    sites.sort();
                    content(&sites, &kinds).map(|labels| kinds = labels)
                };
                match result {
                    Step::Value(()) => Interval,
                    Step::Back if is_custom => Category,
                    Step::Back => Source,
                    Step::Cancel => break,
                }
            }
            Interval => match interval(every) {
                Step::Value(s) => {
                    every = s;
                    Notify
                }
                Step::Back if !is_custom && !source.starts_with("profile:") => Source,
                Step::Back => Configure,
                Step::Cancel => break,
            },
            Notify => match notifications(notify) {
                Step::Value(n) => {
                    notify = n;
                    Preview
                }
                Step::Back => Interval,
                Step::Cancel => break,
            },
            Preview => {
                let task = is_custom.then(|| as_task(&name, &accounts));
                let plan = match watch::preview(&source, &kinds, task.as_ref()) {
                    Ok(plan) => plan,
                    Err(err) => {
                        super::error(&err);
                        page = if is_custom { Configure } else { Source };
                        continue;
                    }
                };
                let summary = vec![
                    format!("{name} · {source}"),
                    format!("{} · {}", duration(every), notification_label(notify)),
                    format!(
                        "Archive: {}",
                        t(if cfg.general.archive { "on" } else { "off" })
                    ),
                ];
                let mut entries = vec![
                    option("watch_save", "watch_save_help"),
                    option("edit", "watch_add_help"),
                    option("watch_cancel", "watch_cancel_help"),
                ];
                for job in plan.jobs {
                    let label = format!("{} · {} · {}", job.site, job.display_account(), job.kind);
                    let req = job.request;
                    entries[0].1.push(label.clone());
                    entries.push((
                        label,
                        vec![
                            job.kind,
                            req.output.unwrap_or_default().display().to_string(),
                            if let Some(browser) = req.cookies_from_browser {
                                format!("{}: {browser}", t("watch_browser"))
                            } else if req.cookies_file.is_some() {
                                t("watch_file")
                            } else {
                                t("task_anonymous")
                            },
                        ],
                    ));
                }
                match menu::pick_single_details(&t("watch_preview"), summary, entries) {
                    Step::Value(0) => match watch::create(
                        db,
                        &name,
                        &source,
                        every,
                        &kinds,
                        notify,
                        task.as_ref(),
                    ) {
                        Ok(()) => return super::service::saved(),
                        Err(err) => {
                            super::error(&err);
                            Name
                        }
                    },
                    Step::Value(1) => Category,
                    Step::Value(2) | Step::Cancel => break,
                    Step::Back => Notify,
                    _ => Preview,
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_intervals_reject_invalid_fields() {
        assert_eq!(seconds([0, 2, 35]), Some(9300));
        assert_eq!(duration(9300), "2 h 35 min");
        assert_eq!(seconds([1, 0, 1]), Some(86460));
        for invalid in [[0, 0, 0], [0, 24, 0], [0, 0, 60], [u32::MAX, 0, 0]] {
            assert_eq!(seconds(invalid), None);
        }
    }
}
