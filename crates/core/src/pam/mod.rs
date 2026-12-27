//! Privileged access management and password-manager backends.
//!
//! Secrets are fetched when a connection opens, held in memory for that connection, and never
//! written to the vault. Every HTTP backend requires TLS, except on the loopback interface.

mod cli;
mod cyberark;
mod delinea;
mod hashicorp;
mod launcher;
mod website;

pub use launcher::{Proxied, Wish};
pub use website::SCHEME;

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use reqwest::{RequestBuilder, StatusCode};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::{
    error::{Error, Result},
    model::{Login, Provider, ProviderKind},
    prompt::{Field, Prompter},
    secret::Secret,
    state::Resolved,
};

/// A check-out. When the last one of a secret is dropped, the secret goes back to the PAM system by itself,
/// also after the vault was locked, and on every path that gives up early.
pub struct Lease {
    client: Arc<PamClient>,
    secret_id: String,
    runtime: tokio::runtime::Handle,
}

impl Lease {
    fn new(client: &Arc<PamClient>, secret_id: &str) -> Self {
        *client.leases.lock().unwrap().entry(secret_id.to_owned()).or_default() += 1;
        Self { client: client.clone(), secret_id: secret_id.to_owned(), runtime: tokio::runtime::Handle::current() }
    }

    /// Leaves the secret checked out until the PAM system ends that itself.
    pub fn keep(self) {
        *self.client.leases.lock().unwrap().entry(self.secret_id.clone()).or_default() += 1;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let client = self.client.clone();
        let last = {
            let mut leases = client.leases.lock().unwrap();
            let count = leases.entry(self.secret_id.clone()).or_default();
            *count = count.saturating_sub(1);
            *count == 0
        };
        if !last || !client.provider.auto_check_in {
            return;
        }
        let id = std::mem::take(&mut self.secret_id);
        self.runtime.spawn(async move {
            // Someone may have connected again in the meantime.
            if client.leases.lock().unwrap().get(&id).is_some_and(|count| *count > 0) {
                return;
            }
            if let Err(e) = client.check_in(&id).await {
                tracing::warn!("check-in failed: {e}");
            }
        });
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    /// A folder to descend into rather than a secret.
    pub folder: bool,
    /// Whether the PAM system itself opens sessions with it.
    pub launch: bool,
}

#[derive(Clone)]
struct Token {
    value: Secret,
    refresh: Secret,
    expires: Option<Instant>,
}

impl Token {
    fn new(value: impl Into<Secret>, lifetime: Option<u64>) -> Self {
        // Renewed a minute early, so a token never expires in the middle of a request.
        let expires = lifetime.map(|s| Instant::now() + Duration::from_secs(s.saturating_sub(60).max(5)));
        Self { value: value.into(), refresh: Secret::default(), expires }
    }

    fn is_valid(&self) -> bool {
        self.expires.is_none_or(|at| Instant::now() < at)
    }
}

pub struct PamClient {
    pub provider: Provider,
    http: reqwest::Client,
    token: Mutex<Option<Token>>,
    /// Secret Server base URL discovered through the Delinea Platform.
    base: Mutex<Option<String>>,
    /// How many live connections use each checked-out secret.
    leases: std::sync::Mutex<HashMap<String, usize>>,
    /// Secrets that were read to launch them, until their session starts.
    opened: std::sync::Mutex<HashMap<u64, (Instant, launcher::Opened)>>,
    /// Where secrets without a computer of their own were used last.
    computers: std::sync::Mutex<HashMap<u64, String>>,
    /// The last sign-in failed. Trying the same password again could lock the account.
    refused: AtomicBool,
    /// The vault was locked, or the provider changed. What is still running may end, but nothing waits here any more.
    closed: AtomicBool,
}

impl PamClient {
    pub fn new(provider: Provider) -> Result<Self> {
        let mut http = reqwest::Client::builder()
            .user_agent("Postern")
            .timeout(Duration::from_secs(30))
            // A redirect could carry the bearer token to another host.
            .redirect(reqwest::redirect::Policy::none());
        if !provider.ca_pem.trim().is_empty() {
            let cert = reqwest::Certificate::from_pem(provider.ca_pem.as_bytes())
                .map_err(|_| Error::invalid("The CA certificate is not valid PEM."))?;
            http = http.add_root_certificate(cert);
        }
        let http = http.build()?;
        Ok(Self {
            provider,
            http,
            token: Mutex::default(),
            base: Mutex::default(),
            leases: std::sync::Mutex::default(),
            opened: std::sync::Mutex::default(),
            computers: std::sync::Mutex::default(),
            refused: AtomicBool::default(),
            closed: AtomicBool::default(),
        })
    }

