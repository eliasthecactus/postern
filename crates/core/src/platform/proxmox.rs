//! Proxmox VE: machines, containers and nodes, their consoles, and switching them on and off.

use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};

use bytes::{Buf, Bytes};
use futures_util::{Sink, SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{Method, StatusCode, header};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc,
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::{Access, Asker, Machine, PlatformClient, Reply, encode, form};
use crate::{
    error::{Error, Result},
    model::*,
    net::BoxStream,
    secret::Secret,
    session::{Input, Session, vnc},
    state::{Core, Resolved},
};

fn refused(reply: &Reply, doing: &str) -> Error {
    let body = reply.json();
    let details = body["errors"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some(format!("{k}: {}", v.as_str()?.trim())));
    let mut why: Vec<String> =
        [reply.reason.trim().to_owned(), body["message"].as_str().unwrap_or_default().trim().to_owned()]
            .into_iter()
            .filter(|t| !t.is_empty())
            .chain(details)
            .collect();
    why.dedup();
    let why = if why.is_empty() { format!("HTTP {}", reply.status.as_u16()) } else { why.join("; ") };
    let message = format!("{doing} failed: {}", why.chars().take(400).collect::<String>());
    if reply.status == StatusCode::UNAUTHORIZED { Error::Auth(message) } else { Error::Protocol(message) }
}

/// `node/pve1`, `qemu/100` and `lxc/101` in the API.
fn api_path(machine: &Machine) -> Result<String> {
    let place = encode(&machine.place);
    match machine.id.split_once('/') {
        Some(("node", _)) => Ok(format!("/nodes/{place}")),
        Some((kind @ ("qemu" | "lxc"), number)) if number.parse::<u32>().is_ok() => {
            Ok(format!("/nodes/{place}/{kind}/{number}"))
        }
        _ => Err(Error::invalid("This entry is damaged. Refresh its folder.")),
    }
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

impl PlatformClient {
    pub(super) async fn proxmox_sign_in(&self, who: Asker<'_>, resolved: Resolved) -> Result<Access> {
        let login = &resolved.login;
        if self.platform.api_token {
            // The first request shows whether it is right.
            let token = format!("PVEAPIToken={}={}", login.username, login.password.expose());
            return Ok(Access {
                token: Secret::new(token),
                extra: String::new(),
                username: login.username.clone(),
                since: Instant::now(),
                _login: resolved,
            });
        }
        // Without a realm Proxmox refuses the name. `pam` is where root and other system users are.
        let username =
            if login.username.contains('@') { login.username.clone() } else { format!("{}@pam", login.username) };
        let mut password = login.password.expose().to_owned();
        let mut challenge: Option<String> = None;
        loop {
            let mut fields = vec![("username", username.as_str()), ("password", password.as_str())];
            if let Some(ticket) = &challenge {
                fields.push(("tfa-challenge", ticket));
            }
            let request = self
                .request(Method::POST, &format!("{}/api2/json/access/ticket", self.base()))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Full::new(Bytes::from(form(&fields))))
                .map_err(|e| Error::invalid(e.to_string()))?;
            let reply = self.send(who, request).await?;
            if !reply.status.is_success() {
                return Err(refused(&reply, "Signing in to Proxmox"));
            }
            let data = &reply.json()["data"];
            let ticket =
                data["ticket"].as_str().ok_or_else(|| Error::Protocol("This is not a Proxmox server.".into()))?;
            if data["NeedTFA"] == 1 && challenge.is_none() {
                password = format!("totp:{}", self.one_time_code(who, login).await?);
                challenge = Some(ticket.to_owned());
                continue;
            }
            return Ok(Access {
                token: Secret::new(ticket),
                extra: data["CSRFPreventionToken"].as_str().unwrap_or_default().to_owned(),
                username,
                since: Instant::now(),
                _login: resolved,
            });
        }
    }

    fn proof(&self, access: &Access) -> Vec<(header::HeaderName, String)> {
        if self.platform.api_token {
            return vec![(header::AUTHORIZATION, access.token.expose().to_owned())];
        }
        vec![
            (header::COOKIE, format!("PVEAuthCookie={}", encode(access.token.expose()))),
            (header::HeaderName::from_static("csrfpreventiontoken"), access.extra.clone()),
        ]
    }

    async fn proxmox(
        &self,
        who: Asker<'_>,
        method: Method,
        path: &str,
        fields: &[(&str, &str)],
        doing: &str,
    ) -> Result<Value> {
        let mut again = true;
        loop {
            let access = self.access(who).await?;
            let mut request = self.request(method.clone(), &format!("{}/api2/json{path}", self.base()));
            for (name, value) in self.proof(&access) {
                request = request.header(name, value);
            }
            let body = if fields.is_empty() { String::new() } else { form(fields) };
            if method == Method::POST {
                request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            }
            let request = request.body(Full::new(Bytes::from(body))).map_err(|e| Error::invalid(e.to_string()))?;
            let reply = self.send(who, request).await?;
            if reply.status.is_success() {
                return Ok(reply.json()["data"].take());
            }
            if reply.status == StatusCode::UNAUTHORIZED {
                self.forget(&access).await;
                if again && !self.platform.api_token {
                    again = false;
                    continue;
                }
            }
            return Err(refused(&reply, doing));
        }
    }

    pub(super) async fn proxmox_list(&self, who: Asker<'_>) -> Result<Vec<Machine>> {
        let all = self.proxmox(who, Method::GET, "/cluster/resources", &[], "Reading the machines").await?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let mut out = Vec::new();
        for item in all.as_array().into_iter().flatten() {
            let kind = match item["type"].as_str() {
                Some("qemu") => "vm",
                Some("lxc") => "container",
                Some("node") => "node",
                _ => continue,
            };
            // Templates cannot be started.
            if item["template"] == 1 {
                continue;
            }
            let id = text(&item["id"]);
            let name = item["name"]
                .as_str()
                .map_or_else(|| if kind == "node" { text(&item["node"]) } else { id.clone() }, str::to_owned);
            out.push(Machine {
                id,
                kind,
                name,
                protocol: Protocol::Proxmox,
                host: if kind == "node" { self.host_of_node(&text(&item["node"])) } else { String::new() },
                tags: text(&item["tags"]).split([';', ',', ' ']).filter(|t| !t.is_empty()).map(str::to_owned).collect(),
                power: match item["status"].as_str() {
                    Some("running" | "online") => "on",
                    Some("paused" | "suspended") => "suspended",
                    Some("stopped" | "offline") => "off",
                    _ => "",
                },
                place: text(&item["node"]),
                ..Machine::default()
            });
        }
        Ok(out)
    }

    /// The address of a node is only known for the one that was entered.
    fn host_of_node(&self, node: &str) -> String {
        if self.host().split('.').next() == Some(node) { self.host().to_owned() } else { String::new() }
    }

    pub(super) async fn proxmox_power(&self, who: Asker<'_>, id: &str, action: &str) -> Result<()> {
        let machine = self.machine(who, id).await?;
        let path = api_path(&machine)?;
        if machine.kind == "node" {
            return Err(Error::invalid("Nodes are not switched from here."));
        }
        if machine.kind == "container" && action == "reset" {
            return Err(Error::invalid("A container cannot be reset. Stop and start it."));
        }
        let action = if machine.power == "suspended" && action == "start" { "resume" } else { action };
        self.proxmox(who, Method::POST, &format!("{path}/status/{action}"), &[], "That").await.map(drop)
    }

    pub(super) async fn proxmox_address(&self, who: Asker<'_>, id: &str) -> Result<String> {
        let machine = self.machine(who, id).await?;
        let path = api_path(&machine)?;
        let doing = "Asking for the address";
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        Ok(match machine.kind {
            "container" => {
                let found = self.proxmox(who, Method::GET, &format!("{path}/interfaces"), &[], doing).await?;
                usable_address(
                    found.as_array().into_iter().flatten().flat_map(|i| [text(&i["inet"]), text(&i["inet6"])]),
                )
            }
            "vm" => {
                let path = format!("{path}/agent/network-get-interfaces");
                let found = self.proxmox(who, Method::GET, &path, &[], doing).await?;
                let interfaces = found["result"].as_array().into_iter().flatten();
                usable_address(
                    interfaces
                        .flat_map(|i| i["ip-addresses"].as_array().into_iter().flatten())
                        .map(|a| text(&a["ip-address"])),
                )
            }
            _ => machine.host,
        })
    }

    /// Opens a console and returns its stream with the ticket that is also its password.
    async fn proxmox_console(
        &self,
        who: Asker<'_>,
        machine: &Machine,
        text: bool,
    ) -> Result<(WebSocketStream<BoxStream>, Value)> {
        let path = api_path(machine)?;
        let call = if text { "termproxy" } else { "vncproxy" };
        let fields: &[(&str, &str)] = match (text, machine.kind) {
            (false, _) => &[("websocket", "1")],
            (true, "vm") => &[("serial", "serial0")],
            _ => &[],
        };
        let console = self.proxmox(who, Method::POST, &format!("{path}/{call}"), fields, "Opening the console").await?;
        let port = console["port"].as_str().map(str::to_owned).unwrap_or_else(|| console["port"].to_string());
        let ticket = console["ticket"].as_str().unwrap_or_default();
        let access = self.access(who).await?;
        let path =
            format!("{}/api2/json{path}/vncwebsocket?{}", self.base(), form(&[("port", &port), ("vncticket", ticket)]));
        Ok((self.websocket(who, &path, "binary", &self.proof(&access)).await?, console))
    }
}

/// The bytes inside binary WebSocket messages as one stream.
struct Bytestream {
    socket: WebSocketStream<BoxStream>,
    pending: Bytes,
}

impl AsyncRead for Bytestream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        while self.pending.is_empty() {
            match ready!(self.socket.poll_next_unpin(cx)) {
                Some(Ok(Message::Binary(bytes))) => self.pending = bytes,
                Some(Ok(Message::Text(text))) => self.pending = Bytes::copy_from_slice(text.as_bytes()),
                Some(Ok(Message::Close(_))) | None => return Poll::Ready(Ok(())),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Poll::Ready(Err(std::io::Error::other(e))),
            }
        }
        let n = buf.remaining().min(self.pending.len());
        buf.put_slice(&self.pending[..n]);
        self.pending.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Bytestream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<std::io::Result<usize>> {
        let socket = Pin::new(&mut self.socket);
        ready!(Sink::<Message>::poll_ready(socket, cx)).map_err(std::io::Error::other)?;
        let message = Message::Binary(Bytes::copy_from_slice(data));
        Pin::new(&mut self.socket).start_send(message).map_err(std::io::Error::other)?;
        // Without this the bytes would wait for the next write.
        let _ = Pin::new(&mut self.socket).poll_flush(cx).map_err(std::io::Error::other)?;
        Poll::Ready(Ok(data.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Sink::<Message>::poll_flush(Pin::new(&mut self.socket), cx).map_err(std::io::Error::other)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Sink::<Message>::poll_close(Pin::new(&mut self.socket), cx).map_err(std::io::Error::other)
    }
}

pub(crate) async fn run(core: &Arc<Core>, session: &Arc<Session>, rx: mpsc::Receiver<Input>) -> Result<()> {
    session.progress("Connecting");
    let remote = super::remote(&session.node)?;
    let client = core.platform_client(&remote.platform_id)?;
    let who = Asker { core, session: Some(&session.id), quiet: false };
    let machine = client.machine(who, &remote.id).await?;
    if machine.power != "on" && !machine.power.is_empty() {
        return Err(Error::Protocol(format!("{} is not running. Start it first.", machine.name)));
    }
    let username = client.access(who).await?.username.clone();
    if machine.kind == "vm" && session.request.view.as_deref() != Some("text") {
        // The console starts a moment after its ticket exists.
        let (socket, console) = client.proxmox_console(who, &machine, false).await?;
        let stream: BoxStream = Box::new(Bytestream { socket, pending: Bytes::new() });
        let password = console["password"].as_str().or(console["ticket"].as_str()).unwrap_or_default();
        let login = Login { password: password.into(), ..Login::default() };
        return vnc::serve(core, session, stream, login, &username, rx).await;
    }
    let (socket, console) = client.proxmox_console(who, &machine, true).await?;
    terminal(core, session, socket, &console, &username, rx).await
}

/// The text console: `0:length:text` types, `1:columns:rows:` resizes, `2` says we are still here.
async fn terminal(
    core: &Core,
    session: &Session,
    socket: WebSocketStream<BoxStream>,
    console: &Value,
    username: &str,
    mut rx: mpsc::Receiver<Input>,
) -> Result<()> {
    let (mut writer, mut reader) = socket.split();
    let lost = |e| Error::Network(format!("The connection was lost: {e}"));
    let user = console["user"].as_str().unwrap_or(username);
    let hello = format!("{user}:{}\n", console["ticket"].as_str().unwrap_or_default());
    writer.send(Message::binary(hello.into_bytes())).await.map_err(lost)?;
    let size = |cols: u32, rows: u32| {
        Message::binary(format!("1:{}:{}:", cols.clamp(1, 1000), rows.clamp(1, 1000)).into_bytes())
    };
    let mut greeted = false;
    let mut ping = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            input = rx.recv() => {
                let message = match input {
                    Some(Input::Bytes(bytes)) => Message::binary([format!("0:{}:", bytes.len()).as_bytes(), &bytes].concat()),
                    Some(Input::Resize { cols, rows }) => size(cols, rows),
                    Some(Input::Json(_)) => continue,
                    None => return Ok(()),
                };
                writer.send(message).await.map_err(lost)?;
            }
            _ = ping.tick(), if greeted => writer.send(Message::binary(b"2".to_vec())).await.map_err(lost)?,
            message = async { session.flow.ready().await; reader.next().await } => {
                let bytes = match message {
                    Some(Ok(Message::Binary(bytes))) => bytes.to_vec(),
                    Some(Ok(Message::Text(text))) => text.as_bytes().to_vec(),
                    Some(Ok(Message::Close(_))) | None if greeted => return Ok(()),
                    Some(Ok(Message::Close(_))) | None => {
                        return Err(Error::Auth("Proxmox refused the console.".into()));
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(lost(e)),
                };
                if greeted {
                    session.output(bytes);
                    continue;
                }
                let Some(rest) = bytes.strip_prefix(b"OK") else {
                    return Err(Error::Auth("Proxmox refused the console.".into()));
                };
                greeted = true;
                session.connected(core, username);
                writer.send(size(session.request.cols, session.request.rows)).await.map_err(lost)?;
                if !rest.is_empty() {
                    session.output(rest.to_vec());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_that_others_can_use_win() {
        let pick = |list: &[&str]| usable_address(list.iter().map(|s| (*s).to_owned()));
        assert_eq!(pick(&["127.0.0.1/8", "::1", "fe80::1", "2001:db8::5", "10.0.0.7/24"]), "10.0.0.7");
        assert_eq!(pick(&["127.0.0.1", "fe80::1", "2001:db8::5/64"]), "2001:db8::5");
        assert_eq!(pick(&["", "169.254.3.4"]), "");
    }

    #[test]
    fn a_damaged_id_never_reaches_the_api() {
        let machine = |id: &str| Machine { id: id.into(), place: "pve/../x".into(), ..Machine::default() };
        assert_eq!(api_path(&machine("qemu/100")).unwrap(), "/nodes/pve%2F..%2Fx/qemu/100");
        assert!(api_path(&machine("qemu/100/../..")).is_err());
        assert!(api_path(&machine("storage/x")).is_err());
    }
}
