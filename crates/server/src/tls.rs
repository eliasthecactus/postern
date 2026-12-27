//! The certificate: one the administrator provides, or one the server makes for itself.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use anyhow::{Context, Result};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use tokio_rustls::TlsAcceptor;

pub struct Tls {
    certificate: PathBuf,
    key: PathBuf,
    loaded: Mutex<Loaded>,
}

struct Loaded {
    acceptor: TlsAcceptor,
    fingerprint: String,
    changed: SystemTime,
}

impl Tls {
    /// Uses the given PEM files, or creates a certificate in the data folder that lasts.
    pub fn open(files: Option<(PathBuf, PathBuf)>, data: &Path) -> Result<Arc<Self>> {
        let (certificate, key) = match files {
            Some(files) => files,
            None => {
                let files = (data.join("server.crt"), data.join("server.key"));
                if !files.0.exists() || !files.1.exists() {
                    std::fs::create_dir_all(data)?;
                    let made = rcgen::generate_simple_self_signed(["postern-server".to_owned()])?;
                    write_private(&files.1, &made.signing_key.serialize_pem())?;
                    std::fs::write(&files.0, made.cert.pem())?;
                }
                files
            }
        };
        let loaded = Mutex::new(load(&certificate, &key)?);
        Ok(Arc::new(Self { certificate, key, loaded }))
    }

    pub fn fingerprint(&self) -> String {
        self.loaded.lock().unwrap().fingerprint.clone()
    }

    /// Notices when a renewed certificate was put in place.
    pub fn acceptor(&self) -> Result<TlsAcceptor> {
        let mut loaded = self.loaded.lock().unwrap();
        let changed = std::fs::metadata(&self.certificate).and_then(|m| m.modified());
        if changed.is_ok_and(|c| c != loaded.changed) {
            match load(&self.certificate, &self.key) {
                Ok(new) => *loaded = new,
                // Perhaps only half of it is there. The next connection tries again.
                Err(e) => tracing::warn!("the new certificate cannot be used: {e:#}"),
            }
        }
        Ok(loaded.acceptor.clone())
    }
}

fn load(certificate: &Path, key: &Path) -> Result<Loaded> {
    let changed = std::fs::metadata(certificate)
        .and_then(|m| m.modified())
        .with_context(|| format!("{} cannot be read", certificate.display()))?;
    let chain = CertificateDer::pem_file_iter(certificate)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .with_context(|| format!("{} is not a PEM certificate", certificate.display()))?;
    let first = chain.first().with_context(|| format!("{} contains no certificate", certificate.display()))?;
    let fingerprint = postern_share::crypto::fingerprint(first);
    let key = PrivateKeyDer::from_pem_file(key).with_context(|| format!("{} is not a PEM key", key.display()))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    Ok(Loaded { acceptor: TlsAcceptor::from(Arc::new(config)), fingerprint, changed })
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(text.as_bytes())?;
    Ok(())
}
