//! Confirmations and notices share one boxed layout.
use super::{Step, chrome_title};
use crate::ui::terminal::{TerminalGuard, View, wait_for_input};

/// Shared chrome for the boxed prompts: border, title and help line.
///
/// `input_text` and `confirm` render through this so a confirmation looks like
/// the rest of the app instead of dropping into a bare inquire prompt.
struct BoxedPrompt {
    title: String,
    terminal: View,
    guard: TerminalGuard,
}

impl BoxedPrompt {
    fn enter(context: &str) -> Result<Self, ()> {
        let guard = TerminalGuard::enter().map_err(|_| ())?;
        let terminal = View::new().map_err(|_| ())?;
        Ok(Self {
            title: chrome_title(context),
            terminal,
            guard,
        })
    }
}

/// Draw `body` inside the bordered box, with `help` pinned at the bottom.
fn draw_boxed(
    title: &str,
    terminal: &mut View,
    body: Vec<ratatui::text::Line<'_>>,
    help: &str,
) -> std::io::Result<()> {
    {
        use ratatui::{
            layout::{Constraint, Layout},
            style::{Color, Style},
            widgets::{Block, Paragraph},
        };
        terminal.draw(|f| {
            let area = f.area();
            let block = Block::bordered()
                .border_set(ratatui::symbols::border::ROUNDED)
                .title(format!(" {title} "));
            let inner = block.inner(area);
            f.render_widget(block, area);
            let chunks = Layout::vertical([
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(if help.is_empty() { 0 } else { 1 }),
            ])
            .split(inner);
            f.render_widget(
                Paragraph::new(body).wrap(ratatui::widgets::Wrap { trim: false }),
                chunks[0],
            );
            if !help.is_empty() {
                f.render_widget(
                    Paragraph::new(ratatui::text::Line::styled(
                        help,
                        Style::default().fg(Color::DarkGray),
                    ))
                    .wrap(ratatui::widgets::Wrap { trim: true }),
                    chunks[2],
                );
            }
        })?;
        Ok(())
    }
}

/// What a key press means on a yes/no question.
///
/// Split out from the event loop so every case is testable without a TTY, the
/// same reasoning that `browser::outcome_for` follows.
///
/// `None` means the key is not an answer and the question stays open.
///
/// Enter always confirms and Esc always steps back, on both kinds of question.
/// That is the flow the rest of the app already teaches: Enter proceeds, Esc
/// retreats. A destructive prompt used to invert Enter to crate::i18n::t("no") on the theory
/// that a stray keypress could delete a profile — but the box is modal, so the
/// user had already chosen "Delete profile" from the menu before the prompt
/// appeared, and the inversion only made the key that confirms every other
/// action silently refuse this one.
pub(super) fn confirm_key(key: crossterm::event::KeyCode) -> Option<Step<bool>> {
    use crossterm::event::KeyCode;
    match key {
        KeyCode::Enter => Some(Step::Value(true)),
        KeyCode::Char('y' | 'Y') => Some(Step::Value(true)),
        // `n` answers no on both kinds of question. On an ordinary question it
        // is the only way to say no at all — dropping it in favour of Enter
        // left questions like "add another account?" answerable only with yes
        // or Esc, which is no way to decline.
        KeyCode::Char('n' | 'N') => Some(Step::Value(false)),
        KeyCode::Esc => Some(Step::Back),
        _ => None,
    }
}

/// Ask a yes/no question inside the app's chrome.
///
/// `Enter` confirms and `Esc` steps back, on every question. The `destructive`
/// flag no longer changes the key mapping — it only adds crate::i18n::t("yes") to the hint so
/// a prompt that removes something reads differently from one that adds.
///
/// The prompt is modal: the caller reached it by already choosing the
/// destructive action, so Enter confirms an intent the user has expressed
/// rather than completing a stray keystroke.
pub fn confirm_back(context: &str, prompt: &str, default: bool, destructive: bool) -> Step<bool> {
    confirm_box(context, prompt, &[], default, destructive)
}

