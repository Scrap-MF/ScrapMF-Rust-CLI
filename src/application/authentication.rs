//! Resolve saved choices without prompting or changing identities on failure.
use std::path::PathBuf;

use crate::config::{Config, TaskAccount};
use crate::domain::SessionSelection;

/// Inherit the profile as a unit. Older profile editors could save a named
/// cookie profile alongside a browser or file; the named choice wins.
pub(crate) fn profile_account(
    mut account: crate::config::Account,
    profile: &crate::config::Profile,
) -> crate::config::Account {
    if account.cookie_profile.is_none()
        && account.cookies.is_none()
        && account.cookies_from_browser.is_none()
    {
        account.cookie_profile = profile.cookie_profile.clone();
        account.cookies = profile.cookies.clone();
        account.cookies_from_browser = profile.cookies_from_browser.clone();
    }
    if account.cookie_profile.is_some() {
        account.cookies = None;
        account.cookies_from_browser = None;
    } else if account.cookies.is_some() {
        account.cookies_from_browser = None;
    }
    account
}

/// Resolve local references only. Whether a site accepts a session is learned
/// from the actual extraction, not from an extra preflight network request.
pub fn resolve_task_session(
    account: &TaskAccount,
    site: &str,
    config: &Config,
) -> anyhow::Result<SessionSelection> {
    resolve_task_session_with(account, site, config, &|name| {
        crate::config::cookies::profile_path(name)
    })
}

fn resolve_task_session_with(
    task: &TaskAccount,
    site: &str,
    config: &Config,
    profile_path: &dyn Fn(&str) -> Option<PathBuf>,
) -> anyhow::Result<SessionSelection> {
    let account = &task.account;
    let legacy_count = usize::from(account.cookie_profile.is_some())
        + usize::from(account.cookies.is_some())
        + usize::from(account.cookies_from_browser.is_some());
    anyhow::ensure!(
        legacy_count <= 1,
        "conflicting saved authentication sources"
    );
    anyhow::ensure!(
        task.session.is_none() || legacy_count == 0,
        "session conflicts with legacy authentication fields"
    );
    let explicit = task.session.clone().unwrap_or_else(|| {
        if let Some(profile) = &account.cookie_profile {
            SessionSelection::Profile(profile.clone())
        } else if let Some(file) = &account.cookies {
            SessionSelection::File(file.clone())
        } else if let Some(browser) = &account.cookies_from_browser {
            SessionSelection::Browser(browser.clone())
        } else {
            SessionSelection::Inherit
        }
    });
    let selected = match explicit {
        SessionSelection::Inherit => crate::config::cookies::site_session(
            config.sites.get(site),
            config.general.cookies_from_browser.clone(),
        ),
        source => source,
    };
    match selected {
        SessionSelection::Profile(name) => {
            let file = profile_path(&name)
                .ok_or_else(|| anyhow::anyhow!("cookie profile '{name}' is unavailable"))?;
            validate_file(&file)?;
            Ok(SessionSelection::File(file))
        }
        SessionSelection::File(file) => {
            validate_file(&file)?;
            Ok(SessionSelection::File(file))
        }
        SessionSelection::Browser(browser) => {
            crate::application::scraper::validate_cookies_browser(&browser)?;
            Ok(SessionSelection::Browser(browser))
        }
        source => Ok(source),
    }
}

