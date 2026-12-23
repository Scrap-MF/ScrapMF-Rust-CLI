//! Saved content batches: a name, the accounts to run it on, and what each one
//! wants.
//!
//! A task answers *what and for whom*; a profile answers *how*, with per-run
//! content choices and per-site overrides. They are separate on purpose —
//! separate directory, struct, menus and flows — but both speak
//! [`config::Account`], so a cookie session behaves the same in each.
//!
//! Content belongs to the account, not the task: the wizard asks site → account
//! → content per account, so two instagram accounts in one task can want
//! different things. A task may span networks, and the kinds are a *filter*
//! rather than an instruction — each account is validated against what its site
//! actually supports, and one that cannot serve the request is named and
//! skipped instead of silently fetching something else.

// Saved execution never goes through wizard prompts.
#[cfg(test)]
use crate::application::tasks::{kinds_for_site, resolve_extra_args, resolve_output_dir};
#[cfg(test)]
use std::collections::HashSet;

use crate::cli::interactive::menu::{self, Step};
use crate::cli::interactive::theme;
use crate::config::{self, Task, TaskAccount};
use crate::domain::SessionSelection;
mod runner;
use runner::run_task;

/// A prompt's answer, keeping the two ways out apart.
///
/// `Option<T>` cannot carry both, and conflating them is what made Ctrl+C a
/// dead key here: every helper returned `None` for "stepped back" *and* for
/// crate::i18n::t("abandoned"), so leaving without saving was the same gesture as going back.
pub(super) enum Answer<T> {
    Value(T),
    /// Esc — return to the previous question.
    Back,
    /// Ctrl+C — leave the wizard without writing.
    Abort,
}

/// What Esc at the site question should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SiteBack {
    /// Leave the wizard without writing.
    Leave,
    /// Re-open the last committed account.
    Reopen,
}

/// Whether Esc at the site question re-opens the previous account or leaves.
///
/// Extracted because the looping case is a flag transition nobody can see in
/// the control flow: inside a re-open, "step back" used to re-open the very
/// same account, and the user could never get out of the wizard with Esc.
fn site_back_escapes(in_reopen_pass: bool, has_last_added: bool) -> SiteBack {
    // Nothing committed yet, or already inside a re-open where re-opening
    // again would land on the screen we started from.
    if !has_last_added || in_reopen_pass {
        SiteBack::Leave
    } else {
        SiteBack::Reopen
    }
}

/// What a finished wizard did.
enum Created {
    Saved(String),
    /// The user stepped out; nothing was written.
    Cancelled,
    /// The write failed, with the reason. Surfaced loudly: a save that fails
    /// quietly is the one thing the user cannot act on.
    Failed(String),
}

/// What the menu can do with a saved task.
enum TaskAction {
    Run,
    Edit,
    Delete,
    Back,
}

