//! Full-screen installation log box used by the interactive Plugins menu.
//!
//! Python, pip, and Playwright write ordinary progress lines. When those are
//! printed directly they paint over the alternate-screen TUI, so the install
//! runs on a worker thread and this view renders its events inside one box.
//! The log follows the newest output automatically and closes as soon as the
//! install/update finishes.

use std::collections::VecDeque;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Paragraph},
};
use unicode_width::UnicodeWidthChar;

use crate::plugins::InstallEvent;
use crate::ui::terminal::{TerminalGuard, View};

const MAX_LOG_LINES: usize = 2000;
const MAX_LOG_CHARS: usize = 4096;
const REFRESH_INTERVAL: Duration = Duration::from_millis(50);
const FINAL_HOLD: Duration = Duration::from_millis(900);

enum WorkerMessage {
    Event(InstallEvent),
    Finished(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogKind {
    Output,
    Stderr,
    Phase,
    Warning,
    Success,
    Error,
}

impl LogKind {
    fn style(self) -> Style {
        match self {
            LogKind::Output => Style::default(),
            LogKind::Stderr | LogKind::Warning => Style::default().fg(Color::Yellow),
            LogKind::Phase => Style::default().fg(Color::Cyan),
            LogKind::Success => Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
            LogKind::Error => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        }
    }
}

struct LogLine {
    text: String,
    kind: LogKind,
}

struct InstallUi {
    title: String,
    status: String,
    started: Instant,
    running: bool,
    failed: bool,
    log: VecDeque<LogLine>,
}

impl InstallUi {
    fn new(title: String) -> Self {
        Self {
            title,
            status: crate::i18n::t("plugins_install_view_running").to_string(),
            started: Instant::now(),
            running: true,
            failed: false,
            log: VecDeque::with_capacity(MAX_LOG_LINES.min(256)),
        }
    }

    fn apply_event(&mut self, event: InstallEvent) {
        match event {
            InstallEvent::Phase(message) => {
                self.status = message.clone();
                self.push(message, LogKind::Phase);
            }
            InstallEvent::Stdout(line) => self.push_raw(&line, LogKind::Output),
            InstallEvent::Stderr(line) => self.push_raw(&line, LogKind::Stderr),
            InstallEvent::Warning(message) => {
                self.push_raw(&format!("⚠ {message}"), LogKind::Warning);
            }
            InstallEvent::Success(message) => {
                let styled = format!("✔ {message}");
                self.status = styled.clone();
                self.push_raw(&styled, LogKind::Success);
            }
        }
    }

    fn finish(&mut self, result: &Result<(), String>) {
        self.running = false;
        match result {
            Ok(()) => {
                if !self.status.starts_with("✔ ") {
                    self.status = format!("✔ {}", crate::i18n::t("plugins_install_view_done"));
                }
            }
            Err(error) => {
                self.failed = true;
                self.status = format!("✖ {}", crate::i18n::t("plugins_install_view_failed"));
                self.push_raw(&format!("✖ {error}"), LogKind::Error);
            }
        }
    }

    fn push_raw(&mut self, raw: &str, kind: LogKind) {
        for fragment in sanitize_fragments(raw) {
            self.push(fragment, kind);
        }
    }

    fn push(&mut self, text: String, kind: LogKind) {
        if self.log.len() == MAX_LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(LogLine { text, kind });
    }

    /// Build the rows that fill `height` lines, ending at the newest output.
    fn visible_rows(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let mut rows: Vec<(String, LogKind)> = Vec::with_capacity(height);
        for entry in self.log.iter().rev() {
            for row in wrap_text(&entry.text, width).into_iter().rev() {
                rows.push((row, entry.kind));
                if rows.len() >= height {
                    break;
                }
            }
            if rows.len() >= height {
                break;
            }
        }
        rows.reverse();
        rows.into_iter()
            .map(|(text, kind)| Line::styled(text, kind.style()))
            .collect()
    }

    fn draw(&self, frame: &mut ratatui::Frame) {
        let area = frame.area();
        let title = format!("SCRAPMF v{} ─ {}", env!("CARGO_PKG_VERSION"), self.title);
        let block = Block::bordered()
            .border_set(ratatui::symbols::border::ROUNDED)
            .title(format!(" {title} "));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

        let status_style = if self.failed {
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
        } else if self.running {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD)
        };
        let status = if self.running {
            let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
            let idx = (self.started.elapsed().as_millis() / 80) as usize % spinner.len();
            format!("{} {}", spinner[idx], self.status)
        } else {
            self.status.clone()
        };
        frame.render_widget(
            Paragraph::new(Line::styled(status, status_style)),
            chunks[0],
        );

        let separator = "─".repeat(inner.width as usize);
        frame.render_widget(
            Paragraph::new(Line::styled(
                separator,
                Style::default().fg(Color::DarkGray),
            )),
            chunks[1],
        );

        let rows = self.visible_rows(chunks[2].width as usize, chunks[2].height as usize);
        frame.render_widget(Paragraph::new(rows), chunks[2]);

        let footer = crate::i18n::t("plugins_install_view_footer");
        frame.render_widget(
            Paragraph::new(Line::styled(footer, Style::default().fg(Color::DarkGray))),
            chunks[3],
        );
    }
}

/// Run an install/update task while showing its output inside one TUI box.
///
/// The task runs on a worker thread; the UI thread owns the terminal, drains
/// the event channel, and redraws. Success closes automatically shortly after
/// the final status is shown. Errors are returned after the same short hold so
/// the caller can surface them in a boxed notice.
pub(super) fn run_install<T>(title: String, task: T) -> Result<(), String>
where
    T: FnOnce(&mut dyn FnMut(InstallEvent)) -> anyhow::Result<()> + Send + 'static,
{
    let guard = TerminalGuard::enter()
        .map_err(|e| crate::i18n::t("tui_error").replace("{e}", &e.to_string()))?;
    let mut terminal = match View::new() {
        Ok(terminal) => terminal,
        Err(error) => {
            drop(guard);
            return Err(crate::i18n::t("tui_error").replace("{e}", &error.to_string()));
        }
    };

    let (sender, receiver) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = {
            let mut emit = |event: InstallEvent| {
                let _ = sender.send(WorkerMessage::Event(event));
            };
            task(&mut emit)
        };
        let _ = sender.send(WorkerMessage::Finished(
            result.map_err(|e| format!("{e:#}")),
        ));
    });

    let mut ui = InstallUi::new(title);
    let mut done: Option<Result<(), String>> = None;
    let mut done_at: Option<Instant> = None;
    let outcome: Result<(), String>;

    loop {
        loop {
            match receiver.try_recv() {
                Ok(WorkerMessage::Event(event)) => ui.apply_event(event),
                Ok(WorkerMessage::Finished(result)) => {
                    ui.finish(&result);
                    done = Some(result);
                    done_at = Some(Instant::now());
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if done.is_none() {
                        let result =
                            Err(crate::i18n::t("plugins_install_view_worker_lost").to_string());
                        ui.finish(&result);
                        done = Some(result);
                        done_at = Some(Instant::now());
                    }
                    break;
                }
            }
        }

        if terminal.draw(|frame| ui.draw(frame)).is_err() {
            outcome = Err(crate::i18n::t("tui_error").replace("{e}", "render failed"));
            break;
        }

        if let Some(finished_at) = done_at
            && finished_at.elapsed() >= FINAL_HOLD
        {
            outcome = done.clone().unwrap_or(Ok(()));
            break;
        }

        let timeout = done_at
            .map(|finished_at| {
                FINAL_HOLD
                    .saturating_sub(finished_at.elapsed())
                    .min(REFRESH_INTERVAL)
            })
            .unwrap_or(REFRESH_INTERVAL);
        if crossterm::event::poll(timeout).unwrap_or(false) {
            // Resize must redraw; keys are ignored while the install is active.
            let _ = crossterm::event::read();
        }
    }

    drop(terminal);
    drop(guard);
    if done.is_some() {
        let _ = worker.join();
    }
    outcome
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut result: String = text.chars().take(max.saturating_sub(1)).collect();
    result.push('…');
    result
}

