//! Shared provider selection for previews, preflight and execution.
use crate::ports::Extractor;

pub fn provider_for_url(url: &str) -> Box<dyn Extractor> {
    match crate::sites::registry::find_by_url(url).map(|site| site.id) {
        Some("threads") => Box::new(crate::providers::threadstractor::Threadstractor),
        Some("tiktok") => Box::new(crate::providers::tikstractormf::Tikstractormf),
        _ => Box::new(crate::providers::gallery_dl::GalleryDl),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn routing_uses_the_actual_host() {
        for (url, name) in [
            ("https://www.tiktok.com/@person", "tikstractormf"),
            ("https://www.threads.net/@person", "threadstractormf"),
            ("https://example.com/?site=tiktok.com", "gallery-dl"),
            ("https://tiktok.com.example.org/person", "gallery-dl"),
        ] {
            assert_eq!(super::provider_for_url(url).name(), name);
        }
    }
}
