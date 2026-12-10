//! Stable cookie API over storage, format, session and browser adapters.
mod browser;
mod keyring;
mod models;
mod netscape;
mod profiles;
mod session;

pub use browser::*;
pub use keyring::{keyring_outside_namespace_for_doctor, resolve_dbus_address_for_doctor};
pub use models::StoredCookie;
pub use netscape::{parse_netscape, to_netscape, to_netscape_with_source};
pub use profiles::{
    AUTO_PROFILE_PREFIX, cookies_dir, delete_profile, list_profiles, load_profile, profile_path,
    save_profile,
};
pub use session::resolve_session;
