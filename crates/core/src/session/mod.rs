//! Live connections. One `Session` backs one tab in the UI.

pub(crate) mod cert;
pub mod files;
pub mod forward;
pub mod pty;
pub mod rdp;
pub(crate) mod run;
pub mod serial;
pub mod ssh;
pub mod telnet;
pub mod vnc;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    error::{Error, Result},
    events::{Flow, Out, Sink},
    model::*,
    net::{self, BoxStream},
    platform,
    recording::Recorder,
    secret::Secret,
    state::Core,
};

#[derive(Debug)]
pub enum Input {
    Bytes(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Json(Value),
}

/// What the UI asks to open: a stored connection, or one typed into the quick-connect bar.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OpenRequest {
    pub node_id: Option<String>,
    pub node: Option<Node>,
    /// `sftp` or `tunnel` on an SSH connection, `text` for the serial console of a machine.
    pub view: Option<String>,
    /// Reaches a stored entry in another way: a machine of a platform with SSH instead of its console.
    pub protocol: Option<Protocol>,
    pub timezone: Option<String>,
    pub cols: u32,
    pub rows: u32,
    pub width: u16,
    pub height: u16,
    pub scale: u32,
}

pub struct Session {
    pub id: String,
    pub node: Node,
    pub request: OpenRequest,
    pub flow: Flow,
    pub cancel: CancellationToken,
    input: mpsc::Sender<Input>,
    sink: Sink,
    pub(crate) ssh: OnceLock<Arc<ssh::SshConn>>,
    pub(crate) sftp: tokio::sync::OnceCell<russh_sftp::client::SftpSession>,
    /// Files of the server that are open in an editor on this computer.
    pub(crate) edits: Mutex<HashMap<String, PathBuf>>,
    /// What a remote desktop and this computer have copied for each other.
    pub(crate) clipboard: Mutex<Option<Arc<rdp::clip::ClipboardShare>>>,
    history: Mutex<Option<HistoryEntry>>,
    recorder: Mutex<Option<Recorder>>,
    /// Columns and rows of the terminal at the moment.
    size: Mutex<(u32, u32)>,
}

impl Session {
    pub fn event(&self, value: Value) {
        (self.sink)(Out::Event(value));
    }

    /// Sends output to the view, and to the recording when there is one.
    pub fn output(&self, bytes: Vec<u8>) {
        if let Some(recorder) = self.recorder.lock().unwrap().as_mut() {
            recorder.output(&bytes);
        }
        self.frame(bytes);
    }

    /// Sends bytes that are not terminal text.
    pub fn frame(&self, bytes: Vec<u8>) {
        self.flow.sent(bytes.len());
        (self.sink)(Out::Bytes(bytes));
    }

    /// Whether a console from Proxmox is a screen and not text.
    fn draws(&self) -> bool {
        self.request.view.as_deref() != Some("text") && self.node.remote.as_ref().is_some_and(|r| r.kind == "vm")
    }

    pub(crate) fn history_id(&self) -> Option<String> {
        self.history.lock().unwrap().as_ref().map(|h| h.id.clone())
    }

    pub fn progress(&self, message: &str) {
        self.event(json!({ "type": "status", "state": "connecting", "message": message }));
    }

    pub async fn send(&self, input: Input) -> Result<()> {
        if let Input::Resize { cols, rows } = input {
            *self.size.lock().unwrap() = (cols, rows);
            if let Some(recorder) = self.recorder.lock().unwrap().as_mut() {
                recorder.resized(cols, rows);
            }
        }
        self.input.send(input).await.map_err(|_| Error::Protocol("This session has ended.".into()))
    }

    pub(crate) fn connected(&self, core: &Core, username: &str) {
        // The vault may have been locked while the server was still thinking about the login.
        if !core.is_unlocked() {
            self.forget_password();
        }
        let password = self.accepted_password().is_some() || core.has_password(&self.node);
        // In this order, because whoever hears of the entry or the session reads the history at once.
        let entry = HistoryEntry::start(&self.node, username);
        *self.history.lock().unwrap() = Some(entry.clone());
        core.note(entry);
        self.event(json!({ "type": "status", "state": "connected", "username": username, "password": password }));
        if self.node.terminal.log_session
            && let Err(e) = self.record(core, true)
        {
            self.event(json!({ "type": "notice", "message": format!("The session is not recorded: {e}") }));
        }
    }

    /// Starts or ends a recording. The view shows which it is.
    pub(crate) fn record(&self, core: &Core, on: bool) -> Result<()> {
        let Some(username) = self.history.lock().unwrap().as_ref().map(|h| h.username.clone()) else {
            return Err(Error::invalid("This session is not connected."));
        };
        let new = if on {
            let text =
                matches!(self.node.protocol, Protocol::Ssh | Protocol::Telnet | Protocol::Local | Protocol::Serial)
                    || self.node.protocol == Protocol::Container
                    || self.node.protocol == Protocol::Proxmox && !self.draws();
            if !text {
                return Err(Error::invalid("Only terminals can be recorded."));
            }
            if self.recorder.lock().unwrap().is_some() {
                return Ok(());
            }
            let size = *self.size.lock().unwrap();
            Some(core.start_recording(&self.node, &username, size)?)
        } else {
            None
        };
        *self.recorder.lock().unwrap() = new;
        self.event(json!({ "type": "recording", "on": on }));
        Ok(())
    }

