#![allow(clippy::expect_used)]
use std::collections::HashSet;
use std::path::Path;

#[test]
fn literal_translation_calls_have_english_fallbacks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut keys = HashSet::new();
    for entry in std::fs::read_dir(root.join("src/locales/en"))
        .expect("locales")
        .flatten()
    {
        let raw = std::fs::read_to_string(entry.path()).expect("locale");
        let values: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&raw).expect("json");
        keys.extend(values.keys().cloned());
    }
    let mut pending = vec![root.join("src")];
    let mut missing = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).expect("sources").flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let raw = std::fs::read_to_string(&path).expect("source");
            let production = raw.split("#[cfg(test)]").next().expect("source");
            for call in ["i18n::t(", "i18n::tf("] {
                for suffix in production.split(call).skip(1) {
                    if let Some(literal) = suffix.trim_start().strip_prefix('"') {
                        let key = literal.split('"').next().expect("key");
                        if !keys.contains(key) {
                            missing.push(format!("{}: {key}", path.display()));
                        }
                    }
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing translations:\n{}",
        missing.join("\n")
    );
}
