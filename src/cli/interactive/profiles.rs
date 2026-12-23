//! Interactive account and content selection for saved profiles.
mod editor;
use super::content::{
    ContentKind, account_labels, content_options, kinds_description, prompt_content_kinds,
    resolve_kinds, shortcut_applicable, site_has_content_menu, validate_kind_selection,
};
use super::{menu::Step, scrape_flow::preview_and_execute, theme::render_config};
pub(super) use editor::{edit_profile_menu, prompt_new_profile_accounts};
use inquire::Text;
/// Outcome of the content-selection tree: the kinds per account, or a way out.
///
/// `Back` is separate from `Leave` so a caller can re-ask the account list
/// instead of dropping the run the way Ctrl+C should.
enum ContentPick {
    Kinds(Vec<Vec<ContentKind>>),
    Back,
    Leave,
}

/// Content selection — decision tree:
///   all non-menu sites (generic) → auto [Posts], no prompts
///   single account → direct content prompt, no shortcut confirm
///   2+ same menu site (instagram/tiktok) → shortcut confirm applies one choice to all
///   mixed sites → per-account prompts with each site's own menu
fn choose_content_kinds(selected: &[(String, String, crate::config::Account)]) -> ContentPick {
    let mut per_account_kinds: Vec<Vec<ContentKind>> = Vec::with_capacity(selected.len());

    if selected.iter().all(|(s, _, _)| !site_has_content_menu(s)) {
        // No account has a content menu — everything is just Posts
        for _ in 0..selected.len() {
            per_account_kinds.push(vec![ContentKind::Posts]);
        }
    } else if !shortcut_applicable(selected) {
        // Single menu-capable account or mixed sites: prompt per account.
        // Esc steps back to the account list, which is where a wrong choice
        // most often needs fixing.
        for (site, label, _acc) in selected {
            if site_has_content_menu(site) {
                match prompt_content_kinds(site, label) {
                    Step::Value(k) if k.is_empty() => {
                        println!("{}", crate::i18n::t("no_content_selected"));
                        return ContentPick::Leave;
                    }
                    Step::Value(k) => per_account_kinds.push(k),
                    // Esc steps back to the account list, which is where a
                    // wrong choice most often needs fixing.
                    Step::Back => return ContentPick::Back,
                    Step::Cancel => return ContentPick::Leave,
                }
            } else {
                per_account_kinds.push(vec![ContentKind::Posts]);
            }
        }
    } else {
        // 2+ accounts of the same menu-capable site — offer the shortcut
        let site = &selected[0].0.clone();
        let options = content_options(site);
        // Enter says yes: applying one choice to every account is the expected
        // action, and nothing is destroyed here.
        let same_for_all = match crate::cli::interactive::menu::confirm_back(
            &crate::i18n::t("profile_add_account"),
            &crate::i18n::t("apply_same_content_all_accounts"),
            true,
            false,
        ) {
            Step::Value(v) => v,
            // Esc on the shortcut goes back to the account list, consistent
            // with the per-account branch below.
            Step::Back => return ContentPick::Back,
            Step::Cancel => return ContentPick::Leave,
        };
        if same_for_all {
            let opts: Vec<(String, Vec<String>)> = options
                .iter()
                .map(|s| (s.to_string(), Vec::new()))
                .collect();
            let idxs = match crate::cli::interactive::menu::pick_multi_back(
                &crate::i18n::t("content_types_for_all_accounts"),
                opts.clone(),
                &[],
            ) {
                Step::Value(v) => v,
                // Esc steps back to the account list, consistent with the
                // per-account branch below.
                Step::Back => return ContentPick::Back,
                Step::Cancel => return ContentPick::Leave,
            };
            if idxs.is_empty() {
                return ContentPick::Leave;
            }
            let picked: Vec<String> = idxs
                .into_iter()
                .filter_map(|i| opts.get(i).map(|(l, _)| l.clone()))
                .collect();
            if let Err(msg) = validate_kind_selection(&picked) {
                eprintln!("{msg}");
                std::thread::sleep(std::time::Duration::from_millis(800));
                return ContentPick::Leave;
            }
            let kinds: Vec<ContentKind> = resolve_kinds(site, &picked);
            for _ in 0..selected.len() {
                per_account_kinds.push(kinds.clone());
            }
        } else {
            for (_site, label, _acc) in selected {
                match prompt_content_kinds(site, label) {
                    Step::Value(k) if k.is_empty() => {
                        println!("{}", crate::i18n::t("no_content_selected"));
                        return ContentPick::Leave;
                    }
                    Step::Value(k) => per_account_kinds.push(k),
                    Step::Back => return ContentPick::Back,
                    Step::Cancel => return ContentPick::Leave,
                }
            }
        }
    }
    ContentPick::Kinds(per_account_kinds)
}