/// List saved tasks and act on one.
pub(super) fn tasks_menu() {
    let cfg = match config::load() {
        Ok(config) => config,
        Err(error) => {
            crate::output::print_error(&error.to_string());
            return;
        }
    };
    // One-shot line on the menu footer. `println!` between prompts lands on the
    // main screen, which the menu's alternate screen then covers — so the
    // outcome of a wizard is reported where the user is actually looking.
    let mut notice: Option<String> = None;
    loop {
        let loaded = config::load_tasks_with_diagnostics();
        let details = loaded
            .diagnostics
            .iter()
            .chain(&cfg.diagnostics)
            .map(ToString::to_string)
            .collect();
        let tasks = loaded.entries;
        let mut names: Vec<String> = tasks.keys().cloned().collect();
        names.sort();

        let mut entries: Vec<(String, Vec<String>)> = Vec::new();
        for name in &names {
            let t = &tasks[name];
            let accounts: usize = t.accounts.values().map(|v| v.len()).sum();
            let sites = t.accounts.len();
            entries.push((
                theme::brand_site_label(name),
                vec![
                    crate::i18n::tf(
                        "accounts_across_sites",
                        &[
                            ("accounts", &accounts.to_string()),
                            ("sites", &sites.to_string()),
                        ],
                    ),
                    describe_task(t),
                ],
            ));
        }
        entries.push((
            crate::i18n::t("create_new_task").to_string(),
            vec![
                crate::i18n::t("pick_content_once_reuse"),
                String::new(),
                crate::i18n::t("each_account_own_content"),
                crate::i18n::t("cookie_session_dot"),
            ],
        ));
        entries.push((crate::i18n::t("back").to_string(), vec![String::new()]));

        let create_idx = names.len();
        let back_idx = names.len() + 1;
        let context = match notice.take() {
            Some(n) => crate::i18n::tf("tasks_with_notice", &[("notice", &n)]),
            None => crate::i18n::t("tasks"),
        };
        let picked = match menu::pick_single_details(&context, details, entries) {
            Step::Value(i) => i,
            // Nothing above this menu: Esc leaves.
            Step::Back | Step::Cancel => return,
        };
        match picked {
            i if i == create_idx => {
                let outcome = create_task(None);
                report(&outcome);
                notice = notice_from(&outcome);
            }
            i if i == back_idx => return,
            i => {
                let id = names[i].clone();
                task_menu(&id, &tasks[&id], &cfg, &mut notice);
            }
        }
    }
}

/// What one can do with a single task.
fn task_menu(id: &str, task: &Task, cfg: &config::Config, notice: &mut Option<String>) {
    let action = {
        let entries = vec![
            (
                crate::i18n::t("run").to_string(),
                vec![String::new(), crate::i18n::t("media_lands_under_task_name")],
            ),
            (
                crate::i18n::t("edit").to_string(),
                vec![
                    crate::i18n::t("rewalk_wizard_today_accounts"),
                    String::new(),
                ],
            ),
            (
                crate::i18n::t("delete").to_string(),
                vec![crate::i18n::t("removes_saved_task"), String::new()],
            ),
            (crate::i18n::t("back").to_string(), vec![String::new()]),
        ];
        let picked = menu::pick_single(&theme::brand_site_label(id), entries);
        match picked {
            Step::Value(0) => TaskAction::Run,
            Step::Value(1) => TaskAction::Edit,
            Step::Value(2) => TaskAction::Delete,
            Step::Value(_) => TaskAction::Back,
            Step::Back | Step::Cancel => TaskAction::Back,
        }
    };
    match action {
        TaskAction::Run => {
            let _ = run_task(task, cfg);
        }
        TaskAction::Edit => {
            let outcome = create_task(Some(task.clone()));
            report(&outcome);
            *notice = notice_from(&outcome);
        }
        TaskAction::Delete => {
            // Destructive: Enter keeps it, `y` deletes it. The key is named in
            // the prompt because every *ordinary* question in the app answers
            // yes on Enter, so pressing it here reads as "broken" rather than
            // as "no" — the hint line alone was not enough.
            let sure = menu::confirm_back(
                &crate::i18n::t("tasks"),
                &crate::i18n::tf("delete_task_confirm", &[("id", id)]),
                false,
                true,
            )
            .value()
            .unwrap_or(false);
            if sure && let Some(dir) = config::tasks_dir() {
                let path = dir.join(format!("{id}.toml"));
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        println!("{}", crate::i18n::tf("task_deleted", &[("id", id)]));
                        *notice = Some(crate::i18n::tf("deleted_notice", &[("id", id)]));
                    }
                    Err(e) => {
                        let why = crate::i18n::tf(
                            "could_not_delete",
                            &[("id", id), ("e", &e.to_string())],
                        );
                        report(&Created::Failed(why.clone()));
                        *notice = Some(why);
                    }
                }
            }
        }
        TaskAction::Back => {}
    }
}

