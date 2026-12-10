use std::ffi::OsString;

use crate::application::ScrapeRequest;

/// Backend argument adapter. Process execution remains in the shared executor.
/// Keep this intentionally small until a provider-independent event protocol exists.
pub trait Extractor {
    fn name(&self) -> &str;
    fn is_available(&self) -> bool;
    fn version(&self) -> anyhow::Result<String>;
    fn build_args(&self, req: &ScrapeRequest) -> anyhow::Result<Vec<OsString>>;
}
