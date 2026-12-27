//! Systems that manage machines of their own: Guacamole, Proxmox VE, vCenter and ESXi through their APIs, and
//! Docker, Kubernetes, Hyper-V, AWS, Azure and Google Cloud through their command-line programs.
//!
//! A folder in the vault stands for the system, and its machines are entries in that folder. Everything
//! else about them (favourites, notes, logins, jump hosts) works like for any other connection.

pub mod cli;
pub mod guacamole;
pub mod proxmox;
mod sync;
mod vsphere;

pub(crate) use sync::tidy;

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, StatusCode, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio_tungstenite::{WebSocketStream, tungstenite::client::IntoClientRequest};
use url::Url;

use crate::{
    error::{Error, Result},
    model::*,
    net::{BoxStream, tls},
    prompt::Field,
    secret::Secret,
    state::{Core, Resolved},
    totp::Totp,
    vault::Origin,
};

const MAX_BODY: usize = 64 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(30);
/// More than that is no list that anybody works with, and a hostile system could fill the memory.
const MAX_MACHINES: usize = 50_000;

/// One entry a platform reports.
#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    /// The id of the group it is in.
    pub group: Option<String>,
    pub protocol: Protocol,
    pub host: String,
    pub tags: Vec<String>,
    /// `on`, `off`, `suspended`, or empty when the platform does not say.
    pub power: &'static str,
    /// The Proxmox node it runs on. Machines move, so this is not part of the id.
    pub place: String,
}

/// Who is asking. Without a person in front of it, nothing may open a dialog.
#[derive(Clone, Copy)]
pub struct Asker<'a> {
    pub core: &'a Arc<Core>,
    pub session: Option<&'a str>,
    pub quiet: bool,
}

struct Access {
    /// Guacamole: the token. Proxmox: the ticket or API token. vSphere: the session cookie.
    token: Secret,
    /// Proxmox: the token that protects against forged requests. Guacamole: the data sources, by comma.
    extra: String,
    username: String,
    since: Instant,
    /// Keeps a password from a PAM system checked out while the session on the platform lasts.
    _login: Resolved,
}

pub struct PlatformClient {
    /// The folder, for its name and for the way to reach the system.
    node: Node,
    platform: Platform,
    url: Url,
    access: tokio::sync::Mutex<Option<Arc<Access>>>,
    http: tokio::sync::Mutex<Option<http1::SendRequest<Full<Bytes>>>>,
    /// Certificates accepted "just this once", until the vault is locked.
    accepted: Mutex<HashSet<String>>,
    machines: Mutex<HashMap<String, Machine>>,
    /// The login was refused. Trying it again in the background could lock the account.
    refused: AtomicBool,
}

/// What a platform reports.
#[derive(Debug, Default)]
struct Listing {
    machines: Vec<Machine>,
    /// Parts of the system that did not answer, as beginnings of ids. Nothing is known about what is in them.
    silent: Vec<String>,
    /// An empty list means that there is nothing. Elsewhere it can also mean that the account lost its rights.
    sure: bool,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: hyper::HeaderMap,
    /// Proxmox explains errors in the status line.
    pub reason: String,
    pub body: Bytes,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

pub fn form(fields: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish()
}

impl PlatformClient {
    fn new(node: Node) -> Result<Self> {
        let platform = node.platform.clone().ok_or_else(|| Error::invalid("This folder is not a platform."))?;
        // Those with a program of their own have no address. Nothing ever connects to this one.
        let text = if platform.kind.runs_commands() { "localhost" } else { platform.url.trim().trim_end_matches('/') };
        let text = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
        let mut url =
            Url::parse(&text).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host()).ok_or_else(
                || Error::invalid("Enter the address of the system, for example https://pve.example.com:8006."),
            )?;
        // A login in the address would end up in places where nobody expects one.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        if platform.kind == PlatformKind::Proxmox && url.port().is_none() && !platform.url.contains(":443") {
            let _ = url.set_port(Some(8006));
        }
        let loopback = match url.host() {
            Some(url::Host::Domain(d)) => d == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        if url.scheme() == "http" && !loopback && !platform.insecure {
            return Err(Error::invalid(
                "This address is not encrypted, so the password could be read on the way. Use https, or allow it in the settings of the folder.",
            ));
        }
        Ok(Self {
            node,
            platform,
            url,
            access: tokio::sync::Mutex::default(),
            http: tokio::sync::Mutex::default(),
            accepted: Mutex::default(),
            machines: Mutex::default(),
            refused: AtomicBool::default(),
        })
    }

    pub fn name(&self) -> &str {
        &self.node.name
    }

    fn host(&self) -> &str {
        self.url.host_str().unwrap_or_default()
    }

    fn port(&self) -> u16 {
        self.url.port_or_known_default().unwrap_or(443)
    }

