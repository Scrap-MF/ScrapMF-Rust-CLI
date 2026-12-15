//! Shared provider selection for previews, preflight and execution.
use crate::ports::Extractor;
use crate::sites::registry::BackendKind;

pub fn provider_for_url(url: &str) -> Box<dyn Extractor> {
    provider_for_backend(backend_for_url(url))
}

pub(super) fn backend_for_url(url: &str) -> BackendKind {
    crate::sites::registry::find_by_url(url)
        .map(|site| site.backend)
        .unwrap_or(BackendKind::GalleryDl)
}

pub(super) fn provider_for_backend(backend: BackendKind) -> Box<dyn Extractor> {
    match backend {
        BackendKind::Threadstractor => Box::new(crate::providers::threadstractor::Threadstractor),
        BackendKind::Tikstractormf => Box::new(crate::providers::tikstractormf::Tikstractormf),
        BackendKind::GalleryDl => Box::new(crate::providers::gallery_dl::GalleryDl),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn routing_uses_the_actual_host() {
        for (url, name) in [
            ("https://www.tiktok.com/@person", "tikstractormf"),
            ("https://www.threads.net/@person", "threadstractormf"),
            ("https://m.tiktok.com/@person", "tikstractormf"),
            ("https://WWW.THREADS.COM/@person", "threadstractormf"),
            ("https://example.com/?site=tiktok.com", "gallery-dl"),
            ("https://tiktok.com.example.org/person", "gallery-dl"),
            ("https://threads.net@example.org/person", "gallery-dl"),
        ] {
            assert_eq!(super::provider_for_url(url).name(), name);
        }
    }
}
