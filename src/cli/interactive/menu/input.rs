//! Editable text fields, including suggested values and character limits.
use super::{Step, chrome_title, key_hint};
use crate::ui::terminal::{TerminalGuard, View, wait_for_input};
/// Text input inside the Browser box `╭ SCRAPMF vX.Y.Z ─ {context} ─╮`.
/// Returns `Back` on Esc, `Cancel` on Ctrl+C, and `Value` on a non-empty
/// submission. `initial` pre-fills the field so stepping back to fix a typo
/// shows what was typed instead of an empty box.
pub fn input_text(context: &str, prompt: &str, placeholder: &str, help: &str) -> Step<String> {
    input_text_inner(
        context,
        prompt,
        placeholder,
        help,
        "",
        false,
        TextMode::Plain,
    )
}

/// As [`input_text`], pre-filled with `initial` and advertising that Esc goes back.
pub fn input_text_back(
    context: &str,
    prompt: &str,
    placeholder: &str,
    help: &str,
    initial: &str,
) -> Step<String> {
    input_text_inner(
        context,
        prompt,
        placeholder,
        help,
        initial,
        true,
        TextMode::Plain,
    )
}

/// Show a suggested value that Enter accepts and typing replaces.
pub(in crate::cli::interactive) fn input_default(
    context: &str,
    prompt: &str,
    value: &str,
    help: &str,
) -> Step<String> {
    input_text_inner(context, prompt, value, help, "", true, TextMode::Default)
}

enum TextMode {
    Plain,
    Default,
    Limited(usize),
}

pub(in crate::cli::interactive) fn input_limited(
    context: &str,
    prompt: &str,
    help: &str,
    initial: &str,
    limit: usize,
) -> Step<String> {
    input_text_inner(
        context,
        prompt,
        "",
        help,
        initial,
        true,
        TextMode::Limited(limit),
    )
}

