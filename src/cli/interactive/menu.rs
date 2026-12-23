//! Unified decorated menu API — every selection goes through `Browser`
//! with the fixed chrome `╭ SCRAPMF vX.Y.Z ─ {context} ─╮`.
//! Adding a new network/site/content kind requires no UI change: just
//! extend `sites::registry` and the menu inherits the chrome.

use crate::cli::interactive::browser::{Browser, Mode, Outcome};
mod dialogs;
mod input;
pub use dialogs::{confirm_back, confirm_box, notice};
pub use input::{ask_nonempty, input_text, input_text_back};
pub(super) use input::{input_default, input_limited};

/// Outcome of one question in a multi-step flow.
///
/// `Option` conflated crate::i18n::t("step_back") with crate::i18n::t("leave"): a caller that received `None`
/// could not offer to go back, so Esc anywhere meant starting over. These
/// three states are what a wizard actually needs — confirm, go back one step,
/// or abandon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step<T> {
    /// The user confirmed this question.
    Value(T),
    /// Esc — return to the previous question, preserving earlier answers.
    Back,
    /// Ctrl+C — abandon the flow entirely.
    Cancel,
}

impl<T> Step<T> {
    /// Value if confirmed, otherwise None.
    pub fn value(self) -> Option<T> {
        match self {
            Step::Value(v) => Some(v),
            Step::Back | Step::Cancel => None,
        }
    }

    /// True when the user asked to go back rather than leave.
    pub fn is_back(&self) -> bool {
        matches!(self, Step::Back)
    }

    /// Convert the value, keeping `Back` and `Cancel` untouched. Used where a
    /// question's `T` is not the shape the caller wants, e.g. a `bool` answer
    /// that only matters as "go again or not".
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Step<U> {
        match self {
            Step::Value(v) => Step::Value(f(v)),
            Step::Back => Step::Back,
            Step::Cancel => Step::Cancel,
        }
    }
}

/// Hint line for a multi-select.
///
/// Separate from [`key_hint`] because `Enter` does something different here:
/// it picks the highlighted row unless rows are already checked, so crate::i18n::t("confirm")
/// alone both hid the `Space` shortcut and described the wrong behaviour.
fn multi_hint(back: bool) -> String {
    let tail = if back {
        crate::i18n::t("esc_back")
    } else {
        crate::i18n::t("esc_cancel")
    };
    crate::i18n::tf("multi_hint", &[("tail", &tail)])
}

/// Hint line describing the keys, shown in prompts that support going back.
pub fn key_hint(back: bool) -> String {
    if back {
        crate::i18n::tf("key_hint_back", &[("esc", &crate::i18n::t("esc_back"))])
    } else {
        format!("⏎ confirm · {}", crate::i18n::t("esc_cancel"))
    }
}

/// Fixed chrome prefix — always SCRAPMF version.
fn chrome_title(context: &str) -> String {
    let ver = env!("CARGO_PKG_VERSION");
    let base = format!("SCRAPMF v{ver}");
    if context.is_empty() || context == base {
        base
    } else if context.starts_with("SCRAPMF") {
        context.to_string()
    } else {
        format!("{base} ─ {context}")
    }
}

/// Single-select decorated menu (Browser Single). `context` is shown in the
/// border title, e.g. crate::i18n::t("download_content") → `╭ SCRAPMF v1.7.0 ─ Download content ─╮`.
/// Returns the picked index, `Back` on Esc/q and `Cancel` on Ctrl+C.
pub fn pick_single(context: &str, options: Vec<(String, Vec<String>)>) -> Step<usize> {
    pick_single_inner(context, Vec::new(), options, false, None)
}

/// As [`pick_single`], but with lines rendered above the options.
pub fn pick_single_details(
    context: &str,
    details: Vec<String>,
    options: Vec<(String, Vec<String>)>,
) -> Step<usize> {
    pick_single_inner(context, details, options, false, None)
}

