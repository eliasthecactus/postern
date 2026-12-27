//! Opens the secrets of a Secret Server the way its own launchers do: straight to the computer that a secret is for,
//! or through the proxy of Secret Server or of a distributed engine.

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Value, json};

use super::{Lease, PamClient, SecretSummary, expect_ok, send, text};
use crate::{
    error::{Error, Result},
    model::{Auth, Login, Node, PamRef, Protocol, ProviderKind},
    prompt::{Field, Prompt, Prompter},
    state::Resolved,
};

/// How long a secret that was read to launch it waits for its session. Reading it twice would ask for the reason
/// twice, and give a checked-out password back in between.
const KEPT: Duration = Duration::from_secs(120);
const PROXY_IS_FOR: &str = "The proxy of Secret Server is for SSH and RDP only.";
const MOST_FOLDERS: usize = 20_000;
const MOST_SECRETS: usize = 2_000;

/// What reading a secret brought.
#[derive(Default)]
pub(super) struct Opened {
    pub name: String,
    pub login: Login,
    pub lease: Option<Lease>,
    /// The reason that was given, for the requests that follow.
    pub comment: String,
    /// The user may use the password but not see it.
    pub hidden: bool,
    template: String,
    site: Option<u64>,
    proxied: bool,
    recorded: bool,
    host: String,
    port: Option<u16>,
    url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
}

/// How someone wants to open a secret. What is missing comes from the secret and its launchers.
#[derive(Clone, Debug, Default)]
pub struct Wish {
    pub protocol: Option<Protocol>,
    pub files: bool,
    pub proxy: bool,
    pub host: String,
    /// For an entry in the vault. No session follows.
    pub save: bool,
}

/// A session through the proxy of Secret Server.
pub struct Proxied {
    /// Where the proxy is, and the login that was made for this session.
    pub node: Node,
    pub resolved: Resolved,
    /// The account on the computer behind it.
    pub user: String,
}

#[derive(Debug, Default)]
struct Launcher {
    id: u64,
    name: String,
    kind: Option<(Protocol, bool)>,
    /// Only these computers, or every computer but these.
    listed: Vec<String>,
    only_listed: bool,
}

impl Launcher {
    fn read(record: &Value) -> Self {
        let first = |keys: &[&str]| keys.iter().map(|k| text(&record[*k])).find(|t| !t.is_empty()).unwrap_or_default();
        let name = first(&["launcherName", "launcherTypeName", "name"]);
        let words = [name.as_str(), &text(&record["customLauncherProcessName"]), &text(&record["application"])];
        let listed = record["restrictedHosts"].as_array().into_iter().flatten().map(|h| text(&h["value"]));
        Self {
            id: first(&["launcherId", "launcherTypeId", "id"]).parse().unwrap_or_default(),
            kind: words.iter().find_map(|w| protocol_of(w)),
            listed: if record["restrictedHost"] == true { listed.filter(|h| !h.is_empty()).collect() } else { vec![] },
            only_listed: record["approvedList"] == true,
            name,
        }
    }

    fn lists(&self, host: &str) -> bool {
        self.listed.iter().any(|h| h.eq_ignore_ascii_case(host))
    }

    fn allows(&self, host: &str) -> bool {
        self.listed.is_empty() || self.lists(host) == self.only_listed
    }
}

/// The protocol that the name of a launcher or template stands for, and whether it is about files.
fn protocol_of(name: &str) -> Option<(Protocol, bool)> {
    let name = name.to_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
    // "WordPress" has "rdp" in it.
    let word =
        |wanted: &str| name.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(wanted) || w.ends_with(wanted));
    Some(if has(&["sftp", "winscp", "filezilla"]) || word("scp") {
        (Protocol::Ssh, true)
    } else if has(&["remote desktop", "mstsc"]) || word("rdp") {
        (Protocol::Rdp, false)
    } else if has(&["ssh", "putty", "kitty", "securecrt"]) {
        (Protocol::Ssh, false)
    } else if has(&["telnet"]) {
        (Protocol::Telnet, false)
    } else if has(&["vnc"]) {
        (Protocol::Vnc, false)
    } else if has(&["website", "browser"]) || word("web") {
        (Protocol::Web, false)
    } else {
        return None;
    })
}

