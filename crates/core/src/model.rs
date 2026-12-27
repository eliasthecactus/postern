//! Everything a vault holds. Field names are camelCase in JSON and shared with the UI.

use std::collections::BTreeMap;

use postern_share::{Role, Roster, Signed};
use serde::{Deserialize, Serialize};

use crate::{
    error::{Error, Result},
    secret::Secret,
};

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Document {
    pub name: String,
    pub nodes: Vec<Node>,
    pub credentials: Vec<Credential>,
    pub providers: Vec<Provider>,
    pub snippets: Vec<Snippet>,
    pub known_hosts: Vec<KnownHost>,
    pub history: Vec<HistoryEntry>,
    pub shares: Vec<Share>,
    /// What we said yes to for entries that others can change, by entry. Never leaves this vault.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agreed: BTreeMap<String, Vec<String>>,
    /// Sets of connections that open together.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<Workspace>,
    /// What was deleted, for a while.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trash: Vec<Trashed>,
    /// Opens the files that this vault keeps outside: the history and the recordings. It stays the same when the
    /// master password changes.
    #[serde(skip_serializing_if = "Secret::is_empty")]
    pub files_key: Secret,
    /// There are recordings that only this vault can open.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recorded: bool,
}

/// Tabs that open together, and how they share the window.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub tabs: Vec<Pane>,
    pub updated_at: i64,
}

/// One session, or two halves of a tab.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Pane {
    Split {
        dir: String,
        ratio: f64,
        a: Box<Pane>,
        b: Box<Pane>,
    },
    One {
        node_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        view: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        protocol: Option<Protocol>,
    },
}

/// Things that were deleted together, and come back together.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Trashed {
    pub id: String,
    pub at: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<Node>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub credentials: Vec<Credential>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<Provider>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<Snippet>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<Workspace>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agreed: BTreeMap<String, Vec<String>>,
}

/// A vault that is shared with others through a server. Its entries live in this document like all others
/// and carry its id in their field `share`. The folder at its top has the same id as the shared vault.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Share {
    pub id: String,
    pub name: String,
    pub server: String,
    /// Who created it. Known from the invite, and the beginning of all trust in the member list.
    pub root: String,
    /// Our own id in it, and the seed of the keys behind that id.
    pub me: String,
    pub seed: Secret,
    /// An owner still has to say yes.
    pub waiting: bool,
    /// The keys of all epochs so far.
    pub keys: BTreeMap<u32, Secret>,
    pub roster: Roster,
    /// How far the changes on the server were read.
    pub seq: u64,
    pub synced: BTreeMap<String, Synced>,
    /// The run of the server, and the version of the app, for which everything was compared last.
    pub run: String,
    /// The latest epoch in which everything on the server was read. Nothing new can come from an earlier one.
    pub read: u32,
    /// We are about to leave, and want to keep the entries.
    pub keep: bool,
    /// The latest entries of the member list, for a server that lost them.
    pub log: Vec<Signed>,
    /// The seeds of invites that were made here, to show their codes again.
    pub invites: BTreeMap<String, Secret>,
}

impl Share {
    pub fn role(&self) -> Option<Role> {
        self.roster.role(&self.me)
    }

    pub fn can_edit(&self) -> bool {
        self.role() >= Some(Role::Editor)
    }
}

/// Why the latest version on the server is not in this vault.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gap {
    #[default]
    None,
    /// Something that is not in the shared vault has the same id.
    Taken,
    /// This version of the app does not understand it.
    Newer,
    /// It is damaged, or not by someone who may write.
    Broken,
}

/// The state of an entry that this vault and the server agree on.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Synced {
    pub version: u64,
    pub epoch: u32,
    /// Tells apart two entries with the same version.
    pub sig: String,
    /// The entry as text, to find out later who changed what. Empty after it was deleted.
    pub base: Secret,
    /// The same as it came from the server, if a newer app wrote something into it that this one does not
    /// know. Empty otherwise.
    pub raw: Secret,
    pub by: String,
    pub at: i64,
    /// The hash of what the entry was at that time, if the server has lost it since. Sending the same again
    /// does not make it newer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    pub gap: Gap,
}

