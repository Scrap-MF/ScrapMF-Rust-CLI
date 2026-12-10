/// One decrypted row. Values are credentials and must never be logged.
#[derive(Clone, Debug)]
pub struct StoredCookie {
    /// Raw Chromium-encrypted blob, only used during capture.
    pub encrypted_value: Vec<u8>,
    pub domain: String,
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    /// Unix seconds, zero for session cookies.
    pub expires: i64,
    pub name: String,
    pub value: String,
    pub http_only: bool,
}
