//! Apache Guacamole: its connections as entries, and their screens through its WebSocket tunnel.
//!
//! The view draws, and this module carries the messages. The token of the Guacamole session stays here.

use std::{sync::Arc, time::Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{Method, StatusCode, header};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use super::{Access, Asker, Listing, Machine, PlatformClient, Reply, encode, form};
use crate::{
    error::{Error, Result},
    model::*,
    secret::Secret,
    session::{Input, Session},
    state::{Core, Resolved},
};

/// Splits `4.sync,3.123;` into its elements. Lengths count characters, not bytes.
pub fn instructions(mut text: &str) -> Vec<Vec<&str>> {
    let mut all = Vec::new();
    let mut current = Vec::new();
    while let Some((length, rest)) = text.split_once('.') {
        let Ok(length) = length.parse::<usize>() else { break };
        // Text without special characters is the rule, and drawings are long.
        let end = match rest.as_bytes().get(..length) {
            Some(head) if head.is_ascii() => length,
            _ => match rest.char_indices().nth(length) {
                Some((at, _)) => at,
                None => break,
            },
        };
        current.push(&rest[..end]);
        text = rest.get(end + 1..).unwrap_or_default();
        match rest.as_bytes().get(end) {
            Some(b',') => {}
            Some(b';') => all.push(std::mem::take(&mut current)),
            _ => break,
        }
    }
    all
}

pub fn instruction(elements: &[&str]) -> String {
    elements.iter().map(|e| format!("{}.{e}", e.chars().count())).collect::<Vec<_>>().join(",") + ";"
}

/// What the view may still send while the vault is locked. Without these answers the server would end the session.
pub fn keeps_alive(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else { return false };
    let all = instructions(text);
    let length: usize = all.iter().map(|i| instruction(i).len()).sum();
    !all.is_empty() && length == text.len() && all.iter().all(|i| matches!(i[0], "sync" | "ack" | "nop"))
}

fn meaning(code: &str) -> Option<&'static str> {
    Some(match code {
        "514" => "The server behind Guacamole did not answer in time.",
        "515" => "Guacamole could not reach the server, or the server reported an error.",
        "516" => "Guacamole does not know this connection any more.",
        "517" | "521" => "This connection is in use elsewhere.",
        "519" => "Guacamole cannot reach the server.",
        "520" => "The server behind Guacamole is not available.",
        "522" => "Guacamole ended the session because it was idle.",
        "523" => "Guacamole ended the session.",
        "513" | "797" => "Guacamole allows no more sessions at the moment.",
        "769" => "The server behind Guacamole refused the login that is stored in Guacamole.",
        "771" => "Your Guacamole account may not use this connection.",
        "512" => "Guacamole reported an internal error.",
        "768" => "Guacamole refused the request.",
        "776" => "The session with Guacamole ran out of time.",
        _ => return None,
    })
}

fn refused(reply: &Reply, doing: &str) -> Error {
    let body = reply.json();
    let why = body["message"].as_str().filter(|m| !m.is_empty()).map(|m| m.chars().take(300).collect::<String>());
    let why = why.unwrap_or_else(|| format!("HTTP {}", reply.status.as_u16()));
    match reply.status {
        StatusCode::NOT_FOUND => {
            Error::Protocol("There is no Guacamole at this address. Check the path, which is often /guacamole.".into())
        }
        StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => Error::Auth(format!("{doing} was refused: {why}")),
        _ => Error::Protocol(format!("{doing} failed: {why}")),
    }
}

/// Connections and groups, however deeply they are nested.
fn collect(source: &str, group: &Value, parent: Option<&str>, out: &mut Vec<Machine>) {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    for item in group["childConnections"].as_array().into_iter().flatten() {
        out.push(Machine {
            id: format!("{source}/c/{}", text(&item["identifier"])),
            kind: "connection",
            name: text(&item["name"]),
            group: parent.map(str::to_owned),
            protocol: Protocol::Guacamole,
            tags: item["protocol"].as_str().map(str::to_owned).into_iter().collect(),
            ..Machine::default()
        });
    }
    for item in group["childConnectionGroups"].as_array().into_iter().flatten() {
        // A balancing group is one thing to connect to, and Guacamole picks the server.
        let balancing = item["type"] == "BALANCING";
        let id = format!("{source}/g/{}", text(&item["identifier"]));
        out.push(Machine {
            id: id.clone(),
            kind: if balancing { "connection" } else { "group" },
            name: text(&item["name"]),
            group: parent.map(str::to_owned),
            protocol: Protocol::Guacamole,
            ..Machine::default()
        });
        if !balancing {
            collect(source, item, Some(&id), out);
        }
    }
}

