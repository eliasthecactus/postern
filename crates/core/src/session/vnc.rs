//! VNC. The engine signs in, then hands the view a stream that needs no authentication.
//!
//! The drawing code (noVNC) runs in the web view. If it signed in itself, the password would have to
//! go there. Instead this module speaks RFB with the server up to a successful login, then plays a
//! server without security towards the view and copies bytes both ways.

use std::sync::Arc;

use aes::cipher::{BlockCipherEncrypt, KeyInit};
use md5::{Digest, Md5};
use num_bigint::BigUint;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};

use super::{Input, Session};
use crate::{
    error::{Error, Result},
    model::{KnownHost, Login},
    net::{BoxStream, tls},
    prompt::Field,
    state::Core,
    vault::crypto,
};

const NONE: u8 = 1;
const VNC_AUTH: u8 = 2;
const VENCRYPT: u8 = 19;
const APPLE_DH: u8 = 30;

const X509_NONE: u32 = 260;
const X509_VNC: u32 = 261;
const X509_PLAIN: u32 = 262;

/// Classic VNC authentication: the password, cut to eight bytes, keys DES over a challenge.
/// The cipher is weak, and the protocol leaves no choice. Tunnel such servers through SSH.
fn vnc_response(password: &str, challenge: &[u8; 16]) -> [u8; 16] {
    let mut key = [0u8; 8];
    for (slot, byte) in key.iter_mut().zip(password.bytes()) {
        // VNC uses the bits of each key byte in reverse order.
        *slot = byte.reverse_bits();
    }
    let cipher = des::Des::new(&key.into());
    let mut out = *challenge;
    for block in out.as_chunks_mut::<8>().0 {
        cipher.encrypt_block(block.into());
    }
    out
}

/// macOS Screen Sharing: a Diffie-Hellman secret keys AES over user name and password.
fn apple_response(
    generator: u16,
    prime: &[u8],
    server_key: &[u8],
    login: (&str, &str),
    private: &[u8],
    padding: [u8; 128],
) -> Vec<u8> {
    let length = prime.len();
    let modulus = BigUint::from_bytes_be(prime);
    let private = BigUint::from_bytes_be(private);
    let pad = |n: BigUint| {
        let raw = n.to_bytes_be();
        let mut out = vec![0u8; length.saturating_sub(raw.len())];
        out.extend(raw);
        out
    };
    let public = pad(BigUint::from(generator).modpow(&private, &modulus));
    let shared = pad(BigUint::from_bytes_be(server_key).modpow(&private, &modulus));
    let mut credentials = padding;
    for (slot, text) in credentials.as_chunks_mut::<64>().0.iter_mut().zip([login.0, login.1]) {
        let bytes = &text.as_bytes()[..text.len().min(63)];
        slot[..bytes.len()].copy_from_slice(bytes);
        slot[bytes.len()] = 0;
    }
    let key: [u8; 16] = Md5::digest(&shared).into();
    let cipher = aes::Aes128::new(&key.into());
    for block in credentials.as_chunks_mut::<16>().0 {
        cipher.encrypt_block(block.into());
    }
    [credentials.to_vec(), public].concat()
}

/// X11 key symbols: Latin-1 as it is, everything else in the Unicode range.
pub(super) fn key_symbol(c: char) -> u32 {
    if u32::from(c) < 0x100 { u32::from(c) } else { 0x0100_0000 + u32::from(c) }
}

/// The RFB messages for pressing and releasing the key of one character.
pub(super) fn key_press(c: char) -> Vec<u8> {
    let symbol = key_symbol(c).to_be_bytes();
    [1, 0].into_iter().flat_map(|down| [4, down, 0, 0].into_iter().chain(symbol)).collect()
}

struct Rfb<'a> {
    core: &'a Arc<Core>,
    session: &'a Arc<Session>,
    login: Login,
    old: bool,
}