    pub(crate) fn flush_recording(&self) {
        if let Some(recorder) = self.recorder.lock().unwrap().as_mut() {
            recorder.flush();
        }
    }

    /// The password that opened this very session. Its server has seen it already.
    fn accepted_password(&self) -> Option<Secret> {
        let password = self.ssh.get()?.password.lock().unwrap().clone();
        (!password.is_empty()).then_some(password)
    }

    pub(crate) fn forget_password(&self) {
        if let Some(conn) = self.ssh.get() {
            *conn.password.lock().unwrap() = Secret::default();
        }
    }
}

impl Core {
    /// Starts connecting in the background and returns the session at once.
    pub fn open_session(self: &Arc<Self>, request: OpenRequest, sink: Sink) -> Result<Arc<Session>> {
        let mut node = match (&request.node_id, &request.node) {
            (Some(id), _) => self.node(id)?,
            (None, Some(node)) if self.is_unlocked() => node.clone(),
            (None, Some(_)) => return Err(Error::Locked),
            (None, None) => return Err(Error::invalid("Nothing to connect to.")),
        };
        if node.kind == NodeKind::Folder {
            return Err(Error::invalid("A folder cannot be opened as a session."));
        }
        if let Some(protocol) = request.protocol.filter(|p| *p != node.protocol) {
            node.protocol = protocol;
            node.port = None;
        }
        let (input, rx) = mpsc::channel(256);
        let size = (request.cols, request.rows);
        let session = Arc::new(Session {
            id: new_id(),
            node,
            request,
            flow: Flow::default(),
            cancel: CancellationToken::new(),
            input,
            sink,
            ssh: OnceLock::new(),
            sftp: tokio::sync::OnceCell::new(),
            edits: Mutex::default(),
            clipboard: Mutex::default(),
            history: Mutex::default(),
            recorder: Mutex::default(),
            size: Mutex::new(size),
        });
        self.sessions.lock().unwrap().insert(session.id.clone(), session.clone());
        let core = self.clone();
        let running = session.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                result = core.run_session(&running, rx) => result,
                () = running.cancel.cancelled() => Err(Error::Cancelled),
            };
            running.cancel.cancel();
            // It is not there any more if another vault was opened, whose history is not about this.
            let ours = core.sessions.lock().unwrap().remove(&running.id).is_some();
            let (outcome, code, message) = match &result {
                Ok(()) => ("closed", "", String::new()),
                Err(Error::Cancelled) => ("closed", "cancelled", String::new()),
                Err(e) => ("failed", e.code(), e.to_string()),
            };
            running.recorder.lock().unwrap().take();
            let entry = running.history.lock().unwrap().take();
            if let Some(entry) = entry.filter(|_| ours) {
                core.record_end(entry, outcome);
            }
            running.event(json!({ "type": "status", "state": outcome, "code": code, "message": message }));
        });
        Ok(session)
    }

    pub fn session(&self, id: &str) -> Result<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned().ok_or_else(|| Error::NotFound("That session".into()))
    }

    /// Keystrokes and VNC traffic from the view. A locked vault takes no input.
    pub async fn send_bytes(&self, id: &str, bytes: Vec<u8>) -> Result<()> {
        let session = self.session(id)?;
        let answers_only = session.node.protocol == Protocol::Guacamole && platform::guacamole::keeps_alive(&bytes);
        if !self.is_unlocked() && !answers_only {
            return Err(Error::Locked);
        }
        session.send(Input::Bytes(bytes)).await
    }

    /// Whether a password is at hand for `sudo` without asking for one first.
    fn has_password(&self, node: &Node) -> bool {
        self.effective_auth(node).is_ok_and(|auth| match &auth {
            Auth::Pam { .. } => true,
            Auth::Saved { credential_id } => {
                matches!(self.credential_login(credential_id), Ok(CredentialSource::Pam { .. }))
                    || self.is_silent(&auth).unwrap_or(false)
            }
            _ => self.is_silent(&auth).unwrap_or(false),
        })
    }

    /// Types the password into a session, for `sudo` prompts and remote lock screens.
    pub async fn type_password(self: &Arc<Self>, id: &str, enter: bool) -> Result<()> {
        let session = self.session(id)?;
        let password = match session.accepted_password() {
            Some(password) => password,
            None => self.resolve_login(&session.node, Some(id)).await?.login.password,
        };
        let Some(text) = password.some() else {
            return Err(Error::NotFound("A stored password".into()));
        };
        let input = match session.node.protocol {
            Protocol::Rdp | Protocol::Hyperv => {
                Input::Json(text.chars().map(|c| json!({ "k": "char", "c": c })).collect())
            }
            Protocol::Guacamole => {
                let keys = text.chars().flat_map(|c| {
                    let symbol = vnc::key_symbol(c).to_string();
                    ["1", "0"].map(|down| platform::guacamole::instruction(&["key", &symbol, down]))
                });
                Input::Bytes(keys.collect::<String>().into_bytes())
            }
            Protocol::Proxmox if session.draws() => Input::Bytes(text.chars().flat_map(vnc::key_press).collect()),
            Protocol::Vnc => Input::Bytes(text.chars().flat_map(vnc::key_press).collect()),
            _ => Input::Bytes([text.as_bytes(), if enter { b"\r" } else { b"" }].concat()),
        };
        session.send(input).await
    }

    pub fn close_session(&self, id: &str) {
        if let Ok(session) = self.session(id) {
            session.cancel.cancel();
        }
    }

    async fn run_session(self: &Arc<Self>, session: &Arc<Session>, rx: mpsc::Receiver<Input>) -> Result<()> {
        match session.node.protocol {
            Protocol::Ssh | Protocol::Sftp => ssh::run(self, session, rx).await,
            Protocol::Telnet => telnet::run(self, session, rx).await,
            Protocol::Local => pty::run(self, session, rx).await,
            Protocol::Serial => serial::run(self, session, rx).await,
            Protocol::Vnc => vnc::run(self, session, rx).await,
            Protocol::Rdp | Protocol::Hyperv => rdp::run(self, session, rx).await,
            Protocol::Container => platform::cli::run(self, session, rx).await,
            Protocol::Guacamole => platform::guacamole::run(self, session, rx).await,
            Protocol::Proxmox => platform::proxmox::run(self, session, rx).await,
            Protocol::Web | Protocol::App => Err(Error::invalid("This connection opens outside a session tab.")),
        }
    }

    /// Opens a byte stream to a host the way the node is configured to reach it.
    pub async fn dial(
        self: &Arc<Self>,
        node: &Node,
        host: &str,
        port: u16,
        session: Option<&str>,
        depth: usize,
    ) -> Result<BoxStream> {
        if host.trim().is_empty() {
            return Err(Error::invalid("Enter a host for this connection."));
        }
        match self.effective_via(node)? {
            Via::Inherit | Via::Direct => Ok(Box::new(net::tcp(host, port).await?)),
            Via::Socks5 { host: proxy, port: proxy_port, username, password } => {
                Ok(Box::new(net::socks5((&proxy, proxy_port), (&username, password.expose()), host, port).await?))
            }
            Via::Http { host: proxy, port: proxy_port, username, password } => {
                let login = (username.as_str(), password.expose());
                Ok(Box::new(net::http_connect((&proxy, proxy_port), login, host, port).await?))
            }
            // A folder's jump host lives in that same folder more often than not. It must not jump through itself.
            Via::Ssh { connection_id } if connection_id == node.id => Ok(Box::new(net::tcp(host, port).await?)),
            Via::Ssh { connection_id } => {
                let jump = self.node(&connection_id)?;
                let conn = self.ssh_connect(&jump, session, depth + 1).await?;
                Ok(Box::new(conn.direct_tcpip(host, port).await?))
            }
        }
    }

    /// A loopback port that leads to the target through the node's jump host or proxy, for clients
    /// that insist on opening their own TCP connection. `None` when the target is reachable directly.
    pub(crate) async fn loopback_bridge(self: &Arc<Self>, session: &Arc<Session>, node: &Node) -> Result<Option<u16>> {
        if matches!(self.effective_via(node)?, Via::Inherit | Via::Direct) {
            return Ok(None);
        }
        // Dial once up front, so an unreachable jump host fails here with a useful message.
        let node = node.clone();
        let first = self.dial(&node, &node.host, node.port_or_default(), Some(&session.id), 0).await?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let (core, session) = (self.clone(), session.clone());
        tokio::spawn(async move {
            let mut ready = Some(first);
            let mut current: Option<tokio::task::JoinHandle<()>> = None;
            loop {
                let accepted = tokio::select! {
                    () = session.cancel.cancelled() => return,
                    accepted = listener.accept() => accepted,
                };
                let Ok((mut local, _)) = accepted else { return };
                // Other programs on this computer can reach the port too. While our client is connected they get
                // nothing. When it reconnects, its previous connection is about to end.
                if let Some(previous) = &mut current
                    && tokio::time::timeout(std::time::Duration::from_secs(3), previous).await.is_err()
                {
                    continue;
                }
                current = None;
                let _ = local.set_nodelay(true);
                let remote = match ready.take() {
                    Some(stream) => Ok(stream),
                    None => core.dial(&node, &node.host, node.port_or_default(), Some(&session.id), 0).await,
                };
                let Ok(mut remote) = remote else { continue };
                let cancel = session.cancel.clone();
                current = Some(tokio::spawn(async move {
                    let (mut from_local, mut to_local) = local.split();
                    let (mut from_remote, mut to_remote) = tokio::io::split(&mut remote);
                    // An RDP connection is over as soon as one side is.
                    tokio::select! {
                        () = cancel.cancelled() => {}
                        _ = tokio::io::copy(&mut from_local, &mut to_remote) => {}
                        _ = tokio::io::copy(&mut from_remote, &mut to_local) => {}
                    }
                }));
            }
        });
        Ok(Some(port))
    }
}