/// "web01", "web01:2222" or "ssh://web01:2222".
fn address(text: &str) -> (String, Option<u16>) {
    let text = text.trim();
    let text = text.split_once("://").map_or(text, |(_, rest)| rest.split('/').next().unwrap_or_default());
    match text.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') || host.starts_with('[') => match port.parse() {
            Ok(port) => (crate::net::bare(host).to_owned(), Some(port)),
            Err(_) => (text.to_owned(), None),
        },
        _ => (crate::net::bare(text).to_owned(), None),
    }
}

/// Some secrets are for several computers, which are then in one field.
fn hosts(field: &str) -> Vec<String> {
    field.split([',', ';', ' ', '\n', '\t', '\r']).filter(|h| !h.is_empty()).map(str::to_owned).collect()
}

pub(super) fn number(id: &str) -> Result<u64> {
    // The id becomes a part of the path, so only the numeric form is accepted.
    id.trim().parse().map_err(|_| Error::invalid("Secret Server ids are numbers."))
}

impl Opened {
    pub fn new(body: &Value) -> Self {
        let flag = |key: &str| body[key] == true;
        Self {
            name: text(&body["name"]),
            template: text(&body["secretTemplateName"]),
            site: body["siteId"].as_u64(),
            proxied: flag("proxyEnabled"),
            recorded: flag("sessionRecordingEnabled"),
            ..Self::default()
        }
    }

    /// Picks up what says where the secret is for.
    pub fn note(&mut self, field: &str, value: &str) {
        let name: String = field.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
        let value = value.trim();
        match name.as_str() {
            "machine" | "machinename" | "server" | "servername" | "host" | "hostname" | "computer" | "computername"
            | "fqdn" | "ip" | "ipaddress" | "address"
                if self.host.is_empty() =>
            {
                self.host = value.to_owned();
            }
            "port" => self.port = self.port.or(value.parse().ok()),
            "url" | "website" if self.url.is_empty() => self.url = value.to_owned(),
            _ => {}
        }
    }

    /// For secrets without a launcher that we know.
    fn guess(&self) -> Option<(Protocol, bool)> {
        let template = self.template.to_lowercase();
        let about = |words: &[&str]| words.iter().any(|w| template.contains(w));
        protocol_of(&template).or_else(|| {
            if about(&["windows", "active directory"]) {
                Some((Protocol::Rdp, false))
            } else if about(&["unix", "linux", "cisco"]) || !self.login.private_key.is_empty() {
                Some((Protocol::Ssh, false))
            } else {
                (self.host.is_empty() && !self.url.is_empty()).then_some((Protocol::Web, false))
            }
        })
    }
}

impl PamClient {
    fn is_delinea(&self) -> Result<()> {
        match self.provider.kind {
            ProviderKind::SecretServer | ProviderKind::DelineaPlatform => Ok(()),
            _ => Err(Error::invalid("Only the secrets of a Secret Server can be opened like this.")),
        }
    }

