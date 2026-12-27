use super::{Failure, Key};

pub fn name() -> Option<&'static str> {
    None
}

pub fn seal(_: &str, _: &Key) -> Result<Vec<u8>, Failure> {
    Err(Failure::Refused)
}

pub fn open(_: &str, _: &[u8], _: &str) -> Result<Key, Failure> {
    Err(Failure::Refused)
}

pub fn forget(_: &str) {}
