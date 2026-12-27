//! The engine behind Postern. It has no UI dependency, so every protocol can be tested headless.

mod agree;
pub mod api;
pub mod args;
pub mod clipboard;
pub mod error;
pub mod events;
pub mod import;
pub mod launch;
pub mod model;
pub mod net;
pub mod pam;
pub mod platform;
pub mod prompt;
pub mod secret;
pub mod session;
pub mod share;
pub mod state;
pub mod totp;
pub mod vault;

pub use clipboard::Clipboard;
pub use error::{Error, Result};
pub use events::{Emit, Out, Sink};
pub use session::{Input, OpenRequest, Session};
pub use state::Core;