pub(super) fn prompt_scrape_as_profile() {
    let Some(cfg) = super::scrape_flow::load_scrape_config() else {
        return;
    };
    // Hide example templates from selection
    let mut profile_names: Vec<String> = cfg
        .profiles
        .keys()
        .filter(|k| *k != "example_person" && *k != "ejemplo_persona")
        .cloned()
        .collect();
    profile_names.sort();
    if profile_names.is_empty() {
        println!("{}", crate::i18n::t("no_profiles_yet"));
        return;
    }
    // First question of this flow: Esc leaves, there is nothing before it.
    // One loop for the whole wizard, so Esc walks back a question at a time
    // instead of abandoning the run: preview → content → accounts → profile.
    'wizard: loop {
        let idx = match crate::cli::interactive::menu::pick_single(
            crate::i18n::t("choose_profile").as_str(),
            profile_names
                .iter()
                .map(|n| {
                    (
                        n.clone(),
                        vec![crate::i18n::tf("profile_label_detail", &[("profile", n)])],
                    )
                })
                .collect(),
        ) {
            Step::Value(i) => i,
            // First question of this flow: Esc leaves.
            Step::Back | Step::Cancel => return,
        };
        let profile_choice = profile_names[idx].clone();
        let Some(profile) = cfg.profiles.get(&profile_choice).cloned() else {
            return;
        };
        // Collect sites for this profile
        let mut available_sites: Vec<String> = profile.accounts.keys().cloned().collect();
        available_sites.sort();
        if available_sites.is_empty() {
            println!(
                "{}",
                crate::i18n::tf("profile_no_accounts", &[("profile", &profile_choice)])
            );
            return;
        }

        // Filter to sites that have a site config? warn if missing but still allow
        let sites_dir = crate::config::sites_dir();
        let mut missing_sites = Vec::new();
        for s in &available_sites {
            if let Some(ref dir) = sites_dir {
                let path = dir.join(format!("{s}.toml"));
                if !path.exists() {
                    missing_sites.push(s.clone());
                }
            }
        }
        if !missing_sites.is_empty() {
            println!(
                "{}",
                crate::i18n::tf(
                    "sites_not_configured",
                    &[("sites", &missing_sites.join(", "))]
                )
            );
        }

        // Flatten all accounts into unique {site}:{username} labels (parallel index mapping)
        let mut flat: Vec<(String, crate::config::Account)> = Vec::new(); // (site, account)
        let mut account_options: Vec<String> = Vec::new(); // parallel labels
        let mut sites_sorted: Vec<&String> = profile.accounts.keys().collect();
        sites_sorted.sort();
        for site in sites_sorted {
            let list = &profile.accounts[site];
            let labels = account_labels(site, list);
            for (acc, label) in list.iter().zip(labels) {
                flat.push((site.clone(), acc.clone()));
                account_options.push(super::theme::brand_account_label(&label));
            }
        }
        if flat.is_empty() {
            println!(
                "{}",
                crate::i18n::tf("profile_no_accounts", &[("profile", &profile_choice)])
            );
            return;
        }

        // MultiSelect accounts — now via decorated Browser (box) so recuadro always present.
        let opts: Vec<(String, Vec<String>)> = account_options
            .iter()
            .map(|o| (o.clone(), vec![]))
            .collect();
        // Esc here goes back to the profile list rather than abandoning the run:
        // picking the wrong profile and stepping back is the common case.
        let idxs = match crate::cli::interactive::menu::pick_multi_back(
            &crate::i18n::t("select_accounts"),
            opts,
            &[],
        ) {
            Step::Value(v) if v.is_empty() => return,
            Step::Value(v) => v,
            Step::Back => continue 'wizard,
            Step::Cancel => return,
        };
        let selected: Vec<(String, String, crate::config::Account)> = idxs
            .into_iter()
            .filter_map(|idx| {
                let (site, account) = flat.get(idx)?;
                Some((
                    site.clone(),
                    account_options.get(idx)?.clone(),
                    account.clone(),
                ))
            })
            .collect();
        if selected.is_empty() {
            println!("{}", crate::i18n::t("no_accounts_selected"));
            return;
        }

        // Content selection, request building and the preview form their own
        // loop: Esc on the preview returns here, to the question that decided
        // what the batch downloads, instead of restarting at the profile list.
        // The batch is rebuilt every pass because the preview consumes it.
        loop {
            let per_account_kinds = match choose_content_kinds(&selected) {
                ContentPick::Kinds(k) => k,
                // Esc steps back to the account list, which is where a wrong choice
                // most often needs fixing.
                ContentPick::Back => continue 'wizard,
                ContentPick::Leave => return,
            };

            let mut requests = Vec::new();
            for ((site, label, account), kinds) in selected.iter().zip(&per_account_kinds) {
                match crate::application::profile_jobs::prepare(
                    &cfg,
                    &profile,
                    &profile_choice,
                    site,
                    account,
                    kinds,
                    kinds_description(site, kinds),
                ) {
                    Ok(jobs) => requests.extend(jobs),
                    Err(error) => {
                        super::menu::notice(&profile_choice, &[format!("{label}: {error}")]);
                    }
                }
            }

            match preview_and_execute(requests, &cfg) {
                // Leaves the wizard so the "press enter" prompt below still runs.
                Step::Value(()) => break 'wizard,
                Step::Cancel => return,
                // Esc on the preview returns to the content question, which this
                // loop asks again.
                Step::Back => {}
            }
        }
    }
    let _ = Text::new(&crate::i18n::t("press_enter_to_continue"))
        .with_render_config(render_config())
        .prompt();
}
