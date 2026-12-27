//! Keeps a key so that only the computer's own check of a person gives it back: Touch ID or Windows Hello.
//!
//! On both systems a chip does the work. What [`seal`] returns is useless on another computer, and useless on this
//! one without the person, so it can lie in an ordinary file. Linux has nothing like it.

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;
#[cfg(not(any(target_os = "macos", windows)))]
#[path = "none.rs"]
mod system;

use zeroize::Zeroizing;

pub type Key = Zeroizing<[u8; 32]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The person closed the dialog.
    Cancelled,
    /// Too many wrong tries. The system wants its own password first.
    LockedOut,
    /// The key does not open any more, for example because a fingerprint was added.
    Refused,
}

/// What the system calls it, when it is there and set up.
pub fn name() -> Option<&'static str> {
    system::name()
}

/// `label` says what the key is for. The same one is needed to open it.
pub fn seal(label: &str, key: &Key) -> Result<Vec<u8>, Failure> {
    system::seal(label, key)
}

/// Asks the person and blocks until they answer.
pub fn open(label: &str, sealed: &[u8], reason: &str) -> Result<Key, Failure> {
    system::open(label, sealed, reason)
}

/// Removes what the system keeps for this label.
pub fn forget(label: &str) {
    system::forget(label);
}
