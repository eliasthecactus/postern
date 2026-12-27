//! Key derivation and authenticated encryption for the vault file.
//!
//! Argon2id turns the master password into a key-encryption key. That key wraps a random data key,
//! and the data key encrypts the document. Both layers use XChaCha20-Poly1305, whose 24-byte nonces
//! are safe to pick at random. The header is bound to each layer as associated data.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

pub type Key = Zeroizing<[u8; 32]>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kdf {
    pub algorithm: String,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
    pub salt: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sealed {
    pub nonce: String,
    pub data: String,
}

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|e| Error::Internal(format!("No system randomness: {e}")))?;
    Ok(out)
}

pub fn random_key() -> Result<Key> {
    Ok(Zeroizing::new(random::<32>()?))
}

impl Kdf {
    /// OWASP recommends at least 19 MiB with two passes. This uses 128 MiB with three.
    pub fn generate() -> Result<Self> {
        Self::with_cost(128 * 1024, 3, 4)
    }

    pub fn with_cost(memory_kib: u32, iterations: u32, parallelism: u32) -> Result<Self> {
        Ok(Self {
            algorithm: "argon2id".into(),
            memory_kib,
            iterations,
            parallelism,
            salt: B64.encode(random::<16>()?),
        })
    }

    pub fn derive(&self, password: &str) -> Result<Key> {
        if self.algorithm != "argon2id" {
            return Err(Error::BadVault(format!("unknown key derivation {:?}", self.algorithm)));
        }
        // Limits keep a hostile file from exhausting memory or hanging the app.
        if self.memory_kib > 2 * 1024 * 1024 || self.iterations > 64 || self.parallelism > 64 {
            return Err(Error::BadVault("key derivation cost is out of range".into()));
        }
        let salt = decode(&self.salt)?;
        let params = Params::new(self.memory_kib, self.iterations, self.parallelism, Some(32))
            .map_err(|e| Error::BadVault(e.to_string()))?;
        let mut key = Zeroizing::new([0u8; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &salt, key.as_mut())
            .map_err(|e| Error::BadVault(e.to_string()))?;
        Ok(key)
    }
}

pub fn seal(key: &Key, plain: &[u8], aad: &[u8]) -> Result<Sealed> {
    let raw = seal_raw(key, plain, aad)?;
    let (nonce, data) = raw.split_at(24);
    Ok(Sealed { nonce: B64.encode(nonce), data: B64.encode(data) })
}

/// The nonce, and right after it the data.
pub fn seal_raw(key: &Key, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<24>()?;
    let data = XChaCha20Poly1305::new((&**key).into())
        .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad })
        .map_err(|_| Error::Internal("Encryption failed.".into()))?;
    Ok([nonce.as_slice(), &data].concat())
}

pub fn open_raw(key: &Key, raw: &[u8], aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let (nonce, data) = raw.split_first_chunk::<24>()?;
    let plain = XChaCha20Poly1305::new((&**key).into()).decrypt(&XNonce::from(*nonce), Payload { msg: data, aad });
    plain.ok().map(Zeroizing::new)
}

/// `None` means the key is wrong or the data was changed; the two cannot be told apart.
pub fn open(key: &Key, sealed: &Sealed, aad: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let nonce: [u8; 24] = decode(&sealed.nonce)?.try_into().map_err(|_| Error::BadVault("bad nonce length".into()))?;
    let data = decode(&sealed.data)?;
    Ok(XChaCha20Poly1305::new((&**key).into())
        .decrypt(&XNonce::from(nonce), Payload { msg: &data, aad })
        .ok()
        .map(Zeroizing::new))
}

fn decode(text: &str) -> Result<Vec<u8>> {
    B64.decode(text).map_err(|_| Error::BadVault("invalid base64".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tamper_detection() {
        let key = random_key().unwrap();
        let sealed = seal(&key, b"attack at dawn", b"header").unwrap();
        assert_eq!(open(&key, &sealed, b"header").unwrap().unwrap().as_slice(), b"attack at dawn");
        assert!(open(&key, &sealed, b"other").unwrap().is_none());
        assert!(open(&random_key().unwrap(), &sealed, b"header").unwrap().is_none());
        let mut raw = B64.decode(&sealed.data).unwrap();
        raw[0] ^= 1;
        let bent = Sealed { data: B64.encode(raw), ..sealed };
        assert!(open(&key, &bent, b"header").unwrap().is_none());
    }

    #[test]
    fn nonces_are_unique() {
        let key = random_key().unwrap();
        let a = seal(&key, b"x", b"").unwrap();
        let b = seal(&key, b"x", b"").unwrap();
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.data, b.data);
    }

    #[test]
    fn absurd_kdf_costs_are_rejected() {
        let kdf = Kdf { memory_kib: u32::MAX, ..Kdf::with_cost(8, 1, 1).unwrap() };
        assert!(matches!(kdf.derive("x"), Err(Error::BadVault(_))));
    }
}
