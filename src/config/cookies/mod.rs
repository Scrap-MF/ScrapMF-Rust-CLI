//! Stable cookie API over storage, format, session and browser adapters.
mod browser;
pub(super) mod chromium;
mod firefox;
mod keyring;
mod metadata;
mod models;
mod netscape;
mod profiles;
mod session;

pub use browser::*;
pub use chromium::{capture_chromium, is_flatpak_browser};
pub use keyring::{keyring_outside_namespace_for_doctor, resolve_dbus_address_for_doctor};
pub use metadata::{
    SourceMeta, auto_profile_name, capture_predates_browser, domains_for_site, has_cookies_for,
    instagram_account_for_channel, instagram_account_hint, instagram_account_hint_file,
    parse_source_metadata, profile_summary, source_metadata_line,
};
pub use models::StoredCookie;
pub use netscape::{parse_netscape, to_netscape, to_netscape_with_source};
pub use profiles::{
    AUTO_PROFILE_PREFIX, cookies_dir, delete_profile, list_profiles, load_profile, profile_path,
    save_profile,
};
pub use session::resolve_session;
pub(crate) use session::site_session;
