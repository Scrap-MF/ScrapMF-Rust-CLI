//! Load saved sources, apply profile settings and validate the resulting plan.
use super::{CustomDraft, CycleFailure, valid_source};
use crate::application::{planner::AccountLayout, tasks};
use crate::config::{self, Task, TaskAccount};
use anyhow::{Context, Result, ensure};
pub(super) fn prepare(source: &str, kinds: &[String]) -> Result<tasks::PreparedTask> {
    let (kind, id) = source
        .split_once(':')
        .context("expected task:NAME, profile:NAME or custom:NAME")?;
    ensure!(valid_source(id), "invalid source name");
    ensure!(
        kinds.is_empty() || kind == "profile",
        "only profiles accept --kinds"
    );
    let mut cfg = config::load().context(CycleFailure("configuration unavailable or invalid"))?;
    let task = match kind {
        "task" => {
            let mut loaded = config::load_tasks_with_diagnostics();
            let invalid = loaded
                .diagnostics
                .iter()
                .any(|d| d.name.as_deref() == Some(id));
            loaded.entries.remove(id).context(CycleFailure(if invalid {
                "invalid task configuration"
            } else {
                "task unavailable"
            }))?
        }
        "custom" => {
            CustomDraft::load(source)
                .map_err(|e| {
                    let reason = if e.is::<toml::de::Error>() {
                        "invalid custom configuration"
                    } else {
                        "custom source unavailable"
                    };
                    e.context(CycleFailure(reason))
                })?
                .task
        }
        "profile" => {
            let invalid = cfg
                .diagnostics
                .iter()
                .any(|d| d.kind == config::LayerKind::Profile && d.name.as_deref() == Some(id));
            let mut profile = cfg.profiles.remove(id).context(CycleFailure(if invalid {
                "invalid profile configuration"
            } else {
                "profile unavailable"
            }))?;
            let mut task = Task {
                task: Some(id.into()),
                ..Default::default()
            };
            for (site, accounts) in std::mem::take(&mut profile.accounts) {
                let settings = cfg.sites.entry(site.clone()).or_default();
                if let Some(overrides) = profile.overrides.get(&site) {
                    crate::application::profile_jobs::apply_overrides(settings, overrides);
                }
                for account in accounts {
                    let mut account =
                        crate::application::authentication::profile_account(account, &profile);
                    account.output_dir = account.output_dir.or_else(|| profile.output_dir.clone());
                    task.accounts
                        .entry(site.clone())
                        .or_default()
                        .push(TaskAccount {
                            account,
                            kinds: kinds.to_vec(),
                            session: None,
                        });
                }
            }
            task
        }
        _ => anyhow::bail!("unknown monitor source"),
    };
    let layout = if kind == "profile" {
        AccountLayout::Quick
    } else {
        AccountLayout::Task
    };
    plan_task(&task, &cfg, layout)
}

fn plan_task(
    task: &Task,
    cfg: &config::Config,
    layout: AccountLayout,
) -> Result<tasks::PreparedTask> {
    let mut plan = tasks::prepare_with_layout(task, cfg, layout);
    for job in &mut plan.jobs {
        let req = &mut job.request;
        req.require_http_guard = true;
        ensure!(
            !req.cookies_from_browser
                .as_deref()
                .is_some_and(|browser| browser.contains(':')),
            "Watch requires a cookie export for explicit browser profiles"
        );
    }
    if plan.jobs.is_empty() {
        ensure!(plan.rejected.is_empty(), "{}", plan.rejected.join("\n"));
        anyhow::bail!("{}", crate::i18n::t("watch_no_accounts"));
    }
    Ok(plan)
}

pub(crate) fn preview(
    source: &str,
    kinds: &[String],
    custom: Option<&Task>,
) -> Result<tasks::PreparedTask> {
    let plan = match custom {
        Some(task) => plan_task(task, &config::load()?, AccountLayout::Task)?,
        None => prepare(source, kinds)?,
    };
    ensure!(plan.rejected.is_empty(), "{}", plan.rejected.join("\n"));
    Ok(plan)
}