/// The wizard: name, then site → account → content, until the user saves.
///
/// `existing` restarts the account list for [`TaskAction::Edit`], so editing is
/// the same walk rather than a second, divergent flow. `Esc` steps back one
/// question at every level and keeps what was typed, matching every other flow.
fn create_task(existing: Option<Task>) -> Created {
    let editing = existing.is_some();
    let (name, mut accounts) = match existing {
        Some(t) => {
            let id = t.task.clone().unwrap_or_else(|| "task".to_string());
            (id, t.accounts)
        }
        None => match ask_task_name() {
            Answer::Value(n) => (n, std::collections::HashMap::new()),
            Answer::Back | Answer::Abort => return Created::Cancelled,
        },
    };

    let Some(site_opts) =
        Some(crate::cli::interactive::scrape_flow::site_options_with_fallbacks(&[]))
    else {
        crate::output::print_error(&crate::i18n::t("no_sites_configured"));
        return Created::Cancelled;
    };
    if site_opts.is_empty() {
        crate::output::print_error(&crate::i18n::t("no_sites_configured"));
        return Created::Cancelled;
    }

    // The most recently committed account, and where it sits in its site's
    // list. Esc at the site question re-opens it instead of leaving: a step
    // back must not save, and must not drop work either.
    let mut last_added: Option<(String, TaskAccount, usize)> = None;
    // True on the pass that re-opens `last_added`: the account is already in
    // `accounts`, so committing must replace it rather than append.
    let mut reopening = false;
    // True for the whole of a re-open pass, not just its entry. Without it Esc
    // at the site question re-opened the same account forever, so stepping
    // back never reached the exit.
    let mut escapes_to_picker = false;
    // The committed account a re-open shows directly, skipping every question.
    let mut reopen_account: Option<TaskAccount> = None;
    // Answers from the pass in flight, so a step back re-opens the question on
    // what the user already gave.
    let mut previous_site: Option<String> = None;
    let mut previous_username: Option<String> = None;
    let mut previous_kinds: Vec<String> = Vec::new();

    'wizard: loop {
        // Re-opening skips the site question entirely: the network and the
        // account are already known.
        // `is_reopen` has to outlive the branch: the account is committed at
        // the picker, several questions later. Clearing `reopening` here made
        // the picker think it was adding a new account and would have stacked
        // a second copy of the one being edited.
        let mut is_reopen = false;
        let site = if reopening {
            reopening = false;
            match &last_added {
                Some((s, _, _)) => {
                    is_reopen = true;
                    s.clone()
                }
                None => return Created::Cancelled,
            }
        } else {
            match ask_site(
                &crate::i18n::tf("task_site_title", &[("task", &name)]),
                &site_opts,
                previous_site.as_deref(),
            ) {
                Answer::Value(s) => s,
                // Ctrl+C leaves without writing, always.
                Answer::Abort => return Created::Cancelled,
                Answer::Back => {
                    // Inside a re-open, going back again would land on the
                    // picker we came from. Leaving is the only way forward.
                    if site_back_escapes(escapes_to_picker, last_added.is_some()) == SiteBack::Leave
                    {
                        return Created::Cancelled;
                    }
                    // Otherwise re-open the last account: the pass that
                    // follows takes the site from `last_added` itself.
                    let Some((_, a, _)) = last_added.clone() else {
                        return Created::Cancelled;
                    };
                    // Restored so the commit question can be shown as it was:
                    // stepping back one question lands on the picker, not on
                    // the username we just came forward from.
                    previous_username = a.account.username.clone();
                    previous_kinds = a.kinds.clone();
                    reopen_account = Some(a);
                    reopening = true;
                    escapes_to_picker = true;
                    continue 'wizard;
                }
            }
        };
        // A remembered username belongs to the network it was typed for.
        // Carrying it into a different site would offer an instagram handle as
        // the answer for a tiktok prompt.
        if previous_site.as_deref() != Some(site.as_str()) {
            previous_username = None;
            previous_kinds.clear();
        }
        previous_site = Some(site.clone());

        'who: loop {
            // On a re-open all four answers are already known, so only the
            // commit question is worth showing.
            let (username, cookies) = if is_reopen {
                (
                    previous_username.clone().unwrap_or_default(),
                    reopen_account
                        .as_ref()
                        .map(|a| {
                            a.session.clone().unwrap_or_else(|| {
                                a.account
                                    .cookie_profile
                                    .clone()
                                    .map(SessionSelection::Profile)
                                    .or_else(|| {
                                        a.account.cookies.clone().map(SessionSelection::File)
                                    })
                                    .or_else(|| {
                                        a.account
                                            .cookies_from_browser
                                            .clone()
                                            .map(SessionSelection::Browser)
                                    })
                                    .unwrap_or(SessionSelection::Inherit)
                            })
                        })
                        .unwrap_or(SessionSelection::Inherit),
                )
            } else {
                let username = match ask_username(&site, previous_username.as_deref()) {
                    Answer::Value(u) => u,
                    Answer::Abort => return Created::Cancelled,
                    Answer::Back => continue 'wizard,
                };
                previous_username = Some(username.clone());
                let cookies = match pick_cookie_for(&site) {
                    Answer::Value(c) => c,
                    Answer::Abort => return Created::Cancelled,
                    Answer::Back => continue 'who,
                };
                (username, cookies)
            };

            'detail: loop {
                // Captured before the flag is cleared. Clearing it *here* rather
                // than on entry is what makes Esc from the picker land on the
                // content question instead of on the picker again.
                let replace = is_reopen;
                is_reopen = false;

                let account = if replace {
                    reopen_account.clone().unwrap_or_default()
                } else {
                    let kinds = match ask_kinds(&site, &previous_kinds) {
                        Answer::Value(k) => k,
                        Answer::Abort => return Created::Cancelled,
                        Answer::Back => continue 'who,
                    };
                    previous_kinds = kinds.clone();

                    // Held back until the picker decides: committing here is
                    // what made Esc at the picker duplicate the account.
                    let mut a = TaskAccount::default();
                    a.account.username = Some(username.clone());
                    if let SessionSelection::Profile(name) = &cookies {
                        a.account.cookie_profile = Some(name.clone());
                    } else {
                        a.session = Some(cookies.clone());
                    }
                    a.kinds = kinds;
                    a
                };

                // Two positive actions rather than a yes/no: there is no "no"
                // to express, and Enter takes the highlighted row, which is
                // save.
                let choice = menu::pick_single(
                    &crate::i18n::tf("new_task_title", &[("name", &name)]),
                    vec![
                        (
                            crate::i18n::tf("save_task_title", &[("name", &name)]),
                            vec![crate::i18n::tf(
                                "accounts_total",
                                &[("count", &(total(&accounts) + 1).to_string())],
                            )],
                        ),
                        (
                            crate::i18n::t("add_another_account").to_string(),
                            vec![crate::i18n::t("site_account_content_again")],
                        ),
                    ],
                );
                match choice {
                    Step::Value(0) => {
                        commit_pending(&mut accounts, &site, &account, replace);
                        return finish(&name, accounts, editing);
                    }
                    Step::Value(_) => {
                        let idx = commit_pending(&mut accounts, &site, &account, replace);
                        last_added = Some((site.clone(), account, idx));
                        previous_username = None;
                        previous_kinds.clear();
                        // A normal pass: Esc at the site re-opens again.
                        escapes_to_picker = false;
                        break 'who;
                    }
                    // Esc re-asks the content question with its selection
                    // still marked, and drops the un-committed account.
                    Step::Back => continue 'detail,
                    Step::Cancel => return Created::Cancelled,
                }
            }
        }
    }
}

