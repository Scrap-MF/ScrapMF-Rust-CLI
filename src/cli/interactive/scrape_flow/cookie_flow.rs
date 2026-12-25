use crate::application::planner::ScrapeJob;
use crate::application::scraper::ScrapeRequest;

use super::CookiePick;
use super::Step;
/// Whether the cookie question has to be shown.
pub(super) fn should_ask_cookies(is_tty: bool, profile_count: usize) -> bool {
    is_tty && profile_count > 0
}

/// Decide which cookie source a run should use, after the user has chosen what
/// to scrape.
///
/// `sites` are the site keys this run touches, used to rank the stored cookie
/// profiles. Passing the real keys matters: the previous call site for direct
/// URLs passed `""`, and `domains_for_site("")` returns no domains, so the
/// filter silently matched every profile and the question was meaningless.
///
/// Behaviour:
///
/// * **not a TTY, or no stored profiles** — do not prompt, so a first-time
///   user goes straight to the site defaults with no extra keystroke;
/// * **at least one stored profile** — always ask, offering the site default
///   alongside the created profiles, so the choice is always explicit.
///
/// `Step::Back` on Esc returns to the previous question of the flow, and
/// `Step::Cancel` on Ctrl+C leaves the run. "Use the site default" stays a
/// single keystroke: it is the first option, which Enter selects.
pub(super) fn prompt_cookie_override(sites: &[String]) -> Step<CookiePick> {
    use crate::config::cookies;

    // The TTY check lives here rather than at each call site: `asked` has to be
    // authoritative, and a caller that forgets the guard would otherwise claim
    // the user saw a question they never did.
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return Step::Value(CookiePick::skipped());
    }

    let profiles = cookies::list_profiles();
    if !should_ask_cookies(true, profiles.len()) {
        return Step::Value(CookiePick::skipped());
    }

    // Rank profiles that actually carry cookies for these sites first. When no
    // profile matches, every profile is still offered — the user may know
    // better than the filter, and silently hiding their profile is worse than
    // showing a mismatch hint.
    let mut ranked: Vec<(bool, String)> = profiles
        .into_iter()
        .map(|name| {
            let matches = cookies::has_cookies_for(&name, sites);
            (matches, name)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let any_match = ranked.iter().any(|(m, _)| *m);
    let mut opts = vec![DEFAULT_COOKIE_CHOICE.to_string()];
    for (matches, name) in &ranked {
        let summary = cookies::profile_summary(name).unwrap_or_default();
        // The label is only a display string; the key is recovered by index
        // below, never by re-parsing the text.
        opts.push(format!(
            "{name}{}  — {summary}",
            if *matches {
                ""
            } else {
                "  (no cookies for this site)"
            }
        ));
    }

    let title = if any_match {
        "Cookies for this run? (Enter = site default)"
    } else {
        "No stored profile has cookies for this site. Cookies for this run?"
    };
    // Index 0 is the site default; the rest are the ranked profiles.
    let entries: Vec<(String, Vec<String>)> = opts
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let details = if i == 0 {
                vec!["keep whatever sites/*.toml configures".to_string()]
            } else {
                Vec::new()
            };
            (label.clone(), details)
        })
        .collect();
    let index = match crate::cli::interactive::menu::pick_single_back(title, entries) {
        Step::Value(i) => i,
        step => return step.map(|_| CookiePick::skipped()),
    };
    // Index 0 is the site default, which is an explicit answer, not a skip.
    let file = if index == 0 {
        None
    } else {
        let name = &ranked[index - 1].1;
        match cookies::resolve_session(Some(name), None, None, None, None) {
            Ok((file, _)) => file,
            Err(error) => {
                crate::cli::interactive::menu::notice(title, &[error.to_string()]);
                return Step::Back;
            }
        }
    };
    Step::Value(CookiePick { file, asked: true })
}

/// Label for the "keep whatever the site config says" option.
const DEFAULT_COOKIE_CHOICE: &str = "Default (from site config)";

/// Human description of the session a job will use, for the pre-flight preview.
#[allow(dead_code)]
pub(super) fn describe_cookie_source(req: &ScrapeRequest) -> String {
    if let Some(file) = req.cookies_file.as_ref() {
        // Show the profile name, not the full path, when the file is one of ours.
        if let Some(dir) = crate::config::cookies::cookies_dir()
            && file.parent() == Some(dir.as_path())
            && let Some(stem) = file.file_stem()
        {
            return format!("cookie profile '{}'", stem.to_string_lossy());
        }
        return format!("cookies {}", file.display());
    }
    if let Some(browser) = req.cookies_from_browser.as_ref() {
        return format!("browser cookies ({browser})");
    }
    "site defaults (no session)".to_string()
}

/// Whether a stored profile holds at least one cookie for any of `sites`.
/// Apply a chosen cookie file to a job, only when that job's site is one the
/// file was chosen for.
///
/// The previous version applied one override to every job in the batch, so in
/// a mixed run a TikTok profile was handed to the Instagram job too — the
/// exact kind of cross-session contamination this feature must never cause.
/// Distinct site keys carried by these jobs, sorted. Used to offer only the
/// cookie profiles that can actually authenticate the batch.
pub(super) fn distinct_sites(jobs: &[ScrapeJob]) -> Vec<String> {
    let mut v: Vec<String> = jobs.iter().map(|job| job.site.clone()).collect();
    v.sort();
    v.dedup();
    v
}

pub(super) fn apply_cookie_file_to_site(
    jobs: &mut [ScrapeJob],
    file: &std::path::Path,
    sites: &[String],
) {
    apply_cookie_file_where(jobs, file, |_, site| sites.iter().any(|s| s == site));
}

/// Apply a cookie file only to the jobs `wants` selects.
///
/// Filtering by site is not enough once an account can carry its own session:
/// two instagram accounts in one batch may need different identities, and a
/// per-site filter would hand both of them the same one.
pub(super) fn apply_cookie_file_where<F>(jobs: &mut [ScrapeJob], file: &std::path::Path, wants: F)
where
    F: Fn(usize, &str) -> bool,
{
    for (i, job) in jobs.iter_mut().enumerate() {
        if wants(i, &job.site) {
            job.request.cookies_file = Some(file.to_path_buf());
            job.request.cookies_from_browser = None;
        }
    }
}
