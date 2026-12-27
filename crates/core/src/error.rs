use serde::{Serialize, Serializer, ser::SerializeStruct};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Every failure the UI can see. `code` is stable and machine-readable, `message` is for people.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The vault is locked. Unlock it to continue.")]
    Locked,
    #[error("That password does not open this vault.")]
    WrongPassword,
    #[error("This is not a Postern vault, or the file is damaged: {0}")]
    BadVault(String),
    #[error("{0} was not found.")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("Cancelled.")]
    Cancelled,
    #[error("{0}")]
    Auth(String),
    #[error("{0}")]
    HostKey(String),
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Pam(String),
    #[error("{0}")]
    Protocol(String),
    #[error("{0}")]
    Import(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Internal(String),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Locked => "locked",
            Error::WrongPassword => "wrong-password",
            Error::BadVault(_) => "bad-vault",
            Error::NotFound(_) => "not-found",
            Error::Invalid(_) => "invalid",
            Error::Cancelled => "cancelled",
            Error::Auth(_) => "auth",
            Error::HostKey(_) => "host-key",
            Error::Network(_) => "network",
            Error::Pam(_) => "pam",
            Error::Protocol(_) => "protocol",
            Error::Import(_) => "import",
            Error::Io(_) => "io",
            Error::Internal(_) => "internal",
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Error::Invalid(message.into())
    }
}

impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Error", 2)?;
        out.serialize_field("code", self.code())?;
        out.serialize_field("message", &self.to_string())?;
        out.end()
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        // serde_json quotes offending values in some messages, so only the position is kept.
        Error::Invalid(format!("Malformed data at line {}, column {}.", e.line(), e.column()))
    }
}

impl From<russh::Error> for Error {
    fn from(e: russh::Error) -> Self {
        Error::Protocol(format!("SSH: {e}"))
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // `without_url` keeps query strings, which can carry identifiers, out of messages.
        let e = e.without_url();
        let mut text = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(inner) = source {
            text = format!("{text}: {inner}");
            source = inner.source();
        }
        Error::Network(text)
    }
}