/// Add the pending account, or replace the one being re-opened.
///
/// Returns where it landed in that site's list. Replacing by index rather than
/// popping keeps the account where the user put it, and matters because two
/// accounts of the same site can exist: popping would have edited the wrong
/// one.
fn commit_pending(
    accounts: &mut std::collections::HashMap<String, Vec<TaskAccount>>,
    site: &str,
    account: &TaskAccount,
    replace: bool,
) -> usize {
    let slot = accounts.entry(site.to_string()).or_default();
    if replace && let Some(idx) = slot.len().checked_sub(1) {
        slot[idx] = account.clone();
        return idx;
    }
    slot.push(account.clone());
    slot.len() - 1
}

fn total(accounts: &std::collections::HashMap<String, Vec<TaskAccount>>) -> usize {
    accounts.values().map(|v| v.len()).sum()
}

fn finish(
    name: &str,
    accounts: std::collections::HashMap<String, Vec<TaskAccount>>,
    editing: bool,
) -> Created {
    if accounts.is_empty() {
        println!("{}", crate::i18n::t("no_accounts_nothing_saved"));
        return Created::Cancelled;
    }
    let Some(dir) = config::tasks_dir() else {
        crate::output::print_error(&crate::i18n::t("tasks_dir_not_found"));
        return Created::Cancelled;
    };
    let path = dir.join(format!("{name}.toml"));
    if !editing && path.exists() {
        crate::output::print_error(&crate::i18n::tf("task_already_exists", &[("name", name)]));
        return Created::Cancelled;
    }
    let task = Task {
        task: Some(name.to_string()),
        display_name: Some(name.to_string()),
        accounts,
    };
    match config::write_task_file(&path, &task) {
        Ok(()) => Created::Saved(name.to_string()),
        Err(e) => Created::Failed(crate::i18n::tf(
            "could_not_save_task",
            &[("name", name), ("e", &e.to_string())],
        )),
    }
}