    fn keep(self: &Arc<Self>, id: u64, opened: Opened) {
        {
            let mut all = self.opened.lock().unwrap();
            if self.closed.load(Ordering::SeqCst) {
                return;
            }
            all.insert(id, (Instant::now(), opened));
        }
        let client = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(KEPT).await;
            if let Some(client) = client.upgrade() {
                client.opened.lock().unwrap().retain(|_, (since, _)| since.elapsed() < KEPT);
            }
        });
    }

    /// A secret that was read a moment ago to launch it, or else a fresh one.
    pub(super) async fn opened(
        self: &Arc<Self>,
        id: u64,
        prompter: &Prompter,
        session: Option<&str>,
    ) -> Result<Opened> {
        let kept = self.opened.lock().unwrap().remove(&id);
        match kept {
            Some((since, opened)) if since.elapsed() < KEPT => Ok(opened),
            _ => self.delinea_read(id, prompter, session).await,
        }
    }

    /// All folders that the user may see, in no particular order.
    pub async fn folders(&self, prompter: &Prompter) -> Result<Vec<Folder>> {
        self.is_delinea()?;
        let records = self.delinea_list("folders", &[], MOST_FOLDERS, prompter).await?;
        Ok(records
            .iter()
            .map(|r| Folder {
                id: text(&r["id"]),
                name: text(&r["folderName"]),
                // The top level has no parent, or "-1".
                parent: r["parentFolderId"].as_u64().filter(|p| *p > 0).map(|p| p.to_string()),
            })
            .collect())
    }

    pub async fn secrets_in(&self, folder: &str, prompter: &Prompter) -> Result<Vec<SecretSummary>> {
        self.is_delinea()?;
        let folder = number(folder)?.to_string();
        let query = [
            ("filter.folderId", folder.as_str()),
            ("filter.includeSubFolders", "false"),
            ("filter.includeRestricted", "true"),
        ];
        let records = self.delinea_list("secrets", &query, MOST_SECRETS, prompter).await?;
        Ok(records.iter().map(super::delinea::summary).collect())
    }

    async fn launchers(&self, id: u64, prompter: &Prompter) -> Result<Vec<Launcher>> {
        let id = id.to_string();
        let records = self.delinea_list("launchers/secret", &[("filter.secretId", &id)], 100, prompter).await?;
        Ok(records.iter().map(Launcher::read).collect())
    }

    /// Works out how to open a secret, and asks for what neither it nor its launchers say. The secret itself waits
    /// here for the session, which comes next.
    pub async fn launch(self: &Arc<Self>, id: &str, wish: &Wish, prompter: &Prompter) -> Result<(Node, bool)> {
        self.is_delinea()?;
        let id = number(id)?;
        let opened = self.opened(id, prompter, None).await?;
        // Not every version has the list, and not everyone may read it.
        let launchers = self.launchers(id, prompter).await.unwrap_or_else(|e| {
            tracing::debug!("no list of launchers: {e}");
            Vec::new()
        });
        let wants_proxy = wish.proxy || opened.proxied;
        let has_proxy = |protocol: Protocol| matches!(protocol, Protocol::Ssh | Protocol::Rdp);
        let known = match wish.protocol {
            Some(protocol) => Some((protocol, wish.files)),
            None => {
                let mut kinds: Vec<_> = launchers.iter().filter_map(|l| l.kind).collect();
                kinds.sort_by_key(|(protocol, _)| wants_proxy && !has_proxy(*protocol));
                kinds.first().copied().or_else(|| opened.guess())
            }
        };
        let (protocol, files) = match known {
            Some(kind) => kind,
            None => (Self::ask_protocol(&opened.name, &launchers, prompter).await?, false),
        };
        let mut node = Node { name: opened.name.clone(), protocol, ..Node::default() };
        let proxy = wants_proxy && has_proxy(protocol);
        // A website has no proxy, and Secret Server opens it without one too. Anything else would go around it.
        if wants_proxy && !proxy && (wish.proxy || protocol != Protocol::Web) {
            return Err(Error::invalid(PROXY_IS_FOR));
        }
        if protocol == Protocol::Web {
            node.web.url = if opened.url.is_empty() { opened.host.clone() } else { opened.url.clone() };
            node.web_address().map_err(|_| Error::invalid("This secret holds no address of a website."))?;
        } else {
            let launcher = launchers.iter().find(|l| l.kind.is_some_and(|(p, _)| p == protocol));
            let asked = self.computer(id, &opened, launcher, wish, prompter).await?;
            (node.host, node.port) = address(&asked);
            if node.port.is_none() && !proxy {
                // The proxy reads this field by itself.
                node.port = opened.port;
            }
        }
        if opened.recorded && !proxy {
            let message =
                format!("Secret Server wants sessions with “{}” to be recorded. Postern does not", opened.name);
            let prompt = if wish.save {
                Prompt::Confirm {
                    title: "Save without a recording?".into(),
                    message: format!("{message} record them, and a saved connection does not ask again."),
                    detail: String::new(),
                    confirm: "Save anyway".into(),
                }
            } else {
                Prompt::Confirm {
                    title: "Connect without a recording?".into(),
                    message: format!("{message} record them."),
                    detail: match protocol {
                        Protocol::Web => node.web.url.clone(),
                        _ => format!("{} to {}", if files { "Files" } else { "Session" }, node.host),
                    },
                    confirm: "Connect anyway".into(),
                }
            };
            if prompter.ask(None, prompt).await? != Value::Bool(true) {
                return Err(Error::Cancelled);
            }
        }
        node.auth = Auth::Pam {
            secret: PamRef {
                provider_id: self.provider.id.clone(),
                secret_id: id.to_string(),
                label: opened.name.clone(),
                proxy,
                ..PamRef::default()
            },
        };
        if !wish.save && protocol != Protocol::Web {
            self.keep(id, opened);
        }
        Ok((node, files))
    }

    /// The name of the account, which is there also when the password is not for the user's eyes.
    pub async fn account(self: &Arc<Self>, id: &str, prompter: &Prompter) -> Result<String> {
        if self.is_delinea().is_err() {
            return Ok(self.fetch(id, prompter, None).await?.login.username);
        }
        let id = number(id)?;
        let opened = self.opened(id, prompter, None).await?;
        let name = opened.login.username.clone();
        // The password is often next.
        self.keep(id, opened);
        Ok(name)
    }

    async fn ask_protocol(name: &str, launchers: &[Launcher], prompter: &Prompter) -> Result<Protocol> {
        const WAYS: [(&str, Protocol); 4] = [
            ("SSH", Protocol::Ssh),
            ("Remote Desktop (RDP)", Protocol::Rdp),
            ("VNC", Protocol::Vnc),
            ("Telnet", Protocol::Telnet),
        ];
        let names: Vec<_> = launchers.iter().map(|l| l.name.as_str()).filter(|n| !n.is_empty()).collect();
        let message = if names.is_empty() {
            "Secret Server does not say how to open this secret.".to_owned()
        } else {
            format!("Postern does not know what Secret Server opens it with: {}.", names.join(", "))
        };
        let field = Field::text("way", "Connect with", WAYS[0].0).one_of(WAYS.map(|(label, _)| label.to_owned()));
        let answer = prompter.fields(None, &format!("Open {name}"), &message, vec![field]).await?;
        let way = answer.get("way").and_then(|a| WAYS.iter().find(|(label, _)| label == a));
        way.map(|(_, protocol)| *protocol).ok_or(Error::Cancelled)
    }

    /// The computer to connect to. An account of a domain has none of its own, so the launcher asks for it.
    async fn computer(
        &self,
        id: u64,
        opened: &Opened,
        launcher: Option<&Launcher>,
        wish: &Wish,
        prompter: &Prompter,
    ) -> Result<String> {
        let refused = |host: &str| Error::Pam(format!("Secret Server does not allow this secret on {host}."));
        let allowed = |host: &str| launcher.is_none_or(|l| l.allows(&address(host).0) || l.allows(host));
        if !wish.host.trim().is_empty() {
            let host = wish.host.trim();
            return if allowed(host) { Ok(host.to_owned()) } else { Err(refused(host)) };
        }
        let own = hosts(&opened.host);
        let mut choice: Vec<String> = own.iter().filter(|h| allowed(h)).cloned().collect();
        if choice.is_empty()
            && let Some(launcher) = launcher.filter(|l| l.only_listed)
        {
            choice.clone_from(&launcher.listed);
        }
        if choice.is_empty() && !own.is_empty() {
            return Err(refused(&opened.host));
        }
        if let [only] = choice.as_slice() {
            return Ok(only.clone());
        }
        let last = self.computers.lock().unwrap().get(&id).cloned().unwrap_or_default();
        let field = if choice.is_empty() {
            Field::text("host", "Computer", &last)
        } else {
            let value = choice.iter().find(|h| **h == last).unwrap_or(&choice[0]).clone();
            Field::text("host", "Computer", &value).one_of(choice)
        };
        let title = format!("Open {}", opened.name);
        let mut answer = prompter.fields(None, &title, "", vec![field]).await?;
        let host = answer.remove("host").unwrap_or_default().trim().to_owned();
        if host.is_empty() {
            return Err(Error::Cancelled);
        }
        if !allowed(&host) {
            return Err(refused(&host));
        }
        self.computers.lock().unwrap().insert(id, host.clone());
        Ok(host)
    }

    /// Has Secret Server open its proxy for one session. The login is made for that and works for a short time.
    pub async fn proxy(
        self: &Arc<Self>,
        id: &str,
        node: &Node,
        prompter: &Prompter,
        session: Option<&str>,
    ) -> Result<Proxied> {
        self.is_delinea()?;
        let id = number(id)?;
        let (path, protocol, name, port) = match node.protocol {
            Protocol::Rdp => ("rdpproxy", Protocol::Rdp, "remote desktop", 3390),
            Protocol::Ssh | Protocol::Sftp => ("sshproxy", Protocol::Ssh, "SSH", 22),
            _ => return Err(Error::invalid(PROXY_IS_FOR)),
        };
        let opened = self.opened(id, prompter, session).await?;
        let launchers = self.launchers(id, prompter).await?;
        let launcher = launchers.iter().find(|l| l.kind.is_some_and(|(p, _)| p == protocol)).ok_or_else(|| {
            Error::Pam(format!("This secret has no launcher for {name}. The proxy of Secret Server needs one."))
        })?;
        let machine = match node.port {
            Some(port) if Some(port) != node.protocol.default_port() => format!("{}:{port}", node.host),
            _ => node.host.clone(),
        };
        let token = self.delinea_token(prompter).await?;
        let url = format!("{}/v1/secrets/{path}", self.delinea_api(&token).await?);
        let args = json!({ "secretId": id, "launcherType": launcher.id, "machine": machine, "siteId": opened.site });
        let mut request = self.http.post(url).bearer_auth(&token).json(&args);
        if !opened.comment.is_empty() {
            request = request.query(&[("autoComment", &opened.comment)]);
        }
        let (status, body) = send(request).await?;
        self.forget_if_expired(status).await;
        let body = expect_ok(status, body, "Opening the proxy of Secret Server")?;
        let (host, own_port) = address(&text(&body["host"]));
        if host.is_empty() {
            return Err(Error::Pam("Secret Server did not say where its proxy is.".into()));
        }
        let port =
            body["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).or(own_port).unwrap_or(port);
        let login = Login {
            username: text(&body["username"]),
            domain: text(&body["domain"]),
            password: text(&body["password"]).into(),
            ..Login::default()
        };
        let user = if opened.login.username.is_empty() { login.username.clone() } else { opened.login.username };
        Ok(Proxied {
            node: Node { host, port: Some(port), ..node.clone() },
            resolved: Resolved { login, lease: opened.lease },
            user,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launchers_are_known_by_their_names() {
        for (name, kind) in [
            ("Remote Desktop", Some((Protocol::Rdp, false))),
            ("RDP Launcher", Some((Protocol::Rdp, false))),
            ("wfreerdp.exe", Some((Protocol::Rdp, false))),
            ("PuTTY", Some((Protocol::Ssh, false))),
            ("Unix Account (SSH)", Some((Protocol::Ssh, false))),
            ("WinSCP", Some((Protocol::Ssh, true))),
            ("SFTP over SSH", Some((Protocol::Ssh, true))),
            ("Website Login", Some((Protocol::Web, false))),
            ("Web Password", Some((Protocol::Web, false))),
            ("WordPress", None),
            ("SQL Server", None),
            ("", None),
        ] {
            assert_eq!(protocol_of(name), kind, "{name}");
        }
        let custom = json!({ "launcherId": 12, "launcherName": "Jump", "customLauncherProcessName": "putty.exe" });
        assert_eq!(Launcher::read(&custom).kind, Some((Protocol::Ssh, false)));
    }

    #[test]
    fn restricted_hosts_are_a_list_of_the_only_ones_or_of_the_others() {
        let read = |only: bool, on: bool| {
            Launcher::read(&json!({ "restrictedHost": on, "approvedList": only,
                                    "restrictedHosts": [{ "category": "", "value": "dc01" }] }))
        };
        assert!(read(true, true).allows("DC01") && !read(true, true).allows("web01"));
        assert!(!read(false, true).allows("dc01") && read(false, true).allows("web01"));
        assert!(read(false, false).allows("dc01"));
    }

    #[test]
    fn addresses_come_with_and_without_a_port() {
        for (text, host, port) in [
            ("web01", "web01", None),
            (" web01:2222 ", "web01", Some(2222)),
            ("ssh://web01:2222/", "web01", Some(2222)),
            ("fe80::1", "fe80::1", None),
            ("[fe80::1]:22", "fe80::1", Some(22)),
            ("web01:abc", "web01:abc", None),
        ] {
            assert_eq!(address(text), (host.to_owned(), port), "{text}");
        }
    }
}