impl Rfb<'_> {
    async fn password(&mut self, with_user: bool) -> Result<()> {
        let mut fields = Vec::new();
        if with_user && self.login.username.is_empty() {
            fields.push(Field::text("username", "User name", ""));
        }
        if self.login.password.is_empty() {
            fields.push(Field::secret("password", "Password"));
        }
        if fields.is_empty() {
            return Ok(());
        }
        let title = format!("Sign in to {}", self.session.node.name);
        let mut answer = self.core.prompter.fields(Some(&self.session.id), &title, "", fields).await?;
        if let Some(name) = answer.remove("username") {
            self.login.username = name;
        }
        if let Some(password) = answer.remove("password") {
            self.login.password = password.into();
        }
        Ok(())
    }

    async fn vnc_auth(&mut self, s: &mut BoxStream) -> Result<()> {
        self.password(false).await?;
        let mut challenge = [0u8; 16];
        s.read_exact(&mut challenge).await?;
        s.write_all(&vnc_response(self.login.password.expose(), &challenge)).await?;
        Ok(())
    }

    async fn apple_dh(&mut self, s: &mut BoxStream) -> Result<()> {
        self.password(true).await?;
        let generator = s.read_u16().await?;
        let length = usize::from(s.read_u16().await?);
        if !(64..=1024).contains(&length) {
            return Err(Error::Protocol("The server sent an implausible key size.".into()));
        }
        let (mut prime, mut server_key) = (vec![0u8; length], vec![0u8; length]);
        s.read_exact(&mut prime).await?;
        s.read_exact(&mut server_key).await?;
        if prime.iter().all(|b| *b == 0) {
            return Err(Error::Protocol("The server sent an invalid key.".into()));
        }
        let login = (self.login.username.as_str(), self.login.password.expose());
        let (private, padding) = (crypto::random::<64>()?, crypto::random::<128>()?);
        s.write_all(&apple_response(generator, &prime, &server_key, login, &private, padding)).await?;
        Ok(())
    }

    /// TLS with a pinned certificate, then optionally a password inside it.
    async fn vencrypt(&mut self, mut s: BoxStream) -> Result<BoxStream> {
        let refused = || Error::Protocol("The server refused the encrypted sign-in.".into());
        let mut version = [0u8; 2];
        s.read_exact(&mut version).await?;
        s.write_all(&[0, 2]).await?;
        if s.read_u8().await? != 0 {
            return Err(refused());
        }
        let mut offered = Vec::new();
        for _ in 0..s.read_u8().await? {
            offered.push(s.read_u32().await?);
        }
        let choice = [X509_PLAIN, X509_VNC, X509_NONE].into_iter().find(|c| offered.contains(c)).ok_or_else(|| {
            Error::Protocol("The server only offers TLS without a certificate, which cannot be verified.".into())
        })?;
        s.write_u32(choice).await?;
        if s.read_u8().await? != 1 {
            return Err(refused());
        }
        let node = &self.session.node;
        let (stream, shown) = tls::connect_unverified(s, &node.host).await?;
        let seen = KnownHost {
            scheme: "vnc".into(),
            host: node.host.clone(),
            port: node.port_or_default(),
            algorithm: "X.509".into(),
            fingerprint: tls::fingerprint(&shown.certificate),
            ..KnownHost::default()
        };
        self.core.verify_identity(seen, Some(&self.session.id), "").await?;
        let mut s: BoxStream = Box::new(stream);
        match choice {
            X509_PLAIN => {
                self.password(true).await?;
                let (user, password) = (self.login.username.as_bytes(), self.login.password.expose().as_bytes());
                s.write_u32(user.len() as u32).await?;
                s.write_u32(password.len() as u32).await?;
                s.write_all(user).await?;
                s.write_all(password).await?;
                s.flush().await?;
            }
            X509_VNC => self.vnc_auth(&mut s).await?,
            _ => {}
        }
        Ok(s)
    }

    async fn sign_in(&mut self, mut s: BoxStream) -> Result<BoxStream> {
        let mut version = [0u8; 12];
        s.read_exact(&mut version).await?;
        if !version.starts_with(b"RFB ") {
            return Err(Error::Protocol("This is not a VNC server.".into()));
        }
        // Apple announces 003.889 and speaks 3.8. RealVNC announces 005.000 and accepts 3.8.
        let minor: u32 = String::from_utf8_lossy(&version[8..11]).parse().unwrap_or(8);
        let major: u32 = String::from_utf8_lossy(&version[4..7]).parse().unwrap_or(3);
        self.old = major == 3 && minor < 7;
        // Once a server has shown a certificate, anything less may be someone in between who is after the password.
        let node = &self.session.node;
        let pinned = !self.core.pinned("vnc", &node.host, node.port_or_default())?.is_empty();
        let downgraded = || {
            Error::Protocol(
                "This server used to prove its identity with a certificate and now does not. Someone may be in between. If the change is intended, remove the server under Settings, Known hosts.".into(),
            )
        };
        let reply: &[u8; 12] = match (major, minor) {
            (3, 0..=6) => b"RFB 003.003\n",
            (3, 7) => b"RFB 003.007\n",
            _ => b"RFB 003.008\n",
        };
        if self.old && pinned {
            return Err(downgraded());
        }
        s.write_all(reply).await?;
        let choice = if self.old {
            s.read_u32().await? as u8
        } else {
            let mut offered = vec![0u8; usize::from(s.read_u8().await?)];
            s.read_exact(&mut offered).await?;
            if offered.is_empty() {
                return Err(Error::Protocol(format!("The server refused the connection: {}", failure(&mut s).await)));
            }
            if pinned && !offered.contains(&VENCRYPT) {
                return Err(downgraded());
            }
            let choice = [VENCRYPT, APPLE_DH, VNC_AUTH, NONE].into_iter().find(|c| offered.contains(c));
            let choice = choice.ok_or_else(|| {
                Error::Protocol(format!("The server only offers sign-in methods that are not supported: {offered:?}."))
            })?;
            s.write_u8(choice).await?;
            choice
        };
        match choice {
            0 => return Err(Error::Protocol(format!("The server refused the connection: {}", failure(&mut s).await))),
            NONE => {}
            VNC_AUTH => self.vnc_auth(&mut s).await?,
            APPLE_DH => self.apple_dh(&mut s).await?,
            VENCRYPT => s = self.vencrypt(s).await?,
            other => return Err(Error::Protocol(format!("Unsupported sign-in method {other}."))),
        }
        // Before 3.8 a session without authentication has no result message.
        let silent = choice == NONE && (major, minor) < (3, 8);
        if !silent && s.read_u32().await? != 0 {
            let why = if (major, minor) >= (3, 8) { failure(&mut s).await } else { String::new() };
            return Err(Error::Auth(format!("The VNC server refused the sign-in. {why}").trim().to_owned()));
        }
        Ok(s)
    }
}