/// The one-line version of a wizard outcome, for the menu footer.
fn notice_from(outcome: &Created) -> Option<String> {
    match outcome {
        Created::Saved(name) => Some(crate::i18n::tf("saved_task", &[("name", name)])),
        Created::Cancelled => Some(crate::i18n::t("canceled").to_string()),
        // A failure already got the loud treatment; repeating it on the
        // footer would only be noise.
        Created::Failed(_) => None,
    }
}

/// Report the outcome of a wizard on the main screen, where it is readable.
///
/// Nothing is on screen while this waits: the menu has not redrawn yet, so the
/// message is not covered by the alternate screen the way a bare `println!`
/// between prompts is.
fn report(outcome: &Created) {
    let line = match outcome {
        Created::Saved(name) => crate::i18n::tf("task_saved", &[("name", name)]),
        Created::Cancelled => crate::i18n::t("cancelled_nothing_saved"),
        Created::Failed(why) => format!("⚠ {why}"),
    };
    println!("{line}");
    if matches!(outcome, Created::Failed(_)) {
        let _ = inquire::Text::new(&crate::i18n::t("press_enter_to_continue"))
            .with_render_config(theme::render_config())
            .prompt();
    }
}

fn ask_task_name() -> Answer<String> {
    loop {
        let raw = menu::input_text_back(
            &crate::i18n::t("new_task"),
            &crate::i18n::t("task_name_becomes_output_folder"),
            "school_stories",
            &crate::i18n::t("letters_digits_dash_underscore"),
            "",
        );
        let name = match raw {
            Step::Value(v) => v,
            Step::Back => return Answer::Back,
            Step::Cancel => return Answer::Abort,
        };
        let name = name.trim().to_string();
        if name.is_empty() {
            println!("{}", crate::i18n::t("task_needs_name"));
            continue;
        }
        // Same rules as profile ids: the name becomes a folder name.
        if name.contains('/') || name.contains('.') || name.contains('\\') {
            println!("{}", crate::i18n::t("no_slash_dot_backslash_task_name"));
            continue;
        }
        return Answer::Value(name);
    }
}

pub(super) fn ask_site(
    title: &str,
    site_opts: &[String],
    previous: Option<&str>,
) -> Answer<String> {
    let site_list: Vec<(String, Vec<String>)> = site_opts
        .iter()
        .map(|s| {
            let details = crate::sites::registry::find_by_id(s)
                .map(|sp| {
                    vec![
                        crate::i18n::tf("kinds_colon", &[("kinds", &sp.content_kinds.join(", "))]),
                        crate::i18n::tf(
                            "backend_colon",
                            &[("backend", &format!("{:?}", sp.backend))],
                        ),
                    ]
                })
                .unwrap_or_else(|| vec![crate::i18n::t("custom_site_sites_toml")]);
            (theme::brand_site_label(s), details)
        })
        .collect();
    let initial = previous
        .and_then(|p| site_opts.iter().position(|s| s == p))
        .unwrap_or(0);
    let picked = menu::pick_single_back_at(title, site_list, initial);
    match picked {
        Step::Value(i) => match site_opts.get(i) {
            Some(s) => Answer::Value(s.clone()),
            None => Answer::Back,
        },
        Step::Back => Answer::Back,
        Step::Cancel => Answer::Abort,
    }
}