/// As [`pick_single`], but advertises that Esc steps back.
pub fn pick_single_back(context: &str, options: Vec<(String, Vec<String>)>) -> Step<usize> {
    pick_single_inner(context, Vec::new(), options, true, None)
}

/// As [`pick_single_back`], but with the cursor starting on `initial`.
///
/// A wizard that steps back re-opens the question on the answer it already
/// has, instead of dropping the user at the top of the list. `initial` is
/// clamped, so a stale index is harmless.
pub fn pick_single_back_at(
    context: &str,
    options: Vec<(String, Vec<String>)>,
    initial: usize,
) -> Step<usize> {
    pick_single_inner(context, Vec::new(), options, true, Some(initial))
}

fn pick_single_inner(
    context: &str,
    details: Vec<String>,
    options: Vec<(String, Vec<String>)>,
    back: bool,
    cursor: Option<usize>,
) -> Step<usize> {
    if options.is_empty() {
        return Step::Cancel;
    }
    let title = chrome_title(context);
    let mut b = Browser::new(title).header(details).mode(Mode::Single);
    if let Some(i) = cursor {
        b = b.cursor_at(i);
    }
    if back {
        b = b.hint(key_hint(true));
    }
    for (label, entry_details) in options {
        b = b.entry(label, entry_details);
    }
    match b.run() {
        Outcome::Picked(i) => Step::Value(i),
        Outcome::Back => Step::Back,
        Outcome::Abandoned => Step::Cancel,
        Outcome::Toggled(_) | Outcome::Quit => Step::Cancel,
    }
}

/// Multi-select decorated menu (Browser Multi). Returns the picked indices,
/// `Back` on Esc/q and `Cancel` on Ctrl+C.
pub fn pick_multi(
    context: &str,
    options: Vec<(String, Vec<String>)>,
    prechecked: &[usize],
) -> Step<Vec<usize>> {
    pick_multi_inner(context, options, prechecked, false)
}

/// As [`pick_multi`], but advertises that Esc steps back.
pub fn pick_multi_back(
    context: &str,
    options: Vec<(String, Vec<String>)>,
    prechecked: &[usize],
) -> Step<Vec<usize>> {
    pick_multi_inner(context, options, prechecked, true)
}

fn pick_multi_inner(
    context: &str,
    options: Vec<(String, Vec<String>)>,
    prechecked: &[usize],
    back: bool,
) -> Step<Vec<usize>> {
    if options.is_empty() {
        return Step::Cancel;
    }
    let title = chrome_title(context);
    let mut b = Browser::new(title).mode(Mode::Multi).checked(prechecked);
    b = b.hint(multi_hint(back));
    for (label, details) in options {
        b = b.entry(label, details);
    }
    match b.run() {
        Outcome::Toggled(v) => Step::Value(v),
        Outcome::Back => Step::Back,
        Outcome::Abandoned => Step::Cancel,
        Outcome::Picked(_) | Outcome::Quit => Step::Cancel,
    }
}

/// Convenience for simple string options without details pane.
pub fn pick_single_labels(context: &str, labels: Vec<String>) -> Option<usize> {
    let opts = labels.into_iter().map(|l| (l, Vec::new())).collect();
    pick_single(context, opts).value()
}

#[cfg(test)]
mod tests {
    use super::{Step, chrome_title, dialogs::confirm_key, key_hint};
    use crossterm::event::KeyCode;

    #[test]
    fn step_separates_back_from_cancel() {
        // The whole point: these two used to be the same `None`, which is why Esc
        // anywhere in a flow meant starting over.
        assert_ne!(Step::<u8>::Back, Step::<u8>::Cancel);
        assert!(Step::<u8>::Back.is_back());
        assert!(!Step::<u8>::Cancel.is_back());
        assert!(!Step::Value(1).is_back());
    }

