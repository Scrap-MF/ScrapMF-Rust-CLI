use std::path::PathBuf;

/// A deliberate authentication choice. Inherit is resolved at execution time;
/// Anonymous never reads a browser or falls back to site credentials.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "source", content = "value", rename_all = "snake_case")]
pub enum SessionSelection {
    Inherit,
    Anonymous,
    Profile(String),
    File(PathBuf),
    Browser(String),
}
