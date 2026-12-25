//! Live scrape execution dashboard (ratatui, alternate screen).
//!
//! Shows a hierarchical tree of jobs (grouped by task/profile root → site →
//! account, one leaf per kind) plus an optional scrolling log feed of
//! gallery-dl stderr lines. Ctrl-C sets the shared abort flag: gallery-dl
//! children are killed and pending jobs are marked cancelled. Nothing is
//! persisted to disk.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const LOG_CAPACITY: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    Pending,
    Running,
    Done(usize), // files downloaded
    Failed(String),
    Cancelled,
}

/// Progress within one job's sub-extractor queue — full plan up front plus
/// the index of the step currently running (1-based; 0 = not started).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepsState {
    pub names: Vec<String>,
    pub current: usize,
}

#[derive(Debug, Clone)]
pub struct JobRow {
    /// Group levels rendered once as a tree (root → site → account).
    pub path: Vec<String>,
    /// Leaf text under the group path (kind, "all content", direct URL label).
    pub label: String,
    pub files: usize,
    pub bytes: u64,
    pub state: JobState,
    pub steps: Option<StepsState>,
}

/// Shared dashboard state — mutated by scrape hooks from the worker thread,
/// read by the render loop.
#[derive(Debug, Default)]
pub struct DashboardState {
    jobs: Vec<JobRow>,
    logs: VecDeque<String>,
}

impl DashboardState {
    /// Legacy flat constructor: one leaf per label with no group path.
    pub fn new(labels: impl IntoIterator<Item = String>) -> Self {
        Self::new_with_paths(labels.into_iter().map(|label| (Vec::new(), label)))
    }

    /// Build the structured dashboard from `(group_path, leaf_label)` rows.
    pub fn new_with_paths(jobs: impl IntoIterator<Item = (Vec<String>, String)>) -> Self {
        Self {
            jobs: jobs
                .into_iter()
                .map(|(path, label)| JobRow {
                    path,
                    label,
                    files: 0,
                    bytes: 0,
                    state: JobState::Pending,
                    steps: None,
                })
                .collect(),
            logs: VecDeque::new(),
        }
    }

    pub fn push_log(&mut self, line: impl Into<String>) {
        if self.logs.len() == LOG_CAPACITY {
            self.logs.pop_front();
        }
        self.logs.push_back(line.into());
    }

    pub fn set_running(&mut self, idx: usize) {
        if let Some(job) = self.jobs.get_mut(idx) {
            job.state = JobState::Running;
        }
    }

    /// Load the full sub-extractor plan for a job (checklist up front).
    pub fn set_steps(&mut self, idx: usize, names: Vec<String>) {
        if let Some(job) = self.jobs.get_mut(idx) {
            job.steps = Some(StepsState { names, current: 0 });
        }
    }

    /// Mark the step currently running (1-based).
    pub fn set_step(&mut self, idx: usize, current: usize) {
        if let Some(job) = self.jobs.get_mut(idx)
            && let Some(steps) = job.steps.as_mut()
        {
            steps.current = current;
        }
    }

    pub fn add_file(&mut self, idx: usize) {
        if let Some(job) = self.jobs.get_mut(idx) {
            job.files += 1;
        }
    }

    pub fn add_bytes(&mut self, idx: usize, n: u64) {
        if let Some(job) = self.jobs.get_mut(idx) {
            job.bytes = job.bytes.saturating_add(n);
        }
    }

    /// Mark job done (with file count) or failed with a message.
    pub fn finish_ok(&mut self, idx: usize) {
        if let Some(job) = self.jobs.get_mut(idx) {
            job.state = JobState::Done(job.files);
            if let Some(steps) = job.steps.as_mut() {
                steps.current = steps.names.len().saturating_add(1);
            }
        }
    }

    pub fn finish_failed(&mut self, idx: usize, message: impl Into<String>) {
        if let Some(job) = self.jobs.get_mut(idx) {
            job.state = JobState::Failed(message.into());
            if let Some(steps) = job.steps.as_mut() {
                steps.current = steps.names.len().saturating_add(1);
            }
        }
    }

