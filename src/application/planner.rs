//! Prepared account → backend requests. No menus, terminal or network access.
use crate::application::content::select_urls;
use crate::application::layout::{apply_quick_override, flatten_for_quick, flatten_quick_dirs};
use crate::application::scraper::{ScrapeRequest, validate_url};
use crate::domain::content::ContentKind;

pub type ScrapeJob = (ScrapeRequest, String, String, String);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AccountLayout {
    Quick,
    Task,
}

pub struct AccountCtx {
    pub site: String,
    pub username: String,
    pub kinds: Vec<ContentKind>,
    pub tagged: Vec<(ContentKind, String)>,
    pub directory_template: Option<Vec<String>>,
    pub extractor_options: std::collections::HashMap<String, toml::Value>,
    pub extra_args: Vec<String>,
    pub cookies_file: Option<std::path::PathBuf>,
    pub cookies_from_browser: Option<String>,
    pub archive: Option<std::path::PathBuf>,
    pub rate_limit: Option<crate::config::RateLimit>,
    pub filename_template: Option<String>,
    pub profile_name: String,
    pub output_dir: std::path::PathBuf,
}

pub fn jobs_for_account(context: &AccountCtx) -> Result<Vec<ScrapeJob>, String> {
    plan_account(
        context,
        crate::plugins::tiktok_enabled(),
        AccountLayout::Quick,
    )
}

