//! Site-aware content rules; callers supply labels, never terminal input.
use crate::domain::content::ContentKind;

pub fn content_options(site: &str) -> Vec<&'static str> {
    match crate::sites::registry::find_by_id(site) {
        Some(spec) => spec
            .content_kinds
            .iter()
            .copied()
            .filter(|kind| {
                site != "tiktok" || *kind != "Stories" || crate::plugins::tiktok_enabled()
            })
            .collect(),
        None => vec!["All", "Posts"],
    }
}

pub fn resolve_kinds(site: &str, picked: &[String]) -> Vec<ContentKind> {
    if picked.iter().any(|label| label == "All") {
        content_options(site)
            .iter()
            .filter_map(|label| ContentKind::from_label(label))
            .collect()
    } else {
        picked
            .iter()
            .filter_map(|label| ContentKind::from_label(label))
            .collect()
    }
}

pub fn build_tagged_urls(site: &str, username: &str) -> Vec<(ContentKind, String)> {
    if let Some(spec) = crate::sites::registry::find_by_id(site) {
        let urls: Vec<_> = spec
            .url_templates
            .iter()
            .filter(|(kind, _)| {
                site != "tiktok" || *kind != "Stories" || crate::plugins::tiktok_enabled()
            })
            .map(|(kind, template)| {
                (
                    ContentKind::from_label(kind).unwrap_or(ContentKind::Posts),
                    template.replace("{username}", username),
                )
            })
            .collect();
        if !urls.is_empty() {
            return urls;
        }
    }
    vec![(
        ContentKind::Posts,
        format!("https://www.{site}.com/{username}/"),
    )]
}

pub fn select_urls(
    tagged: &[(ContentKind, String)],
    kinds: &[ContentKind],
) -> Option<(String, Vec<String>)> {
    let mut seen = std::collections::HashSet::new();
    let mut chosen = tagged
        .iter()
        .filter(|(kind, url)| kinds.contains(kind) && seen.insert(url.clone()))
        .map(|(_, url)| url.clone());
    Some((chosen.next()?, chosen.collect()))
}
