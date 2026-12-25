//! Prepared account → backend requests. No menus, terminal or network access.
use crate::application::content::select_urls;
use crate::application::layout::{apply_quick_override, flatten_for_quick, flatten_quick_dirs};
use crate::application::scraper::{ScrapeRequest, validate_url};
use crate::domain::content::ContentKind;

#[derive(Debug)]
pub struct ScrapeJob {
    pub request: ScrapeRequest,
    pub site: String,
    pub account: String,
    pub kind: String,
    pub root: Option<String>,
    pub label: Option<String>,
}

impl ScrapeJob {
    pub fn new(
        request: ScrapeRequest,
        site: impl Into<String>,
        account: impl Into<String>,
        kind: impl Into<String>,
    ) -> Self {
        Self {
            request,
            site: site.into(),
            account: account.into(),
            kind: kind.into(),
            root: None,
            label: None,
        }
    }

    pub fn with_root(mut self, root: Option<String>) -> Self {
        self.root = root.filter(|value| !value.is_empty());
        self
    }

    /// Account label used by legacy flat consumers (run logs, reports, errors).
    /// Direct-link jobs carry their visible label instead of pretending it is
    /// an account name.
    pub fn display_account(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.account)
    }

    /// Leaf text shown below the grouped path in the dashboard.
    pub fn display_leaf(&self) -> String {
        match &self.label {
            Some(label) if !label.is_empty() => label.clone(),
            _ => self.kind.clone(),
        }
    }

    /// Group path (`root` → `site` → `account`) without the leaf.
    /// Direct-link jobs are grouped by site and render their label as the leaf.
    pub fn display_path(&self) -> Vec<String> {
        let mut path = Vec::new();
        if let Some(root) = &self.root
            && !root.is_empty()
        {
            path.push(root.clone());
        }
        if !self.site.is_empty() {
            path.push(self.site.clone());
        }
        if self.label.is_none() && !self.account.is_empty() {
            path.push(self.account.clone());
        }
        path
    }
}

/// Whether the selection asks for the site's complete native content set.
/// Those sites can download everything in one plugin run with no content
/// selection flags, instead of splitting the same profile into filtered jobs.
pub(crate) fn is_native_all(site: &str, kinds: &[ContentKind], tiktok_enabled: bool) -> bool {
    let required: &[ContentKind] = match site {
        "threads" => &[
            ContentKind::Photos,
            ContentKind::Videos,
            ContentKind::Profile,
        ],
        "tiktok" if tiktok_enabled => &[
            ContentKind::Videos,
            ContentKind::Photos,
            ContentKind::Stories,
            ContentKind::Profile,
        ],
        _ => return false,
    };
    kinds.len() == required.len() && required.iter().all(|kind| kinds.contains(kind))
}