fn ask_username(site: &str, previous: Option<&str>) -> Answer<String> {
    loop {
        let raw = menu::input_text_back(
            &crate::i18n::tf("task_site_title2", &[("site", site)]),
            &crate::i18n::t("username"),
            "someone",
            &crate::i18n::t("no_at_needed"),
            previous.unwrap_or(""),
        );
        let value = match raw {
            Step::Value(v) => v,
            Step::Back => return Answer::Back,
            Step::Cancel => return Answer::Abort,
        };
        let value = value.trim().trim_start_matches('@').trim().to_string();
        if value.is_empty() {
            println!("{}", crate::i18n::t("enter_a_username"));
            continue;
        }
        return Answer::Value(value);
    }
}

/// Choose which stored cookie session this account uses.
///
/// Only stored profiles are offered, and the ones that actually carry cookies
/// for this site come first — offering a session that cannot authenticate the
/// account is worse than offering none.
fn pick_cookie_for(site: &str) -> Answer<SessionSelection> {
    choose_session(site, None)
}

pub(super) fn choose_session(
    site: &str,
    previous: Option<&SessionSelection>,
) -> Answer<SessionSelection> {
    use crate::config::cookies;
    let stored = cookies::list_profiles();
    let sites = vec![site.to_string()];
    let ranked = rank_cookie_profiles(stored, &sites);

    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    entries.push((
        crate::i18n::t("site_default").to_string(),
        vec![crate::i18n::t("whatever_sites_toml_configures")],
    ));
    entries.push((
        crate::i18n::t("task_anonymous"),
        vec![crate::i18n::t("task_anonymous_help")],
    ));
    for (matches, name) in &ranked {
        let summary = cookies::profile_summary(name).unwrap_or_default();
        entries.push((
            crate::i18n::tf(
                "profile_summary_line",
                &[("name", name), ("summary", &summary)],
            ),
            vec![if *matches {
                crate::i18n::tf("has_cookies_for_site", &[("site", site)])
            } else {
                crate::i18n::tf("no_cookies_for_site", &[("site", site)])
            }],
        ));
    }
    let browser = entries.len();
    entries.push((
        crate::i18n::t("watch_browser"),
        vec![crate::i18n::t("watch_browser_help")],
    ));
    entries.push((
        crate::i18n::t("watch_file"),
        vec![crate::i18n::t("watch_file_help")],
    ));
    let initial = match previous {
        Some(SessionSelection::Anonymous) => 1,
        Some(SessionSelection::Profile(name)) => ranked
            .iter()
            .position(|(_, n)| n == name)
            .map_or(0, |i| i + 2),
        Some(SessionSelection::Browser(_)) => browser,
        Some(SessionSelection::File(_)) => browser + 1,
        _ => 0,
    };
    loop {
        match menu::pick_single_back_at(
            &crate::i18n::tf("cookies_for_site", &[("site", site)]),
            entries.clone(),
            initial,
        ) {
            // Index 0 is the site default, an explicit answer rather than a skip.
            Step::Value(0) => return Answer::Value(SessionSelection::Inherit),
            Step::Value(1) => return Answer::Value(SessionSelection::Anonymous),
            Step::Value(i) if i == browser => {
                let channels = crate::browsers::CHANNELS;
                let opts = channels
                    .iter()
                    .map(|c| {
                        (
                            c.display.to_owned(),
                            vec![crate::i18n::t("watch_browser_help")],
                        )
                    })
                    .collect();
                match menu::pick_single_back(&crate::i18n::t("watch_browser"), opts) {
                    Step::Value(idx) => {
                        return Answer::Value(SessionSelection::Browser(channels[idx].id.into()));
                    }
                    Step::Cancel => return Answer::Abort,
                    Step::Back => continue,
                }
            }
            Step::Value(i) if i == browser + 1 => {
                let initial = match previous {
                    Some(SessionSelection::File(p)) => p.to_string_lossy().to_string(),
                    _ => String::new(),
                };
                match menu::input_text_back(
                    site,
                    &crate::i18n::t("watch_file"),
                    "~/cookies.txt",
                    &crate::i18n::t("watch_file_help"),
                    &initial,
                ) {
                    Step::Value(path) => {
                        let path = config::expand_output_dir(std::path::Path::new(path.trim()));
                        if path.is_absolute() && path.is_file() {
                            return Answer::Value(SessionSelection::File(path));
                        }
                        menu::notice(site, &[crate::i18n::t("watch_file_help")]);
                    }
                    Step::Cancel => return Answer::Abort,
                    Step::Back => continue,
                }
            }
            Step::Value(i) => {
                return match ranked.get(i - 2) {
                    Some((_, name)) => Answer::Value(SessionSelection::Profile(name.clone())),
                    None => Answer::Back,
                };
            }
            Step::Back => return Answer::Back,
            Step::Cancel => return Answer::Abort,
        }
    }
}