impl PlatformClient {
    pub(super) async fn guacamole_sign_in(&self, who: Asker<'_>, resolved: Resolved) -> Result<Access> {
        let mut code: Option<String> = None;
        loop {
            let login = &resolved.login;
            let mut fields = vec![("username", login.username.as_str()), ("password", login.password.expose())];
            if let Some(code) = &code {
                fields.push(("guac-totp", code));
            }
            let request = self
                .request(Method::POST, &format!("{}/api/tokens", self.base()))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Full::new(Bytes::from(form(&fields))))
                .map_err(|e| Error::invalid(e.to_string()))?;
            let reply = self.send(who, request).await?;
            let body = reply.json();
            if let Some(token) = body["authToken"].as_str().filter(|_| reply.status.is_success()) {
                let own = body["dataSource"].as_str();
                let all = body["availableDataSources"].as_array().into_iter().flatten().filter_map(Value::as_str);
                let mut sources: Vec<&str> = own.into_iter().chain(all).collect();
                let mut seen = std::collections::HashSet::new();
                sources.retain(|s| seen.insert(*s));
                return Ok(Access {
                    token: Secret::new(token),
                    extra: sources.join(","),
                    username: login.username.clone(),
                    since: Instant::now(),
                    _login: resolved,
                });
            }
            let wants_code = body["expected"].as_array().into_iter().flatten().any(|f| f["name"] == "guac-totp");
            if wants_code && code.is_none() {
                code = Some(self.one_time_code(who, login).await?);
                continue;
            }
            return Err(refused(&reply, "Signing in to Guacamole"));
        }
    }

    async fn guacamole_get(&self, who: Asker<'_>, path: &str) -> Result<Value> {
        let reply = self.guacamole_ask(who, path).await?;
        if reply.status.is_success() { Ok(reply.json()) } else { Err(refused(&reply, "Reading the connections")) }
    }

    async fn guacamole_ask(&self, who: Asker<'_>, path: &str) -> Result<Reply> {
        let mut again = true;
        loop {
            let access = self.access(who).await?;
            let request = self
                .request(Method::GET, &format!("{}{path}", self.base()))
                .header("Guacamole-Token", access.token.expose())
                .body(Full::default())
                .map_err(|e| Error::invalid(e.to_string()))?;
            let reply = self.send(who, request).await?;
            // Tokens expire when they are not used for a while.
            if again && matches!(reply.status, StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED) {
                self.forget(&access).await;
                again = false;
                continue;
            }
            return Ok(reply);
        }
    }

    pub(super) async fn guacamole_list(&self, who: Asker<'_>) -> Result<Listing> {
        let mut out = Listing::default();
        let mut problem = None;
        let sources = self.access(who).await?.extra.clone();
        for source in sources.split(',').filter(|s| !s.is_empty()) {
            let path = format!("/api/session/data/{}/connectionGroups/ROOT/tree", encode(source));
            let reply = self.guacamole_ask(who, &path).await?;
            match reply.status {
                s if s.is_success() => collect(source, &reply.json(), None, &mut out.machines),
                // Some sources only know users.
                StatusCode::NOT_FOUND => {}
                _ => match refused(&reply, "Reading the connections") {
                    e @ Error::Auth(_) => return Err(e),
                    e => {
                        out.silent.push(format!("{source}/"));
                        problem = Some(e);
                    }
                },
            }
        }
        match problem {
            Some(e) if out.machines.is_empty() => Err(e),
            _ => Ok(out),
        }
    }
}