    /// Cancel the running job plus every pending one (Ctrl-C path).
    pub fn cancel_from(&mut self, idx: usize) {
        for job in self.jobs.iter_mut().skip(idx) {
            if matches!(job.state, JobState::Pending | JobState::Running) {
                job.state = JobState::Cancelled;
                if let Some(steps) = job.steps.as_mut() {
                    steps.current = steps.names.len().saturating_add(1);
                }
            }
        }
    }
}

/// Slice of `logs` visible in a panel of `rows` content lines, scrolled
/// `scroll` lines up from the tail (0 = follow the latest line).
fn log_window<'a>(logs: &'a [&'a String], scroll: usize, rows: usize) -> &'a [&'a String] {
    let len = logs.len();
    let rows = rows.max(1);
    let max_off = len.saturating_sub(rows);
    let off = scroll.min(max_off);
    let end = len - off;
    let start = end.saturating_sub(rows);
    &logs[start..end]
}

/// One rendered job row (pure — unit-testable).
fn job_line(job: &JobRow, index: usize, total: usize) -> String {
    let files = if matches!(job.state, JobState::Running | JobState::Done(_)) {
        let mut s = format!(
            " · {}",
            crate::i18n::tf("dashboard_files", &[("n", &job.files.to_string())])
        );
        if job.bytes > 0 {
            s.push_str(&format!(" · {} B", job.bytes));
        }
        s
    } else {
        String::new()
    };
    format!("[{}/{}] {}{files}", index + 1, total, job.label)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepMark {
    Done,
    Active,
    Pending,
}

/// One rendered checklist row for a sub-step.
fn step_line(name: &str, index: usize, total: usize, current: usize) -> (String, StepMark) {
    let mark = if index < current {
        StepMark::Done
    } else if index == current {
        StepMark::Active
    } else {
        StepMark::Pending
    };
    let text = match mark {
        StepMark::Done => format!("✔ [{index}/{total}] {name}"),
        StepMark::Active => format!("▶ [{index}/{total}] {name}"),
        StepMark::Pending => format!("  [{index}/{total}] {name}"),
    };
    (text, mark)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Group,
    Pending,
    Running,
    Done,
    Failed,
    Cancelled,
    StepDone,
    StepActive,
    StepPending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RenderedLine {
    text: String,
    kind: LineKind,
}

fn state_presentation(state: &JobState) -> (&'static str, LineKind) {
    match state {
        JobState::Pending => (" ", LineKind::Pending),
        JobState::Running => ("▶", LineKind::Running),
        JobState::Done(_) => ("✔", LineKind::Done),
        JobState::Failed(_) => ("✖", LineKind::Failed),
        JobState::Cancelled => ("⚠", LineKind::Cancelled),
    }
}

/// Render the grouped job tree as pure text rows. Group headers are emitted
/// only when the corresponding path prefix changes, so repeated accounts/sites
/// appear once while execution order stays untouched.
fn render_jobs(state: &DashboardState) -> Vec<RenderedLine> {
    let mut lines = Vec::new();
    let mut previous_path: Vec<String> = Vec::new();
    let total = state.jobs.len();
    for (i, job) in state.jobs.iter().enumerate() {
        let common = previous_path
            .iter()
            .zip(&job.path)
            .take_while(|(a, b)| a == b)
            .count();
        for (depth, segment) in job.path.iter().enumerate().skip(common) {
            let indent = "  ".repeat(depth);
            lines.push(RenderedLine {
                text: format!("{indent}▾ {segment}"),
                kind: LineKind::Group,
            });
        }
        previous_path = job.path.clone();

        let indent = "  ".repeat(job.path.len());
        let (icon, kind) = state_presentation(&job.state);
        let detail = match &job.state {
            JobState::Failed(msg) => format!(" — {msg}"),
            _ => String::new(),
        };
        lines.push(RenderedLine {
            text: format!("{indent}{icon} {}{detail}", job_line(job, i, total)),
            kind,
        });
        if let Some(steps) = &job.steps {
            // A single sub-step repeats the leaf label and adds no information.
            if steps.names.len() > 1 {
                let step_indent = "  ".repeat(job.path.len() + 1);
                for (n, name) in steps.names.iter().enumerate() {
                    let (text, mark) = step_line(name, n + 1, steps.names.len(), steps.current);
                    let kind = match mark {
                        StepMark::Done => LineKind::StepDone,
                        StepMark::Active => LineKind::StepActive,
                        StepMark::Pending => LineKind::StepPending,
                    };
                    lines.push(RenderedLine {
                        text: format!("{step_indent}{text}"),
                        kind,
                    });
                }
            }
        }
    }
    lines
}

fn line_style(kind: LineKind) -> ratatui::style::Style {
    use ratatui::style::{Color, Modifier, Style};
    match kind {
        LineKind::Group => Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
        LineKind::Pending => Style::default().fg(Color::DarkGray),
        LineKind::Running => Style::default().fg(Color::Cyan),
        LineKind::Done | LineKind::StepDone => Style::default().fg(Color::Green),
        LineKind::Failed => Style::default().fg(Color::Red),
        LineKind::Cancelled => Style::default().fg(Color::Yellow),
        LineKind::StepActive => Style::default().fg(Color::Cyan),
        LineKind::StepPending => Style::default().fg(Color::DarkGray),
    }
}

use super::terminal::{TerminalGuard, View};

fn draw(
    f: &mut ratatui::Frame,
    state: &DashboardState,
    show_logs: bool,
    log_scroll: usize,
    finished: bool,
    cancelled: bool,
) {
    use ratatui::{
        layout::{Constraint, Layout},
        style::{Color, Modifier, Style},
        text::Line,
        widgets::{Block, Paragraph, Wrap},
    };

    let chunks: Vec<ratatui::layout::Rect> = if show_logs {
        // Jobs left (~40%), logs right (~60%), full height each.
        Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(f.area())
            .to_vec()
    } else {
        Layout::vertical([Constraint::Percentage(100)])
            .split(f.area())
            .to_vec()
    };

    // Jobs panel (left) — grouped tree plus one checklist per leaf job
    let mut lines: Vec<Line> = render_jobs(state)
        .into_iter()
        .map(|row| Line::styled(row.text, line_style(row.kind)))
        .collect();
    if finished {
        let (msg, color) = if cancelled {
            (crate::i18n::t("dashboard_cancelled_prompt"), Color::Yellow)
        } else {
            (crate::i18n::t("dashboard_done_prompt"), Color::Green)
        };
        lines.push(Line::styled(
            msg,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
    } else {
        lines.push(Line::styled(
            crate::i18n::t("ctrl_c_abort"),
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        ));
    }
    let jobs_block = Paragraph::new(lines)
        .block(
            Block::bordered()
                .border_set(ratatui::symbols::border::ROUNDED)
                .title(" scrapmf "),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(jobs_block, chunks[0]);

    // Log panel (right, batch flow only) — color-coded by line prefix,
    // scrollable with keyboard (↑↓ / PgUp/PgDn).
    if show_logs {
        let rows = usize::from(chunks[1].height.saturating_sub(2)).max(1);
        let all: Vec<&String> = state.logs.iter().collect();
        let max_width = usize::from(chunks[1].width.saturating_sub(2)).max(1);
        let window = log_window(&all, log_scroll, rows);
        let log_lines: Vec<Line> = window
            .iter()
            .flat_map(|l| {
                let raw = l.as_str();
                // Hard-wrap long lines so they never overflow the panel on
                // narrow terminals (Windows Terminal included).
                let chunks: Vec<&str> = if raw.len() <= max_width {
                    vec![raw]
                } else {
                    raw.as_bytes()
                        .chunks(max_width)
                        .map(|c| std::str::from_utf8(c).unwrap_or(raw))
                        .collect()
                };
                chunks.into_iter().map(|chunk| {
                    if chunk.starts_with('✔') {
                        Line::styled(format!("· {chunk}"), Style::default().fg(Color::Green))
                    } else if chunk.contains("[warning]") || chunk.starts_with('⚠') {
                        Line::styled(format!("· {chunk}"), Style::default().fg(Color::Yellow))
                    } else if chunk.contains("[error]") || chunk.contains("failed:") {
                        Line::styled(format!("· {chunk}"), Style::default().fg(Color::Red))
                    } else if chunk.contains("retrying") {
                        Line::styled(format!("· {chunk}"), Style::default().fg(Color::Yellow))
                    } else {
                        Line::from(format!("· {chunk}"))
                    }
                })
            })
            .collect();
        let title = if log_scroll > 0 {
            crate::i18n::t("log_more")
        } else {
            crate::i18n::t("log_scroll_hint")
        };
        let log_block = Paragraph::new(log_lines)
            .block(
                Block::bordered()
                    .border_set(ratatui::symbols::border::ROUNDED)
                    .title(title),
            )
            .wrap(Wrap { trim: false });
        f.render_widget(log_block, chunks[1]);
    }
}

/// Run the blocking TUI dashboard while `worker` executes the batch.
///
/// The worker closure receives nothing; it interacts through the shared
/// `state` (hooks mutate it) and must respect `abort` (checked between
/// reads by the executor; on abort children are killed).
///
/// When the user presses Ctrl-C in the dashboard the abort flag is also set.
/// After the worker returns the dashboard does NOT close: it keeps rendering
/// a finished state (crate::i18n::t("done")) until the user presses Enter (or Ctrl-C),
/// so results can be inspected before returning to the menu. While running,
/// ↑↓ / PgUp / PgDn scroll the log panel (no mouse capture — text selection
/// stays available).
pub fn run_dashboard<F, R>(
    state: Arc<Mutex<DashboardState>>,
    abort: Arc<AtomicBool>,
    show_logs: bool,
    worker: F,
) -> R
where
    F: FnOnce() -> R,
{
    let guard = match TerminalGuard::enter() {
        Ok(guard) => guard,
        Err(e) => {
            eprintln!(
                "{}",
                crate::i18n::t("tui_error").replace("{e}", &e.to_string())
            );
            return worker();
        }
    };

    let finished = Arc::new(AtomicBool::new(true));
    finished.store(false, Ordering::Relaxed);
    let exit_req = Arc::new(AtomicBool::new(false));
    let render_finished = finished.clone();
    let render_exit = exit_req.clone();
    let render_abort = abort.clone();
    // Always notify the worker if rendering/keyboard handling ends unexpectedly.
    struct RenderExit(Arc<AtomicBool>, Arc<AtomicBool>);
    impl Drop for RenderExit {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            self.1.store(true, Ordering::Relaxed);
        }
    }
    let handle = std::thread::spawn(move || {
        let _exit = RenderExit(render_exit.clone(), render_abort.clone());
        let mut terminal = match View::new() {
            Ok(t) => t,
            Err(_) => return,
        };
        let mut log_scroll: usize = 0;
        loop {
            if render_exit.load(Ordering::Relaxed) {
                break;
            }
            // NOTE: an abort must NOT kill this render loop — the finished
            // phase below waits for exit_req, and only this loop reads the
            // keyboard. Breaking here would freeze the app with no way out.
            let mut snapshot_scroll = log_scroll;
            let _ = terminal.draw(|f| {
                let Ok(snapshot) = state.lock() else {
                    return;
                };
                // Clamp scroll against current content length and panel size.
                let rows = usize::from(f.area().height.saturating_sub(2)).max(1);
                let max_off = snapshot.logs.len().saturating_sub(rows);
                log_scroll = log_scroll.min(max_off);
                snapshot_scroll = log_scroll;
                draw(
                    f,
                    &snapshot,
                    show_logs,
                    snapshot_scroll,
                    render_finished.load(Ordering::Relaxed),
                    // crate::i18n::t("cancelled") only in the finished phase (abort + done)
                    render_finished.load(Ordering::Relaxed) && render_abort.load(Ordering::Relaxed),
                );
            });
            let _ = snapshot_scroll; // (kept for clarity; clamp applied above)
            // Poll keyboard: Ctrl-C sets abort; arrows/PgUp/PgDn scroll logs;
            // Enter leaves once finished.
            let has_event =
                crossterm::event::poll(std::time::Duration::from_millis(33)).unwrap_or(false);
            if has_event
                && let Ok(ev) = crossterm::event::read()
                && let crossterm::event::Event::Key(key) = ev
            {
                use crossterm::event::KeyCode;
                let ctrl_c = matches!(key.code, KeyCode::Char('c' | 'C'))
                    && key
                        .modifiers
                        .contains(crossterm::event::KeyModifiers::CONTROL);
                if ctrl_c {
                    render_abort.store(true, Ordering::Relaxed);
                    if render_finished.load(Ordering::Relaxed) {
                        render_exit.store(true, Ordering::Relaxed);
                    }
                    continue;
                }
                if key.kind == crossterm::event::KeyEventKind::Press {
                    match key.code {
                        KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
                            log_scroll = log_scroll.saturating_add(1)
                        }
                        KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
                            log_scroll = log_scroll.saturating_sub(1)
                        }
                        KeyCode::PageUp => log_scroll = log_scroll.saturating_add(10),
                        KeyCode::PageDown => log_scroll = log_scroll.saturating_sub(10),
                        KeyCode::Home => log_scroll = usize::MAX,
                        KeyCode::End => log_scroll = 0,
                        KeyCode::Enter if render_finished.load(Ordering::Relaxed) => {
                            render_exit.store(true, Ordering::Relaxed)
                        }
                        _ => {}
                    }
                }
            }
        }
    });

    let result = worker();

    // Finished: keep the dashboard up until Enter/Ctrl-C instead of kicking
    // the user back to the main menu.
    finished.store(true, Ordering::Relaxed);
    while !exit_req.load(Ordering::Relaxed) && !crate::process::cancellation::received_signal() {
        std::thread::sleep(std::time::Duration::from_millis(33));
    }

    // Stop the render thread and wait for it before restoring the terminal
    exit_req.store(true, Ordering::Relaxed);
    abort.store(true, Ordering::Relaxed);
    let _ = handle.join();
    drop(guard);
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn row(path: &[&str], label: &str, state: JobState) -> JobRow {
        let files = match state {
            JobState::Done(files) => files,
            _ => 0,
        };
        JobRow {
            path: path.iter().map(|s| s.to_string()).collect(),
            label: label.into(),
            files,
            bytes: 0,
            state,
            steps: None,
        }
    }

    fn state(rows: Vec<JobRow>) -> DashboardState {
        DashboardState {
            jobs: rows,
            logs: VecDeque::new(),
        }
    }

    fn rendered_text(rows: &[RenderedLine]) -> String {
        rows.iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn log_window_follows_tail_and_scrolls() {
        let v: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        let refs: Vec<&String> = v.iter().collect();
        // follow tail: last 3 lines
        let w = log_window(&refs, 0, 3);
        assert_eq!(
            w.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            vec!["7", "8", "9"]
        );
        // scrolled 2 up: 5..8
        let w = log_window(&refs, 2, 3);
        assert_eq!(
            w.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            vec!["5", "6", "7"]
        );
        // scroll beyond top clamps
        let w = log_window(&refs, 99, 3);
        assert_eq!(
            w.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            vec!["0", "1", "2"]
        );
        // more rows than content clamps to whole content
        let w = log_window(&refs, 0, 50);
        assert_eq!(w.len(), 10);
    }

    #[test]
    fn job_line_keeps_header_simple() {
        let mut j = row(&["instagram", "example_user"], "posts", JobState::Running);
        j.files = 14;
        let line = job_line(&j, 0, 1);
        assert!(line.contains("14 archivos"), "got {line}");
        // sub-process names live in the checklist rows, not the header
        assert!(!line.contains("stories"), "got {line}");
    }

    #[test]
    fn step_line_marks_done_active_pending() {
        // current=3 → steps 1-2 done, 3 active, 4+ pending
        assert!(step_line("posts", 1, 4, 3).0.starts_with("✔ [1/4] posts"));
        assert!(step_line("reels", 2, 4, 3).0.starts_with("✔ [2/4] reels"));
        assert!(
            step_line("highlights", 3, 4, 3)
                .0
                .starts_with("▶ [3/4] highlights")
        );
        assert_eq!(
            step_line("stories", 4, 4, 3),
            ("  [4/4] stories".to_string(), StepMark::Pending)
        );
    }

    #[test]
    fn repeated_account_is_grouped_once_for_contiguous_jobs() {
        let dashboard = state(vec![
            row(&["threads", "sbtn_mf"], "photos", JobState::Running),
            row(&["threads", "sbtn_mf"], "videos", JobState::Pending),
            row(&["threads", "sbtn_mf"], "profile", JobState::Pending),
        ]);
        let rows = render_jobs(&dashboard);
        let text = rendered_text(&rows);
        assert_eq!(text.matches("threads").count(), 1, "{text}");
        assert_eq!(text.matches("sbtn_mf").count(), 1, "{text}");
        assert_eq!(text.matches("▾ threads").count(), 1, "{text}");
        assert_eq!(text.matches("  ▾ sbtn_mf").count(), 1, "{text}");
        assert!(text.contains("[1/3] photos"), "{text}");
        assert!(text.contains("[2/3] videos"), "{text}");
        assert!(text.contains("[3/3] profile"), "{text}");
        assert_eq!(rows[0].text, "▾ threads");
        assert_eq!(rows[1].text, "  ▾ sbtn_mf");
        assert!(rows[2].text.starts_with("    ▶ [1/3] photos"));
    }

    #[test]
    fn several_accounts_under_one_site_share_the_site_header() {
        let dashboard = state(vec![
            row(&["threads", "alice"], "photos", JobState::Done(1)),
            row(&["threads", "alice"], "profile", JobState::Done(0)),
            row(&["threads", "bob"], "all content", JobState::Pending),
        ]);
        let text = rendered_text(&render_jobs(&dashboard));
        assert_eq!(text.matches("▾ threads").count(), 1, "{text}");
        assert_eq!(text.matches("  ▾ alice").count(), 1, "{text}");
        assert_eq!(text.matches("  ▾ bob").count(), 1, "{text}");
        assert!(text.contains("[1/3] photos"), "{text}");
        assert!(text.contains("[2/3] profile"), "{text}");
        assert!(text.contains("[3/3] all content"), "{text}");
    }

    #[test]
    fn several_sites_each_get_their_own_root_header() {
        let dashboard = state(vec![
            row(&["threads", "alice"], "photos", JobState::Done(0)),
            row(&["tiktok", "bob"], "videos", JobState::Done(0)),
        ]);
        let text = rendered_text(&render_jobs(&dashboard));
        assert!(text.contains("▾ threads\n  ▾ alice"), "{text}");
        assert!(text.contains("▾ tiktok\n  ▾ bob"), "{text}");
    }

    #[test]
    fn single_all_job_renders_as_one_leaf_under_account() {
        let mut dashboard = state(vec![row(
            &["threads", "sbtn_mf"],
            "all content",
            JobState::Running,
        )]);
        dashboard.add_file(0);
        let rows = render_jobs(&dashboard);
        let text = rendered_text(&rows);
        assert!(text.contains("  ▾ sbtn_mf\n    ▶ [1/1] all content · 1 archivos"));
        assert_eq!(text.matches("sbtn_mf").count(), 1, "{text}");
    }

    #[test]
    fn saved_task_root_precedes_site_and_account() {
        let dashboard = state(vec![row(
            &["Seguimiento", "threads", "sbtn_mf"],
            "all content",
            JobState::Pending,
        )]);
        let rows = render_jobs(&dashboard);
        assert_eq!(rows[0].text, "▾ Seguimiento");
        assert_eq!(rows[1].text, "  ▾ threads");
        assert_eq!(rows[2].text, "    ▾ sbtn_mf");
        assert_eq!(rows[3].text, "        [1/1] all content");
    }

    #[test]
    fn failure_detail_lives_on_the_leaf_and_keeps_its_state_style() {
        let dashboard = state(vec![row(
            &["threads", "alice"],
            "photos",
            JobState::Failed("network down".into()),
        )]);
        let rows = render_jobs(&dashboard);
        let leaf = rows.last().expect("leaf");
        assert_eq!(leaf.kind, LineKind::Failed);
        assert_eq!(leaf.text, "    ✖ [1/1] photos — network down");
    }

    #[test]
    fn cancelled_job_uses_warning_icon_and_style() {
        let mut dashboard = state(vec![row(
            &["threads", "alice"],
            "videos",
            JobState::Running,
        )]);
        dashboard.cancel_from(0);
        let rows = render_jobs(&dashboard);
        let leaf = rows.last().expect("leaf");
        assert_eq!(leaf.kind, LineKind::Cancelled);
        assert_eq!(leaf.text, "    ⚠ [1/1] videos");
    }

    #[test]
    fn checklist_steps_are_indented_under_their_leaf_job() {
        let mut dashboard = state(vec![
            row(&["instagram", "alice"], "posts", JobState::Running),
            row(&["instagram", "alice"], "stories", JobState::Pending),
        ]);
        dashboard.set_steps(0, vec!["posts".into(), "media".into()]);
        dashboard.set_step(0, 2);
        let rows = render_jobs(&dashboard);
        let text = rendered_text(&rows);
        assert!(
            text.contains(
                "    ▶ [1/2] posts · 0 archivos\n      ✔ [1/2] posts\n      ▶ [2/2] media\n      [2/2] stories"
            ),
            "{text}"
        );
    }

    #[test]
    fn single_step_checklist_is_hidden_to_avoid_repeating_leaf() {
        let mut dashboard = state(vec![row(
            &["tiktok"],
            "stories",
            JobState::Running,
        )]);
        dashboard.set_steps(0, vec!["stories".into()]);
        dashboard.set_step(0, 1);
        let rows = render_jobs(&dashboard);
        let text = rendered_text(&rows);
        assert_eq!(text.matches("stories").count(), 1, "{text}");
        assert_eq!(
            rows.iter()
                .filter(|row| row.text.contains("[1/1] stories"))
                .count(),
            1,
            "{text}"
        );
    }

    #[test]
    fn finished_job_marks_steps_complete() {
        let mut dashboard = state(vec![row(
            &["instagram", "alice"],
            "posts",
            JobState::Running,
        )]);
        dashboard.set_steps(0, vec!["posts".into(), "media".into()]);
        dashboard.set_step(0, 2);
        dashboard.finish_ok(0);
        let rows = render_jobs(&dashboard);
        let text = rendered_text(&rows);
        assert!(text.contains("✔ [1/2] posts"), "{text}");
        assert!(text.contains("✔ [2/2] media"), "{text}");
        assert!(!text.contains("▶ [2/2] media"), "{text}");
    }

    #[test]
    fn direct_url_label_is_a_leaf_not_a_fake_account() {
        let dashboard = state(vec![row(&["tiktok"], "video/123", JobState::Done(1))]);
        let rows = render_jobs(&dashboard);
        assert_eq!(rows[0].text, "▾ tiktok");
        assert_eq!(rows[1].text, "  ✔ [1/1] video/123 · 1 archivos");
        assert!(!rows.iter().any(|row| row.text.contains("tiktok:video")));
    }

    #[test]
    fn files_bytes_and_counters_are_preserved() {
        let mut dashboard = state(vec![
            row(&["threads", "alice"], "photos", JobState::Running),
            row(&["threads", "bob"], "videos", JobState::Done(2)),
        ]);
        dashboard.add_file(0);
        dashboard.add_bytes(0, 2048);
        let text = rendered_text(&render_jobs(&dashboard));
        assert!(
            text.contains("[1/2] photos · 1 archivos · 2048 B"),
            "{text}"
        );
        assert!(text.contains("[2/2] videos · 2 archivos"), "{text}");
    }

    #[test]
    fn non_consecutive_same_account_regroups_only_its_contiguous_run() {
        let dashboard = state(vec![
            row(&["threads", "alice"], "photos", JobState::Done(0)),
            row(&["threads", "bob"], "photos", JobState::Done(0)),
            row(&["threads", "alice"], "videos", JobState::Done(0)),
        ]);
        let rows = render_jobs(&dashboard);
        assert_eq!(
            rows.iter().filter(|r| r.text == "  ▾ alice").count(),
            2,
            "alice opens a new group for its second contiguous run"
        );
        assert_eq!(rows[0].text, "▾ threads");
        assert_eq!(rows[1].text, "  ▾ alice");
        assert_eq!(rows[3].text, "  ▾ bob");
        assert_eq!(rows[5].text, "  ▾ alice");
    }

    #[test]
    fn legacy_flat_constructor_still_renders_leaves() {
        let dashboard = state_from_labels();
        let rows = render_jobs(&dashboard);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "  [1/1] flat");
    }

    fn state_from_labels() -> DashboardState {
        DashboardState::new(vec!["flat".into()])
    }
}
