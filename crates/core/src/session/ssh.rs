//! SSH: host key pinning, authentication, jump hosts and interactive shells.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use russh::{
    Channel, ChannelMsg, ChannelStream, Disconnect, MethodKind, MethodSet, Preferred, cipher,
    client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse as Kbd, Msg},
    kex,
    keys::{
        Algorithm, EcdsaCurve, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate,
        agent::{AgentIdentity, client::AgentClient},
    },
    mac,
};
use serde_json::json;
use tokio::sync::mpsc;

use super::{Input, Session, cert, forward};
use crate::{
    error::{Error, Result},
    model::*,
    pam::Proxied,
    prompt::Field,
    secret::Secret,
    state::Core,
    totp::Totp,
};

pub(crate) const MAX_JUMPS: usize = 8;
/// How often a server may come back with more questions during one sign-in.
const MAX_ROUNDS: usize = 10;

/// An authenticated connection. Tabs, tunnels and jump hosts share it.
pub struct SshConn {
    handle: Handle<Client>,
    /// Remote forwards: the port the server listens on, and where its connections go.
    pub(super) remote: RemoteForwards,
    pub username: String,
    /// The password that the server accepted, to answer `sudo` with. Empty after a sign-in with a key, and
    /// forgotten when the vault is locked.
    pub(super) password: Mutex<Secret>,
    /// The PAM check-out goes back when the last tab lets go of the connection.
    _lease: Option<crate::pam::Lease>,
}

pub(super) type RemoteForwards = Arc<Mutex<HashMap<u32, (String, u16)>>>;

impl SshConn {
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    pub async fn direct_tcpip(&self, host: &str, port: u16) -> Result<ChannelStream<Msg>> {
        let host = crate::net::bare(host);
        let channel = self
            .handle
            .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0)
            .await
            .map_err(|e| Error::Network(format!("The jump host could not reach {host}:{port}: {e}")))?;
        Ok(channel.into_stream())
    }

    pub async fn open_channel(&self) -> Result<Channel<Msg>> {
        Ok(self.handle.channel_open_session().await?)
    }

    pub(super) async fn listen_remote(&self, host: &str, port: u16) -> Result<u32> {
        let bound = self
            .handle
            .tcpip_forward(host, u32::from(port))
            .await
            .map_err(|e| Error::Network(format!("The server refused to listen on {host}:{port}: {e}")))?;
        Ok(if bound == 0 { u32::from(port) } else { bound })
    }

    pub(super) async fn unlisten_remote(&self, host: &str, port: u32) {
        let _ = self.handle.cancel_tcpip_forward(host, port).await;
    }
}

pub struct Client {
    core: Arc<Core>,
    host: String,
    port: u16,
    session: Option<String>,
    remote: RemoteForwards,
    agent_forwarding: bool,
}

impl client::Handler for Client {
    type Error = Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        let mut problem = String::new();
        if let PublicKeyOrCertificate::Certificate(certificate) = key {
            let trusted = self.core.authorities(&self.host)?;
            match cert::check_host(certificate, crate::net::bare(&self.host), &trusted) {
                Ok(()) => return Ok(true),
                // Without a good certificate, its key is one like any other.
                Err(e) => problem = e,
            }
        }
        let key = key.public_key();
        let seen = KnownHost {
            scheme: "ssh".into(),
            host: self.host.clone(),
            port: self.port,
            algorithm: key.algorithm().to_string(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            ..KnownHost::default()
        };
        self.core.verify_identity(seen, self.session.as_deref(), &problem).await.map(|()| true)
    }