/// Drop terminal escape/control sequences, keep printable text, and split
/// carriage-return progress updates into separate log lines.
fn sanitize_fragments(raw: &str) -> Vec<String> {
    let mut fragments = Vec::new();
    for part in raw.split(['\n', '\r']) {
        let cleaned = strip_terminal_sequences(part);
        let trimmed = cleaned.trim_end();
        if trimmed.trim().is_empty() {
            continue;
        }
        fragments.push(truncate_chars(trimmed, MAX_LOG_CHARS));
    }
    fragments
}

fn strip_terminal_sequences(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => match chars.next() {
                Some('[') => {
                    // CSI: parameters/intermediates until the final byte.
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC: terminated by BEL or ST (ESC \).
                    let mut previous_was_esc = false;
                    for c in chars.by_ref() {
                        if c == '\x07' || (previous_was_esc && c == '\\') {
                            break;
                        }
                        previous_was_esc = c == '\x1b';
                    }
                }
                Some(_) => {}
                None => {}
            },
            '\t' => output.push_str("    "),
            c if c.is_control() => {}
            c => output.push(c),
        }
    }
    output
}

/// Hard-wrap one log line to `width` terminal cells.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut rows = Vec::new();
    let mut current = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let cell_width = ch.width().unwrap_or(0);
        if used > 0 && used + cell_width > width {
            rows.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(ch);
        used += cell_width;
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_splits_carriage_return_progress() {
        let fragments = sanitize_fragments(
            "\x1b[32mCollecting\x1b[0m foo\rDownloading 50%\rDownloading 100%\x1b[0K",
        );
        assert_eq!(
            fragments,
            vec!["Collecting foo", "Downloading 50%", "Downloading 100%"]
        );
    }

    #[test]
    fn drops_osc_and_blank_lines() {
        let fragments = sanitize_fragments("\x1b]0;title\x07\x1b[31mboom\x1b[0m\n   \r\n");
        assert_eq!(fragments, vec!["boom"]);
    }

    #[test]
    fn visible_rows_follow_the_newest_output() {
        let mut ui = InstallUi::new("Installing test".to_string());
        for i in 0..5 {
            ui.push(format!("line {i}"), LogKind::Output);
        }
        let rows = ui.visible_rows(40, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].to_string(), "line 3");
        assert_eq!(rows[1].to_string(), "line 4");
    }

    #[test]
    fn visible_rows_wrap_and_keep_the_tail_visible() {
        let mut ui = InstallUi::new("Installing test".to_string());
        ui.push("abcdefghij".to_string(), LogKind::Output);
        let rows = ui.visible_rows(4, 2);
        let text: Vec<String> = rows.iter().map(|line| line.to_string()).collect();
        assert_eq!(text, vec!["efgh", "ij"]);
    }

    #[test]
    fn log_buffer_is_bounded() {
        let mut ui = InstallUi::new("Installing test".to_string());
        for i in 0..(MAX_LOG_LINES + 10) {
            ui.push(format!("line {i}"), LogKind::Output);
        }
        assert_eq!(ui.log.len(), MAX_LOG_LINES);
        assert_eq!(ui.log.front().unwrap().text, "line 10");
    }
}