pub(super) fn plan_account(
    context: &AccountCtx,
    tiktok_enabled: bool,
    layout: AccountLayout,
) -> Result<Vec<ScrapeJob>, String> {
    let Some((url, extra_urls)) = select_urls(&context.tagged, &context.kinds) else {
        return Err("no content selected".into());
    };
    validate_url(&url).map_err(|error| error.to_string())?;
    let root_name = super::scraper::scrapmf_root(&ScrapeRequest {
        profile_name: Some(context.profile_name.clone()),
        ..Default::default()
    });
    let root = &root_name;
    let task_prefix = if layout == AccountLayout::Task {
        // Account names come from editable TOML, not trusted path components.
        let valid = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
        };
        if !valid(&context.username) || !valid(&context.site) {
            return Err("invalid site or account directory name".into());
        }
        Some([root.clone(), context.site.clone(), context.username.clone()])
    } else {
        None
    };
    let directories = |parts: Vec<String>| match &task_prefix {
        Some(prefix) => prefix
            .iter()
            .cloned()
            .chain(
                parts
                    .into_iter()
                    .filter(|s| !super::layout::task_prefix_segment(s)),
            )
            .collect(),
        None => flatten_quick_dirs(parts, root),
    };
    let dirs = context
        .directory_template
        .clone()
        .or_else(|| task_prefix.as_ref().map(|_| vec!["{subcategory}".into()]))
        .map(directories);
    let mut options = context.extractor_options.clone();
    for value in options.values_mut() {
        if let toml::Value::Table(table) = value
            && let Some(directory) = table.get_mut("directory")
        {
            if let Some(prefix) = &task_prefix {
                super::layout::task_directory(directory, prefix);
            } else {
                flatten_for_quick(directory, root);
            }
        }
    }
    let request = |dirs, extra, extra_urls| {
        let mut directory = None;
        let mut options = options.clone();
        apply_quick_override(&mut options, &mut directory, &context.site, dirs, extra);
        ScrapeRequest {
            url: url.clone(),
            output: Some(context.output_dir.clone()),
            preset: Some(context.site.clone()),
            extra_args: context.extra_args.clone(),
            cookies_file: context.cookies_file.clone(),
            cookies_from_browser: context.cookies_from_browser.clone(),
            archive: context.archive.clone(),
            rate_limit: context.rate_limit.clone(),
            extractor_options: options,
            filename_template: context.filename_template.clone(),
            directory_template: directory,
            extra_urls,
            profile_name: Some(context.profile_name.clone()),
            ..Default::default()
        }
    };
    let job = |request, kind: &str| {
        (
            request,
            context.site.clone(),
            format!("{} ({kind})", context.username),
            kind.to_string(),
        )
    };
    if context.site == "twitter" {
        return Ok(["photos", "videos"]
            .into_iter()
            .map(|kind| {
                let directory = if task_prefix.is_some() {
                    directories(vec![kind.into()])
                } else {
                    vec![
                        root.clone(),
                        "twitter".into(),
                        "{user[name]}".into(),
                        kind.into(),
                    ]
                };
                let filter = if kind == "photos" {
                    "type == 'photo'"
                } else {
                    "type != 'photo'"
                };
                job(
                    request(
                        Some(directory),
                        vec![("file-filter".into(), filter.into())],
                        Vec::new(),
                    ),
                    kind,
                )
            })
            .collect());
    }
    if context.site == "tiktok" && tiktok_enabled {
        let mut jobs = Vec::new();
        for (kind, label, flag) in [
            (ContentKind::Videos, "videos", Some("--videos-only")),
            (ContentKind::Photos, "photos", Some("--photos-only")),
            (ContentKind::Stories, "stories", Some("--stories-only")),
            (ContentKind::Profile, "profile", None),
        ] {
            if !context.kinds.contains(&kind) {
                continue;
            }
            let target = context
                .tagged
                .iter()
                .find(|(tag, _)| {
                    if matches!(kind, ContentKind::Photos | ContentKind::Videos) {
                        matches!(tag, ContentKind::Photos | ContentKind::Videos)
                    } else {
                        *tag == kind
                    }
                })
                .map(|(_, url)| url.clone());
            let Some(target) = target else { continue };
            let directory = if task_prefix.is_some() {
                directories(vec![label.into()])
            } else {
                vec![root.clone()]
            };
            let mut req = request(Some(directory), Vec::new(), Vec::new());
            req.url = target;
            if let Some(flag) = flag {
                req.filename_template =
                    Some("{date:%Y-%m-%d}_{post_id}{num:?_//>02}.{extension}".into());
                req.extra_args.push(flag.into());
            } else {
                req.filename_template = None;
                req.profile_pic_only = true;
            }
            jobs.push(job(req, label));
        }
        if !jobs.is_empty() {
            return Ok(jobs);
        }
    }
    if context.site == "threads" {
        let mut jobs = Vec::new();
        for (kind, label, flag) in [
            (ContentKind::Photos, "photos", Some("--photos-only")),
            (ContentKind::Videos, "videos", Some("--videos-only")),
            (ContentKind::Profile, "profile", None),
        ] {
            if !context.kinds.contains(&kind) {
                continue;
            }
            let directory = directories(vec![
                "{scrapmf_root}".into(),
                "{category}".into(),
                "{username}".into(),
                label.into(),
            ]);
            let extras = if flag.is_some() {
                extra_urls.clone()
            } else {
                Vec::new()
            };
            let mut req = request(Some(directory), Vec::new(), extras);
            if let Some(flag) = flag {
                req.extra_args.push(flag.into());
            }
            req.profile_pic_only = flag.is_none();
            jobs.push(job(req, label));
        }
        if !jobs.is_empty() {
            return Ok(jobs);
        }
    }
    let description =
        if context.kinds.len() == super::content::content_options(&context.site).len() - 1 {
            "all content".into()
        } else {
            context
                .kinds
                .iter()
                .map(|kind| kind.label().to_lowercase())
                .collect::<Vec<_>>()
                .join(", ")
        };
    Ok(vec![(
        request(dirs, Vec::new(), extra_urls),
        context.site.clone(),
        context.username.clone(),
        description,
    )])
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn context(site: &str, kinds: Vec<ContentKind>) -> AccountCtx {
        let spec = crate::sites::registry::find_by_id(site).expect("known site");
        AccountCtx {
            site: site.into(),
            username: "person".into(),
            kinds,
            tagged: spec
                .url_templates
                .iter()
                .map(|(kind, template)| {
                    (
                        ContentKind::from_label(kind).expect("kind"),
                        template.replace("{username}", "person"),
                    )
                })
                .collect(),
            directory_template: Some(vec![
                "{scrapmf_root}".into(),
                "{category}".into(),
                "{username}".into(),
                "{subcategory}".into(),
            ]),
            extractor_options: Default::default(),
            extra_args: Vec::new(),
            cookies_file: None,
            cookies_from_browser: None,
            archive: None,
            rate_limit: None,
            filename_template: None,
            profile_name: "saved-task".into(),
            output_dir: std::path::PathBuf::from("downloads"),
        }
    }

    #[test]
    fn tiktok_passes_keep_distinct_urls_and_flags() {
        let context = context(
            "tiktok",
            vec![
                ContentKind::Videos,
                ContentKind::Photos,
                ContentKind::Stories,
                ContentKind::Profile,
            ],
        );
        let jobs = plan_account(&context, true, AccountLayout::Task).expect("plan");
        assert_eq!(jobs.len(), 4);
        assert!(jobs[0].0.url.ends_with("/posts"));
        assert!(
            jobs[0]
                .0
                .extra_args
                .iter()
                .any(|arg| arg == "--videos-only")
        );
        assert!(
            jobs[1]
                .0
                .extra_args
                .iter()
                .any(|arg| arg == "--photos-only")
        );
        assert!(jobs[2].0.url.ends_with("/stories"));
        assert!(
            jobs[2]
                .0
                .extra_args
                .iter()
                .any(|arg| arg == "--stories-only")
        );
        assert!(jobs[3].0.url.ends_with("/avatar"));
        assert!(jobs[3].0.profile_pic_only);
        for (request, _, _, kind) in jobs {
            assert_eq!(
                request.directory_template.expect("directory"),
                ["saved-task", "tiktok", "person", &kind]
            );
        }
    }

    #[test]
    fn threads_separates_content_without_losing_task_root() {
        let jobs = plan_account(
            &context(
                "threads",
                vec![
                    ContentKind::Photos,
                    ContentKind::Videos,
                    ContentKind::Profile,
                ],
            ),
            false,
            AccountLayout::Task,
        )
        .expect("plan");
        assert_eq!(jobs.len(), 3);
        for (request, _, _, kind) in &jobs {
            assert_eq!(
                request.directory_template.as_deref().expect("directory"),
                ["saved-task", "threads", "person", kind]
            );
        }
        assert!(jobs[2].0.profile_pic_only);
    }

    #[test]
    fn gallery_sites_preserve_requested_suburls() {
        for (site, kinds, count) in [
            (
                "instagram",
                vec![ContentKind::Posts, ContentKind::Stories],
                2,
            ),
            ("vsco", vec![ContentKind::Media, ContentKind::Profile], 2),
            (
                "facebook",
                vec![ContentKind::Posts, ContentKind::Albums, ContentKind::Videos],
                3,
            ),
        ] {
            let jobs =
                plan_account(&context(site, kinds), false, AccountLayout::Quick).expect("plan");
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].0.extra_urls.len() + 1, count);
            assert_eq!(
                jobs[0].0.directory_template.as_ref().expect("directory")[0],
                "saved-task"
            );
        }
    }

    #[test]
    fn twitter_keeps_photo_and_video_filters() {
        let jobs = plan_account(
            &context("twitter", vec![ContentKind::Media]),
            false,
            AccountLayout::Task,
        )
        .expect("plan");
        assert_eq!(jobs.len(), 2);
        for (request, ..) in jobs {
            let media = request
                .extractor_options
                .get("twitter:media")
                .expect("media options");
            assert!(media.get("file-filter").is_some());
            assert_eq!(media["directory"][0].as_str(), Some("saved-task"));
        }
    }
}
