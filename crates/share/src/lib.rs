//! What the Postern app and its server agree on.
//!
//! The server passes messages on and keeps them. It is not trusted with content, and not with the question
//! who belongs to a shared vault: every change of the member list is signed, and app and server judge it by
//! the same code in [`roster`].

pub mod crypto;
pub mod roster;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crypto::{Identity, Key};
pub use roster::{Entry, Invite, Member, Op, Person, Role, Roster, Rotation, Signed, Without};

/// Apps and servers with another number do not understand each other.
pub const PROTOCOL: u32 = 1;
/// The encrypted content of one entry, in characters.
pub const MAX_BLOB: usize = 512 * 1024;
pub const MAX_ITEMS: usize = 20_000;
pub const PAGE: usize = 200;
pub const FEW: usize = 8;
/// The longest text that still fits into [`MAX_BLOB`], in bytes.
pub const MAX_TEXT: usize = MAX_BLOB / 4 * 3 - 64;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("The data is malformed.")]
    Malformed,
    #[error("A signature is wrong.")]
    Signature,
    #[error("The data cannot be decrypted.")]
    Decrypt,
    /// Someone else was faster. Look at the news and try again.
    #[error("The member list has changed in the meantime.")]
    Outdated,
    #[error("{0}")]
    Refused(&'static str),
}

/// One encrypted entry, folder or credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    /// Counts up by one with every change.
    pub version: u64,
    pub epoch: u32,
    pub by: String,
    /// Always later than the version before, whatever the clock says.
    pub at: i64,
    pub blob: String,
    pub sig: String,
}

impl Item {
    fn context(space: &str, id: &str, version: u64, epoch: u32) -> String {
        format!("{space}/{id}/{version}/{epoch}")
    }

    /// Encrypts and signs. `plain` says itself whether the entry was deleted, so the server cannot tell.
    #[expect(clippy::too_many_arguments, reason = "each one is a part of what gets signed")]
    pub fn seal(
        me: &Identity,
        key: &Key,
        space: &str,
        epoch: u32,
        id: &str,
        version: u64,
        at: i64,
        plain: &[u8],
    ) -> Self {
        let blob = crypto::seal(key, plain, &Self::context(space, id, version, epoch));
        let mut item = Self { id: id.into(), version, epoch, by: me.id(), at, blob, sig: String::new() };
        item.sig = item.with_parts(space, |parts| me.sign("item", parts));
        item
    }

    fn with_parts<T>(&self, space: &str, f: impl FnOnce(&[&str]) -> T) -> T {
        let (version, epoch, at) = (self.version.to_string(), self.epoch.to_string(), self.at.to_string());
        f(&[space, &self.id, &version, &epoch, &at, &crypto::hash(self.blob.as_bytes())])
    }

    pub fn verify(&self, space: &str) -> Result<()> {
        self.with_parts(space, |parts| crypto::verify(&self.by, &self.sig, "item", parts))
    }

    pub fn open(&self, key: &Key, space: &str) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        crypto::open(key, &self.blob, &Self::context(space, &self.id, self.version, self.epoch))
    }
}

/// Someone with an invite who waits for an owner to say yes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub person: Person,
    pub invite: String,
    pub at: i64,
    /// Made with the invite, so only someone who has it can ask.
    pub sig: String,
}

impl Request {
    pub fn new(space: &str, invite: &Identity, person: Person, at: i64) -> Self {
        let mut request = Self { person, invite: invite.id(), at, sig: String::new() };
        request.sig = request.with_parts(space, |parts| invite.sign("request", parts));
        request
    }

    fn with_parts<T>(&self, space: &str, f: impl FnOnce(&[&str]) -> T) -> T {
        f(&[space, &self.person.id, &self.person.lock, &self.person.name, &self.at.to_string()])
    }

    pub fn verify(&self, space: &str) -> Result<()> {
        self.person.verify(space)?;
        self.with_parts(space, |parts| crypto::verify(&self.invite, &self.sig, "request", parts))
    }
}

/// What the app asks. The number comes back with the answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Call {
    pub n: u64,
    #[serde(flatten)]
    pub ask: Ask,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Ask {
    /// Starts a shared vault. The key is the one that the server printed at its first start.
    Create {
        space: String,
        server_key: String,
        first: Signed,
    },
    /// Proves who is there, as a member or with an invite. `sig` covers the greeting of this connection.
    Enter {
        space: String,
        id: String,
        sig: String,
    },
    /// Entries of the member list from the given number on.
    Log {
        from: u64,
    },
    Append {
        entry: Signed,
    },
    /// Everything that was stored after the given position.
    Items {
        after: u64,
    },
    /// These entries again, at most [`FEW`] at once.
    Get {
        ids: Vec<String>,
    },
    /// Stores a change to version `item.version - 1`.
    Put {
        item: Item,
    },
    Request {
        request: Request,
    },
    Requests {},
    Refuse {
        id: String,
    },
}

/// The answer to [`Ask::Enter`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entered {
    pub standing: Standing,
    /// Another one after every start of the server. Its data may be a restored backup then.
    pub run: String,
    /// The length of the member list and the hash of its last entry.
    pub next: u64,
    pub head: String,
}

/// How someone who entered is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Standing {
    Member,
    /// May read the member list, to join or to ask.
    Invited,
    /// Asked, and nobody has answered yet.
    Waiting,
    /// Was a member. May still read the member list, up to the entry that says so.
    Former,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Say {
    Hello {
        protocol: u32,
        version: String,
        nonce: String,
    },
    Answer {
        n: u64,
        ok: Value,
    },
    Refusal {
        n: u64,
        error: Refusal,
    },
    /// Something is new. What it is can be asked.
    News {
        news: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Refusal {
    pub code: Code,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Code {
    /// The entry or the member list changed in the meantime.
    Outdated,
    /// This person, invite or shared vault is not known here.
    Unknown,
    Refused,
    /// The server itself has a problem.
    Internal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Items {
    pub items: Vec<Item>,
    pub seq: u64,
    pub more: bool,
}

/// What an invite code contains.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    /// The address of the server.
    #[serde(rename = "u")]
    pub server: String,
    /// The fingerprint of its certificate, if no authority vouches for it.
    #[serde(rename = "f", default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    #[serde(rename = "s")]
    pub space: String,
    /// The person who created the shared vault. All trust in the member list starts here.
    #[serde(rename = "o")]
    pub root: String,
    /// The seed of the invite.
    #[serde(rename = "k")]
    pub seed: String,
    /// The name of the shared vault, to show before joining.
    #[serde(rename = "n")]
    pub name: String,
}

const TICKET: &str = "postern-invite-1.";

impl Ticket {
    pub fn write(&self) -> String {
        format!("{TICKET}{}", crypto::encode(serde_json::to_vec(self).expect("a ticket is plain data")))
    }

    /// Reads a code the way it arrives from a chat or a mail, with spaces and line breaks in it.
    pub fn read(text: &str) -> Result<Self> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let raw = crypto::decode(text.strip_prefix(TICKET).ok_or(Error::Malformed)?)?;
        serde_json::from_slice(&raw).map_err(|_| Error::Malformed)
    }
}