    #[test]
    fn value_carries_the_answer() {
        assert_eq!(Step::Value(7).value(), Some(7));
        assert_eq!(Step::<u8>::Back.value(), None);
        assert_eq!(Step::<u8>::Cancel.value(), None);
    }

    #[test]
    fn hint_advertises_back_only_when_supported() {
        assert!(key_hint(true).contains(&crate::i18n::t("esc_back")));
        assert!(!key_hint(false).contains(&crate::i18n::t("esc_back")));
    }

    // ─── Yes/no confirmation ───────────────────────────────────────────────

    /// Enter is the fast path: one keystroke to continue. This is what the
    /// scrape preview depends on.
    #[test]
    fn enter_confirms_yes_for_an_ordinary_question() {
        assert_eq!(
            confirm_key(crossterm::event::KeyCode::Enter),
            Some(Step::Value(true))
        );
    }

    /// Enter confirms a deletion too. The prompt is modal — the user already
    /// picked "Delete profile" to get here — so Enter carries an intent
    /// already expressed rather than completing a stray keystroke. Inverting
    /// it made the key that confirms every other action refuse this one.
    #[test]
    fn enter_confirms_a_destructive_question() {
        assert_eq!(
            confirm_key(crossterm::event::KeyCode::Enter),
            Some(Step::Value(true))
        );
    }

    #[test]
    fn letters_remain_valid_answers() {
        assert_eq!(confirm_key(KeyCode::Char('y')), Some(Step::Value(true)));
        assert_eq!(confirm_key(KeyCode::Char('Y')), Some(Step::Value(true)));
        assert_eq!(confirm_key(KeyCode::Char('n')), Some(Step::Value(false)));
        assert_eq!(confirm_key(KeyCode::Char('N')), Some(Step::Value(false)));
    }

    #[test]
    fn esc_steps_back_rather_than_answering() {
        assert_eq!(confirm_key(KeyCode::Esc), Some(Step::Back));
    }

    /// Keys that mean nothing here must not answer the question — otherwise a
    /// stray letter could delete a profile.
    #[test]
    fn map_converts_the_value_and_keeps_the_way_out() {
        assert_eq!(Step::Value(2).map(|n| n * 2), Step::Value(4));
        // Backing out must survive the conversion, otherwise the caller loses
        // the only signal that the user wanted to go back.
        assert_eq!(
            Step::<u8>::Back.map(|n| n * 2),
            Step::Back,
            "{}",
            crate::i18n::t("back_not_a_value")
        );
        assert_eq!(Step::<u8>::Cancel.map(|n| n * 2), Step::Cancel);
    }

    #[test]
    fn an_ordinary_question_can_still_be_declined() {
        // Enter answers yes in one keystroke, but a question whose answer is
        // often crate::i18n::t("no") needs a way to say so that is not Esc — Esc means "step
        // back" everywhere else, and a caller that maps it to `false` is
        // leaning on a side effect rather than a designed answer.
        assert_eq!(confirm_key(KeyCode::Char('n')), Some(Step::Value(false)));
        assert_eq!(confirm_key(KeyCode::Char('N')), Some(Step::Value(false)));
        assert_eq!(confirm_key(KeyCode::Char('y')), Some(Step::Value(true)));
    }

    #[test]
    fn unrelated_keys_are_ignored() {
        assert_eq!(confirm_key(KeyCode::Char('x')), None);
        assert_eq!(confirm_key(KeyCode::Left), None);
        assert_eq!(confirm_key(KeyCode::Tab), None);
    }

    #[test]
    fn chrome_title_formats() {
        let v = env!("CARGO_PKG_VERSION");
        assert_eq!(chrome_title(""), format!("SCRAPMF v{v}"));
        assert_eq!(
            chrome_title(crate::i18n::t("download_content").as_str()),
            format!("SCRAPMF v{v} ─ {}", crate::i18n::t("download_content"))
        );
        assert_eq!(
            chrome_title(&format!("SCRAPMF v{v}")),
            format!("SCRAPMF v{v}")
        );
    }
}
