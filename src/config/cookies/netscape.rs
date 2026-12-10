//! Portable Netscape serialization. No filesystem, browser or keyring access.
use super::{StoredCookie, source_metadata_line};

const HEADER: &str = "# Netscape HTTP Cookie File\n# This is a generated file! Do not edit.\n\n";

fn line(cookie: &StoredCookie) -> String {
    format!(
        "{}{}\t{}\t{}\t{}\t{}\t{}\t{}",
        if cookie.http_only { "#HttpOnly_" } else { "" },
        cookie.domain,
        if cookie.include_subdomains {
            "TRUE"
        } else {
            "FALSE"
        },
        cookie.path,
        if cookie.secure { "TRUE" } else { "FALSE" },
        cookie.expires,
        cookie.name,
        cookie.value
    )
}

/// Tolerates comments and malformed rows, but never accepts an empty session.
pub fn parse_netscape(content: &str) -> Result<Vec<StoredCookie>, String> {
    let mut out = Vec::new();
    for raw in content.lines() {
        let raw = raw.trim_end_matches('\r');
        let (http_only, raw) = match raw.strip_prefix("#HttpOnly_") {
            Some(rest) => (true, rest),
            None => (false, raw),
        };
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = raw.split('\t').collect();
        if fields.len() != 7 || fields[5].is_empty() {
            continue;
        }
        let Ok(expires) = fields[4].trim().parse() else {
            continue;
        };
        out.push(StoredCookie {
            encrypted_value: Vec::new(),
            domain: fields[0].into(),
            include_subdomains: fields[1] == "TRUE",
            path: fields[2].into(),
            secure: fields[3] == "TRUE",
            expires,
            name: fields[5].into(),
            value: fields[6].into(),
            http_only,
        });
    }
    if out.is_empty() {
        Err("no valid cookie lines found — expected Netscape format \
            (7 tab-separated fields per line, header '# Netscape HTTP Cookie File')"
            .into())
    } else {
        Ok(out)
    }
}

pub fn to_netscape(cookies: &[StoredCookie]) -> String {
    serialize(cookies, "")
}

/// Metadata follows the mandatory Netscape header, for MozillaCookieJar.
pub fn to_netscape_with_source(
    cookies: &[StoredCookie],
    browser: &str,
    networks: &[String],
) -> String {
    serialize(cookies, &source_metadata_line(browser, networks))
}

fn serialize(cookies: &[StoredCookie], metadata: &str) -> String {
    let mut output = String::from(HEADER);
    output.push_str(metadata);
    for cookie in cookies {
        output.push_str(&line(cookie));
        output.push('\n');
    }
    output
}
