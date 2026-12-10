use super::*;
use std::path::{Path, PathBuf};

#[test]
fn kinds_for_site_keeps_only_what_the_site_offers() {
    // A kind the site does not offer is dropped, skipping the account.
    let requested: HashSet<String> = ["Highlights".to_string()].into_iter().collect();
    let ig = kinds_for_site("instagram", &requested);
    assert_eq!(ig.len(), 1, "instagram has highlights");
    assert!(
        kinds_for_site("tiktok", &requested).is_empty(),
        "tiktok offers no highlights"
    );
}

#[test]
fn all_expands_per_site_not_globally() {
    let requested: HashSet<String> = ["All".to_string()].into_iter().collect();
    let ig = kinds_for_site("instagram", &requested);
    let tiktok = kinds_for_site("tiktok", &requested);
    assert!(!ig.is_empty() && !tiktok.is_empty());
    assert_ne!(
        ig.len(),
        tiktok.len(),
        "'All' means whatever this site supports"
    );
}

#[test]
fn two_accounts_can_want_different_things() {
    // Content is per account, so one account asking for stories does not
    // drag the other along — the whole reason kinds moved onto the account.
    let stories: HashSet<String> = ["Stories".to_string()].into_iter().collect();
    let reels: HashSet<String> = ["Reels".to_string()].into_iter().collect();
    assert_eq!(kinds_for_site("instagram", &stories).len(), 1);
    assert_eq!(kinds_for_site("instagram", &reels).len(), 1);
    assert_ne!(
        kinds_for_site("instagram", &stories),
        kinds_for_site("instagram", &reels)
    );
}

#[test]
fn a_stale_kind_skips_the_account_instead_of_failing() {
    // A hand-edited task, or a site whose menu changed: the account is
    // dropped and named, never silently given different content.
    let gone: HashSet<String> = ["Nonsense".to_string()].into_iter().collect();
    assert!(kinds_for_site("instagram", &gone).is_empty());
}

#[test]
fn an_account_with_no_kinds_falls_back_to_the_whole_menu() {
    let requested = HashSet::new();
    assert!(
        !kinds_for_site("instagram", &requested).is_empty(),
        "a task written before kinds were per-account still runs"
    );
}

fn account(username: &str, kinds: &[&str]) -> TaskAccount {
    let mut a = TaskAccount::default();
    a.account.username = Some(username.to_string());
    a.kinds = kinds.iter().map(|k| k.to_string()).collect();
    a
}

#[test]
fn the_accounts_output_dir_wins_over_the_sites_and_the_global() {
    // A task file is meant to be hand-edited, so `output_dir` inside it has
    // to do something — the same precedence the profile flow uses.
    use super::resolve_output_dir;
    let global = std::path::Path::new("/global");
    assert_eq!(
        resolve_output_dir(
            Some(Path::new("/account")),
            Some(Path::new("/site")),
            global
        ),
        PathBuf::from("/account")
    );
}

#[test]
fn without_an_account_output_dir_the_site_or_the_global_decides() {
    use super::resolve_output_dir;
    let global = std::path::Path::new("/global");
    assert_eq!(
        resolve_output_dir(None, Some(Path::new("/site")), global),
        PathBuf::from("/site"),
        "falls back to the site"
    );
    assert_eq!(
        resolve_output_dir(None, None, global),
        PathBuf::from("/global"),
        "and to the global when the site says nothing"
    );
}

#[test]
fn extra_args_append_the_accounts_after_the_sites() {
    // Last wins is why the account's go second: an account can override
    // something the site set for everyone.
    use super::resolve_extra_args;
    let site = vec!["--quiet".to_string(), "--retries".to_string()];
    let account = vec!["--retries".to_string(), "9".to_string()];
    assert_eq!(
        resolve_extra_args(&site, &account),
        vec![
            "--quiet".to_string(),
            "--retries".to_string(),
            "--retries".to_string(),
            "9".to_string()
        ]
    );
    assert!(resolve_extra_args(&[], &[]).is_empty());
}

#[test]
fn esc_at_the_site_re_opens_until_it_would_loop() {
    use super::{SiteBack, site_back_escapes};
    // Nothing committed yet: there is no previous account to go back to.
    assert_eq!(site_back_escapes(false, false), SiteBack::Leave);
    // A normal pass with an account to return to: re-open it.
    assert_eq!(site_back_escapes(false, true), SiteBack::Reopen);
    // Already inside a re-open: re-opening lands on the picker we came
    // from, so Esc has to leave or the user is trapped in the wizard.
    assert_eq!(site_back_escapes(true, true), SiteBack::Leave);
    assert_eq!(site_back_escapes(true, false), SiteBack::Leave);
}

#[test]
fn the_reopen_escape_is_not_the_same_as_an_unreopened_pass() {
    use super::site_back_escapes;
    // The whole bug in one assertion: same state, opposite outcome,
    // because the pass is a re-open rather than a fresh account.
    assert_ne!(
        site_back_escapes(false, true),
        site_back_escapes(true, true),
        "only the pass kind distinguishes leaving from looping"
    );
}