fn validate_file(path: &std::path::Path) -> anyhow::Result<()> {
    let content = std::fs::read_to_string(path)?;
    crate::config::cookies::parse_netscape(&content).map_err(anyhow::Error::msg)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::expect_used)]
    fn account_profile_beats_inherited_browser_in_manual_and_watch_runs() {
        let profile = crate::config::Profile {
            cookies_from_browser: Some("firefox".into()),
            ..Default::default()
        };
        let account = profile_account(
            crate::config::Account {
                cookie_profile: Some("chosen".into()),
                ..Default::default()
            },
            &profile,
        );
        assert_eq!(account.cookies_from_browser, None);
        let file = tempfile::NamedTempFile::new().expect("cookie file");
        std::fs::write(
            file.path(),
            ".instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tsynthetic\n",
        )
        .expect("fixture");
        let task = TaskAccount {
            account,
            ..Default::default()
        };
        let resolved = resolve_task_session_with(&task, "instagram", &Config::default(), &|name| {
            (name == "chosen").then(|| file.path().to_owned())
        })
        .expect("session");
        assert_eq!(resolved, SessionSelection::File(file.path().to_owned()));
    }

    #[test]
    fn explicit_account_browser_does_not_inherit_profile_file() {
        let profile = crate::config::Profile {
            cookies: Some("other.txt".into()),
            ..Default::default()
        };
        let account = profile_account(
            crate::config::Account {
                cookies_from_browser: Some("firefox".into()),
                ..Default::default()
            },
            &profile,
        );
        assert!(account.cookies.is_none());
        assert_eq!(account.cookies_from_browser.as_deref(), Some("firefox"));
    }

    #[test]
    fn anonymous_never_inherits_a_browser() {
        let mut cfg = Config::default();
        cfg.general.cookies_from_browser = Some("firefox".into());
        let account = TaskAccount {
            session: Some(SessionSelection::Anonymous),
            ..Default::default()
        };
        assert_eq!(
            resolve_task_session(&account, "instagram", &cfg).ok(),
            Some(SessionSelection::Anonymous)
        );
        assert_eq!(
            resolve_task_session(&TaskAccount::default(), "instagram", &cfg).ok(),
            Some(SessionSelection::Browser("firefox".into()))
        );
    }

    #[test]
    fn missing_explicit_profile_never_falls_back() {
        let mut cfg = Config::default();
        cfg.general.cookies_from_browser = Some("firefox".into());
        let mut account = TaskAccount::default();
        account.account.cookie_profile = Some("missing".into());
        assert!(resolve_task_session_with(&account, "instagram", &cfg, &|_| None).is_err());
    }

    #[test]
    fn explicit_browser_beats_site_session_and_conflicts_are_rejected() {
        let mut cfg = Config::default();
        cfg.sites.insert(
            "instagram".into(),
            crate::config::Site {
                cookie_profile: Some("missing-site-profile".into()),
                ..Default::default()
            },
        );
        let mut account = TaskAccount::default();
        account.account.cookies_from_browser = Some("firefox".into());
        assert_eq!(
            resolve_task_session(&account, "instagram", &cfg).ok(),
            Some(SessionSelection::Browser("firefox".into()))
        );
        account.session = Some(SessionSelection::Anonymous);
        assert!(resolve_task_session(&account, "instagram", &cfg).is_err());
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn saved_accounts_keep_distinct_files_after_reload() {
        let dir = tempfile::tempdir().expect("tempdir");
        for name in ["first", "second"] {
            std::fs::write(dir.path().join(name),
                "# Netscape HTTP Cookie File\n.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tsynthetic\n")
                .expect("cookie fixture");
        }
        let raw = r#"
task = "backup"
[[accounts.instagram]]
username = "one"
cookie_profile = "first"
kinds = ["Posts"]
[[accounts.instagram]]
username = "two"
cookie_profile = "second"
kinds = ["Stories"]
"#;
        let task: crate::config::Task = toml::from_str(raw).expect("legacy task");
        let path = dir.path().join("task.toml");
        crate::config::write_task_file(&path, &task).expect("save");
        let loaded: crate::config::Task =
            toml::from_str(&std::fs::read_to_string(path).expect("read")).expect("reload");
        for (account, name) in loaded.accounts["instagram"].iter().zip(["first", "second"]) {
            let resolved =
                resolve_task_session_with(account, "instagram", &Config::default(), &|n| {
                    Some(dir.path().join(n))
                })
                .expect("resolve");
            assert_eq!(resolved, SessionSelection::File(dir.path().join(name)));
        }
    }
}