impl Trashed {
    /// What the interface gets to see of it.
    pub fn summary(&self) -> serde_json::Value {
        let ids: Vec<&str> = self.nodes.iter().map(|n| n.id.as_str()).collect();
        // The ones that were picked, without what was inside of them.
        let top = self.nodes.iter().filter(|n| n.parent.as_deref().is_none_or(|p| !ids.contains(&p)));
        let names: Vec<&str> = top
            .map(|n| n.name.as_str())
            .chain(self.credentials.iter().map(|x| x.name.as_str()))
            .chain(self.providers.iter().map(|x| x.name.as_str()))
            .chain(self.snippets.iter().map(|x| x.name.as_str()))
            .chain(self.workspaces.iter().map(|x| x.name.as_str()))
            .collect();
        let count = self.nodes.len()
            + self.credentials.len()
            + self.providers.len()
            + self.snippets.len()
            + self.workspaces.len();
        serde_json::json!({ "id": self.id, "at": self.at, "names": names, "count": count })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Folder,
    #[default]
    Connection,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Ssh,
    Sftp,
    Rdp,
    Vnc,
    Telnet,
    Serial,
    Local,
    Web,
    App,
    /// A connection that a Guacamole server makes for us.
    Guacamole,
    /// The console of a machine, container or node on Proxmox VE.
    Proxmox,
    /// A shell inside a container of Docker or Kubernetes.
    Container,
    /// The screen of a machine on Hyper-V.
    Hyperv,
}

impl Protocol {
    pub fn default_port(self) -> Option<u16> {
        match self {
            Protocol::Ssh | Protocol::Sftp => Some(22),
            Protocol::Rdp => Some(3389),
            Protocol::Vnc => Some(5900),
            Protocol::Telnet => Some(23),
            Protocol::Web => Some(443),
            // The port on which a Hyper-V host offers the screens of its machines.
            Protocol::Hyperv => Some(2179),
            Protocol::Serial
            | Protocol::Local
            | Protocol::App
            | Protocol::Guacamole
            | Protocol::Proxmox
            | Protocol::Container => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Node {
    pub id: String,
    pub parent: Option<String>,
    pub order: f64,
    pub kind: NodeKind,
    pub name: String,
    pub color: Option<String>,
    pub notes: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub protocol: Protocol,
    pub host: String,
    pub port: Option<u16>,
    pub mac: String,
    pub auth: Auth,
    pub via: Via,
    pub ssh: SshOptions,
    pub terminal: TerminalOptions,
    pub rdp: RdpOptions,
    pub vnc: VncOptions,
    pub serial: SerialOptions,
    pub local: LocalOptions,
    pub web: WebOptions,
    pub app: AppOptions,
    /// Set on a folder that shows the machines of another system.
    pub platform: Option<Platform>,
    /// Set on the entries inside such a folder.
    pub remote: Option<Remote>,
    /// The shared vault this belongs to.
    pub share: Option<String>,
    /// In a shared vault: a login that only we use, instead of the one that everyone sees.
    pub own_auth: Option<Auth>,
    pub updated_at: i64,
}

impl Node {
    /// The login that counts here: our own, or else the one of the entry.
    pub fn login(&self) -> &Auth {
        self.own_auth.as_ref().unwrap_or(&self.auth)
    }

    /// The folder at the top of a shared vault.
    pub fn is_share_root(&self) -> bool {
        self.share.as_ref() == Some(&self.id)
    }

    pub fn port_or_default(&self) -> u16 {
        self.port.or(self.protocol.default_port()).unwrap_or(0)
    }

    /// The page of a web connection. Only http and https, so a vault cannot open files or other programs.
    pub fn web_address(&self) -> Result<url::Url> {
        let text = if self.web.url.trim().is_empty() { self.host.trim() } else { self.web.url.trim() };
        let text = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
        let url = url::Url::parse(&text).map_err(|_| Error::invalid("Enter a web address for this connection."))?;
        if matches!(url.scheme(), "http" | "https") && url.host().is_some() {
            Ok(url)
        } else {
            Err(Error::invalid("Only http and https addresses can be opened."))
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatformKind {
    #[default]
    Guacamole,
    Proxmox,
    /// vCenter, or a single ESXi host.
    Vsphere,
    Docker,
    Kubernetes,
    Hyperv,
    Aws,
    Azure,
    Gcloud,
}

impl PlatformKind {
    /// Whether it is reached through its command-line program and not through its API.
    pub fn runs_commands(self) -> bool {
        !matches!(self, PlatformKind::Guacamole | PlatformKind::Proxmox | PlatformKind::Vsphere)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Platform {
    pub kind: PlatformKind,
    pub url: String,
    /// The login for the system itself. The login of the folder is for the machines in it, so that the
    /// administrator's password of a hypervisor never goes to a guest.
    pub auth: Auth,
    /// In a shared vault: a login that only we use.
    pub own_auth: Option<Auth>,
    /// Proxmox: the login is an API token, `user@realm!name` and its secret.
    pub api_token: bool,
    /// Allow http, where anyone on the way can read the password.
    pub insecure: bool,
    /// Look for changes after unlocking and every few minutes, as long as that needs no questions.
    pub auto_refresh: bool,
    /// The SSH connection to the server where the command-line program runs. Without one it runs here.
    pub run_on: Option<String>,
    /// Another program than the usual one, such as `podman` for `docker`.
    pub program: String,
    /// Context of Docker or Kubernetes, profile of AWS, subscription of Azure, project of Google Cloud.
    pub scope: String,
    /// Namespace of Kubernetes, region of AWS.
    pub area: String,
}

impl Platform {
    pub fn login(&self) -> &Auth {
        self.own_auth.as_ref().unwrap_or(&self.auth)
    }
}

/// What an entry is on the platform it came from, and what the platform last said about it. A value that
/// still matches is replaced by the next refresh, one that was edited here stays.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Remote {
    /// The id of the folder that is the platform.
    pub platform_id: String,
    pub id: String,
    /// `vm`, `container`, `node`, `connection` or `group`.
    pub kind: String,
    pub name: String,
    pub host: String,
    pub tags: Vec<String>,
}

/// Where a connection gets its credentials.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Auth {
    /// Use whatever the parent folder uses.
    #[default]
    Inherit,
    None,
    /// Ask every time and never store the answer.
    Prompt {
        #[serde(default)]
        username: String,
    },
    Inline {
        #[serde(flatten)]
        login: Login,
    },
    Saved {
        credential_id: String,
    },
    Pam {
        #[serde(flatten)]
        secret: PamRef,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Login {
    pub username: String,
    pub domain: String,
    pub password: Secret,
    pub private_key: Secret,
    pub passphrase: Secret,
    /// Offer the keys held by the running SSH agent.
    pub use_agent: bool,
    /// Base32 TOTP seed, used to answer one-time-code prompts.
    pub totp: Secret,
    /// An OpenSSH certificate for the private key. It is no secret.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub certificate: String,
}

/// A pointer to a secret in a PAM system. The value is fetched at connect time and not stored.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PamRef {
    pub provider_id: String,
    pub secret_id: String,
    pub label: String,
    /// Overrides for secrets that lack these fields.
    pub username: String,
    pub domain: String,
    /// Connect through the proxy of Secret Server or of a distributed engine, which signs in there by itself.
    pub proxy: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Credential {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub source: CredentialSource,
    /// The shared vault this belongs to.
    pub share: Option<String>,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CredentialSource {
    Login {
        #[serde(flatten)]
        login: Login,
    },
    Pam {
        #[serde(flatten)]
        secret: PamRef,
    },
}

impl Default for CredentialSource {
    fn default() -> Self {
        CredentialSource::Login { login: Login::default() }
    }
}

/// How the TCP connection to the target is made.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Via {
    #[default]
    Inherit,
    Direct,
    /// Through another SSH connection in this vault.
    Ssh {
        connection_id: String,
    },
    Socks5 {
        host: String,
        port: u16,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: Secret,
    },
    Http {
        host: String,
        port: u16,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: Secret,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SshOptions {
    pub startup_command: String,
    pub keepalive_seconds: u32,
    pub compression: bool,
    /// Also offer SHA-1 key exchange, CBC ciphers and SHA-1 MACs, for old network equipment.
    pub legacy_algorithms: bool,
    pub agent_forwarding: bool,
    pub forwards: Vec<Forward>,
}

impl Default for SshOptions {
    fn default() -> Self {
        Self {
            startup_command: String::new(),
            keepalive_seconds: 30,
            compression: false,
            legacy_algorithms: false,
            agent_forwarding: false,
            forwards: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    #[default]
    Local,
    Remote,
    /// A SOCKS5 proxy that exits at the server.
    Dynamic,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Forward {
    pub id: String,
    pub name: String,
    pub kind: ForwardKind,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub auto_start: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TerminalOptions {
    pub term: String,
    pub scheme: String,
    pub font_size: Option<u16>,
    pub log_session: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RdpOptions {
    /// Follow the window size, or use `width` x `height`.
    pub dynamic_size: bool,
    pub width: u16,
    pub height: u16,
    pub scale: u32,
    pub clipboard: bool,
    /// Files that are copied here can be pasted there. The other direction always asks.
    pub clipboard_files: bool,
    pub sound: bool,
    pub nla: bool,
    pub admin_session: bool,
    pub keyboard_layout: u32,
    pub gateway: RdpGateway,
    /// Open in the operating system's own client instead of the built-in one.
    pub external: bool,
    /// Fill all screens. Only the operating system's own client can do that.
    pub all_monitors: bool,
    /// Folders of this computer that the server may use. In a shared vault everyone has their own.
    pub drives: Vec<Drive>,
    pub printers: bool,
    pub smart_card: bool,
    pub microphone: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Drive {
    pub name: String,
    pub path: String,
    pub read_only: bool,
}

impl Default for RdpOptions {
    fn default() -> Self {
        Self {
            dynamic_size: true,
            width: 1600,
            height: 900,
            scale: 100,
            clipboard: true,
            clipboard_files: true,
            sound: true,
            nla: true,
            admin_session: false,
            keyboard_layout: 0,
            gateway: RdpGateway::default(),
            external: false,
            all_monitors: false,
            drives: Vec::new(),
            printers: false,
            smart_card: false,
            microphone: false,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RdpGateway {
    pub host: String,
    /// Try the server directly first and only then the gateway.
    pub prefer_direct: bool,
    /// Saved credential for the gateway. Empty means the same login as the server.
    pub credential_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VncOptions {
    pub view_only: bool,
    pub shared: bool,
    pub quality: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SerialOptions {
    pub device: String,
    pub baud: u32,
    pub data_bits: u8,
    pub parity: String,
    pub stop_bits: u8,
    pub flow: String,
}

impl Default for SerialOptions {
    fn default() -> Self {
        Self {
            device: String::new(),
            baud: 115_200,
            data_bits: 8,
            parity: "none".into(),
            stop_bits: 1,
            flow: "none".into(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalOptions {
    pub shell: String,
    pub args: Vec<String>,
    pub cwd: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WebOptions {
    pub url: String,
    pub system_browser: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppOptions {
    pub program: String,
    /// Arguments with `{host}`, `{port}`, `{username}`, `{domain}` and `{name}` placeholders.
    pub args: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    #[default]
    SecretServer,
    DelineaPlatform,
    HashicorpVault,
    CyberarkPvwa,
    CyberarkCcp,
    OnePassword,
    Bitwarden,
}

/// A configured PAM or password-manager backend.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub url: String,
    /// Meaning depends on `kind`: `password`, `token`, `ldap`, `userpass`, `approle`, ...
    pub method: String,
    pub username: String,
    pub domain: String,
    pub password: Secret,
    pub client_id: String,
    pub client_secret: Secret,
    pub token: Secret,
    /// Ask for a one-time code when signing in.
    pub ask_otp: bool,
    /// Vault: KV mount. CyberArk CCP: safe. Platform: Secret Server URL.
    pub scope: String,
    pub namespace: String,
    /// Extra PEM root certificate for servers with a private CA.
    pub ca_pem: String,
    /// Give checked-out secrets back when the session ends.
    pub auto_check_in: bool,
    /// The shared vault this belongs to.
    pub share: Option<String>,
    /// In a shared vault: everyone signs in with their own account, which stays in their own vault.
    pub own_login: bool,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub body: String,
    pub tags: Vec<String>,
    pub send_enter: bool,
    /// The shared vault this belongs to.
    pub share: Option<String>,
    pub updated_at: i64,
}

/// A pinned SSH host key or TLS certificate.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KnownHost {
    pub id: String,
    /// `ssh`, `rdp` or `vnc`. `ssh-ca` is an authority that signs host keys, for all hosts that match.
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    pub added_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HistoryEntry {
    pub id: String,
    pub node_id: String,
    pub name: String,
    pub protocol: Protocol,
    pub target: String,
    pub username: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub outcome: String,
}