#[test]
fn commit_appends_when_the_account_is_new() {
    let mut accounts = std::collections::HashMap::new();
    assert_eq!(
        commit_pending(
            &mut accounts,
            "instagram",
            &account("one", &["Stories"]),
            false
        ),
        0
    );
    assert_eq!(
        commit_pending(
            &mut accounts,
            "instagram",
            &account("two", &["Reels"]),
            false
        ),
        1
    );
    let list = &accounts["instagram"];
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].account.username.as_deref(), Some("one"));
}

#[test]
fn commit_replaces_in_place_when_reopening() {
    // Re-opening the last account must edit it, not stack a copy: this is
    // what made Esc at the picker duplicate an entry.
    let mut accounts = std::collections::HashMap::new();
    commit_pending(
        &mut accounts,
        "instagram",
        &account("one", &["Stories"]),
        false,
    );
    let idx = commit_pending(
        &mut accounts,
        "instagram",
        &account("one", &["Reels"]),
        true,
    );

    let list = &accounts["instagram"];
    assert_eq!(list.len(), 1, "replaced, not appended");
    assert_eq!(idx, 0);
    assert_eq!(list[0].kinds, vec!["Reels"], "the new content stuck");
}

#[test]
fn replacing_edits_the_last_of_several_accounts_on_the_same_site() {
    // Two accounts on one network: popping the last element would have
    // edited the wrong one.
    let mut accounts = std::collections::HashMap::new();
    commit_pending(
        &mut accounts,
        "instagram",
        &account("one", &["Stories"]),
        false,
    );
    commit_pending(
        &mut accounts,
        "instagram",
        &account("two", &["Posts"]),
        false,
    );
    commit_pending(
        &mut accounts,
        "instagram",
        &account("two", &["Highlights"]),
        true,
    );

    let list = &accounts["instagram"];
    assert_eq!(list.len(), 2, "still two accounts");
    assert_eq!(list[0].kinds, vec!["Stories"], "the first is untouched");
    assert_eq!(list[1].kinds, vec!["Highlights"]);
}

#[test]
fn replacing_on_an_empty_site_appends_instead() {
    // `replace` is only ever true for an account already in the list, but a
    // defensive branch beats an underflow panic.
    let mut accounts = std::collections::HashMap::new();
    let idx = commit_pending(
        &mut accounts,
        "instagram",
        &account("one", &["Stories"]),
        true,
    );
    assert_eq!(idx, 0);
    assert_eq!(accounts["instagram"].len(), 1);
}

#[test]
fn back_and_abort_stay_distinct_answers() {
    // Collapsing these is what made Ctrl+C a dead key: it used to return
    // the same `None` as Esc, so leaving without saving was impossible.
    fn shape(a: Answer<String>) -> String {
        match a {
            Answer::Value(_) => "value".to_string(),
            Answer::Back => "back".to_string(),
            Answer::Abort => crate::i18n::t("abort"),
        }
    }
    assert_eq!(shape(Answer::Value("x".into())), "value");
    assert_eq!(shape(Answer::Back), "back");
    assert_eq!(shape(Answer::Abort), crate::i18n::t("abort"));
}

#[test]
fn precheck_marks_the_kinds_already_chosen() {
    // Esc at the content question has to re-open it marked, or the user
    // loses the selection just by stepping back one question.
    let options = ["All", "Posts", "Reels", "Highlights", "Stories", "Profile"];
    // Order follows the stored selection, not the menu: `prechecked` is a
    // set of rows to mark, so the order carries no meaning either way.
    assert_eq!(
        prechecked_indices(&options, &["Stories".into(), "Highlights".into()]),
        vec![4, 3]
    );
    assert_eq!(prechecked_indices(&options, &["Posts".into()]), vec![1]);
}

#[test]
fn precheck_skips_a_kind_the_site_no_longer_offers() {
    // Written when the site offered it, or kept across a registry change:
    // the menu still opens, and the run reports the account as skipped.
    let options = ["All", "Posts", "Reels"];
    let stale: Vec<usize> = prechecked_indices(&options, &["Stories".into()]);
    assert!(stale.is_empty());
    let both = prechecked_indices(&options, &["Reels".into(), "Gone".into()]);
    assert_eq!(
        both,
        vec![2],
        "the stale kind is dropped, the live one is not"
    );
}

#[test]
fn precheck_of_nothing_marks_nothing() {
    let options = ["All", "Posts"];
    assert!(prechecked_indices(&options, &[]).is_empty());
}

#[test]
fn task_list_line_names_each_site_and_its_content() {
    let mut task = Task {
        task: Some("colegio".into()),
        display_name: Some("colegio".into()),
        accounts: Default::default(),
    };
    task.accounts.insert(
        "instagram".into(),
        vec![TaskAccount {
            account: config::Account {
                username: Some("one".into()),
                ..Default::default()
            },
            kinds: vec!["Stories".into()],
            session: None,
        }],
    );
    task.accounts.insert(
        "tiktok".into(),
        vec![TaskAccount {
            account: config::Account {
                username: Some("two".into()),
                ..Default::default()
            },
            kinds: vec!["Videos".into()],
            session: None,
        }],
    );
    let line = describe_task(&task);
    assert!(line.contains("instagram: Stories"), "{line}");
    assert!(line.contains("tiktok: Videos"), "{line}");
}