    async fn auth_banner(&mut self, banner: &str, _: &mut client::Session) -> Result<()> {
        if let Some(session) = self.session.as_ref().and_then(|id| self.core.session(id).ok()) {
            session.event(json!({ "type": "banner", "message": banner }));
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _address: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<()> {
        // Only ports this app asked for lead anywhere.
        let target = self.remote.lock().unwrap().get(&port).cloned();
        let Some((host, target_port)) = target else {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        tokio::spawn(async move {
            match crate::net::tcp(&host, target_port).await {
                Ok(mut local) => {
                    reply.accept().await;
                    let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut local).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<Msg>,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<()> {
        if !self.agent_forwarding {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        tokio::spawn(async move {
            match agent().await {
                Ok(agent) => {
                    reply.accept().await;
                    let mut agent = agent.into_inner();
                    let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut agent).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }
}

type Agent = AgentClient<Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>>;

async fn agent() -> Result<Agent> {
    let unavailable = |e| Error::Auth(format!("The SSH agent is not available: {e}"));
    #[cfg(unix)]
    return Ok(AgentClient::connect_env().await.map_err(unavailable)?.dynamic());
    #[cfg(windows)]
    {
        if let Ok(agent) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
            return Ok(agent.dynamic());
        }
        Ok(AgentClient::connect_pageant().await.map_err(unavailable)?.dynamic())
    }
}

fn preferences(options: &SshOptions, pinned: &[KnownHost], certificates: bool) -> Preferred {
    let mut preferred = Preferred::default();
    if certificates {
        // Servers show one only if they are asked, and that only makes sense if an authority is trusted.
        let rsa = |hash| Algorithm::Rsa { hash: Some(hash) };
        let curve = |curve| Algorithm::Ecdsa { curve };
        preferred.host_key_certificates = Cow::Owned(vec![
            Algorithm::Ed25519,
            curve(EcdsaCurve::NistP256),
            curve(EcdsaCurve::NistP384),
            curve(EcdsaCurve::NistP521),
            rsa(HashAlg::Sha512),
            rsa(HashAlg::Sha256),
        ]);
    }
    let mut keys: Vec<Algorithm> = preferred.key.to_vec();
    if !options.legacy_algorithms {
        // SHA-1 signatures are forgeable.
        keys.retain(|k| !matches!(k, Algorithm::Rsa { hash: None }));
    }
    // Asking first for the pinned key type avoids a false alarm when a server gains another one.
    keys.sort_by_key(|k| {
        let family = |name: &str| name.replace("rsa-sha2-512", "ssh-rsa").replace("rsa-sha2-256", "ssh-rsa");
        !pinned.iter().any(|p| family(&p.algorithm) == family(k.as_str()))
    });
    preferred.key = Cow::Owned(keys);
    if options.compression {
        preferred.compression = Preferred::COMPRESSED.compression.iter().rev().copied().collect::<Vec<_>>().into();
    }
    if options.legacy_algorithms {
        let mut kexes = preferred.kex.to_vec();
        kexes.extend([kex::DH_GEX_SHA1, kex::DH_G14_SHA1, kex::DH_G1_SHA1]);
        preferred.kex = kexes.into();
        let mut ciphers = preferred.cipher.to_vec();
        ciphers.extend([cipher::AES_256_CBC, cipher::AES_192_CBC, cipher::AES_128_CBC, cipher::TRIPLE_DES_CBC]);
        preferred.cipher = ciphers.into();
        let mut macs = preferred.mac.to_vec();
        macs.extend([mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]);
        preferred.mac = macs.into();
    }
    preferred
}

fn connection_key(node: &Node) -> String {
    format!("{}@{}", node.id, node.updated_at)
}

impl Core {
    /// A connection to this entry that is open already.
    pub(crate) fn ssh_alive(&self, node: &Node) -> Option<Arc<SshConn>> {
        let known = self.connections.lock().unwrap().get(&connection_key(node)).and_then(std::sync::Weak::upgrade);
        known.filter(|c| !node.id.is_empty() && !c.is_closed())
    }

    /// Connects and signs in, or reuses a live connection to the same node.
    pub async fn ssh_connect(
        self: &Arc<Self>,
        node: &Node,
        session: Option<&str>,
        depth: usize,
    ) -> Result<Arc<SshConn>> {
        if depth > MAX_JUMPS {
            return Err(Error::invalid("The jump hosts form a loop."));
        }
        if !matches!(node.protocol, Protocol::Ssh | Protocol::Sftp) {
            return Err(Error::invalid(format!("{} is not an SSH connection.", node.name)));
        }
        if let Some(conn) = self.ssh_alive(node) {
            return Ok(conn);
        }
        let (target, given) = match self.through_proxy(node, session).await? {
            Some(Proxied { node, resolved, user }) => (Cow::Owned(node), Some((resolved, user))),
            None => (Cow::Borrowed(node), None),
        };
        let node: &Node = &target;
        let port = node.port_or_default();
        // Boxed because dialling through a jump host comes back here.
        let stream = Box::pin(self.dial(node, &node.host, port, session, depth)).await?;
        let remote = RemoteForwards::default();
        let mut config = client::Config::default();
        config.client_id = russh::SshId::Standard(concat!("SSH-2.0-Postern_", env!("CARGO_PKG_VERSION")).into());
        config.preferred =
            preferences(&node.ssh, &self.pinned("ssh", &node.host, port)?, !self.authorities(&node.host)?.is_empty());
        config.keepalive_interval =
            (node.ssh.keepalive_seconds > 0).then(|| Duration::from_secs(node.ssh.keepalive_seconds.into()));
        config.nodelay = true;
        let client = Client {
            core: self.clone(),
            host: node.host.clone(),
            port,
            session: session.map(str::to_owned),
            remote: remote.clone(),
            agent_forwarding: node.ssh.agent_forwarding,
        };
        let mut handle = client::connect_stream(Arc::new(config), stream, client).await.map_err(|e| match e {
            Error::Protocol(m) if m.contains("No common") => Error::Protocol(format!(
                "{m}. The server may only offer outdated algorithms, which can be allowed in the connection's SSH options."
            )),
            other => other,
        })?;

        let (resolved, behind) = match given {
            Some((resolved, user)) => (resolved, Some(user)),
            None => (self.resolve_login(node, session).await?, None),
        };
        let mut login = resolved.login;
        if login.username.is_empty() {
            let field = vec![Field::text("username", "User name", "")];
            let title = format!("Sign in to {}", node.name);
            login.username =
                self.prompter.fields(session, &title, "", field).await?.remove("username").unwrap_or_default();
        }
        let password = match self.authenticate(&mut handle, node, &login, session).await {
            // The one for the proxy is no answer to `sudo` on the server behind it.
            Ok(_) if behind.is_some() => Mutex::default(),
            Ok(password) => Mutex::new(password),
            Err(e) => {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "").await;
                return Err(e);
            }
        };
        let username = behind.unwrap_or(login.username);
        let conn = Arc::new(SshConn { handle, remote, username, password, _lease: resolved.lease });
        if !node.id.is_empty() {
            let mut connections = self.connections.lock().unwrap();
            connections.retain(|_, c| c.strong_count() > 0);
            connections.insert(connection_key(node), Arc::downgrade(&conn));
        }
        Ok(conn)
    }

    /// Signs in, and returns the password if that is what the server let us in with.
    async fn authenticate(
        &self,
        handle: &mut Handle<Client>,
        node: &Node,
        login: &Login,
        session: Option<&str>,
    ) -> Result<Secret> {
        let user = login.username.as_str();
        // Asking with "none" first is how a client learns which methods the server wants.
        let mut methods = match handle.authenticate_none(user).await? {
            AuthResult::Success => return Ok(Secret::default()),
            AuthResult::Failure { remaining_methods, .. } => remaining_methods,
        };
        let mut tried: Vec<&str> = Vec::new();
        let mut hint = String::new();

        if methods.contains(&MethodKind::PublicKey) {
            let rsa_hash = handle.best_supported_rsa_hash().await?.flatten();
            let rsa_hash = rsa_hash.or((!node.ssh.legacy_algorithms).then_some(HashAlg::Sha256));
            let mut certificate = match login.certificate.trim() {
                "" => None,
                text => Some(cert::parse(text)?),
            };
            if let Some(text) = login.private_key.some() {
                let key = Arc::new(self.decode_key(text, &login.passphrase, node, session).await?);
                let problem = certificate.as_ref().and_then(|c| cert::problem(c, Some(&key)));
                if let Some(problem) = problem {
                    hint = format!(" {problem}");
                } else if let Some(certificate) = certificate.take() {
                    tried.push("certificate");
                    let key = PrivateKeyWithHashAlg::new(key.clone(), rsa_hash);
                    let result = handle.authenticate_openssh_cert(user, key, certificate).await?;
                    if accepted(result, &mut methods) {
                        return Ok(Secret::default());
                    }
                }
                tried.push("private key");
                let key = PrivateKeyWithHashAlg::new(key, rsa_hash);
                if accepted(handle.authenticate_publickey(user, key).await?, &mut methods) {
                    return Ok(Secret::default());
                }
            }
            let nothing_set = login.private_key.is_empty() && login.password.is_empty();
            if (login.use_agent || nothing_set) && methods.contains(&MethodKind::PublicKey) {
                match agent().await {
                    Ok(mut agent) => {
                        tried.push("SSH agent");
                        let mut identities = agent.request_identities().await.unwrap_or_default();
                        // An agent offers a certificate next to its key. The server was told to trust the certificate.
                        identities.sort_by_key(|i| !matches!(i, AgentIdentity::Certificate { .. }));
                        // The key of our own certificate can be in the agent, or on a token behind it.
                        let ours = certificate.take().filter(|_| login.private_key.is_empty());
                        let ours =
                            ours.map(|certificate| AgentIdentity::Certificate { certificate, comment: String::new() });
                        // Servers hang up after a handful of refused keys.
                        for identity in ours.into_iter().chain(identities).take(5) {
                            let hash = |algorithm: Algorithm| algorithm.is_rsa().then_some(rsa_hash).flatten();
                            let result = match identity {
                                AgentIdentity::PublicKey { key, .. } => {
                                    let hash = hash(key.algorithm());
                                    handle.authenticate_publickey_with(user, key, hash, &mut agent).await
                                }
                                AgentIdentity::Certificate { certificate, .. } => {
                                    if let Some(problem) = cert::problem(&certificate, None) {
                                        hint = format!(" {problem}");
                                        continue;
                                    }
                                    let hash = hash(certificate.algorithm());
                                    handle.authenticate_certificate_with(user, certificate, hash, &mut agent).await
                                }
                            };
                            let result = match result {
                                Ok(result) => result,
                                Err(e) if handle.is_closed() => return Err(Error::Auth(format!("SSH agent: {e}"))),
                                // The next key may be the one that is at hand.
                                Err(_) => {
                                    hint = " The SSH agent could not sign with a key that this server accepts. If the \
                                            key is on a YubiKey or another token, plug it in and touch it when it blinks."
                                        .into();
                                    continue;
                                }
                            };
                            if accepted(result, &mut methods) {
                                return Ok(Secret::default());
                            }
                        }
                    }
                    Err(e) if login.use_agent => return Err(e),
                    Err(_) => {}
                }
            }
        }

        let mut password = login.password.clone();
        for attempt in 0..3 {
            if password.is_empty() && methods.contains(&MethodKind::Password) {
                let title = format!("Password for {user}@{}", node.host);
                let hint = if attempt == 0 { "" } else { "That password was not accepted." };
                let fields = vec![Field::secret("password", "Password")];
                password = self
                    .prompter
                    .fields(session, &title, hint, fields)
                    .await?
                    .remove("password")
                    .unwrap_or_default()
                    .into();
            }
            if methods.contains(&MethodKind::Password) {
                if !tried.contains(&"password") {
                    tried.push("password");
                }
                if accepted(handle.authenticate_password(user, password.expose()).await?, &mut methods) {
                    return Ok(password);
                }
            }
            if methods.contains(&MethodKind::KeyboardInteractive) {
                if !tried.contains(&"keyboard-interactive") {
                    tried.push("keyboard-interactive");
                }
                let used = self.keyboard_interactive(handle, node, login, &password, session, &mut methods).await?;
                if let Some(password) = used {
                    return Ok(password);
                }
            }
            if !methods.contains(&MethodKind::Password) && !methods.contains(&MethodKind::KeyboardInteractive) {
                break;
            }
            // The stored password was refused. Ask instead of repeating it into a lockout.
            password = Secret::default();
        }
        let tried = if tried.is_empty() { "nothing usable".to_owned() } else { tried.join(", ") };
        let wanted: Vec<&str> = methods.iter().map(Into::into).collect();
        Err(Error::Auth(format!(
            "{} refused the sign-in for {user}. Tried: {tried}. The server accepts: {}.{hint}",
            node.host,
            wanted.join(", ")
        )))
    }

    async fn keyboard_interactive(
        &self,
        handle: &mut Handle<Client>,
        node: &Node,
        login: &Login,
        password: &Secret,
        session: Option<&str>,
        methods: &mut MethodSet,
    ) -> Result<Option<Secret>> {
        let mut reply = handle.authenticate_keyboard_interactive_start(login.username.as_str(), None).await?;
        let mut used = Secret::default();
        for _ in 0..MAX_ROUNDS {
            let (name, instructions, prompts) = match reply {
                Kbd::Success => return Ok(Some(used)),
                Kbd::Failure { remaining_methods, .. } => {
                    *methods = remaining_methods;
                    return Ok(None);
                }
                Kbd::InfoRequest { name, instructions, prompts } => (name, instructions, prompts),
            };
            let mut answers = vec![None; prompts.len()];
            for (answer, prompt) in answers.iter_mut().zip(&prompts) {
                let text = prompt.prompt.to_lowercase();
                if prompt.echo {
                    continue;
                }
                let wants_code = ["code", "otp", "token", "verification", "authenticator", "one-time"];
                if wants_code.iter().any(|w| text.contains(w)) {
                    *answer = login.totp.some().and_then(|seed| Totp::parse(seed).ok()).map(|t| t.now());
                } else if text.contains("password") && !password.is_empty() && used.is_empty() {
                    used = password.clone();
                    *answer = Some(password.expose().to_owned());
                }
            }
            if answers.iter().any(Option::is_none) {
                let fields = prompts
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| answers[*i].is_none())
                    .map(|(i, p)| Field {
                        options: vec![],
                        name: i.to_string(),
                        label: remote_text(&p.prompt, 100).trim_end_matches(':').to_owned(),
                        secret: !p.echo,
                        value: String::new(),
                        optional: true,
                    })
                    .collect();
                // The words are the server's, and must not pass for a question of ours.
                let title = format!("{} asks", node.host);
                let said = remote_text(&format!("{name}\n{instructions}"), 500);
                let message = if said.is_empty() { said } else { format!("The server says: \"{said}\"") };
                let typed = self.prompter.fields(session, &title, &message, fields).await?;
                for (i, value) in typed {
                    let Some(i) = i.parse::<usize>().ok().filter(|i| *i < answers.len()) else { continue };
                    if !prompts[i].echo && prompts[i].prompt.trim().eq_ignore_ascii_case("password:") {
                        used = value.as_str().into();
                    }
                    answers[i] = Some(value);
                }
            }
            let answers = answers.into_iter().map(Option::unwrap_or_default).collect();
            reply = handle.authenticate_keyboard_interactive_respond(answers).await?;
        }
        Err(Error::Auth("The server kept asking without an end.".into()))
    }

    async fn decode_key(
        &self,
        text: &str,
        passphrase: &Secret,
        node: &Node,
        session: Option<&str>,
    ) -> Result<PrivateKey> {
        let mut passphrase = passphrase.clone();
        for _ in 0..3 {
            match russh::keys::decode_secret_key(text, passphrase.some()) {
                Ok(key) if matches!(key.algorithm(), Algorithm::SkEd25519 | Algorithm::SkEcdsaSha2NistP256) => {
                    return Err(Error::Auth(
                        "This private key is on a security key such as a YubiKey, and the file only points to it. Add it \
                         to the SSH agent with ssh-add, remove it from the login, and turn on \"Offer the keys of the \
                         SSH agent\"."
                            .into(),
                    ));
                }
                Ok(key) => return Ok(key),
                Err(e) => {
                    let encrypted = matches!(e, russh::keys::Error::KeyIsEncrypted)
                        || !passphrase.is_empty()
                        || text.contains("ENCRYPTED")
                        || text.contains("Encryption: aes");
                    if !encrypted {
                        return Err(Error::Auth(format!("The private key could not be read: {e}")));
                    }
                }
            }
            let hint =
                if passphrase.is_empty() { "The key is encrypted." } else { "That passphrase was not accepted." };
            let fields = vec![Field::secret("passphrase", "Passphrase")];
            let title = format!("Private key for {}", node.name);
            let mut answer = self.prompter.fields(session, &title, hint, fields).await?;
            passphrase = answer.remove("passphrase").unwrap_or_default().into();
        }
        Err(Error::Auth("The private key could not be decrypted.".into()))
    }
}

/// Text of the server for a dialog: no control characters, and not endless.
fn remote_text(text: &str, limit: usize) -> String {
    let clean: String = text.chars().filter(|c| *c == '\n' || !c.is_control()).take(limit).collect();
    clean.trim().to_owned()
}

/// Notes which methods are left after a refusal or a first factor.
fn accepted(result: AuthResult, methods: &mut MethodSet) -> bool {
    match result {
        AuthResult::Success => true,
        AuthResult::Failure { remaining_methods, .. } => {
            *methods = remaining_methods;
            false
        }
    }
}

pub(super) async fn run(core: &Arc<Core>, session: &Arc<Session>, rx: mpsc::Receiver<Input>) -> Result<()> {
    session.progress("Connecting");
    let conn = core.ssh_connect(&session.node, Some(&session.id), 0).await?;
    let _ = session.ssh.set(conn.clone());
    let view = session.request.view.as_deref();
    if view == Some("sftp") || session.node.protocol == Protocol::Sftp {
        super::files::start(session, &conn).await?;
        session.connected(core, &conn.username);
        return wait_closed(session, &conn).await;
    }
    for forward in &session.node.ssh.forwards {
        if forward.auto_start || view == Some("tunnel") {
            forward::start(session, forward).await;
        }
    }
    if view == Some("tunnel") {
        session.connected(core, &conn.username);
        return wait_closed(session, &conn).await;
    }
    shell(core, session, &conn, rx, None).await
}

async fn wait_closed(session: &Session, conn: &SshConn) -> Result<()> {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            () = session.cancel.cancelled() => return Ok(()),
            _ = tick.tick() => if conn.is_closed() {
                return Err(Error::Network("The server closed the connection.".into()));
            },
        }
    }
}

/// A shell, or a single command in a terminal.
pub(crate) async fn shell(
    core: &Arc<Core>,
    session: &Arc<Session>,
    conn: &SshConn,
    mut rx: mpsc::Receiver<Input>,
    command: Option<String>,
) -> Result<()> {
    let channel = conn.open_channel().await?;
    let options = &session.node.ssh;
    if options.agent_forwarding {
        channel.agent_forward(false).await?;
    }
    let term = if session.node.terminal.term.is_empty() { "xterm-256color" } else { &session.node.terminal.term };
    let (cols, rows) = (session.request.cols.max(1), session.request.rows.max(1));
    channel.request_pty(false, term, cols, rows, 0, 0, &[]).await?;
    match command {
        Some(command) => channel.exec(true, command).await?,
        None => channel.request_shell(true).await?,
    }
    session.connected(core, &conn.username);
    let (mut reader, writer) = channel.split();
    if !options.startup_command.trim().is_empty() {
        writer.data_bytes(format!("{}\n", options.startup_command.trim_end()).into_bytes()).await?;
    }
    let mut exited = false;
    loop {
        tokio::select! {
            input = rx.recv() => match input {
                Some(Input::Bytes(bytes)) => writer.data_bytes(bytes).await?,
                Some(Input::Resize { cols, rows }) => writer.window_change(cols, rows, 0, 0).await?,
                Some(Input::Json(_)) => {}
                None => return Ok(()),
            },
            message = async { session.flow.ready().await; reader.wait().await } => match message {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    session.output(data.to_vec());
                }
                Some(ChannelMsg::Failure) => {
                    return Err(Error::Protocol("The server does not allow a shell for this account.".into()));
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    exited = true;
                    session.event(json!({ "type": "exit", "status": exit_status }));
                }
                Some(ChannelMsg::ExitSignal { .. } | ChannelMsg::Close) => exited = true,
                Some(_) => {}
                None if exited => return Ok(()),
                None => return Err(Error::Network("The connection was lost.".into())),
            },
        }
    }
}