/// A complete selection is one native job; partial selections keep their
/// per-kind behavior.
pub(crate) fn native_all_description() -> &'static str {
    "all content"
}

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
    let display_root = (layout == AccountLayout::Task)
        .then(|| context.profile_name.trim().to_string())
        .filter(|value| !value.is_empty());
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
    let structured_all_dirs = || {
        directories(vec![
            "{scrapmf_root}".into(),
            "{category}".into(),
            "{username}".into(),
            "{subcategory}".into(),
        ])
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
        ScrapeJob::new(
            request,
            context.site.clone(),
            context.username.clone(),
            kind,
        )
        .with_root(display_root.clone())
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
        if is_native_all("tiktok", &context.kinds, tiktok_enabled) {
            let base = context
                .tagged
                .iter()
                .find(|(kind, _)| matches!(kind, ContentKind::Videos | ContentKind::Photos))
                .map(|(_, url)| url.clone())
                .unwrap_or_else(|| url.clone());
            let mut req = request(Some(structured_all_dirs()), Vec::new(), Vec::new());
            req.url = base;
            return Ok(vec![job(req, native_all_description())]);
        }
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
        if is_native_all("threads", &context.kinds, tiktok_enabled) {
            let req = request(Some(structured_all_dirs()), Vec::new(), Vec::new());
            return Ok(vec![job(req, native_all_description())]);
        }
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
            native_all_description().into()
        } else {
            context
                .kinds
                .iter()
                .map(|kind| kind.label().to_lowercase())
                .collect::<Vec<_>>()
                .join(", ")
        };
    Ok(vec![job(
        request(dirs, Vec::new(), extra_urls),
        &description,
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

    fn all_threads() -> Vec<ContentKind> {
        vec![
            ContentKind::Photos,
            ContentKind::Videos,
            ContentKind::Profile,
        ]
    }

    fn all_tiktok() -> Vec<ContentKind> {
        vec![
            ContentKind::Videos,
            ContentKind::Photos,
            ContentKind::Stories,
            ContentKind::Profile,
        ]
    }

    #[test]
    fn threads_all_is_one_native_job_without_content_flags() {
        let jobs = plan_account(
            &context("threads", all_threads()),
            false,
            AccountLayout::Task,
        )
        .expect("plan");
        assert_eq!(jobs.len(), 1);
        let job = &jobs[0];
        assert_eq!(job.account, "person");
        assert_eq!(job.kind, "all content");
        assert_eq!(job.root.as_deref(), Some("saved-task"));
        assert_eq!(job.request.url, "https://www.threads.com/@person");
        assert!(job.request.extra_urls.is_empty());
        assert!(!job.request.profile_pic_only);
        assert!(!job.request.extra_args.iter().any(|arg| matches!(
            arg.as_str(),
            "--photos-only" | "--videos-only" | "--profile-pic-only"
        )));
        assert_eq!(
            job.request
                .directory_template
                .as_deref()
                .expect("directory"),
            ["saved-task", "threads", "person", "{subcategory}"]
        );
    }

    #[test]
    fn threads_all_quick_uses_flattened_structured_directory() {
        let mut ctx = context("threads", all_threads());
        ctx.profile_name = "person".into();
        let jobs = plan_account(&ctx, false, AccountLayout::Quick).expect("plan");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].root, None);
        assert_eq!(
            jobs[0]
                .request
                .directory_template
                .as_deref()
                .expect("directory"),
            ["person", "{subcategory}"]
        );
    }

    #[test]
    fn threads_partial_selections_keep_existing_flags() {
        for (kind, expected_flag, profile_pic_only) in [
            (ContentKind::Photos, "--photos-only", false),
            (ContentKind::Videos, "--videos-only", false),
            (ContentKind::Profile, "--profile-pic-only", true),
        ] {
            let jobs = plan_account(&context("threads", vec![kind]), false, AccountLayout::Task)
                .expect("plan");
            assert_eq!(jobs.len(), 1);
            let job = &jobs[0];
            assert_eq!(job.request.profile_pic_only, profile_pic_only);
            if kind == ContentKind::Profile {
                assert!(
                    !job.request
                        .extra_args
                        .iter()
                        .any(|arg| arg == "--profile-pic-only")
                );
                assert_eq!(
                    job.request
                        .directory_template
                        .as_deref()
                        .expect("directory"),
                    ["saved-task", "threads", "person", "profile"]
                );
            } else {
                assert!(
                    job.request
                        .extra_args
                        .iter()
                        .any(|arg| arg == expected_flag)
                );
                let label = if kind == ContentKind::Photos {
                    "photos"
                } else {
                    "videos"
                };
                assert_eq!(
                    job.request
                        .directory_template
                        .as_deref()
                        .expect("directory"),
                    ["saved-task", "threads", "person", label]
                );
            }
        }
    }

    #[test]
    fn tiktok_all_is_one_native_job_without_content_flags() {
        let jobs = plan_account(&context("tiktok", all_tiktok()), true, AccountLayout::Task)
            .expect("plan");
        assert_eq!(jobs.len(), 1);
        let job = &jobs[0];
        assert_eq!(job.account, "person");
        assert_eq!(job.kind, "all content");
        assert_eq!(job.request.url, "https://www.tiktok.com/@person/posts");
        assert!(job.request.extra_urls.is_empty());
        assert!(!job.request.profile_pic_only);
        assert!(!job.request.extra_args.iter().any(|arg| matches!(
            arg.as_str(),
            "--videos-only" | "--photos-only" | "--stories-only" | "--profile-pic-only"
        )));
        assert_eq!(
            job.request
                .directory_template
                .as_deref()
                .expect("directory"),
            ["saved-task", "tiktok", "person", "{subcategory}"]
        );
    }

    #[test]
    fn tiktok_partial_selections_keep_distinct_urls_and_flags() {
        let jobs = plan_account(&context("tiktok", all_tiktok()), true, AccountLayout::Task)
            .expect("plan");
        assert_eq!(jobs.len(), 1);

        let partial = plan_account(
            &context(
                "tiktok",
                vec![
                    ContentKind::Videos,
                    ContentKind::Photos,
                    ContentKind::Stories,
                    ContentKind::Profile,
                ],
            ),
            true,
            AccountLayout::Quick,
        )
        .expect("plan");
        assert_eq!(
            partial.len(),
            1,
            "full selection stays native even in quick"
        );

        for (kinds, expected_kind, expected_flag, profile_pic_only) in [
            (vec![ContentKind::Videos], "videos", "--videos-only", false),
            (vec![ContentKind::Photos], "photos", "--photos-only", false),
            (
                vec![ContentKind::Stories],
                "stories",
                "--stories-only",
                false,
            ),
            (vec![ContentKind::Profile], "profile", "", true),
        ] {
            let jobs =
                plan_account(&context("tiktok", kinds), true, AccountLayout::Task).expect("plan");
            assert_eq!(jobs.len(), 1);
            let job = &jobs[0];
            assert_eq!(job.kind, expected_kind);
            assert_eq!(job.request.profile_pic_only, profile_pic_only);
            if expected_flag.is_empty() {
                assert!(
                    !job.request
                        .extra_args
                        .iter()
                        .any(|arg| arg.starts_with("--") && arg.ends_with("-only"))
                );
            } else {
                assert!(
                    job.request
                        .extra_args
                        .iter()
                        .any(|arg| arg == expected_flag)
                );
            }
        }

        let mut ctx = context("tiktok", vec![ContentKind::Stories]);
        ctx.extra_args = vec![
            "--restrict-filenames".into(),
            "auto".into(),
            "--retries".into(),
            "10".into(),
            "--http-timeout".into(),
            "120".into(),
        ];
        let jobs = plan_account(&ctx, true, AccountLayout::Task).expect("plan");
        assert_eq!(jobs.len(), 1);
        crate::application::scraper::validate_extra_args(&jobs[0].request.extra_args)
            .expect("planned TikTok flags must pass validation");

        let two = plan_account(
            &context("tiktok", vec![ContentKind::Videos, ContentKind::Photos]),
            true,
            AccountLayout::Task,
        )
        .expect("plan");
        assert_eq!(two.len(), 2);
        assert_eq!(two[0].kind, "videos");
        assert_eq!(two[1].kind, "photos");
        assert!(
            two[0]
                .request
                .extra_args
                .iter()
                .any(|arg| arg == "--videos-only")
        );
        assert!(
            two[1]
                .request
                .extra_args
                .iter()
                .any(|arg| arg == "--photos-only")
        );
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
            assert_eq!(jobs[0].request.extra_urls.len() + 1, count);
            assert_eq!(
                jobs[0]
                    .request
                    .directory_template
                    .as_ref()
                    .expect("directory")[0],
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
        assert_eq!(jobs[0].account, "person");
        assert_eq!(jobs[1].account, "person");
        assert_eq!(jobs[0].kind, "photos");
        assert_eq!(jobs[1].kind, "videos");
        for job in &jobs {
            let media = job
                .request
                .extractor_options
                .get("twitter:media")
                .expect("media options");
            assert!(media.get("file-filter").is_some());
            assert_eq!(media["directory"][0].as_str(), Some("saved-task"));
        }
    }
}
