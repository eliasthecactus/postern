//! Keys of people and of shared vaults.
//!
//! A person (and an invite) has one random seed. Two keys come from it: Ed25519 for signatures, whose
//! public half is also the person's id, and X25519 for receiving keys. A shared vault has a random key per
//! epoch, and a new epoch begins whenever someone loses access. Content is encrypted with XChaCha20-Poly1305.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::{Error, Result};

pub type Key = Zeroizing<[u8; 32]>;

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).expect("the system has randomness");
    out
}

pub fn random_key() -> Key {
    Zeroizing::new(random())
}

pub fn encode(bytes: impl AsRef<[u8]>) -> String {
    B64.encode(bytes)
}

pub fn decode(text: &str) -> Result<Vec<u8>> {
    B64.decode(text).map_err(|_| Error::Malformed)
}

pub fn decode_key(text: &str) -> Result<[u8; 32]> {
    decode(text)?.try_into().map_err(|_| Error::Malformed)
}

pub fn hash(bytes: &[u8]) -> String {
    encode(Sha256::digest(bytes))
}

fn derive(secret: &[u8], salt: &[u8], label: &str) -> Key {
    let mut out = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(Some(salt), secret).expand(label.as_bytes(), out.as_mut()).expect("32 bytes are allowed");
    out
}

/// The keys of a person or of an invite.
pub struct Identity {
    seed: Key,
    sign: SigningKey,
    receive: StaticSecret,
}

impl Identity {
    pub fn generate() -> Self {
        Self::from_seed(random_key())
    }

    pub fn from_seed(seed: Key) -> Self {
        let sign = SigningKey::from_bytes(&derive(&*seed, b"postern-share/1", "sign"));
        let receive = StaticSecret::from(*derive(&*seed, b"postern-share/1", "receive"));
        Self { seed, sign, receive }
    }

    pub fn parse(seed: &str) -> Result<Self> {
        Ok(Self::from_seed(Zeroizing::new(decode_key(seed)?)))
    }

    pub fn seed(&self) -> Zeroizing<String> {
        Zeroizing::new(encode(*self.seed))
    }

    pub fn id(&self) -> String {
        encode(self.sign.verifying_key().as_bytes())
    }

    /// The public key that others encrypt keys to.
    pub fn lock(&self) -> String {
        encode(PublicKey::from(&self.receive).as_bytes())
    }

    pub fn sign(&self, what: &str, parts: &[&str]) -> String {
        encode(self.sign.sign(&statement(what, parts)).to_bytes())
    }

    /// Opens a key that [`wrap`] encrypted to this identity.
    pub fn unwrap(&self, wrapped: &str, context: &str) -> Result<Key> {
        let raw = decode(wrapped)?;
        let (sender, sealed) = raw.split_at_checked(32).ok_or(Error::Malformed)?;
        let sender: [u8; 32] = sender.try_into().unwrap();
        let shared = self.receive.diffie_hellman(&PublicKey::from(sender));
        if !shared.was_contributory() {
            return Err(Error::Malformed);
        }
        let key = wrapping_key(shared.as_bytes(), &sender, &decode_key(&self.lock())?);
        let plain = Zeroizing::new(open_raw(&key, sealed, context)?);
        plain.as_slice().try_into().map(Zeroizing::new).map_err(|_| Error::Malformed)
    }
}

/// Every signature says what it is for, and the lengths keep parts from running into each other.
fn statement(what: &str, parts: &[&str]) -> Vec<u8> {
    let mut out = format!("postern-share/1/{what}").into_bytes();
    for part in parts {
        out.extend((part.len() as u64).to_be_bytes());
        out.extend(part.as_bytes());
    }
    out
}

pub fn verify(id: &str, signature: &str, what: &str, parts: &[&str]) -> Result<()> {
    let key = VerifyingKey::from_bytes(&decode_key(id)?).map_err(|_| Error::Signature)?;
    let signature = Signature::from_slice(&decode(signature)?).map_err(|_| Error::Signature)?;
    key.verify_strict(&statement(what, parts), &signature).map_err(|_| Error::Signature)
}

fn wrapping_key(shared: &[u8], sender: &[u8; 32], receiver: &[u8; 32]) -> Key {
    derive(shared, &[sender.as_slice(), receiver].concat(), "postern-share/1/wrap")
}

/// Encrypts a key to someone's public key. The context ties it to one vault, epoch and receiver.
pub fn wrap(key: &Key, lock: &str, context: &str) -> Result<String> {
    let receiver = decode_key(lock)?;
    let once = StaticSecret::from(random::<32>());
    let sender = PublicKey::from(&once).to_bytes();
    let shared = once.diffie_hellman(&PublicKey::from(receiver));
    if !shared.was_contributory() {
        return Err(Error::Malformed);
    }
    let sealed = seal_raw(&wrapping_key(shared.as_bytes(), &sender, &receiver), &**key, context);
    Ok(encode([sender.as_slice(), &sealed].concat()))
}

