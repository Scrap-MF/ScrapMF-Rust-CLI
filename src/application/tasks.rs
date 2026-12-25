//! Saved task preparation: no prompts, terminal access or execution.
use crate::application::planner::{AccountCtx, AccountLayout, ScrapeJob, plan_account};
use crate::config::{Config, Task};
use crate::domain::SessionSelection;

#[derive(Default)]
pub struct PreparedTask {
    pub jobs: Vec<ScrapeJob>,
    pub rejected: Vec<String>,
}

pub fn prepare_task(task: &Task, config: &Config) -> PreparedTask {
    prepare_with_layout(task, config, AccountLayout::Task)
}

pub(super) fn prepare_with_layout(
    task: &Task,
    config: &Config,
    layout: AccountLayout,
) -> PreparedTask {
    let mut prepared = PreparedTask::default();
    let mut sites: Vec<_> = task.accounts.keys().collect();
    sites.sort();
    for site in sites {
        for saved in &task.accounts[site] {
            let account = &saved.account;
            let username = account.username.as_deref().unwrap_or("").trim();
            let result = (|| -> anyhow::Result<Vec<ScrapeJob>> {
                config.validate_selection(Some(site))?;
                anyhow::ensure!(!username.is_empty(), "missing username");
                let kinds = kinds_for_site(site, &saved.kinds.iter().cloned().collect());
                anyhow::ensure!(!kinds.is_empty(), "no supported content selected");
                let session =
                    crate::application::authentication::resolve_task_session(saved, site, config)?;
                let (cookies_file, cookies_from_browser) = match session {
                    SessionSelection::File(path) => (Some(path), None),
                    SessionSelection::Browser(browser) => (None, Some(browser)),
                    SessionSelection::Anonymous => (None, None),
                    _ => anyhow::bail!("unresolved session"),
                };
                let settings = config.sites.get(site);
                let context = AccountCtx {
                    site: site.clone(),
                    username: username.into(),
                    kinds,
                    tagged: crate::application::content::build_tagged_urls(site, username),
                    directory_template: settings.and_then(|s| s.directory_template.clone()),
                    extractor_options: settings.map(|s| s.extractor.clone()).unwrap_or_default(),
                    extra_args: resolve_extra_args(
                        settings.map(|s| s.extra_args.as_slice()).unwrap_or(&[]),
                        &account.extra_args,
                    ),
                    cookies_file,
                    cookies_from_browser,
                    archive: settings.and_then(|s| s.archive.clone()),
                    rate_limit: settings.and_then(|s| s.rate_limit.clone()),
                    filename_template: settings.and_then(|s| s.filename_template.clone()),
                    profile_name: task.task.clone().unwrap_or_else(|| "task".into()),
                    output_dir: resolve_output_dir(
                        account.output_dir.as_deref(),
                        settings.and_then(|s| s.output_dir.as_deref()),
                        &config.general.output_dir,
                    ),
                };
                plan_account(&context, crate::plugins::tiktok_enabled(), layout)
                    .map_err(anyhow::Error::msg)
            })();
            match result {
                Ok(jobs) => prepared.jobs.extend(jobs),
                Err(error) => prepared.rejected.push(crate::i18n::tf(
                    "task_auth_invalid",
                    &[
                        ("site", site),
                        ("username", username),
                        ("reason", &error.to_string()),
                    ],
                )),
            }
        }
    }
    prepared
}

pub(crate) fn resolve_output_dir(
    account: Option<&std::path::Path>,
    site: Option<&std::path::Path>,
    global: &std::path::Path,
) -> std::path::PathBuf {
    crate::config::expand_output_dir(account.or(site).unwrap_or(global))
}

pub(crate) fn resolve_extra_args(site: &[String], account: &[String]) -> Vec<String> {
    site.iter().chain(account).cloned().collect()
}

pub(crate) fn kinds_for_site(
    site: &str,
    requested: &std::collections::HashSet<String>,
) -> Vec<crate::domain::content::ContentKind> {
    use crate::domain::content::ContentKind;
    super::content::content_options(site)
        .iter()
        .filter(|kind| **kind != "All")
        .filter(|kind| {
            requested.is_empty() || requested.contains("All") || requested.contains(**kind)
        })
        .filter_map(|kind| ContentKind::from_label(kind))
        .collect()
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn instagram_task_keeps_each_accounts_content_in_its_own_tree() {
        let task: Task = toml::from_str(
            r#"
task = "Seguimiento"
[[accounts.instagram]]
username = "ana"
kinds = ["Posts", "Reels"]
session = { source = "anonymous" }
[[accounts.instagram]]
username = "luis"
kinds = ["Posts"]
session = { source = "anonymous" }
"#,
        )
        .expect("task");
        let mut config = Config::default();
        let site = config.sites.entry("instagram".into()).or_default();
        site.extractor.insert("instagram:stories".into(), toml::from_str(
            r#"directory = ["{scarpmf_root}", "{category}", "{username}", "stories", "{date:%Y}"]"#,
        ).expect("stories template"));
        let plan = prepare_task(&task, &config);
        assert!(plan.rejected.is_empty());
        assert_eq!(plan.jobs.len(), 2);
        for (job, user) in plan.jobs.iter().zip(["ana", "luis"]) {
            let req = &job.request;
            assert_eq!(
                req.directory_template
                    .as_deref()
                    .expect("default directory"),
                ["Seguimiento", "instagram", user, "{subcategory}"]
            );
            let stories = &req.extractor_options["instagram:stories"]["directory"];
            assert_eq!(
                stories
                    .as_array()
                    .expect("stories")
                    .iter()
                    .filter_map(toml::Value::as_str)
                    .collect::<Vec<_>>(),
                ["Seguimiento", "instagram", user, "stories", "{date:%Y}"]
            );
        }
        assert_eq!(plan.jobs[0].request.extra_urls.len(), 1);
        assert!(plan.jobs[1].request.extra_urls.is_empty());
    }

    #[test]
    fn prepare_saved_task_never_prompts_and_keeps_valid_accounts() {
        let task: Task = toml::from_str(
            r#"
task = "backup"
[[accounts.instagram]]
username = "valid"
kinds = ["Posts"]
session = { source = "anonymous" }
[[accounts.instagram]]
username = "invalid"
cookie_profile = "missing"
kinds = ["Stories"]
"#,
        )
        .expect("task");
        let prepared = prepare_task(&task, &Config::default());
        assert_eq!(prepared.jobs.len(), 1);
        assert_eq!(prepared.rejected.len(), 1);
        assert!(prepared.jobs[0].request.cookies_file.is_none());
        assert!(prepared.jobs[0].request.cookies_from_browser.is_none());
        assert!(prepared.jobs[0].request.url.contains("/valid/"));
    }
}