/// As [`confirm_back`], but also shows `lines` above the question — used for
/// the scrape preview so the summary and the decision share one box.
pub fn confirm_box(
    context: &str,
    prompt: &str,
    lines: &[String],
    default: bool,
    destructive: bool,
) -> Step<bool> {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

    let help = if destructive {
        // Enter confirms everywhere in this app, and Esc is the way back, so
        // the hint says exactly that. Marking Enter as crate::i18n::t("no") here was the
        // opposite of what every other prompt does.
        &crate::i18n::t("hint_yes_esc_back")
    } else {
        &crate::i18n::t("hint_yes_no_esc_back")
    };

    let mut boxed = match BoxedPrompt::enter(context) {
        Ok(b) => b,
        // No TTY: keep the previous inquire behaviour so scripts still work.
        Err(_) => {
            return match inquire::Confirm::new(prompt).with_default(default).prompt() {
                Ok(v) => Step::Value(v),
                Err(_) => Step::Cancel,
            };
        }
    };
    // Split the borrow: `title` is read while `terminal` is drawn.
    let BoxedPrompt {
        title,
        terminal,
        guard: _guard,
    } = &mut boxed;

    loop {
        let mut body: Vec<ratatui::text::Line<'_>> = Vec::new();
        for line in lines {
            body.push(ratatui::text::Line::raw(line.clone()));
        }
        if !body.is_empty() {
            body.push(ratatui::text::Line::raw(String::new()));
        }
        body.push(ratatui::text::Line::styled(
            format!("◆ {prompt}"),
            ratatui::style::Style::default().fg(ratatui::style::Color::Magenta),
        ));
        if draw_boxed(title, terminal, body, help).is_err() {
            break;
        }

        let key = match wait_for_input() {
            Ok(Some(key)) => key,
            Ok(None) => continue,
            Err(_) => return Step::Cancel,
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        // Ctrl+C is checked before the match so it wins over any character.
        if matches!(key.code, KeyCode::Char('c' | 'C'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            // `boxed` owns the guard; dropping it here restores the terminal.
            return Step::Cancel;
        }
        let Some(result) = confirm_key(key.code) else {
            continue;
        };
        return result;
    }
    Step::Cancel
}

/// Show a result inside the Browser chrome and wait for acknowledgement.
///
/// Every menu in this app draws through `Browser` or [`BoxedPrompt`], both of
/// which render on the alternate screen. A `println!` issued between two menus
/// therefore lands on the normal buffer and is covered the moment the next box
/// is drawn — so an action that had already succeeded looked like it had done
/// nothing. That is the whole reason a delete reported nothing back.
///
/// Lines are coloured by leading marker, matching the log panel: `✔` green,
/// `✖` red, `ℹ`/`⚠` yellow. Anything else is plain.
///
/// Returns `Back` on Esc, `Cancel` on Ctrl+C, so a caller can tell crate::i18n::t("dismissed")
/// from "left".
pub fn notice(context: &str, lines: &[String]) -> Step<()> {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

    let mut boxed = match BoxedPrompt::enter(context) {
        Ok(b) => b,
        // No TTY: fall back to plain lines so scripted runs still see them.
        Err(_) => {
            for line in lines {
                println!("{line}");
            }
            return Step::Value(());
        }
    };
    let BoxedPrompt {
        title,
        terminal,
        guard: _guard,
    } = &mut boxed;

    // Hard-wrap long lines so they never overflow the boxed notice.
    const MAX_W: usize = 78;
    let mut wrapped: Vec<String> = Vec::new();
    for line in lines {
        if line.len() <= MAX_W {
            wrapped.push(line.clone());
        } else {
            let mut rest = line.as_str();
            while !rest.is_empty() {
                let mut idx = rest.len().min(MAX_W);
                while idx > 0 && !rest.is_char_boundary(idx) {
                    idx -= 1;
                }
                if idx == 0 {
                    idx = 1;
                }
                wrapped.push(rest[..idx].to_string());
                rest = &rest[idx..];
            }
        }
    }
    loop {
        let body: Vec<ratatui::text::Line<'_>> = wrapped
            .iter()
            .map(|line| {
                use ratatui::style::{Color, Style};
                let style = if line.trim_start().starts_with('✔') {
                    Style::default().fg(Color::Green)
                } else if line.trim_start().starts_with('✖') {
                    Style::default().fg(Color::Red)
                } else if line.trim_start().starts_with(['ℹ', '⚠']) {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default()
                };
                ratatui::text::Line::styled(line.clone(), style)
            })
            .collect();
        if draw_boxed(title, terminal, body, &crate::i18n::t("hint_dismiss")).is_err() {
            break;
        }
        let key = match wait_for_input() {
            Ok(Some(key)) => key,
            Ok(None) => continue,
            Err(_) => return Step::Cancel,
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if matches!(key.code, KeyCode::Char('c' | 'C'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            return Step::Cancel;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ' | 'q') => return Step::Value(()),
            KeyCode::Esc => return Step::Back,
            _ => {}
        }
    }
    Step::Value(())
}
