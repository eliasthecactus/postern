//! TLS for protocols whose servers normally carry self-signed certificates.
//!
//! The certificate is captured during the handshake and pinned like an SSH host key. Signatures are
//! still verified, so the peer has to own the key of the certificate it shows.

use std::sync::{Arc, Mutex};

use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use tokio_rustls::{TlsConnector, client::TlsStream};

use super::{BoxStream, bare};
use crate::error::{Error, Result};

const PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug)]
struct Capture {
    provider: Arc<CryptoProvider>,
    /// Knows the authorities this computer trusts.
    system: rustls_platform_verifier::Verifier,
    seen: Mutex<Option<Shown>>,
}

/// The certificate a server showed, and what this computer thinks of it.
#[derive(Debug)]
pub struct Shown {
    pub certificate: Vec<u8>,
    /// `None` when the system trusts it for this name.
    pub problem: Option<String>,
}

impl ServerCertVerifier for Capture {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let verdict = self.system.verify_server_cert(end_entity, intermediates, name, ocsp, now);
        let problem = verdict.err().map(|e| e.to_string() + &format!(" {e:?}"));
        *self.seen.lock().unwrap() = Some(Shown { certificate: end_entity.to_vec(), problem });
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

pub use postern_share::crypto::fingerprint;

/// A certificate problem in words. The original text names types of the TLS library.
pub fn explain(problem: &str) -> &'static str {
    let is = |word: &str| problem.contains(word);
    if is("NotValidForName") {
        "The certificate was issued for a different name."
    } else if is("Expired") {
        "The certificate has expired."
    } else if is("NotValidYet") {
        "The certificate is not valid yet."
    } else {
        "This computer does not know who issued the certificate. That is normal for servers that made their own."
    }
}

/// Finishes the handshake and returns the certificate. The caller must check it before sending
/// anything that matters.
pub async fn connect_unverified(stream: BoxStream, host: &str) -> Result<(TlsStream<BoxStream>, Shown)> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let system = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|e| Error::Internal(format!("The certificates of this computer could not be read: {e}")))?;
    let capture = Arc::new(Capture { provider: provider.clone(), system, seen: Mutex::default() });
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Internal(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(capture.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(bare(host).to_owned())
        .or_else(|_| ServerName::try_from("server.invalid"))
        .map_err(|e| Error::Internal(e.to_string()))?;
    let stream = tokio::time::timeout(PATIENCE, TlsConnector::from(Arc::new(config)).connect(name, stream))
        .await
        .map_err(|_| Error::Network(format!("{host} accepted the connection and then said nothing.")))?
        .map_err(|e| Error::Network(format!("TLS with {host} failed: {e}")))?;
    let shown = capture.seen.lock().unwrap().take();
    let shown = shown.ok_or_else(|| Error::Network(format!("{host} showed no certificate.")))?;
    Ok((stream, shown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_does_not_hold_us_forever() {
        let (near, _far) = tokio::io::duplex(64);
        let error = connect_unverified(Box::new(near), "quiet.lan").await.err().unwrap();
        assert!(error.to_string().contains("said nothing"), "{error}");
    }
}
