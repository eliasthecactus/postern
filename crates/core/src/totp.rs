//! RFC 6238 one-time codes, from a Base32 seed or an `otpauth://` link.

use hmac::{Hmac, KeyInit, Mac};

use crate::error::{Error, Result};

pub struct Totp {
    key: Vec<u8>,
    digits: u32,
    period: u64,
    algorithm: String,
}

impl Totp {
    pub fn parse(input: &str) -> Result<Self> {
        let mut totp = Totp { key: Vec::new(), digits: 6, period: 30, algorithm: "SHA1".into() };
        let mut seed = input.trim().to_owned();
        if seed.starts_with("otpauth://") {
            let url = url::Url::parse(&seed).map_err(|_| Error::invalid("The otpauth link is malformed."))?;
            seed.clear();
            for (key, value) in url.query_pairs() {
                match &*key {
                    "secret" => seed = value.into_owned(),
                    "digits" => totp.digits = value.parse().unwrap_or(6).clamp(6, 9),
                    "period" => totp.period = value.parse().unwrap_or(30).max(1),
                    "algorithm" => totp.algorithm = value.to_uppercase(),
                    _ => {}
                }
            }
        }
        totp.key = base32(&seed)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| Error::invalid("The one-time code seed is not valid Base32."))?;
        Ok(totp)
    }

    pub fn at(&self, unix: u64) -> String {
        let counter = (unix / self.period).to_be_bytes();
        macro_rules! mac {
            ($hash:ty) => {{
                let mut mac = Hmac::<$hash>::new_from_slice(&self.key).expect("HMAC takes any key length");
                mac.update(&counter);
                mac.finalize().into_bytes().to_vec()
            }};
        }
        let digest = match self.algorithm.as_str() {
            "SHA256" => mac!(sha2::Sha256),
            "SHA512" => mac!(sha2::Sha512),
            _ => mac!(sha1::Sha1),
        };
        let offset = usize::from(digest[digest.len() - 1] & 0xf);
        let code = u32::from_be_bytes(digest[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
        format!("{:0width$}", u64::from(code) % 10u64.pow(self.digits), width = self.digits as usize)
    }

    pub fn now(&self) -> String {
        self.at(crate::model::now().unsigned_abs())
    }

    pub fn seconds_left(&self) -> u64 {
        self.period - crate::model::now().unsigned_abs() % self.period
    }
}

fn base32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '=')) {
        let value = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        buffer = (buffer << 5 | value) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_rfc_6238_vectors() {
        let sha1 = "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8";
        let totp = Totp::parse(sha1).unwrap();
        assert_eq!(totp.at(59), "94287082");
        assert_eq!(totp.at(1_111_111_109), "07081804");
        assert_eq!(totp.at(20_000_000_000), "65353130");
        let sha256 =
            "otpauth://totp/x?algorithm=SHA256&digits=8&secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA";
        assert_eq!(Totp::parse(sha256).unwrap().at(59), "46119246");
    }

    #[test]
    fn accepts_spaced_seeds_and_rejects_junk() {
        assert_eq!(Totp::parse("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").unwrap().at(59), "287082");
        assert!(Totp::parse("not base32!").is_err());
        assert!(Totp::parse("").is_err());
    }
}
