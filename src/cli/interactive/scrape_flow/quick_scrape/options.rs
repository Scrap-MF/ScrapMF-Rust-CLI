use crate::cli::interactive::menu::Step;

pub(super) fn site_options_with_fallbacks(fallbacks: &[&str]) -> Vec<String> {
    let mut opts: Vec<String> = Vec::new();
    if let Some(dir) = crate::config::sites_dir()
        && let Ok(rd) = std::fs::read_dir(&dir)
    {
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "toml")
                && let Some(stem) = e.path().file_stem().and_then(|n| n.to_str())
            {
                opts.push(stem.to_string());
            }
        }
    }
    // Ensure registry sites appear even without a file yet (e.g. threads before install)
    for spec in crate::sites::registry::all_specs() {
        if !opts.iter().any(|s| s == spec.id) {
            opts.push(spec.id.to_string());
        }
    }
    for fb in fallbacks {
        if !opts.iter().any(|s| s == fb) {
            opts.push((*fb).to_string());
        }
    }
    // Plugin gating: sites backed by an optional provider only appear when
    // the plugin is installed and enabled (threads → threadstractormf,
    // tiktok → tikstractormf).
    if !crate::plugins::threads_enabled() {
        opts.retain(|s| s != "threads");
    }
    if !crate::plugins::tiktok_enabled() {
        opts.retain(|s| s != "tiktok");
    }
    opts.sort();
    opts
}

/// Normalise what the user typed for a username: trim surrounding whitespace
/// and nothing else.
///
/// A leading `@` is deliberately kept. It is stripped later, where the value is
/// turned into a URL, and stripping it here made the text change under the user
/// when a question was revisited — and reduced a lone `@` to an empty string,
/// which the caller could not tell apart from no answer at all.
pub(crate) fn username_prompt_value(raw: &str) -> String {
    raw.trim().to_string()
}

/// Ask for the account to scrape. Returns `None` when the user steps back, in
/// which case the caller shows the previous question again; `initial` carries
/// whatever was typed before so only the wrong part has to be corrected.
pub(super) fn username_prompt(site: &str, initial: &str) -> Option<String> {
    let prompt = if site == "facebook" {
        "Profile ID or URL (e.g. 123..., https://www.facebook.com/profile.php?id=...):"
    } else if site == "instagram" {
        "Username or ID (without @):"
    } else {
        "Username (without @):"
    };
    match crate::cli::interactive::menu::input_text_back(
        &crate::i18n::tf("download_content_site", &[("site", site)]),
        prompt,
        "someuser",
        "",
        initial,
    ) {
        Step::Value(v) => Some(username_prompt_value(&v)),
        Step::Back | Step::Cancel => None,
    }
}