    /// Forgets the secrets that wait for a session. Their check-outs hold on to this client, so it would stay.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let opened = std::mem::take(&mut *self.opened.lock().unwrap());
        drop(opened);
    }

    /// Signs in and makes one harmless request.
    pub async fn test(&self, prompter: &Prompter) -> Result<String> {
        let found = match self.provider.kind {
            ProviderKind::CyberarkCcp => {
                self.ccp_ping().await?;
                return Ok("The provider answered. Access is checked per account.".into());
            }
            _ => self.search("", prompter).await?,
        };
        Ok(format!("Signed in. {} entries visible.", found.len()))
    }

    /// Whether a request needs nobody at the keyboard. Something typed into a search box is no reason to ask for a
    /// password, and none to repeat one that was refused.
    pub async fn is_ready(&self) -> bool {
        self.token.lock().await.as_ref().is_some_and(Token::is_valid) || self.can_sign_in()
    }

    /// Whether everything for a sign-in is stored, and may still work.
    fn can_sign_in(&self) -> bool {
        let p = &self.provider;
        !self.refused.load(Ordering::SeqCst)
            && match p.kind {
                ProviderKind::SecretServer if p.method == "token" => !p.token.is_empty(),
                ProviderKind::SecretServer => !p.ask_otp && !p.username.is_empty() && !p.password.is_empty(),
                ProviderKind::DelineaPlatform => true,
                _ => false,
            }
    }

    /// Remembers what a server said to a sign-in.
    fn signed_in(&self, status: StatusCode) {
        if status.is_success() || status.is_client_error() {
            self.refused.store(!status.is_success(), Ordering::SeqCst);
        }
    }

    pub async fn search(&self, query: &str, prompter: &Prompter) -> Result<Vec<SecretSummary>> {
        match self.provider.kind {
            ProviderKind::SecretServer | ProviderKind::DelineaPlatform => self.delinea_search(query, prompter).await,
            ProviderKind::HashicorpVault => self.vault_search(query, prompter).await,
            ProviderKind::CyberarkPvwa => self.pvwa_search(query, prompter).await,
            ProviderKind::CyberarkCcp => {
                Err(Error::Pam("The Central Credential Provider cannot list accounts. Enter the object name.".into()))
            }
            ProviderKind::OnePassword => self.op_search(query).await,
            ProviderKind::Bitwarden => self.bw_search(query, prompter).await,
        }
    }

    pub async fn fetch(self: &Arc<Self>, id: &str, prompter: &Prompter, session: Option<&str>) -> Result<Resolved> {
        if id.trim().is_empty() {
            return Err(Error::invalid("No secret is selected for this connection."));
        }
        match self.provider.kind {
            ProviderKind::SecretServer | ProviderKind::DelineaPlatform => {
                self.delinea_fetch(id, prompter, session).await
            }
            ProviderKind::HashicorpVault => self.vault_fetch(id, prompter).await,
            ProviderKind::CyberarkPvwa => self.pvwa_fetch(id, prompter, session).await,
            ProviderKind::CyberarkCcp => self.ccp_fetch(id).await,
            ProviderKind::OnePassword => self.op_fetch(id).await,
            ProviderKind::Bitwarden => self.bw_fetch(id, prompter).await,
        }
    }

    async fn check_in(&self, secret_id: &str) -> Result<()> {
        match self.provider.kind {
            ProviderKind::SecretServer | ProviderKind::DelineaPlatform => self.delinea_check_in(secret_id).await,
            ProviderKind::CyberarkPvwa => self.pvwa_check_in(secret_id).await,
            _ => Ok(()),
        }
    }

