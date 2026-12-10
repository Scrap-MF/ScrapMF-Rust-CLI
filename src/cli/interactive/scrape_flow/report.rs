/// Render the integrity report as `(to_stderr, text)` lines.
pub(super) fn integrity_report_lines(
    checked: usize,
    issues: &[(
        std::path::PathBuf,
        crate::application::integrity::IntegrityIssue,
    )],
) -> Vec<(bool, String)> {
    if issues.is_empty() {
        if checked > 0 {
            tracing::debug!(checked, "{}", crate::i18n::t("integrity_ok"));
        }
        return Vec::new();
    }
    let (delete, leave, unknown) = crate::application::integrity::partition_by_remedy(issues);
    let mut out = Vec::new();

    if !delete.is_empty() {
        out.push((
            true,
            crate::i18n::tf("files_look_incomplete", &[("n", &delete.len().to_string())]),
        ));
        for (path, issue) in &delete {
            out.push((
                true,
                format!("    - {} ({})", path.display(), issue.description()),
            ));
        }
        out.push((true, crate::i18n::t("delete_files_rerun_advice")));
    }

    if !leave.is_empty() {
        out.push((
            false,
            crate::i18n::tf("files_downloaded_hevc", &[("n", &leave.len().to_string())]),
        ));
        for (path, issue) in &leave {
            out.push((
                false,
                format!("    - {} ({})", path.display(), issue.description()),
            ));
        }
        out.push((false, crate::i18n::t("complete_downloads_leave_vlc_ffmpeg")));
    }

    if !unknown.is_empty() {
        out.push((
            true,
            crate::i18n::tf(
                "files_could_not_be_read",
                &[("n", &unknown.len().to_string())],
            ),
        ));
        for (path, issue) in &unknown {
            out.push((
                true,
                format!("    - {} ({})", path.display(), issue.description()),
            ));
        }
        out.push((true, crate::i18n::t("completeness_unknown_advice")));
    }
    out
}

/// Format per-job outcome summary lines (shared TTY/non-TTY).
pub(super) fn format_job_outcome(
    result: &anyhow::Result<crate::application::scraper::ScrapeOutcome>,
    site: &str,
    username: &str,
) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut push = |stderr: bool, msg: String| out.push((stderr, msg));
    match result {
        Ok(outcome) => {
            if outcome.success_count > 0 {
                push(
                    false,
                    format!(
                        "✔ {site}:{username} done ({} sub-extractors)",
                        outcome.success_count
                    ),
                );
            }
            if !outcome.skipped.is_empty() {
                push(
                    false,
                    format!(
                        "⚠ {site}:{username} — {} sub-extractor(s) skipped (auth/unsupported):",
                        outcome.skipped.len()
                    ),
                );
                for s in &outcome.skipped {
                    push(false, format!("    - {s}"));
                }
            }
            if !outcome.failed.is_empty() {
                push(
                    true,
                    format!(
                        "✖ {site}:{username} — {} sub-extractor(s) failed:",
                        outcome.failed.len()
                    ),
                );
                for f in &outcome.failed {
                    push(true, format!("    - {f}"));
                }
            }
            if outcome.challenge_failures > 0 {
                push(
                    false,
                    format!(
                        "⚠ {site}:{username} — {} post(s) lost to JavaScript challenges. \
                         Refresh your browser session on the site, then re-run",
                        outcome.challenge_failures
                    ),
                );
            }
        }
        Err(e) => {
            let short = e.to_string().lines().next().unwrap_or("error").to_string();
            tracing::debug!(error = %e, "scrape job failed");
            push(true, format!("✖ {site}:{username} — {short}"));
        }
    }
    out
}

/// Print per-job outcome summary lines (shared TTY/non-TTY).
pub(super) fn report_job_outcome(
    result: &anyhow::Result<crate::application::scraper::ScrapeOutcome>,
    site: &str,
    username: &str,
) {
    for (stderr, line) in format_job_outcome(result, site, username) {
        if stderr {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    }
}
