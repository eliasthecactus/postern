//! Everything a vault holds. Field names are camelCase in JSON and shared with the UI.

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
}

impl Protocol {
    pub fn default_port(self) -> Option<u16> {
        match self {
            Protocol::Ssh | Protocol::Sftp => Some(22),
            Protocol::Rdp => Some(3389),
            Protocol::Vnc => Some(5900),
            Protocol::Telnet => Some(23),
            Protocol::Web => Some(443),
            Protocol::Serial | Protocol::Local | Protocol::App | Protocol::Guacamole | Protocol::Proxmox => None,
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
    pub updated_at: i64,
}

impl Node {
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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Platform {
    pub kind: PlatformKind,
    pub url: String,
    /// The login for the system itself. The login of the folder is for the machines in it, so that the
    /// administrator's password of a hypervisor never goes to a guest.
    pub auth: Auth,
    /// Proxmox: the login is an API token, `user@realm!name` and its secret.
    pub api_token: bool,
    /// Allow http, where anyone on the way can read the password.
    pub insecure: bool,
    /// Look for changes after unlocking and every few minutes, as long as that needs no questions.
    pub auto_refresh: bool,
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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Credential {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub source: CredentialSource,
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
    pub sound: bool,
    pub nla: bool,
    pub admin_session: bool,
    pub keyboard_layout: u32,
    pub gateway: RdpGateway,
    /// Open in the operating system's own client instead of the built-in one.
    pub external: bool,
}

impl Default for RdpOptions {
    fn default() -> Self {
        Self {
            dynamic_size: true,
            width: 1600,
            height: 900,
            scale: 100,
            clipboard: true,
            sound: true,
            nla: true,
            admin_session: false,
            keyboard_layout: 0,
            gateway: RdpGateway::default(),
            external: false,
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
    pub updated_at: i64,
}

/// A pinned SSH host key or TLS certificate.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KnownHost {
    pub id: String,
    /// `ssh`, `rdp` or `vnc`.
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
