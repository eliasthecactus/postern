//! What we agreed to for entries that others can change.
//!
//! In a shared vault, whoever may edit decides where an entry leads and what happens there. A login that only
//! we use, our account in a PAM system, tunnels on our computer and our SSH agent are ours, though. They are
//! used the way we have seen it, and after a change by someone else only when we say so. The same goes for a
//! login that we entered for one machine, when its platform reports another address for it.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    error::{Error, Result},
    model::*,
    prompt::Prompt,
    session::ssh::MAX_JUMPS,
    state::Core,
    vault::Origin,
};

/// So many ways to use one entry are remembered, for example a machine with SSH and with RDP.
const KEPT: usize = 4;

/// Something that needs a yes from us.
struct Matter<'a> {
    /// What the yes is kept under.
    subject: String,
    /// Everything the yes is about. If one of these changes, it is a new question.
    facts: Value,
    login: Option<&'a Auth>,
    title: String,
    message: String,
    detail: Vec<String>,
}

impl Matter<'_> {
    fn digest(&self) -> String {
        Sha256::digest(self.facts.to_string()).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Whether this was set up in the same way before. Another login is another matter.
    fn same(&self, other: &Matter<'_>) -> bool {
        self.facts == other.facts && json!(self.login) == json!(other.login)
    }
}

fn stored(auth: &Auth) -> bool {
    matches!(auth, Auth::Inline { .. } | Auth::Saved { .. } | Auth::Pam { .. })
}

pub(crate) fn is_console(protocol: Protocol) -> bool {
    use Protocol::{Container, Guacamole, Hyperv, Proxmox};
    matches!(protocol, Guacamole | Proxmox | Container | Hyperv)
}

/// Text from others, so that a line break in it does not look like a line of ours.
fn plain(text: &str) -> String {
    text.chars().flat_map(|c| if c.is_control() { c.escape_default().collect() } else { vec![c] }).collect()
}

/// Looks up entries by id, for walks through many of them.
struct Book<'a> {
    doc: &'a Document,
    nodes: HashMap<&'a str, &'a Node>,
}

impl<'a> Book<'a> {
    fn new(doc: &'a Document) -> Self {
        Self { doc, nodes: doc.nodes.iter().map(|n| (n.id.as_str(), n)).collect() }
    }