    // Shared by the HTTP backends

    fn secure_base(&self, url: &str) -> Result<String> {
        let parsed = url::Url::parse(url.trim())
            .map_err(|_| Error::invalid("Enter the full address, for example https://vault.example.com."))?;
        let loopback = match parsed.host() {
            Some(url::Host::Domain(d)) => d == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        if parsed.scheme() != "https" && !(parsed.scheme() == "http" && loopback) {
            return Err(Error::invalid("Credentials are only fetched over https."));
        }
        Ok(url.trim().trim_end_matches('/').to_owned())
    }

    /// The stored password, or one typed for this sign-in only.
    async fn sign_in_password(&self, prompter: &Prompter, with_otp: bool) -> Result<(String, Secret, String)> {
        let p = &self.provider;
        let mut fields = Vec::new();
        if p.username.is_empty() {
            fields.push(Field::text("username", "User name", ""));
        }
        if p.password.is_empty() {
            fields.push(Field::secret("password", "Password"));
        }
        if with_otp {
            fields.push(Field::text("otp", "One-time code", ""));
        }
        let mut answer = HashMap::new();
        if !fields.is_empty() {
            answer = prompter.fields(None, &format!("Sign in to {}", p.name), &p.url, fields).await?;
        }
        let username = answer.remove("username").unwrap_or_else(|| p.username.clone());
        let password = answer.remove("password").map_or_else(|| p.password.clone(), Secret::from);
        Ok((username, password, answer.remove("otp").unwrap_or_default()))
    }
}

/// Runs a request and returns status and JSON, whatever the status was.
async fn send(request: RequestBuilder) -> Result<(StatusCode, Value)> {
    let response = request.send().await?;
    let status = response.status();
    if status.is_redirection() {
        return Err(Error::Pam("The server redirected the request. Check the address, including its path.".into()));
    }
    let text = response.text().await?;
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    Ok((status, body))
}

/// The explanation a server gave, whichever of the common shapes it used.
fn reason(status: StatusCode, body: &Value) -> String {
    for key in ["message", "Message", "error_description", "ErrorMessage", "ErrorMsg", "error", "errorCode"] {
        if let Some(text) = body[key].as_str().filter(|t| !t.is_empty()) {
            return text.chars().take(300).collect();
        }
    }
    let errors: Vec<_> = body["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if errors.is_empty() { format!("HTTP {}", status.as_u16()) } else { errors.join("; ") }
}

fn expect_ok(status: StatusCode, body: Value, doing: &str) -> Result<Value> {
    if status.is_success() {
        return Ok(body);
    }
    let message = format!("{doing} failed: {}", reason(status, &body));
    Err(if status == StatusCode::UNAUTHORIZED { Error::Auth(message) } else { Error::Pam(message) })
}

/// Sorts loosely named fields ("User Name", "private-key", "SSH Key") into a login.
fn assign(login: &mut Login, field: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    let name: String = field.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    let first = |slot: &mut Secret| {
        if slot.is_empty() {
            *slot = value.into();
        }
    };
    match name.as_str() {
        "username" | "user" | "login" | "account" | "accountname" if login.username.is_empty() => {
            login.username = value.to_owned();
        }
        "domain" if login.domain.is_empty() => login.domain = value.to_owned(),
        "password" | "pass" | "currentpassword" => first(&mut login.password),
        "privatekey" | "sshprivatekey" | "sshkey" | "key" => first(&mut login.private_key),
        "privatekeypassphrase" | "passphrase" | "keypassphrase" => first(&mut login.passphrase),
        "certificate" | "sshcertificate" | "signedkey" if login.certificate.is_empty() => {
            login.certificate = value.to_owned();
        }
        "totp" | "otp" | "otpauth" | "onetimepassword" => first(&mut login.totp),
        _ => {}
    }
}

fn require_usable(login: Login, id: &str) -> Result<Resolved> {
    if login.password.is_empty() && login.private_key.is_empty() {
        return Err(Error::Pam(format!("Secret {id} holds neither a password nor a private key.")));
    }
    Ok(Resolved { login, lease: None })
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