fn input_text_inner(
    context: &str,
    prompt: &str,
    placeholder: &str,
    help: &str,
    initial: &str,
    back: bool,
    mode: TextMode,
) -> Step<String> {
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::{
        layout::{Constraint, Layout},
        style::{Color, Style},
        text::Line,
        widgets::{Block, Paragraph},
    };

    let accept_default = matches!(mode, TextMode::Default);
    let title = chrome_title(context);
    let guard = match TerminalGuard::enter() {
        Ok(g) => g,
        Err(_) => {
            // Fallback to plain inquire if TUI cannot be entered
            return match inquire::Text::new(prompt)
                .with_initial_value(initial)
                .with_placeholder(placeholder)
                .with_help_message(help)
                .prompt()
            {
                Ok(s) => {
                    let t = s.trim().to_string();
                    if t.is_empty() && accept_default {
                        Step::Value(placeholder.to_owned())
                    } else if t.is_empty() && !matches!(mode, TextMode::Limited(_)) {
                        Step::Back
                    } else {
                        Step::Value(t)
                    }
                }
                Err(_) => Step::Cancel,
            };
        }
    };

    let Ok(mut terminal) = View::new() else {
        drop(guard);
        return Step::Cancel;
    };

    let mut input = initial.to_string();
    let mut cursor: usize = input.chars().count();
    let mut confirmed = false;
    let mut went_back = false;
    let mut abandoned = false;

    while !confirmed && !went_back && !abandoned {
        let _ = terminal.draw(|f| {
            let area = f.area();
            let block = Block::bordered()
                .border_set(ratatui::symbols::border::ROUNDED)
                .title(format!(" {title} "));
            let inner = block.inner(area);
            f.render_widget(block, area);

            let chunks = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(if matches!(mode, TextMode::Limited(_)) {
                    3
                } else {
                    1
                }),
            ])
            .split(inner);

            // Prompt line inside box
            let label = match mode {
                TextMode::Limited(limit) => {
                    format!("◆ {prompt}  {}/{limit}", input.chars().count())
                }
                _ => format!("◆ {prompt}"),
            };
            let prompt_line = Line::styled(label, Style::default().fg(Color::Magenta));
            f.render_widget(Paragraph::new(vec![prompt_line]), chunks[0]);
            f.render_widget(
                Paragraph::new(Line::styled(
                    "─".repeat(inner.width as usize),
                    Style::default().fg(Color::DarkGray),
                )),
                chunks[1],
            );

            // Input line with cursor — wrap placeholder/input to avoid cutting
            let limited = matches!(mode, TextMode::Limited(_));
            let display = if input.is_empty() && !placeholder.is_empty() {
                Line::styled(
                    format!("  {placeholder}"),
                    Style::default().fg(Color::DarkGray),
                )
            } else {
                let before: String = input.chars().take(cursor).collect();
                let at = input
                    .chars()
                    .nth(cursor)
                    .unwrap_or(if limited { '▏' } else { ' ' });
                let after: String = input.chars().skip(cursor + 1).collect();
                let prefix = if limited { "> " } else { "  " };
                Line::from(vec![
                    ratatui::text::Span::raw(format!("{prefix}{before}")),
                    ratatui::text::Span::styled(
                        at.to_string(),
                        Style::default().bg(Color::White).fg(Color::Black),
                    ),
                    ratatui::text::Span::raw(after),
                ])
            };
            f.render_widget(
                Paragraph::new(vec![display]).wrap(ratatui::widgets::Wrap { trim: !limited }),
                chunks[2],
            );

            // Help inside box bottom. When the screen supports going back, say
            // so — an Esc that silently jumps to the previous question would
            // otherwise look like the run was cancelled.
            let help_text = if back {
                let mut h = String::new();
                if !help.is_empty() {
                    h.push_str(help);
                    h.push_str("  ·  ");
                }
                h.push_str(&key_hint(true));
                h
            } else {
                help.to_string()
            };
            if !help_text.is_empty() {
                f.render_widget(
                    Paragraph::new(Line::styled(
                        help_text,
                        Style::default().fg(Color::DarkGray),
                    ))
                    .wrap(ratatui::widgets::Wrap { trim: true }),
                    chunks[3],
                );
            }
        });

        let key = match wait_for_input() {
            Ok(Some(key)) => key,
            Ok(None) => continue,
            Err(_) => return Step::Cancel,
        };
        let ctrl_c = matches!(key.code, KeyCode::Char('c' | 'C'))
            && key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl_c {
            abandoned = true;
            continue;
        }
        match key.code {
            KeyCode::Enter => confirmed = true,
            KeyCode::Esc => went_back = true,
            KeyCode::Backspace => {
                if cursor > 0 {
                    let mut chars: Vec<char> = input.chars().collect();
                    chars.remove(cursor - 1);
                    input = chars.into_iter().collect();
                    cursor -= 1;
                }
            }
            KeyCode::Delete => {
                let mut chars: Vec<char> = input.chars().collect();
                if cursor < chars.len() {
                    chars.remove(cursor);
                    input = chars.into_iter().collect();
                }
            }
            KeyCode::Left => cursor = cursor.saturating_sub(1),
            KeyCode::Right => {
                let len = input.chars().count();
                if cursor < len {
                    cursor += 1;
                }
            }
            KeyCode::Home => cursor = 0,
            KeyCode::End => cursor = input.chars().count(),
            KeyCode::Char(c) => {
                if matches!(mode, TextMode::Limited(limit) if input.chars().count() >= limit) {
                    continue;
                }
                let mut chars: Vec<char> = input.chars().collect();
                chars.insert(cursor, c);
                input = chars.into_iter().collect();
                cursor += 1;
            }
            _ => {}
        }
    }

    drop(guard);

    if abandoned {
        return Step::Cancel;
    }
    if went_back {
        return Step::Back;
    }
    let trimmed = input.trim().to_string();
    if trimmed.is_empty() && accept_default {
        Step::Value(placeholder.to_owned())
    } else if trimmed.is_empty() && !matches!(mode, TextMode::Limited(_)) {
        // An empty submission is not an answer; treat it as crate::i18n::t("step_back") so the
        // user is not stranded on a screen with nothing typed.
        Step::Back
    } else {
        Step::Value(trimmed)
    }
}

/// Generic nonempty input inside the box — loops until nonempty or cancel.
pub fn ask_nonempty(context: &str, prompt: &str) -> Option<String> {
    loop {
        let s = input_text(context, prompt, "", "").value()?;
        let t = s.trim().to_string();
        if !t.is_empty() {
            return Some(t);
        }
    }
}