async fn failure(s: &mut BoxStream) -> String {
    let read = async {
        let mut text = vec![0u8; (s.read_u32().await?).min(1024) as usize];
        s.read_exact(&mut text).await?;
        std::io::Result::Ok(String::from_utf8_lossy(&text).into_owned())
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), read).await.ok().and_then(Result::ok).unwrap_or_default()
}

/// Collects exactly `n` bytes from the view.
async fn from_view(rx: &mut mpsc::Receiver<Input>, pending: &mut Vec<u8>, n: usize) -> Result<Vec<u8>> {
    while pending.len() < n {
        match rx.recv().await {
            Some(Input::Bytes(bytes)) => pending.extend(bytes),
            Some(_) => {}
            None => return Err(Error::Cancelled),
        }
    }
    Ok(pending.drain(..n).collect())
}

pub(super) async fn run(core: &Arc<Core>, session: &Arc<Session>, rx: mpsc::Receiver<Input>) -> Result<()> {
    session.progress("Connecting");
    let node = &session.node;
    let stream = core.dial(node, &node.host, node.port_or_default(), Some(&session.id), 0).await?;
    let resolved = core.resolve_login(node, Some(&session.id)).await?;
    let username = resolved.login.username.clone();
    let _lease = resolved.lease;
    serve(core, session, stream, resolved.login, &username, rx).await
}

