pub mod browser;
pub mod gallery_dl;
pub mod threadstractor;
pub mod tikstractormf;

pub use crate::application::ScrapeRequest;
/// Compatibility name; the contract belongs to application ports.
pub use crate::ports::Extractor as Provider;
