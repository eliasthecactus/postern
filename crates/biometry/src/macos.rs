use super::{Failure, Key};

unsafe extern "C" {
    fn postern_enclave_available() -> bool;
    fn postern_enclave_seal(
        label: *const u8,
        label_count: isize,
        secret: *const u8,
        secret_count: isize,
        guarded: bool,
        out: *mut u8,
        capacity: isize,
    ) -> i32;
    fn postern_enclave_open(
        label: *const u8,
        label_count: isize,
        sealed: *const u8,
        sealed_count: isize,
        reason: *const u8,
        reason_count: isize,
        out: *mut u8,
        capacity: isize,
    ) -> i32;
}

fn answer(code: i32) -> Result<usize, Failure> {
    match code {
        -2 => Err(Failure::Cancelled),
        -3 => Err(Failure::LockedOut),
        n => usize::try_from(n).map_err(|_| Failure::Refused),
    }
}

pub fn name() -> Option<&'static str> {
    // SAFETY: takes nothing and returns a plain value.
    unsafe { postern_enclave_available() }.then_some("Touch ID")
}

pub fn seal(label: &str, key: &Key) -> Result<Vec<u8>, Failure> {
    seal_with(label, key, true)
}

fn seal_with(label: &str, key: &Key, guarded: bool) -> Result<Vec<u8>, Failure> {
    let mut out = vec![0u8; 4096];
    // SAFETY: every pointer comes with the length of what it points to, and is not kept.
    let written = unsafe {
        postern_enclave_seal(
            label.as_ptr(),
            label.len().cast_signed(),
            key.as_ptr(),
            key.len().cast_signed(),
            guarded,
            out.as_mut_ptr(),
            out.len().cast_signed(),
        )
    };
    out.truncate(answer(written)?);
    Ok(out)
}

pub fn open(label: &str, sealed: &[u8], reason: &str) -> Result<Key, Failure> {
    let mut key = Key::default();
    // SAFETY: as above.
    let written = unsafe {
        postern_enclave_open(
            label.as_ptr(),
            label.len().cast_signed(),
            sealed.as_ptr(),
            sealed.len().cast_signed(),
            reason.as_ptr(),
            reason.len().cast_signed(),
            key.as_mut_ptr(),
            key.len().cast_signed(),
        )
    };
    if answer(written)? == key.len() { Ok(key) } else { Err(Failure::Refused) }
}

/// The enclave keeps nothing: its key is a part of the sealed text.
pub fn forget(_: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_key_opens_with_its_label_only() {
        let key = Key::new([7; 32]);
        // Build machines are virtual and may lack the chip.
        let Ok(sealed) = seal_with("vault-a", &key, false) else {
            assert!(name().is_none(), "Touch ID is there, so sealing has to work");
            return;
        };
        assert!(!sealed.windows(8).any(|w| w == &key[..8]));
        assert_eq!(open("vault-a", &sealed, "test").unwrap(), key);
        assert_eq!(open("vault-b", &sealed, "test"), Err(Failure::Refused));
        for at in [0, 1, 2, 40, sealed.len() - 1] {
            let mut damaged = sealed.clone();
            damaged[at] ^= 1;
            assert_eq!(open("vault-a", &damaged, "test"), Err(Failure::Refused), "byte {at}");
        }
        for length in [0, 1, 3, 60, sealed.len() - 1] {
            assert_eq!(open("vault-a", &sealed[..length], "test"), Err(Failure::Refused), "{length} bytes");
        }
    }

    #[test]
    fn sealing_for_a_finger_works_without_one() {
        if name().is_some() {
            assert!(seal("vault-a", &Key::new([7; 32])).is_ok());
        }
    }
}
