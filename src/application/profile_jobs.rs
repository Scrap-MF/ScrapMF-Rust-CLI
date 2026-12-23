//! Prepare a selected profile account without opening a terminal or touching the network.
use super::{
    content::{build_tagged_urls, select_urls},
    planner::ScrapeJob,
    scraper::{ScrapeRequest, validate_url},
};
use crate::{
    config::{Account, Config, Profile, Site},
    domain::content::ContentKind,
};

pub(super) fn apply_overrides(settings: &mut Site, overrides: &Site) {
    if let Some(value) = &overrides.archive {
        settings.archive = Some(value.clone());
    }
    if let Some(value) = &overrides.rate_limit {
        settings.rate_limit = Some(value.clone());
    }
    if let Some(value) = &overrides.filename_template {
        settings.filename_template = Some(value.clone());
    }
    if let Some(value) = &overrides.directory_template {
        settings.directory_template = Some(value.clone());
    }
    settings.extractor.extend(overrides.extractor.clone());
}

pub(crate) fn prepare(
    cfg: &Config,
    profile: &Profile,
    profile_choice: &str,
    site_name: &str,
    account: &Account,
    kinds: &[ContentKind],
    kinds_desc: String,
) -> anyhow::Result<Vec<ScrapeJob>> {
    let mut requests = Vec::new();
    let account = super::authentication::profile_account(account.clone(), profile);
    let username = account
        .username
        .clone()
        .unwrap_or_else(|| "unknown".to_string());
    let tagged = build_tagged_urls(site_name, &username);
    let Some((url, extra_urls)) = select_urls(&tagged, kinds) else {
        return Ok(requests);
    };
    validate_url(&url)?;
    let mut site = cfg.sites.get(site_name).cloned().unwrap_or_default();
    if let Some(overrides) = profile.overrides.get(site_name) {
        apply_overrides(&mut site, overrides);
    }
    let (cookies_file, cookies_from_browser) = crate::config::cookies::resolve_session(
        account.cookie_profile.as_deref(),
        account.cookies,
        account.cookies_from_browser,
        cfg.general.cookies_from_browser.clone(),
        Some(&site),
    )?;
    let Site {
        archive,
        rate_limit,
        filename_template,
        directory_template,
        extractor: mut extractor_options,
        ..
    } = site;

    // TikTok real filtering: selecting only Videos or only Photos sets the
    // extractor's native photos/videos options (verified in tiktok.py:
    // self.photo = config("photos", True); self.video = config("videos", True))
    if site_name == "tiktok" {
        let wants_videos = kinds.contains(&ContentKind::Videos);
        let wants_photos = kinds.contains(&ContentKind::Photos);
        if wants_videos != wants_photos {
            let posts = extractor_options
                .entry("tiktok:posts".to_string())
                .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
            if let toml::Value::Table(map) = posts {
                map.insert("photos".to_string(), toml::Value::Boolean(wants_photos));
                map.insert("videos".to_string(), toml::Value::Boolean(wants_videos));
            }
        }
    }

    let extra_args = super::tasks::resolve_extra_args(&site.extra_args, &account.extra_args);
    let output = account
        .output_dir
        .or_else(|| profile.output_dir.clone())
        .or(site.output_dir)
        .or_else(|| Some(crate::config::expand_output_dir(&cfg.general.output_dir)));

    // Twitter Media needs TWO passes (photos / videos): per-FILE conditional
    // directories don't work on twitter ({type} is only set after the
    // Directory message), so each pass pre-filters with file-filter and
    // pins a static directory. Profile URLs ride along the videos pass.
    if site_name == "twitter" && kinds.contains(&ContentKind::Media) {
        for (pass, dir_name, filter) in [
            ("photos", "photos", "type == 'photo'"),
            ("videos", "videos", "type != 'photo'"),
        ] {
            let mut opts = extractor_options.clone();
            let media = opts
                .entry("twitter:media".to_string())
                .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
            if let toml::Value::Table(map) = media {
                map.insert(
                    "directory".to_string(),
                    toml::Value::Array(vec![
                        toml::Value::String("{scrapmf_root}".to_string()),
                        toml::Value::String("{category}".to_string()),
                        toml::Value::String("{user[name]}".to_string()),
                        toml::Value::String(dir_name.to_string()),
                    ]),
                );
                map.insert(
                    "file-filter".to_string(),
                    toml::Value::String(filter.to_string()),
                );
            }
            let pass_req = ScrapeRequest {
                url: url.clone(),
                output: output.clone(),
                preset: Some(site_name.to_owned()),
                extra_args: extra_args.clone(),
                cookies_from_browser: cookies_from_browser.clone(),
                cookies_file: cookies_file.clone(),
                archive: archive.clone(),
                rate_limit: rate_limit.clone(),
                extractor_options: opts,
                filename_template: filename_template.clone(),
                directory_template: None,
                // Profile URLs ride the videos pass; photos pass gets none.
                extra_urls: if pass == "videos" {
                    extra_urls
                        .iter()
                        .filter(|u| !u.ends_with("/media"))
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                },
                profile_name: Some(profile_choice.to_owned()),
                extra_extractor_opts: Vec::new(),

                ..Default::default()
            };
            requests.push((
                pass_req,
                site_name.to_owned(),
                format!("{username} ({pass})"),
                pass.to_string(),
            ));
        }
        return Ok(requests);
    }

    let req = ScrapeRequest {
        url,
        output,
        preset: Some(site_name.to_owned()),
        extra_args,
        cookies_from_browser,
        cookies_file,
        archive,
        rate_limit,
        extractor_options,
        filename_template,
        directory_template,
        extra_urls,
        profile_name: Some(profile_choice.to_owned()),
        extra_extractor_opts: Vec::new(),

        ..Default::default()
    };
    requests.push((req, site_name.to_owned(), username, kinds_desc));

    Ok(requests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twitter_passes_preserve_profile_overrides_and_account_session() -> anyhow::Result<()> {
        let mut cfg = Config::default();
        cfg.sites.insert(
            "twitter".into(),
            Site {
                filename_template: Some("site".into()),
                ..Default::default()
            },
        );
        let mut profile = Profile {
            cookies: Some("inherited.txt".into()),
            ..Default::default()
        };
        profile.overrides.insert(
            "twitter".into(),
            Site {
                filename_template: Some("profile".into()),
                ..Default::default()
            },
        );
        let account = Account {
            username: Some("sample".into()),
            cookies_from_browser: Some("firefox".into()),
            ..Default::default()
        };
        let jobs = prepare(
            &cfg,
            &profile,
            "test",
            "twitter",
            &account,
            &[ContentKind::Media, ContentKind::Profile],
            "all".into(),
        )?;
        assert_eq!(jobs.len(), 2);
        for (request, _, _, pass) in &jobs {
            assert_eq!(request.filename_template.as_deref(), Some("profile"));
            assert!(request.cookies_file.is_none());
            assert_eq!(request.cookies_from_browser.as_deref(), Some("firefox"));
            assert_eq!(
                request.extra_urls.len(),
                if pass == "videos" { 2 } else { 0 }
            );
        }
        assert_eq!(
            cfg.sites["twitter"].filename_template.as_deref(),
            Some("site")
        );
        Ok(())
    }
}
