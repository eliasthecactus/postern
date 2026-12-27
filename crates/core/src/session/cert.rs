//! OpenSSH certificates: ours, to sign in with, and those of servers.

use std::sync::Arc;

use russh::keys::{
    Certificate, HashAlg, PrivateKey, PublicKey,
    ssh_key::{Fingerprint, certificate::CertType},
};

use crate::{
    error::{Error, Result},
    model::{KnownHost, new_id, now},
    state::Core,
};

/// The scheme of a pinned authority in the list of known hosts.
pub(crate) const AUTHORITY: &str = "ssh-ca";

pub(crate) fn parse(text: &str) -> Result<Certificate> {
    // Files end with a line break, and some have empty lines around it.
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or_default();
    let certificate = Certificate::from_openssh(line);
    let certificate = certificate.map_err(|_| {
        Error::invalid(
            "This is not an OpenSSH certificate. It starts with a word like ssh-ed25519-cert-v01@openssh.com.",
        )
    })?;
    if certificate.cert_type() != CertType::User {
        return Err(Error::invalid("This certificate is for a server. To sign in you need one for a user."));
    }
    Ok(certificate)
}

/// Why a certificate of ours does not help right now, if that is so.
pub(super) fn problem(certificate: &Certificate, key: Option<&PrivateKey>) -> Option<String> {
    if key.is_some_and(|k| k.public_key().key_data() != certificate.public_key()) {
        return Some("The certificate belongs to another private key.".into());
    }
    let now = now().max(0) as u64;
    if now >= certificate.valid_before() {
        return Some(format!("The certificate ran out on {}.", day(certificate.valid_before())));
    }
    if now < certificate.valid_after() {
        return Some(format!("The certificate is not valid before {}.", day(certificate.valid_after())));
    }
    None
}

fn day(at: u64) -> String {
    let at = i64::try_from(at).ok().and_then(|at| time::OffsetDateTime::from_unix_timestamp(at).ok());
    at.map_or_else(|| "an unknown day".into(), |at| at.date().to_string())
}

/// For the interface, when a certificate is entered.
pub(crate) fn describe(text: &str) -> Result<serde_json::Value> {
    let certificate = parse(text)?;
    let forever = certificate.valid_before() == u64::MAX;
    Ok(serde_json::json!({
        "id": certificate.key_id(),
        "users": certificate.valid_principals(),
        "until": if forever { None } else { Some(certificate.valid_before()) },
        "problem": problem(&certificate, None),
    }))
}

/// `*.example.com, !test.example.com`, like in the `known_hosts` file of OpenSSH.
fn covers(patterns: &str, host: &str) -> bool {
    let mut covered = false;
    for pattern in patterns.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match pattern.strip_prefix('!') {
            Some(pattern) if matches(pattern, host) => return false,
            Some(_) => {}
            None => covered |= matches(pattern, host),
        }
    }
    covered
}

/// `*` stands for any text and `?` for one letter. Upper and lower case do not matter.
fn matches(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.to_lowercase().into_bytes(), text.to_lowercase().into_bytes());
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == text[t]) {
            (p, t) = (p + 1, t + 1);
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            (p, t) = (at + 1, from + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|b| *b == b'*')
}

/// Checks the certificate of a server. The text says what is wrong with it.
pub(super) fn check_host(certificate: &Certificate, host: &str, trusted: &[KnownHost]) -> Result<(), String> {
    if certificate.cert_type() != CertType::Host {
        return Err("Its certificate is not one for servers.".into());
    }
    let trusted: Vec<Fingerprint> = trusted.iter().filter_map(|k| k.fingerprint.parse().ok()).collect();
    let authority = certificate.signature_key().fingerprint(HashAlg::Sha256);
    if !trusted.contains(&authority) {
        return Err(format!("Its certificate was signed by {authority}, which you do not trust."));
    }
    if certificate.validate_at(now().max(0) as u64, &trusted).is_err() {
        return Err("Its certificate ran out or is damaged.".into());
    }
    // An empty list would mean every server there is. No authority should sign that.
    if !certificate.valid_principals().iter().any(|p| matches(p, host)) {
        return Err(format!("Its certificate is for {}.", certificate.valid_principals().join(", ")));
    }
    if !certificate.critical_options().is_empty() {
        return Err("Its certificate has conditions that Postern does not know.".into());
    }
    Ok(())
}

impl Core {
    /// The authorities that may sign the key of this host.
    pub(super) fn authorities(&self, host: &str) -> Result<Vec<KnownHost>> {
        let host = crate::net::bare(host);
        self.read(|doc| {
            let ours = |k: &&KnownHost| k.scheme == AUTHORITY && covers(&k.host, host);
            Ok(doc.known_hosts.iter().filter(ours).cloned().collect())
        })
    }

