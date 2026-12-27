//! Windows Hello holds a key pair per label and signs with it once the person has proven who they are. The
//! signature over the same bytes is always the same, so a key can be made of it. It never leaves this module.

use std::time::Duration;

use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use sha2::{Digest, Sha256};
use windows::{
    Security::{
        Credentials::{
            KeyCredential, KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialRetrievalResult,
            KeyCredentialStatus,
        },
        Cryptography::CryptographicBuffer,
    },
    Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow},
    core::{Array, HSTRING, w},
};
use zeroize::Zeroizing;

use super::{Failure, Key};

const VERSION: u8 = 1;
const CHALLENGE: usize = 32;
const NONCE: usize = 24;

fn refused<E>(_: E) -> Failure {
    Failure::Refused
}

fn account(label: &str) -> HSTRING {
    format!("Postern {label}").into()
}

fn granted(status: KeyCredentialStatus) -> Result<(), Failure> {
    match status {
        KeyCredentialStatus::Success => Ok(()),
        KeyCredentialStatus::UserCanceled | KeyCredentialStatus::UserPrefersPassword => Err(Failure::Cancelled),
        KeyCredentialStatus::SecurityDeviceLocked => Err(Failure::LockedOut),
        _ => Err(Failure::Refused),
    }
}

fn credential(found: windows::core::Result<KeyCredentialRetrievalResult>) -> Result<KeyCredential, Failure> {
    let found = found.map_err(refused)?;
    granted(found.Status().map_err(refused)?)?;
    found.Credential().map_err(refused)
}

/// The dialog belongs to another process and often opens behind the window that asked for it.
fn bring_dialog_forward() {
    std::thread::spawn(|| {
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(200));
            // SAFETY: both take plain values, and a window that is gone by then is only not found.
            unsafe {
                if let Ok(window) = FindWindowW(w!("Credential Dialog Xaml Host"), None) {
                    let _ = SetForegroundWindow(window);
                    return;
                }
            }
        }
    });
}

fn wrapping(credential: &KeyCredential, challenge: &[u8], label: &str) -> Result<Key, Failure> {
    let buffer = CryptographicBuffer::CreateFromByteArray(challenge).map_err(refused)?;
    bring_dialog_forward();
    let signed = credential.RequestSignAsync(&buffer).and_then(|s| s.join()).map_err(refused)?;
    granted(signed.Status().map_err(refused)?)?;
    let mut signature = Array::<u8>::new();
    CryptographicBuffer::CopyToByteArray(&signed.Result().map_err(refused)?, &mut signature).map_err(refused)?;
    let signature = Zeroizing::new(signature.to_vec());
    if signature.len() < 64 {
        return Err(Failure::Refused);
    }
    // The signature has far more entropy than the key needs, so one pass over it is enough.
    let mut hash = Sha256::new();
    hash.update(b"postern|hello|1|");
    hash.update((label.len() as u64).to_le_bytes());
    hash.update(label.as_bytes());
    hash.update(challenge);
    hash.update(&*signature);
    Ok(Zeroizing::new(hash.finalize().into()))
}

pub fn name() -> Option<&'static str> {
    let supported = KeyCredentialManager::IsSupportedAsync().and_then(|s| s.join());
    supported.unwrap_or(false).then_some("Windows Hello")
}

pub fn seal(label: &str, key: &Key) -> Result<Vec<u8>, Failure> {
    let mut random = [0u8; CHALLENGE + NONCE];
    getrandom::fill(&mut random).map_err(refused)?;
    let (challenge, nonce) = random.split_at(CHALLENGE);
    bring_dialog_forward();
    let made = KeyCredentialManager::RequestCreateAsync(&account(label), KeyCredentialCreationOption::ReplaceExisting)
        .and_then(|m| m.join());
    let wrapping = wrapping(&credential(made)?, challenge, label)?;
    let nonce: [u8; NONCE] = nonce.try_into().map_err(refused)?;
    let sealed = XChaCha20Poly1305::new((&*wrapping).into())
        .encrypt(&XNonce::from(nonce), Payload { msg: key.as_ref(), aad: label.as_bytes() })
        .map_err(refused)?;
    Ok([&[VERSION][..], &random, &sealed].concat())
}

pub fn open(label: &str, sealed: &[u8], _reason: &str) -> Result<Key, Failure> {
    let (Some((&VERSION, rest)), true) = (sealed.split_first(), sealed.len() > 1 + CHALLENGE + NONCE) else {
        return Err(Failure::Refused);
    };
    let (challenge, rest) = rest.split_at(CHALLENGE);
    let (nonce, sealed) = rest.split_at(NONCE);
    let found = KeyCredentialManager::OpenAsync(&account(label)).and_then(|f| f.join());
    let wrapping = wrapping(&credential(found)?, challenge, label)?;
    let nonce: [u8; NONCE] = nonce.try_into().map_err(refused)?;
    let plain = XChaCha20Poly1305::new((&*wrapping).into())
        .decrypt(&XNonce::from(nonce), Payload { msg: sealed, aad: label.as_bytes() })
        .map(Zeroizing::new)
        .map_err(refused)?;
    plain.as_slice().try_into().map(Zeroizing::new).map_err(refused)
}

pub fn forget(label: &str) {
    let _ = KeyCredentialManager::DeleteAsync(&account(label)).and_then(|d| d.join());
}
