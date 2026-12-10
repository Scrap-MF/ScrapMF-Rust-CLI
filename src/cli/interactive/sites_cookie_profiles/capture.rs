use inquire::Text;

use super::super::notice;

pub(super) fn capture_browser_options() -> Vec<String> {
    let present: Vec<&crate::browsers::BrowserChannel> = crate::browsers::CHANNELS
        .iter()
        .filter(|c| {
            crate::browsers::binary_for(c).is_some()
                || crate::browsers::find_cookie_db(c, "Cookies").is_some()
                || crate::browsers::find_cookie_db(c, "cookies.sqlite").is_some()
        })
        .collect();
    // Only offer browsers that are actually present on this machine; never
    // fall back to the full channel list, which made every browser look
    // selectable even when it was not installed.
    present.iter().map(|c| c.display.to_string()).collect()
}

/// Wizard: pick browser + networks, capture their session cookies into a
/// new named profile. Firefox uses direct SQLite reads; Chromium-family
/// browsers (Brave/Chrome/…) use keyring-based decryption.
pub(super) fn create_profile_wizard() {
    use crate::config::cookies;
    let browsers = capture_browser_options();
    if browsers.is_empty() {
        println!("{}", crate::i18n::t("no_browsers_detected"));
        return;
    }
    let b_idx = match crate::cli::interactive::menu::pick_single(
        &crate::i18n::t("config_cookie_capture_browser"),
        browsers
            .iter()
            .map(|b| {
                (
                    b.clone(),
                    vec![crate::i18n::tf("capture_from", &[("browser", b)])],
                )
            })
            .collect(),
    ) {
        crate::cli::interactive::menu::Step::Value(i) => i,
        _ => return,
    };
    let browser = browsers[b_idx].clone();

    // Network multi-select with an "All" shortcut. Plugin-backed networks
    // (threads) only appear while their plugin is enabled.
    let mut networks: Vec<&str> = vec![
        "instagram",
        "tiktok",
        "twitter",
        "vsco",
        // Facebook was missing here even though `domains_for_site` supports it,
        // so its cookies were unreachable from the wizard.
        "facebook",
    ];
    if crate::plugins::threads_enabled() {
        networks.push("threads");
    }
    let net_opts: Vec<(String, Vec<String>)> = {
        let mut v = vec![(
            crate::i18n::t("all_networks"),
            vec![crate::i18n::t("select_all")],
        )];
        v.extend(networks.iter().map(|s| {
            (
                crate::cli::interactive::theme::brand_site_label(s),
                vec![crate::i18n::tf("domain_colon", &[("domain", s)])],
            )
        }));
        v
    };
    let picked_idxs = match crate::cli::interactive::menu::pick_multi(
        &crate::i18n::t("config_cookie_capture_networks"),
        net_opts.clone(),
        &[],
    ) {
        crate::cli::interactive::menu::Step::Value(v) => v,
        _ => return,
    };
    let picked_raw: Vec<String> = picked_idxs
        .into_iter()
        .filter_map(|i| net_opts.get(i).map(|(l, _)| l.clone()))
        .collect();
    if picked_raw.is_empty() {
        notice(&[crate::i18n::t("no_networks_selected")]);
        return;
    }
    // Labels carry ANSI; map back to clean keys via brand_site_label output.
    let mut sites: Vec<String> = Vec::new();
    for picked in &picked_raw {
        if *picked == crate::i18n::t("all_networks") {
            sites.extend(networks.iter().map(|site| (*site).to_string()));
            continue;
        }
        for net in &networks {
            if crate::cli::interactive::theme::brand_site_label(net) == *picked {
                sites.push((*net).to_string());
                break;
            }
        }
    }
    sites.sort();
    sites.dedup();

    let suggested = format!("{}-{}", browser.to_lowercase(), sites.join("-"));
    let Some(name) = Text::new(&crate::i18n::t("profile_name"))
        .with_default(&suggested)
        .prompt()
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return;
    };

    let result = if browser.eq_ignore_ascii_case("firefox") {
        cookies::capture_firefox(&sites, &name)
    } else {
        cookies::capture_chromium(&browser, &sites, &name)
    };
    match result {
        Ok((path, count)) => notice(&[
            crate::i18n::tf(
                "cookies_captured_count",
                &[
                    ("count", &count.to_string()),
                    ("path", &path.display().to_string()),
                ],
            ),
            crate::i18n::t("cookie_files_grant_access_warning"),
        ]),
        Err(e) => notice(&[crate::i18n::tf("error_x", &[("e", &e.to_string())])]),
    }
}