    /// Trusts an authority for all hosts that match the patterns.
    pub(crate) fn trust_authority(&self, patterns: &str, key: &str) -> Result<()> {
        let patterns: Vec<&str> = patterns.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
        if patterns.is_empty() {
            return Err(Error::invalid("Enter the hosts, for example *.example.com."));
        }
        // A line of a known_hosts file is fine, too.
        let line = key.trim();
        let line = line.strip_prefix("@cert-authority").and_then(|l| l.trim().split_once(' ')).map_or(line, |(_, k)| k);
        let key = PublicKey::from_openssh(line.trim())
            .map_err(|_| Error::invalid("This is not a public key. It starts with a word like ssh-ed25519."))?;
        let entry = KnownHost {
            id: new_id(),
            scheme: AUTHORITY.into(),
            host: patterns.join(", "),
            port: 0,
            algorithm: key.algorithm().to_string(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            added_at: now(),
        };
        self.mutate(|doc| {
            doc.known_hosts
                .retain(|k| (&k.scheme, &k.host, &k.fingerprint) != (&entry.scheme, &entry.host, &entry.fingerprint));
            doc.known_hosts.push(entry);
            Ok(())
        })
    }
}

/// A key that exists for one sign-in only, for an authority to sign.
pub(crate) fn short_lived_key() -> Result<(Arc<PrivateKey>, String, String)> {
    use russh::keys::ssh_key::{LineEnding, private::Ed25519Keypair};
    let seed = crate::vault::crypto::random_key()?;
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    let bad = |_| Error::Internal("the key could not be written".into());
    let private = key.to_openssh(LineEnding::LF).map_err(bad)?.to_string();
    let public = key.public_key().to_openssh().map_err(bad)?;
    Ok((Arc::new(key), private, public))
}

#[cfg(test)]
mod tests {
    use russh::keys::ssh_key::{certificate::Builder, private::Ed25519Keypair};

    use super::*;

    fn key(seed: u8) -> PrivateKey {
        PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))
    }

    fn certificate(kind: CertType, principal: &str, until: i64) -> Certificate {
        let (from, to) = ((now() - 100) as u64, (now() + until) as u64);
        let mut builder = Builder::new(vec![7; 16], key(2).public_key().key_data().clone(), from, to).unwrap();
        builder.cert_type(kind).unwrap().key_id("test").unwrap().valid_principal(principal).unwrap();
        builder.sign(&key(1)).unwrap()
    }

    fn authority(seed: u8) -> KnownHost {
        let fingerprint = key(seed).public_key().fingerprint(HashAlg::Sha256).to_string();
        KnownHost { fingerprint, ..KnownHost::default() }
    }

    #[test]
    fn hosts_are_matched_by_pattern() {
        assert!(covers("*.example.com", "Web.example.com") && !covers("*.example.com", "example.com"));
        assert!(covers("web?, db", "web1") && covers("web?, db", "db") && !covers("web?", "web12"));
        assert!(!covers("*.lan, !old.lan", "old.lan") && covers("*.lan, !old.lan", "new.lan"));
        assert!(covers("*", "anything") && !covers("", "anything") && covers("10.0.*.1", "10.0.3.1"));
    }

    #[test]
    fn only_good_certificates_of_a_trusted_authority_count() {
        let good = certificate(CertType::Host, "web.lan", 100);
        assert_eq!(check_host(&good, "web.lan", &[authority(1)]), Ok(()));
        assert!(check_host(&good, "db.lan", &[authority(1)]).is_err());
        assert!(check_host(&good, "web.lan", &[authority(3)]).is_err());
        assert!(check_host(&good, "web.lan", &[]).is_err());
        assert!(check_host(&certificate(CertType::Host, "web.lan", -50), "web.lan", &[authority(1)]).is_err());
        assert!(check_host(&certificate(CertType::User, "web.lan", 100), "web.lan", &[authority(1)]).is_err());
    }

    #[test]
    fn our_certificates_are_explained() {
        let text = |c: &Certificate| format!("\n{}\n", c.to_openssh().unwrap());
        let good = certificate(CertType::User, "anna", 100);
        assert_eq!(describe(&text(&good)).unwrap()["users"], serde_json::json!(["anna"]));
        assert_eq!(problem(&good, Some(&key(2))), None);
        assert!(problem(&good, Some(&key(3))).unwrap().contains("another private key"));
        assert!(problem(&certificate(CertType::User, "anna", -50), None).unwrap().contains("ran out"));
        assert!(parse(&text(&certificate(CertType::Host, "web.lan", 100))).is_err());
        assert!(parse("ssh-ed25519 AAAA").is_err());
    }
}
