//! Backend-independent concepts. No terminal, config loader or process access.
pub mod content;
pub mod session;
pub use session::SessionSelection;