/// Stored profiles, the ones carrying cookies for `sites` first, then by name.
fn rank_cookie_profiles(stored: Vec<String>, sites: &[String]) -> Vec<(bool, String)> {
    use crate::config::cookies;
    let mut ranked: Vec<(bool, String)> = stored
        .into_iter()
        .map(|name| {
            let matches = cookies::has_cookies_for(&name, sites);
            (matches, name)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked
}

/// Pick what this account wants, from its own site's menu.
fn ask_kinds(site: &str, previous: &[String]) -> Answer<Vec<String>> {
    let options = crate::cli::interactive::content::content_options(site);
    if options.is_empty() {
        return Answer::Value(vec!["All".to_string()]);
    }
    let entries: Vec<(String, Vec<String>)> = options
        .iter()
        .map(|o| (o.to_string(), Vec::new()))
        .collect();
    let prechecked = prechecked_indices(&options, previous);
    let idxs =
        match menu::pick_multi_back(&format!("Task ─ {site} ─ content"), entries, &prechecked) {
            Step::Value(v) => v,
            Step::Back => return Answer::Back,
            Step::Cancel => return Answer::Abort,
        };
    let picked: Vec<String> = idxs
        .into_iter()
        .filter_map(|i| options.get(i).map(|o| o.to_string()))
        .collect();
    if picked.is_empty() {
        println!("{}", crate::i18n::t("pick_at_least_one_kind"));
        return ask_kinds(site, previous);
    }
    Answer::Value(picked)
}

/// Indices of `previous` within `options`, for the picker to pre-mark.
///
/// A label the site no longer offers is skipped rather than treated as an
/// error: the task was written when the site offered it, and the run reports
/// the account as skipped instead of refusing to open the menu.
fn prechecked_indices(options: &[&str], previous: &[String]) -> Vec<usize> {
    previous
        .iter()
        .filter_map(|k| options.iter().position(|o| *o == k.as_str()))
        .collect()
}

/// One line describing what a task fetches, for the list.
fn describe_task(task: &Task) -> String {
    let mut per: Vec<String> = Vec::new();
    let mut sites: Vec<&String> = task.accounts.keys().collect();
    sites.sort();
    for site in sites {
        let mut kinds: Vec<&String> = task.accounts[site]
            .iter()
            .flat_map(|a| a.kinds.iter())
            .collect();
        kinds.sort();
        kinds.dedup();
        per.push(format!("{site}: {}", describe_kinds_owned(&kinds)));
    }
    per.join("  ")
}

fn describe_kinds_owned(labels: &[&String]) -> String {
    if labels.is_empty() {
        crate::i18n::t("no_content")
    } else {
        labels
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "tasks_tests.rs"]
mod tests;