fn seal_raw(key: &Key, plain: &[u8], context: &str) -> Vec<u8> {
    let nonce = random::<24>();
    let payload = Payload { msg: plain, aad: context.as_bytes() };
    let sealed = XChaCha20Poly1305::new((&**key).into()).encrypt(&XNonce::from(nonce), payload);
    [nonce.as_slice(), &sealed.expect("encryption in memory works")].concat()
}

fn open_raw(key: &Key, sealed: &[u8], context: &str) -> Result<Vec<u8>> {
    let (nonce, data) = sealed.split_at_checked(24).ok_or(Error::Malformed)?;
    let nonce: [u8; 24] = nonce.try_into().unwrap();
    let payload = Payload { msg: data, aad: context.as_bytes() };
    XChaCha20Poly1305::new((&**key).into()).decrypt(&XNonce::from(nonce), payload).map_err(|_| Error::Decrypt)
}

pub fn seal(key: &Key, plain: &[u8], context: &str) -> String {
    encode(seal_raw(key, plain, context))
}

pub fn open(key: &Key, sealed: &str, context: &str) -> Result<Zeroizing<Vec<u8>>> {
    open_raw(key, &decode(sealed)?, context).map(Zeroizing::new)
}

/// The fingerprint of a certificate: `SHA256:` and colon-separated hex, as certificate viewers print it.
pub fn fingerprint(der: &[u8]) -> String {
    let hex: Vec<String> = Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect();
    format!("SHA256:{}", hex.join(":"))
}

/// Sixteen digits that two people can compare to be sure they mean the same person. With much fewer, someone
/// could try keys until the digits are the same.
pub fn code(id: &str) -> String {
    let digest = Sha256::digest(statement("code", &[id]));
    let number = u64::from_be_bytes(digest[..8].try_into().unwrap()) % 10_000_000_000_000_000;
    let digits = format!("{number:016}");
    [0, 4, 8, 12].map(|i| &digits[i..i + 4]).join(" ")
}

/// Whether a public key can receive anything. A few special ones give the same secret for everybody, and
/// encrypting to them fails.
pub fn check_lock(lock: &str) -> Result<()> {
    let shared = StaticSecret::from([1; 32]).diffie_hellman(&PublicKey::from(decode_key(lock)?));
    if shared.was_contributory() { Ok(()) } else { Err(Error::Malformed) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_reach_only_their_receiver() {
        let (anna, ben) = (Identity::generate(), Identity::generate());
        let key = random_key();
        let wrapped = wrap(&key, &anna.lock(), "vault/1/anna").unwrap();
        assert_eq!(*anna.unwrap(&wrapped, "vault/1/anna").unwrap(), *key);
        assert!(matches!(ben.unwrap(&wrapped, "vault/1/anna"), Err(Error::Decrypt)));
        assert!(matches!(anna.unwrap(&wrapped, "vault/2/anna"), Err(Error::Decrypt)));
        // The point zero would make the shared secret the same for everyone.
        assert!(wrap(&key, &encode([0u8; 32]), "").is_err());
        assert!(anna.unwrap(&encode([0u8; 90]), "").is_err());
        assert!(anna.unwrap("", "").is_err());
    }

    #[test]
    fn signatures_are_bound_to_their_purpose_and_parts() {
        let anna = Identity::parse(&Identity::generate().seed()).unwrap();
        let signature = anna.sign("log", &["ab", "c"]);
        verify(&anna.id(), &signature, "log", &["ab", "c"]).unwrap();
        for (what, parts) in [("item", ["ab", "c"]), ("log", ["a", "bc"]), ("log", ["ab", "d"])] {
            assert!(matches!(verify(&anna.id(), &signature, what, &parts), Err(Error::Signature)));
        }
        assert!(verify(&Identity::generate().id(), &signature, "log", &["ab", "c"]).is_err());
        // The neutral element as a public key would accept almost any signature.
        let mut neutral = [0u8; 32];
        neutral[0] = 1;
        let forged = [neutral, [0; 32]].concat();
        assert!(verify(&encode(neutral), &encode(forged), "log", &[]).is_err());
    }

    #[test]
    fn content_opens_only_in_its_place() {
        let key = random_key();
        let sealed = seal(&key, b"secret", "vault/item/1");
        assert_eq!(open(&key, &sealed, "vault/item/1").unwrap().as_slice(), b"secret");
        assert!(open(&key, &sealed, "vault/item/2").is_err());
        assert!(open(&random_key(), &sealed, "vault/item/1").is_err());
    }

    #[test]
    fn codes_are_sixteen_digits() {
        let code = code(&Identity::generate().id());
        assert!(code.len() == 19 && code.chars().all(|c| c.is_ascii_digit() || c == ' '), "{code}");
    }
}
