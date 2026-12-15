//! Versioned machine-readable scrape results. Human progress stays elsewhere.
use std::io::Write;
use std::path::PathBuf;

use crate::application::integrity::{IntegrityIssue, Remedy};
use crate::application::scraper::ScrapeOutcome;

#[derive(Default, serde::Serialize)]
pub(super) struct IntegrityReport {
    pub checked: usize,
    pub issues: Vec<IntegrityFinding>,
}

#[derive(serde::Serialize)]
pub(super) struct IntegrityFinding {
    pub path: String,
    pub kind: IntegrityIssue,
    pub remedy: Remedy,
}

impl IntegrityReport {
    pub fn set(&mut self, checked: usize, issues: &[(PathBuf, IntegrityIssue)]) {
        self.checked = checked;
        self.issues = issues
            .iter()
            .map(|(path, kind)| IntegrityFinding {
                path: path.to_string_lossy().into_owned(),
                kind: *kind,
                remedy: kind.remedy(),
            })
            .collect();
    }

    pub fn has_failures(&self) -> bool {
        self.issues
            .iter()
            .any(|issue| issue.remedy != Remedy::LeaveIt)
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Success,
    Partial,
    Failed,
    Cancelled,
}

#[derive(serde::Serialize)]
pub(super) struct ScrapeReport {
    schema_version: u8,
    command: &'static str,
    dry_run: bool,
    status: Status,
    exit_code: u8,
    #[serde(flatten)]
    pub outcome: ScrapeOutcome,
    pub files: Vec<String>,
    pub integrity: IntegrityReport,
    pub diagnostics: Vec<crate::config::LayerDiagnostic>,
    error: Option<String>,
}

impl ScrapeReport {
    pub fn new(dry_run: bool) -> Self {
        Self {
            schema_version: 1,
            command: "scrape",
            dry_run,
            status: Status::Failed,
            exit_code: 1,
            outcome: ScrapeOutcome::default(),
            files: Vec::new(),
            integrity: IntegrityReport::default(),
            diagnostics: Vec::new(),
            error: None,
        }
    }

    pub fn finish(&mut self, result: &anyhow::Result<()>) {
        match result {
            Ok(()) => {
                self.status = Status::Success;
                self.exit_code = 0;
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                if crate::error::is_aborted(error) {
                    self.status = Status::Cancelled;
                    self.exit_code = 130;
                } else {
                    self.status = if self.outcome.success_count > 0 {
                        Status::Partial
                    } else {
                        Status::Failed
                    };
                    if self.outcome.failed.is_empty() && self.outcome.skipped.is_empty() {
                        self.outcome.failed.push(error.to_string());
                    }
                }
            }
        }
    }

    pub fn emit(&self) -> anyhow::Result<()> {
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer(&mut stdout, self)?;
        writeln!(stdout)?;
        Ok(())
    }
}