    /// `host:port` the way a browser writes it, without the default port.
    fn authority(&self) -> String {
        self.url.port().map_or_else(|| self.host().to_owned(), |port| format!("{}:{port}", self.host()))
    }

    /// The path of the address without a slash at its end.
    fn base(&self) -> &str {
        self.url.path().trim_end_matches('/')
    }

    /// A connection to the system, encrypted and with its identity checked.
    async fn stream(&self, who: Asker<'_>) -> Result<BoxStream> {
        who.core.agree(&self.node, true, who.session, who.quiet).await?;
        if who.quiet && !who.core.reaches_quietly(&self.node)? {
            return Err(Error::Cancelled);
        }
        let plain = who.core.dial(&self.node, self.host(), self.port(), who.session, 0).await?;
        if self.url.scheme() == "http" {
            return Ok(plain);
        }
        let (stream, shown) = tls::connect_unverified(plain, self.host()).await?;
        if let Some(problem) = shown.problem {
            let fingerprint = tls::fingerprint(&shown.certificate);
            if !self.accepted.lock().unwrap().contains(&fingerprint) {
                let seen = KnownHost {
                    scheme: "https".into(),
                    host: self.host().into(),
                    port: self.port(),
                    algorithm: "X.509".into(),
                    fingerprint: fingerprint.clone(),
                    ..KnownHost::default()
                };
                if who.quiet
                    && !who.core.pinned("https", self.host(), self.port())?.iter().any(|k| k.fingerprint == fingerprint)
                {
                    return Err(Error::Cancelled);
                }
                who.core.verify_identity(seen, who.session, tls::explain(&problem)).await?;
                self.accepted.lock().unwrap().insert(fingerprint);
            }
        }
        Ok(Box::new(stream))
    }

    async fn send(&self, who: Asker<'_>, request: Request<Full<Bytes>>) -> Result<Reply> {
        // Reading a long list goes on for a while, and must not after the vault was locked.
        if !who.core.is_unlocked() {
            return Err(Error::Locked);
        }
        let mut http = self.http.lock().await;
        let usable = match http.as_mut() {
            Some(sender) => sender.ready().await.is_ok(),
            None => false,
        };
        if !usable {
            *http = None;
            let stream = self.stream(who).await?;
            // This only sets things up. The first words are part of the exchange below.
            let (sender, connection) = http1::handshake(TokioIo::new(stream)).await.map_err(network)?;
            tokio::spawn(connection);
            *http = Some(sender);
        }
        let sender = http.as_mut().unwrap();
        let talk = async {
            let mut response = sender.send_request(request).await.map_err(network)?;
            let reason = response
                .extensions()
                .get::<hyper::ext::ReasonPhrase>()
                .map(|r| String::from_utf8_lossy(r.as_bytes()).into_owned())
                .unwrap_or_default();
            let (status, headers) = (response.status(), std::mem::take(response.headers_mut()));
            let body = Limited::new(response.into_body(), MAX_BODY).collect().await;
            let body = body.map_err(|e| Error::Network(format!("The answer could not be read: {e}")))?.to_bytes();
            Ok(Reply { status, headers, reason, body })
        };
        let result = tokio::time::timeout(PATIENCE, talk)
            .await
            .unwrap_or_else(|_| Err(Error::Network(format!("{} did not answer within 30 seconds.", self.host()))));
        if result.is_err() {
            // A half-read answer would be taken for the next one.
            *http = None;
        }
        result
    }