    /// The entry and the folders around it, as far as it inherits from them.
    fn around(&self, node: &'a Node) -> Vec<&'a Node> {
        let mut all = vec![node];
        while let Some(last) = all.last().filter(|n| !n.is_share_root() && all.len() <= self.nodes.len()) {
            let Some(folder) = last.parent.as_deref().and_then(|p| self.nodes.get(p)) else { break };
            all.push(folder);
        }
        all
    }

    /// The login that an entry uses, and whether it is one that only we have.
    fn login(&self, around: &[&'a Node]) -> Option<(&'a Node, &'a Auth, bool)> {
        let found = around.iter().find(|n| !matches!(n.login(), Auth::Inherit))?;
        let auth = found.login();
        Some((found, auth, stored(auth) && (found.own_auth.is_some() || found.share.is_none())))
    }

    /// The secret that a shared login has us fetch with our own account.
    fn secret(&self, auth: &'a Auth) -> Option<(&'a PamRef, &'a Provider)> {
        let secret = match auth {
            Auth::Pam { secret } => secret,
            Auth::Saved { credential_id } => {
                match &self.doc.credentials.iter().find(|c| c.id == *credential_id)?.source {
                    CredentialSource::Pam { secret } => secret,
                    CredentialSource::Login { .. } => return None,
                }
            }
            _ => return None,
        };
        let provider = self.doc.providers.iter().find(|p| p.id == secret.provider_id)?;
        provider.own_login.then_some((secret, provider))
    }

    /// The way to a server: every proxy and jump host.
    fn route(&self, node: &'a Node, depth: usize) -> Vec<String> {
        let around = self.around(node);
        match around.iter().map(|n| &n.via).find(|v| !matches!(v, Via::Inherit)) {
            None | Some(Via::Inherit | Via::Direct) => Vec::new(),
            Some(Via::Socks5 { host, port, .. } | Via::Http { host, port, .. }) => vec![format!("{host}:{port}")],
            Some(Via::Ssh { connection_id }) if *connection_id == node.id => Vec::new(),
            Some(Via::Ssh { connection_id }) => match self.nodes.get(connection_id.as_str()) {
                Some(jump) if depth < MAX_JUMPS => {
                    let mut way = self.route(jump, depth + 1);
                    way.push(format!("{}:{}", jump.host, jump.port_or_default()));
                    way
                }
                _ => vec![connection_id.clone()],
            },
        }
    }

    /// What is asked about the login itself, and the line for it.
    fn who(&self, auth: Option<&'a Auth>, mine: bool) -> Option<(Value, String)> {
        if mine {
            return Some((json!("own"), "Login: your own".into()));
        }
        let (secret, provider) = self.secret(auth?)?;
        let mut facts = vec![&provider.id, &provider.url, &secret.secret_id, &secret.username, &secret.domain];
        let mut line =
            format!("Login: secret {} from {}, with your account", plain(&secret.secret_id), plain(&provider.url));
        // Without the proxy, the password goes to the server itself.
        let proxy = "proxy".to_owned();
        if secret.proxy {
            facts.push(&proxy);
            line.push_str(", through its proxy");
        }
        let facts = json!(facts);
        Some((facts, line))
    }

    /// A connection: an entry of a shared vault, or a machine that a platform reports.
    fn connection(&self, node: &'a Node) -> Option<Matter<'a>> {
        // These send no login anywhere. Programs have a question of their own.
        if node.kind == NodeKind::Folder
            || matches!(node.protocol, Protocol::Web | Protocol::App | Protocol::Local | Protocol::Serial)
        {
            return None;
        }
        let around = self.around(node);
        let shared = around.iter().any(|n| n.share.is_some());
        if !shared && node.remote.is_none() {
            return None;
        }
        let login = self.login(&around);
        let mine = login.is_some_and(|(_, _, mine)| mine);
        let auth = login.map(|(_, auth, _)| auth);
        let who = self.who(auth, mine);
        let mut to = format!("{}:{}", plain(&node.host), node.port_or_default());
        if let Some(remote) = &node.remote {
            let platform = self.nodes.get(remote.platform_id.as_str())?;
            let typed_here = mine && login.is_some_and(|(at, _, _)| at.id == node.id);
            if !typed_here || is_console(node.protocol) {
                return self.machines(platform, auth, mine);
            }
            return Some(Matter {
                subject: node.id.clone(),
                facts: json!({ "to": [node.protocol, node.host, node.port_or_default()] }),
                login: auth,
                title: format!("Is {} here now?", plain(&node.name)),
                message: format!(
                    "{} reports another address than before. Your login for this machine would go there.",
                    plain(&platform.name)
                ),
                detail: vec![format!("Server: {to}")],
            });
        }

        let mut detail = Vec::new();
        let way = self.route(node, 0);
        if !way.is_empty() {
            to.push_str(&format!(", through {}", plain(&way.join(", then "))));
        }
        detail.push(format!("Server: {to}"));
        let mut facts = json!({ "to": [node.protocol, node.host, node.port_or_default()], "way": way });
        let mut needed = false;
        if let Some((fact, line)) = who {
            (facts["login"], needed) = (fact, true);
            detail.push(line);
        }
        let gateway = &node.rdp.gateway;
        if node.protocol == Protocol::Rdp && !gateway.host.trim().is_empty() {
            facts["gateway"] = json!([gateway.host, gateway.prefer_direct]);
            detail.push(format!("Gateway: {}", plain(&gateway.host)));
            let source = self.doc.credentials.iter().find(|c| c.id == gateway.credential_id).map(|c| &c.source);
            if let Some(CredentialSource::Pam { secret }) = source
                && let Some(provider) = self.doc.providers.iter().find(|p| p.id == secret.provider_id && p.own_login)
            {
                facts["gatewayLogin"] = json!([provider.id, provider.url, secret.secret_id]);
                detail.push(format!(
                    "Login for the gateway: secret {} from {}, with your account",
                    plain(&secret.secret_id),
                    plain(&provider.url)
                ));
                needed = true;
            }
        }
        if node.protocol == Protocol::Rdp && !node.rdp.drives.is_empty() {
            needed = true;
            facts["drives"] = json!(node.rdp.drives);
            for drive in &node.rdp.drives {
                let how = if drive.read_only { "read" } else { "read and change" };
                detail.push(format!("The server may {how} your folder {}", plain(&drive.path)));
            }
        }
        if node.protocol == Protocol::Ssh {
            let ssh = &node.ssh;
            let command = ssh.startup_command.trim();
            if !command.is_empty() {
                (facts["run"], needed) = (command.into(), true);
                detail.push(format!("Runs there after signing in: {}", plain(command)));
            }
            for f in &ssh.forwards {
                needed = true;
                let host = if f.bind_host.is_empty() { "localhost" } else { &f.bind_host };
                let from = format!("{}:{}", plain(host), f.bind_port);
                let target = format!("{}:{}", plain(&f.target_host), f.target_port);
                let start = if f.auto_start { ", starts by itself" } else { "" };
                detail.push(match f.kind {
                    ForwardKind::Local => format!("Tunnel: {from} here leads to {target} there{start}"),
                    ForwardKind::Remote => format!("Tunnel: {from} there leads to {target} here{start}"),
                    ForwardKind::Dynamic => format!("Tunnel: {from} here is a proxy into that network{start}"),
                });
            }
            let tunnels = ssh
                .forwards
                .iter()
                .map(|f| json!([f.kind, f.bind_host, f.bind_port, f.target_host, f.target_port, f.auto_start]));
            facts["tunnels"] = tunnels.collect();
            if ssh.agent_forwarding {
                (facts["agent"], needed) = (true.into(), true);
                detail.push("The server may use the keys in your SSH agent".into());
            }
        }
        needed.then(|| Matter {
            subject: node.id.clone(),
            facts,
            login: auth.filter(|_| mine),
            title: format!("Connect to {} like this?", plain(&node.name)),
            message: "Others can change this entry of a shared vault. You are asked once, and again after a change."
                .into(),
            detail,
        })
    }

    fn platform_facts(&self, folder: &'a Node, platform: &'a Platform) -> (Value, Vec<String>) {
        let (url, way) = (platform.url.trim(), self.route(folder, 0));
        let mut line = format!("Address: {}", plain(url));
        if !way.is_empty() {
            line.push_str(&format!(", through {}", plain(&way.join(", then "))));
        }
        (json!({ "platform": [platform.kind, url, platform.insecure], "way": way }), vec![line])
    }

    /// The login for the machines of a shared platform. Which machines those are is up to the platform.
    fn machines(&self, folder: &'a Node, auth: Option<&'a Auth>, mine: bool) -> Option<Matter<'a>> {
        let platform = folder.platform.as_ref().filter(|_| folder.share.is_some())?;
        let (fact, line) = self.who(auth, mine)?;
        let (mut facts, mut detail) = self.platform_facts(folder, platform);
        facts["login"] = fact;
        detail.push(line);
        Some(Matter {
            subject: format!("{}/machines", folder.id),
            facts,
            login: auth.filter(|_| mine),
            title: format!("Use your login for the machines of {}?", plain(&folder.name)),
            message: "Others can change this folder of a shared vault. Your login goes to every machine that this address reports, when you connect to it.".into(),
            detail,
        })
    }

    /// Running the program of a shared platform, with the sign-in that it has.
    fn tool(&self, folder: &Node, platform: &Platform) -> Matter<'a> {
        let server = platform.run_on.as_deref().map(|id| match self.nodes.get(id) {
            Some(server) => (format!("{}:{}", server.host, server.port_or_default()), self.route(server, 0)),
            None => (id.to_owned(), Vec::new()),
        });
        let mut detail = vec![match &server {
            None => "Runs on: this computer, as you".to_owned(),
            Some((server, _)) => format!("Runs on: {}", plain(server)),
        }];
        let usual = platform.program.trim().is_empty();
        detail.push(format!("Program: {}", if usual { "the usual one".into() } else { plain(&platform.program) }));
        for (what, value) in [("Works on", &platform.scope), ("Part of it", &platform.area)] {
            if !value.trim().is_empty() {
                detail.push(format!("{what}: {}", plain(value)));
            }
        }
        Matter {
            subject: format!("{}/platform", folder.id),
            facts: json!({ "tool": [platform.kind, platform.program, platform.scope, platform.area], "on": server }),
            login: None,
            title: format!("Run a program for {}?", plain(&folder.name)),
            message:
                "Others can change this folder of a shared vault. Its program works with the rights that you have \
                      there. You are asked once, and again after a change."
                    .into(),
            detail,
        }
    }

    /// Signing in to a shared platform.
    fn platform(&self, folder: &'a Node) -> Option<Matter<'a>> {
        let platform = folder.platform.as_ref().filter(|_| folder.share.is_some())?;
        if platform.kind.runs_commands() {
            return Some(self.tool(folder, platform));
        }
        let (auth, mine) = (platform.login(), platform.own_auth.as_ref().is_some_and(stored));
        let (fact, line) = self.who(Some(auth), mine)?;
        let (mut facts, mut detail) = self.platform_facts(folder, platform);
        facts["login"] = fact;
        detail.push(line);
        Some(Matter {
            subject: format!("{}/platform", folder.id),
            facts,
            login: mine.then_some(auth),
            title: format!("Sign in to {} with your login?", plain(&folder.name)),
            message: "Others can change this folder of a shared vault. You are asked once, and again after a change."
                .into(),
            detail,
        })
    }

    fn all(&self) -> HashMap<String, Matter<'a>> {
        let nodes = self.doc.nodes.iter();
        let matters = nodes.flat_map(|node| {
            if node.kind != NodeKind::Folder {
                return [self.connection(node), None];
            }
            if node.platform.is_none() || node.share.is_none() {
                return [None, None];
            }
            let login = self.login(&self.around(node));
            let mine = login.is_some_and(|(_, _, mine)| mine);
            [self.platform(node), self.machines(node, login.map(|(_, auth, _)| auth), mine)]
        });
        matters.flatten().map(|m| (m.subject.clone(), m)).collect()
    }
}

/// Runs with every change, before it is saved. What we set up ourselves needs no question later.
pub(crate) fn settle(doc: &mut Document, before: &Document, origin: Origin) {
    if doc.shares.is_empty() && doc.nodes.iter().all(|n| n.remote.is_none()) {
        doc.agreed.clear();
        return;
    }
    if origin == Origin::Here {
        let (now, then) = (Book::new(doc).all(), Book::new(before).all());
        let new = now.into_iter().filter(|(subject, m)| !then.get(subject).is_some_and(|old| old.same(m)));
        let new: Vec<_> = new.map(|(subject, m)| (subject, vec![m.digest()])).collect();
        doc.agreed.extend(new);
    }
    let known: HashSet<&str> = doc.nodes.iter().map(|n| n.id.as_str()).collect();
    doc.agreed.retain(|subject, _| known.contains(subject.split('/').next().unwrap_or_default()));
}

impl Core {
    /// Asks before our own login, a command or a tunnel is used in a way that we have not seen yet.
    /// `platform` is for signing in to the system behind a folder.
    pub(crate) async fn agree(&self, node: &Node, platform: bool, session: Option<&str>, quiet: bool) -> Result<()> {
        // Something may change again while the dialog is open. Then it was a yes to something else.
        loop {
            let open = self.read(|doc| {
                let book = Book::new(doc);
                let matter = if platform { book.platform(node) } else { book.connection(node) };
                Ok(matter.and_then(|m| {
                    let digest = m.digest();
                    let known = doc.agreed.get(&m.subject).is_some_and(|all| all.contains(&digest));
                    let prompt = Prompt::Confirm {
                        title: m.title,
                        message: m.message,
                        detail: m.detail.join("\n"),
                        confirm: match platform {
                            true if node.platform.as_ref().is_some_and(|p| p.kind.runs_commands()) => "Run it",
                            true => "Sign in",
                            false => "Connect",
                        }
                        .into(),
                    };
                    (!known).then_some((m.subject, digest, prompt))
                }))
            })?;
            let Some((subject, digest, prompt)) = open else { return Ok(()) };
            if quiet || self.prompter.ask(session, prompt).await? != Value::Bool(true) {
                return Err(Error::Cancelled);
            }
            self.mutate_from(Origin::Server, |doc| {
                let all = doc.agreed.entry(subject).or_default();
                all.push(digest);
                let extra = all.len().saturating_sub(KEPT);
                all.drain(..extra);
                Ok(())
            })?;
        }
    }
}