pub(crate) async fn run(core: &Arc<Core>, session: &Arc<Session>, mut rx: mpsc::Receiver<Input>) -> Result<()> {
    session.progress("Connecting");
    let remote = super::remote(&session.node)?;
    let client = core.platform_client(&remote.platform_id)?;
    let who = Asker { core, session: Some(&session.id), quiet: false };
    let mut parts = remote.id.splitn(3, '/');
    let (Some(source), Some(kind), Some(id)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Error::invalid("This entry is damaged. Refresh its folder."));
    };
    // A cheap request first: it renews an expired token, which a WebSocket could only fail with.
    client.guacamole_get(who, "/api/session/data").await.or_else(|e| match e {
        Error::Protocol(_) => Ok(Value::Null),
        e => Err(e),
    })?;
    let access = client.access(who).await?;
    let request = &session.request;
    let zone = request.timezone.clone().unwrap_or_default();
    let (width, height) = (request.width.clamp(200, 8192).to_string(), request.height.clamp(200, 8192).to_string());
    let dpi = (96 * request.scale.clamp(100, 400) / 100).to_string();
    let mut fields = vec![
        ("token", access.token.expose()),
        ("GUAC_DATA_SOURCE", source),
        ("GUAC_ID", id),
        ("GUAC_TYPE", kind),
        ("GUAC_WIDTH", &width),
        ("GUAC_HEIGHT", &height),
        ("GUAC_DPI", &dpi),
        ("GUAC_IMAGE", "image/png"),
        ("GUAC_IMAGE", "image/jpeg"),
        ("GUAC_IMAGE", "image/webp"),
        ("GUAC_AUDIO", "audio/L8"),
        ("GUAC_AUDIO", "audio/L16"),
    ];
    if !zone.is_empty() {
        fields.push(("GUAC_TIMEZONE", &zone));
    }
    let path = format!("{}/websocket-tunnel?{}", client.base(), form(&fields));
    let socket = client.websocket(who, &path, "guacamole", &[]).await?;
    let (mut writer, mut reader) = socket.split();

    let lost = |e| Error::Network(format!("The connection was lost: {e}"));
    let mut connected = false;
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tokio::select! {
            input = rx.recv() => match input {
                Some(Input::Bytes(bytes)) => {
                    let text = String::from_utf8(bytes).map_err(|_| Error::invalid("Not a Guacamole message."))?;
                    writer.send(Message::text(text)).await.map_err(lost)?;
                }
                Some(_) => {}
                None => return Ok(()),
            },
            _ = ping.tick() => {
                let now = (now() * 1000).to_string();
                writer.send(Message::text(instruction(&["", "ping", &now]))).await.map_err(lost)?;
            }
            message = async { session.flow.ready().await; reader.next().await } => match message {
                Some(Ok(Message::Text(text))) => {
                    // The tunnel talks to itself in instructions without a name.
                    if text.starts_with("0.,") {
                        continue;
                    }
                    // An error ends the session. The server would only keep an empty tunnel open for a while.
                    if text.contains("5.error,")
                        && let Some(found) = instructions(&text).into_iter().find(|i| i[0] == "error" && i.len() > 2)
                    {
                        let why = meaning(found[2]).map_or_else(|| found[1].to_owned(), str::to_owned);
                        return Err(Error::Protocol(why));
                    }
                    if !connected {
                        connected = true;
                        session.connected(core, &access.username);
                        session.event(json!({ "type": "guacamole" }));
                    }
                    session.frame(text.as_bytes().to_vec());
                }
                Some(Ok(Message::Close(frame))) => {
                    let code = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                    return meaning(&code).map_or(Ok(()), |why| Err(Error::Protocol(why.to_owned())));
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(lost(e)),
                None => return Err(Error::Network("The server closed the connection.".into())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_are_split_by_characters() {
        let text = "4.sync,3.123;3.png,4.gr\u{fc}n;5.error,2.no,3.519;";
        assert_eq!(instructions(text), [vec!["sync", "123"], vec!["png", "gr\u{fc}n"], vec!["error", "no", "519"]]);
        assert_eq!(instruction(&["png", "gr\u{fc}n"]), "3.png,4.gr\u{fc}n;");
        assert!(instructions("9.short;").is_empty());
        assert!(instructions("x").is_empty());
    }

    #[test]
    fn a_locked_vault_lets_only_the_heartbeat_through() {
        assert!(keeps_alive(b"4.sync,3.123;"));
        assert!(keeps_alive(b"3.ack,1.1,2.OK,1.0;4.sync,1.1;"));
        assert!(!keeps_alive(b"3.key,2.65,1.1;"));
        assert!(!keeps_alive(b"4.sync,3.123;3.key,2.65,1.1;"));
        assert!(!keeps_alive(b"4.sync,3.123;3.key,2.65,1.1"));
        assert!(!keeps_alive(b""));
    }

    #[test]
    fn groups_become_folders_and_balancers_do_not() {
        let tree = json!({ "childConnections": [{ "name": "a", "identifier": "1", "protocol": "ssh" }],
            "childConnectionGroups": [
                { "name": "G", "identifier": "2", "type": "ORGANIZATIONAL", "childConnections": [{ "name": "b", "identifier": "3" }] },
                { "name": "B", "identifier": "4", "type": "BALANCING", "childConnections": [{ "name": "c", "identifier": "5" }] }] });
        let mut out = Vec::new();
        collect("db", &tree, None, &mut out);
        let seen: Vec<_> = out.iter().map(|m| (m.id.as_str(), m.kind, m.group.as_deref())).collect();
        assert_eq!(
            seen,
            [
                ("db/c/1", "connection", None),
                ("db/g/2", "group", None),
                ("db/c/3", "connection", Some("db/g/2")),
                ("db/g/4", "connection", None)
            ]
        );
    }
}