    fn request(&self, method: Method, path: &str) -> hyper::http::request::Builder {
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, self.authority())
            .header(header::USER_AGENT, "Postern")
    }

    async fn websocket(
        &self,
        who: Asker<'_>,
        path: &str,
        protocol: &'static str,
        headers: &[(header::HeaderName, String)],
    ) -> Result<WebSocketStream<BoxStream>> {
        let scheme = if self.url.scheme() == "http" { "ws" } else { "wss" };
        let bad = |_| Error::invalid("The address of the system is not usable.");
        let mut request =
            format!("{scheme}://{}{path}", self.authority()).into_client_request().map_err(|_| bad(()))?;
        let list = request.headers_mut();
        list.insert(header::SEC_WEBSOCKET_PROTOCOL, header::HeaderValue::from_static(protocol));
        let origin = format!("{}://{}", self.url.scheme(), self.authority());
        list.insert(header::ORIGIN, origin.parse().map_err(|_| bad(()))?);
        for (name, value) in headers {
            list.insert(name, value.parse().map_err(|_| bad(()))?);
        }
        let stream = self.stream(who).await?;
        let connect = tokio_tungstenite::client_async(request, stream);
        let (socket, _) = tokio::time::timeout(PATIENCE, connect)
            .await
            .map_err(|_| Error::Network(format!("{} did not answer within 30 seconds.", self.host())))?
            .map_err(|e| Error::Network(format!("{} did not open the session: {e}", self.host())))?;
        Ok(socket)
    }

    /// The login for the system. Quiet callers get one only if it is stored here in full.
    async fn login(&self, who: Asker<'_>) -> Result<Resolved> {
        who.core.agree(&self.node, true, who.session, who.quiet).await?;
        if self.platform.own_auth.is_none() {
            who.core.check_reach(self.node.share.as_deref(), &self.platform.auth)?;
        }
        if who.quiet && !who.core.is_silent(self.platform.login())? {
            return Err(Error::Cancelled);
        }
        let auth = match self.platform.login() {
            Auth::Inherit | Auth::None => Auth::Prompt { username: String::new() },
            other => other.clone(),
        };
        let mut resolved = who.core.resolve_auth(&auth, &self.node.name, false, who.session).await?;
        let login = &mut resolved.login;
        if login.username.is_empty() || login.password.is_empty() {
            if who.quiet {
                return Err(Error::Cancelled);
            }
            let fields =
                vec![Field::text("username", "User name", &login.username), Field::secret("password", "Password")];
            let title = format!("Sign in to {}", self.node.name);
            let mut answer = who.core.prompter.fields(who.session, &title, "", fields).await?;
            login.username = answer.remove("username").unwrap_or_default();
            login.password = answer.remove("password").unwrap_or_default().into();
        }
        // "DOMAIN\user" is what people type, and the domain field is where imports put it.
        if !login.domain.is_empty() && !login.username.contains(['@', '\\']) {
            login.username = format!("{}@{}", login.username, login.domain);
        }
        Ok(resolved)
    }

    async fn one_time_code(&self, who: Asker<'_>, login: &Login) -> Result<String> {
        if let Some(seed) = login.totp.some() {
            return Ok(Totp::parse(seed)?.now());
        }
        if who.quiet {
            return Err(Error::Cancelled);
        }
        let title = format!("Sign in to {}", self.node.name);
        let fields = vec![Field::text("code", "One-time code", "")];
        let mut answer = who.core.prompter.fields(who.session, &title, "", fields).await?;
        Ok(answer.remove("code").unwrap_or_default().trim().to_owned())
    }

    /// The running session on the system, or a new one.
    async fn access(&self, who: Asker<'_>) -> Result<Arc<Access>> {
        let mut access = self.access.lock().await;
        // Proxmox tickets last two hours.
        let fresh = |a: &Arc<Access>| {
            self.platform.kind != PlatformKind::Proxmox || a.since.elapsed() < Duration::from_secs(5400)
        };
        if let Some(access) = access.as_ref().filter(|a| fresh(a)) {
            return Ok(access.clone());
        }
        if who.quiet && self.refused.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let resolved = self.login(who).await?;
        let new = match self.platform.kind {
            PlatformKind::Guacamole => self.guacamole_sign_in(who, resolved).await,
            PlatformKind::Proxmox => self.proxmox_sign_in(who, resolved).await,
            PlatformKind::Vsphere => self.vsphere_sign_in(who, resolved).await,
            _ => Err(Error::Internal("this platform signs in by itself".into())),
        };
        self.refused.store(matches!(new, Err(Error::Auth(_))), Ordering::Relaxed);
        let new = new?;
        Ok(access.insert(Arc::new(new)).clone())
    }

    /// Forgets an expired session, unless someone else has already replaced it.
    async fn forget(&self, used: &Arc<Access>) {
        let mut access = self.access.lock().await;
        if access.as_ref().is_some_and(|a| Arc::ptr_eq(a, used)) {
            *access = None;
        }
    }

    async fn list(&self, who: Asker<'_>) -> Result<Listing> {
        let sure = matches!(self.platform.kind, PlatformKind::Docker | PlatformKind::Kubernetes);
        let whole = |machines| Listing { machines, silent: Vec::new(), sure };
        let found = match self.platform.kind {
            PlatformKind::Guacamole => self.guacamole_list(who).await,
            PlatformKind::Proxmox => self.proxmox_list(who).await.map(whole),
            PlatformKind::Vsphere => self.vsphere_list(who).await.map(whole),
            _ => self.cli_list(who).await.map(whole),
        }?;
        if found.machines.len() > MAX_MACHINES {
            return Err(too_many());
        }
        *self.machines.lock().unwrap() = found.machines.iter().map(|m| (m.id.clone(), m.clone())).collect();
        Ok(found)
    }

    async fn machine(&self, who: Asker<'_>, id: &str) -> Result<Machine> {
        // Machines move between nodes and change their state, so what was seen a while ago does not count.
        let known = self.list(who).await?.machines.into_iter().find(|m| m.id == id);
        known.ok_or_else(|| Error::NotFound(format!("This machine on {}", self.node.name)))
    }
}