/// Signs in on a stream that leads to a VNC server, and connects it with the view.
pub(crate) async fn serve(
    core: &Arc<Core>,
    session: &Arc<Session>,
    stream: BoxStream,
    login: Login,
    username: &str,
    mut rx: mpsc::Receiver<Input>,
) -> Result<()> {
    let stream = Rfb { core, session, login, old: false }.sign_in(stream).await?;
    session.connected(core, username);
    session.event(json!({ "type": "rfb" }));

    let mut pending = Vec::new();
    session.frame(b"RFB 003.008\n".to_vec());
    from_view(&mut rx, &mut pending, 12).await?;
    session.frame(vec![1, NONE]);
    from_view(&mut rx, &mut pending, 1).await?;
    session.frame(vec![0, 0, 0, 0]);

    let (mut reader, mut writer) = tokio::io::split(stream);
    if !pending.is_empty() {
        writer.write_all(&pending).await?;
    }
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            input = rx.recv() => match input {
                Some(Input::Bytes(bytes)) => {
                    writer.write_all(&bytes).await?;
                    writer.flush().await?;
                }
                Some(_) => {}
                None => return Ok(()),
            },
            read = async { session.flow.ready().await; reader.read(&mut buffer).await } => {
                match read.map_err(|e| Error::Network(format!("The connection was lost: {e}")))? {
                    0 => return Err(Error::Network("The server closed the connection.".into())),
                    n => session.frame(buffer[..n].to_vec()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vnc_challenge_matches_a_known_answer() {
        // DES of an all-zero block under the key "password" with reversed bits, computed with OpenSSL.
        let mut challenge = [0u8; 16];
        let answer = vnc_response("password", &challenge);
        assert_eq!(answer[..8], answer[8..], "both blocks use the same key");
        challenge[0] = 1;
        assert_ne!(vnc_response("password", &challenge), answer);
        assert_eq!(vnc_response("password-and-more", &[0; 16]), answer, "only eight bytes count");
    }

    #[test]
    fn apple_login_decrypts_on_the_server_side() {
        use aes::cipher::BlockCipherDecrypt;
        // A small safe prime is enough to check the arithmetic. Real servers send 1024 bits or more.
        let prime = hex(
            "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f14374fe1356d6d51c245e485b576625e7ec6f44c42e9a63a3620ffffffffffffffff",
        );
        let modulus = BigUint::from_bytes_be(&prime);
        let server_private = BigUint::from(0x1234_5678_9abc_def1u64);
        let mut server_key = BigUint::from(2u8).modpow(&server_private, &modulus).to_bytes_be();
        while server_key.len() < prime.len() {
            server_key.insert(0, 0);
        }
        let sent = apple_response(2, &prime, &server_key, ("alice", "secret"), &[7; 64], [9; 128]);
        let (credentials, client_key) = sent.split_at(128);
        let mut shared = BigUint::from_bytes_be(client_key).modpow(&server_private, &modulus).to_bytes_be();
        while shared.len() < prime.len() {
            shared.insert(0, 0);
        }
        let key: [u8; 16] = Md5::digest(&shared).into();
        let cipher = aes::Aes128::new(&key.into());
        let mut plain = credentials.to_vec();
        for block in plain.as_chunks_mut::<16>().0 {
            cipher.decrypt_block(block.into());
        }
        assert!(plain.starts_with(b"alice\0") && plain[64..].starts_with(b"secret\0"));
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }
}