fn too_many() -> Error {
    Error::Protocol(format!("The system reports more than {MAX_MACHINES} entries. That cannot be right."))
}

fn network(e: hyper::Error) -> Error {
    Error::Network(format!("The connection to the system was lost: {e}"))
}

/// The first address other computers can probably use: not loopback, not link-local, IPv4 before IPv6.
fn usable_address(found: impl Iterator<Item = String>) -> String {
    let mut best = String::new();
    for text in found {
        let Ok(ip) = text.split('/').next().unwrap_or_default().parse::<std::net::IpAddr>() else { continue };
        match ip {
            std::net::IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() => return v4.to_string(),
            std::net::IpAddr::V6(v6) if best.is_empty() && !v6.is_loopback() && !v6.is_unicast_link_local() => {
                best = v6.to_string();
            }
            _ => {}
        }
    }
    best
}

fn remote(node: &Node) -> Result<&Remote> {
    node.remote.as_ref().ok_or_else(|| Error::invalid("This entry does not belong to a platform."))
}

impl Core {
    pub fn platform_client(&self, id: &str) -> Result<Arc<PlatformClient>> {
        let node = self.node(id)?;
        let mut clients = self.platforms.lock().unwrap();
        // The folder around it decides about the route.
        let same = |c: &&Arc<PlatformClient>| c.node.updated_at == node.updated_at && c.node.parent == node.parent;
        if let Some(client) = clients.get(id).filter(same) {
            return Ok(client.clone());
        }
        let client = Arc::new(PlatformClient::new(node)?);
        clients.insert(id.to_owned(), client.clone());
        Ok(client)
    }

    /// Whether the way there needs nobody at the keyboard: signing in to a jump host may ask something.
    fn reaches_quietly(&self, node: &Node) -> Result<bool> {
        Ok(match self.effective_via(node)? {
            Via::Ssh { connection_id } if connection_id != node.id => {
                self.ssh_alive(&self.node(&connection_id)?).is_some()
            }
            _ => true,
        })
    }

    pub(crate) async fn platform_call(self: &Arc<Self>, method: &str, id: &str, params: &Value) -> Result<Value> {
        let quiet = params["quiet"] == true;
        let who = Asker { core: self, session: None, quiet };
        if method == "platform.refresh" {
            return match self.refresh_platform(who, id).await {
                // Nobody asked for this, so nobody has to hear that it needs a password.
                Err(Error::Cancelled) if quiet => Ok(Value::Null),
                other => other,
            };
        }
        let node = self.node(id)?;
        let remote = remote(&node)?;
        let client = self.platform_client(&remote.platform_id)?;
        let kind = client.platform.kind;
        match method {
            "platform.power" => {
                let action = params["action"].as_str().unwrap_or_default();
                if !["start", "shutdown", "reboot", "stop", "reset", "suspend"].contains(&action) {
                    return Err(Error::invalid("Unknown action."));
                }
                match kind {
                    PlatformKind::Proxmox => client.proxmox_power(who, &remote.id, action).await?,
                    PlatformKind::Vsphere => client.vsphere_power(who, &remote.id, action).await?,
                    PlatformKind::Guacamole => {
                        return Err(Error::invalid("Guacamole cannot switch machines on or off."));
                    }
                    _ => client.cli_power(who, &remote.id, action).await?,
                }
                Ok(Value::Null)
            }
            // The address inside the guest, asked for when it is needed because it changes.
            "platform.address" => {
                let found = match kind {
                    PlatformKind::Proxmox => client.proxmox_address(who, &remote.id).await?,
                    PlatformKind::Guacamole => String::new(),
                    _ => client.machine(who, &remote.id).await?.host,
                };
                if found.is_empty() {
                    return Err(Error::Protocol(format!(
                        "The address of {} is not known. The machine has to run, and most systems know its address \
                         only from a guest agent or VMware Tools in it. You can also enter a host yourself.",
                        node.name
                    )));
                }
                let unedited = node.host == remote.host || node.host.trim().is_empty();
                if unedited && node.host != found {
                    // The first address of a machine is as good as the machine. Another one later is news.
                    let origin = if remote.host.is_empty() { Origin::Here } else { Origin::Platform };
                    self.mutate_from(origin, |doc| {
                        if let Some(node) = doc.nodes.iter_mut().find(|n| n.id == id) {
                            node.host.clone_from(&found);
                            if let Some(remote) = &mut node.remote {
                                remote.host.clone_from(&found);
                            }
                        }
                        Ok(())
                    })?;
                }
                Ok(json!(if unedited { found } else { node.host }))
            }
            "platform.console" if kind == PlatformKind::Vsphere => {
                client.vsphere_console(who, &remote.id, params["browser"] == true).await.map(Value::from)
            }
            _ => Err(Error::Invalid(format!("Unknown method {method:?}."))),
        }
    }
}
