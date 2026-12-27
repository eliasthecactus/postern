//! The engine's shared state: the open vault, settings, prompts, sessions and PAM logins.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicI64, Ordering},
    },
};

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::{
    error::{Error, Result},
    events::Emit,
    model::*,
    pam::{Lease, PamClient},
    prompt::{Field, Prompt, Prompter},
    secret::{self, Secret},
    session::{Session, ssh::SshConn},
    vault::{Vault, write_atomic},
};

const KEYCHAIN_SERVICE: &str = "io.github.eliasthecactus.postern";
const HISTORY_KEPT: usize = 500;

/// Preferences that must be readable before the vault is open. Nothing here is secret.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub vault_path: Option<PathBuf>,
    pub recent_vaults: Vec<PathBuf>,
    /// Vault ids whose key is in this device's keychain.
    pub device_unlock: Vec<String>,
    /// Zero turns automatic locking off.
    pub auto_lock_minutes: u32,
    pub clipboard_clear_seconds: u32,
    pub log_dir: Option<PathBuf>,
    /// Hashes of external commands the user has agreed to run.
    pub trusted_programs: Vec<String>,
    /// Appearance and behaviour owned by the UI.
    pub ui: Value,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            vault_path: None,
            recent_vaults: Vec::new(),
            device_unlock: Vec::new(),
            auto_lock_minutes: 15,
            clipboard_clear_seconds: 30,
            log_dir: None,
            trusted_programs: Vec::new(),
            ui: json!({}),
        }
    }
}

pub struct Core {
    pub emit: Emit,
    pub prompter: Prompter,
    config_dir: PathBuf,
    vault: RwLock<Option<Vault>>,
    settings: Mutex<Settings>,
    pub(crate) sessions: Mutex<HashMap<String, Arc<Session>>>,
    pub(crate) connections: Mutex<HashMap<String, std::sync::Weak<SshConn>>>,
    pam: Mutex<HashMap<String, Arc<PamClient>>>,
    pub(crate) imports: Mutex<HashMap<String, crate::import::Imported>>,
    last_activity: AtomicI64,
}

/// Credentials ready to use, plus the PAM check-out to hand back afterwards.
#[derive(Default)]
pub struct Resolved {
    pub login: Login,
    pub lease: Option<Lease>,
}

impl Core {
    pub fn new(config_dir: PathBuf, emit: Emit) -> Arc<Self> {
        let settings = std::fs::read(config_dir.join("settings.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Arc::new(Self {
            prompter: Prompter::new(emit.clone()),
            emit,
            config_dir,
            vault: RwLock::default(),
            settings: Mutex::new(settings),
            sessions: Mutex::default(),
            connections: Mutex::default(),
            pam: Mutex::default(),
            imports: Mutex::default(),
            last_activity: AtomicI64::new(now()),
        })
    }

    // Settings

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let mut settings = self.settings.lock().unwrap();
        change(&mut settings);
        std::fs::create_dir_all(&self.config_dir)?;
        write_atomic(&self.config_dir.join("settings.json"), &serde_json::to_vec_pretty(&*settings)?)?;
        Ok(settings.clone())
    }

    pub fn vault_path(&self) -> PathBuf {
        self.settings().vault_path.unwrap_or_else(|| self.config_dir.join("vault.postern"))
    }

    pub fn log_dir(&self) -> PathBuf {
        self.settings().log_dir.unwrap_or_else(|| self.config_dir.join("logs"))
    }

    // Vault

    pub fn status(&self) -> Value {
        let path = self.vault_path();
        let vault = self.vault.read().unwrap();
        let settings = self.settings();
        let device = !settings.device_unlock.is_empty()
            && std::fs::read(&path)
                .ok()
                .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
                .and_then(|file| file["id"].as_str().map(|id| settings.device_unlock.iter().any(|d| d == id)))
                .unwrap_or(false);
        json!({
            "vaultPath": path,
            "vaultExists": path.exists(),
            "unlocked": vault.is_some(),
            "deviceUnlock": device,
            "recentVaults": settings.recent_vaults.iter().filter(|p| p.exists()).collect::<Vec<_>>(),
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
        })
    }

    pub fn create_vault(&self, path: Option<PathBuf>, name: &str, password: &str) -> Result<()> {
        let path = path.unwrap_or_else(|| self.vault_path());
        let vault = Vault::create(&path, name, password)?;
        self.adopt(vault)
    }

    pub fn unlock(&self, password: &str) -> Result<()> {
        self.adopt(Vault::unlock(&self.vault_path(), password)?)
    }

    fn adopt(&self, vault: Vault) -> Result<()> {
        let path = vault.path().to_owned();
        *self.vault.write().unwrap() = Some(vault);
        self.touch();
        self.update_settings(|s| {
            s.recent_vaults.retain(|p| p != &path);
            s.recent_vaults.insert(0, path.clone());
            s.recent_vaults.truncate(8);
            s.vault_path = Some(path);
        })?;
        Ok(())
    }

    /// Points at another vault file and leaves it locked.
    pub fn select_vault(&self, path: PathBuf) -> Result<()> {
        if !path.is_file() {
            return Err(Error::NotFound(path.display().to_string()));
        }
        self.lock();
        self.update_settings(|s| s.vault_path = Some(path))?;
        Ok(())
    }

    pub fn lock(&self) {
        *self.vault.write().unwrap() = None;
        self.pam.lock().unwrap().clear();
        self.imports.lock().unwrap().clear();
        self.prompter.cancel_all();
        (self.emit)("locked", json!({}));
    }

    pub fn is_unlocked(&self) -> bool {
        self.vault.read().unwrap().is_some()
    }

    pub fn touch(&self) {
        self.last_activity.store(now(), Ordering::Relaxed);
    }

    /// Locks after the configured idle time. Called every few seconds by the host application.
    pub fn tick(&self) {
        let minutes = i64::from(self.settings().auto_lock_minutes);
        if minutes > 0 && self.is_unlocked() && now() - self.last_activity.load(Ordering::Relaxed) >= minutes * 60 {
            self.lock();
            return;
        }
        let changed = match self.vault.write().unwrap().as_mut() {
            Some(vault) => vault.reload_if_changed(),
            None => return,
        };
        match changed {
            Ok(true) => (self.emit)("vault-changed", json!({})),
            Ok(false) => {}
            // The password was changed elsewhere, or the file was swapped.
            Err(_) => self.lock(),
        }
    }

    pub fn change_password(&self, current: &str, new: &str) -> Result<()> {
        let mut guard = self.vault.write().unwrap();
        let vault = guard.as_mut().ok_or(Error::Locked)?;
        vault.change_password(current, new)?;
        if self.settings().device_unlock.iter().any(|id| id == vault.id()) {
            keychain_set(vault.id(), vault.data_key())?;
        }
        Ok(())
    }

    pub fn set_device_unlock(&self, enabled: bool) -> Result<()> {
        let guard = self.vault.read().unwrap();
        let vault = guard.as_ref().ok_or(Error::Locked)?;
        let id = vault.id().to_owned();
        if enabled {
            keychain_set(&id, vault.data_key())?;
        } else if let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, &id) {
            let _ = entry.delete_credential();
        }
        self.update_settings(|s| {
            s.device_unlock.retain(|d| d != &id);
            if enabled {
                s.device_unlock.push(id);
            }
        })?;
        Ok(())
    }

    pub fn unlock_with_device(&self) -> Result<()> {
        let path = self.vault_path();
        let file: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        let id = file["id"].as_str().unwrap_or_default();
        let stored = keyring::Entry::new(KEYCHAIN_SERVICE, id)
            .and_then(|e| e.get_password())
            .map(Zeroizing::new)
            .map_err(|e| Error::Auth(format!("The system keychain did not return the key: {e}")))?;
        let raw = Zeroizing::new(B64.decode(stored.as_bytes()).unwrap_or_default());
        let key: [u8; 32] =
            raw.as_slice().try_into().map_err(|_| Error::Auth("The key in the system keychain is damaged.".into()))?;
        self.adopt(Vault::unlock_with_key(&path, Zeroizing::new(key))?)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Document) -> Result<T>) -> Result<T> {
        f(&self.vault.read().unwrap().as_ref().ok_or(Error::Locked)?.doc)
    }

    /// Changes the document, saves it, and tells the UI to refresh.
    pub fn mutate<T>(&self, f: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
        let result = self.vault.write().unwrap().as_mut().ok_or(Error::Locked)?.mutate(f)?;
        (self.emit)("vault-changed", json!({}));
        Ok(result)
    }

    /// The document as the UI may see it: every secret reduced to "set" or "empty".
    pub fn snapshot(&self) -> Result<Value> {
        let mut view = self.read(|doc| Ok(serde_json::to_value(doc)?))?;
        secret::redact(&mut view);
        Ok(view)
    }

    pub fn with_vault<T>(&self, f: impl FnOnce(&Vault) -> Result<T>) -> Result<T> {
        f(self.vault.read().unwrap().as_ref().ok_or(Error::Locked)?)
    }

    pub fn node(&self, id: &str) -> Result<Node> {
        self.read(|doc| {
            doc.nodes.iter().find(|n| n.id == id).cloned().ok_or_else(|| Error::NotFound("This connection".into()))
        })
    }

    // Resolution of inherited settings

    /// Walks from the node to the root until `pick` returns something other than "inherit".
    fn inherited<T>(&self, node: &Node, pick: impl Fn(&Node) -> Option<T>) -> Result<Option<T>> {
        if let Some(found) = pick(node) {
            return Ok(Some(found));
        }
        self.read(|doc| {
            let mut parent = node.parent.clone();
            let mut seen = HashSet::new();
            while let Some(id) = parent {
                if !seen.insert(id.clone()) {
                    break;
                }
                let Some(folder) = doc.nodes.iter().find(|n| n.id == id) else { break };
                if let Some(found) = pick(folder) {
                    return Ok(Some(found));
                }
                parent = folder.parent.clone();
            }
            Ok(None)
        })
    }

    pub fn effective_auth(&self, node: &Node) -> Result<Auth> {
        let found = self.inherited(node, |n| (!matches!(n.auth, Auth::Inherit)).then(|| n.auth.clone()))?;
        Ok(found.unwrap_or(Auth::None))
    }

    pub fn effective_via(&self, node: &Node) -> Result<Via> {
        let found = self.inherited(node, |n| (!matches!(n.via, Via::Inherit)).then(|| n.via.clone()))?;
        Ok(found.unwrap_or(Via::Direct))
    }

    pub fn credential_login(&self, id: &str) -> Result<CredentialSource> {
        self.read(|doc| {
            let found = doc.credentials.iter().find(|c| c.id == id);
            found.map(|c| c.source.clone()).ok_or_else(|| Error::NotFound("The saved credential".into()))
        })
    }

    pub async fn resolve_login(&self, node: &Node, session: Option<&str>) -> Result<Resolved> {
        match self.effective_auth(node)? {
            Auth::Inherit | Auth::None => Ok(Resolved::default()),
            Auth::Prompt { username } => {
                let mut fields = vec![Field::text("username", "User name", &username)];
                if matches!(node.protocol, Protocol::Rdp) {
                    fields.push(Field::text("domain", "Domain", "").optional());
                }
                fields.push(Field::secret("password", "Password").optional());
                let answer = self.prompter.fields(session, &format!("Sign in to {}", node.name), "", fields).await?;
                let get = |key: &str| answer.get(key).cloned().unwrap_or_default();
                let login = Login {
                    username: get("username"),
                    domain: get("domain"),
                    password: get("password").into(),
                    ..Login::default()
                };
                Ok(Resolved { login, lease: None })
            }
            Auth::Inline { login } => Ok(Resolved { login, lease: None }),
            Auth::Pam { secret } => self.fetch_pam(&secret, session).await,
            Auth::Saved { credential_id } => self.resolve_credential(&credential_id, session).await,
        }
    }

    pub async fn resolve_credential(&self, id: &str, session: Option<&str>) -> Result<Resolved> {
        match self.credential_login(id)? {
            CredentialSource::Login { login } => Ok(Resolved { login, lease: None }),
            CredentialSource::Pam { secret } => self.fetch_pam(&secret, session).await,
        }
    }

    async fn fetch_pam(&self, secret: &PamRef, session: Option<&str>) -> Result<Resolved> {
        let client = self.pam_client(&secret.provider_id)?;
        let mut resolved = client.fetch(&secret.secret_id, &self.prompter, session).await?;
        if !secret.username.is_empty() {
            resolved.login.username = secret.username.clone();
        }
        if !secret.domain.is_empty() {
            resolved.login.domain = secret.domain.clone();
        }
        Ok(resolved)
    }

    pub fn pam_client(&self, id: &str) -> Result<Arc<PamClient>> {
        let provider = self.read(|doc| {
            let found = doc.providers.iter().find(|p| p.id == id);
            found.cloned().ok_or_else(|| Error::NotFound("The vault provider".into()))
        })?;
        let mut clients = self.pam.lock().unwrap();
        if let Some(client) = clients.get(id).filter(|c| c.provider.updated_at == provider.updated_at) {
            return Ok(client.clone());
        }
        let client = Arc::new(PamClient::new(provider)?);
        clients.insert(id.to_owned(), client.clone());
        Ok(client)
    }

    /// Gives a checked-out secret back in the background.
    pub fn release(&self, lease: Option<Lease>) {
        let Some(lease) = lease else { return };
        let client = self.pam.lock().unwrap().get(&lease.provider_id).cloned();
        if let Some(client) = client.filter(|c| c.provider.auto_check_in) {
            tokio::spawn(async move {
                if let Err(e) = client.check_in(&lease).await {
                    tracing::warn!("check-in failed: {e}");
                }
            });
        }
    }

    // Server identity

    pub fn pinned(&self, scheme: &str, host: &str, port: u16) -> Result<Vec<KnownHost>> {
        let host = host.to_lowercase();
        self.read(|doc| {
            let matches = |k: &&KnownHost| k.scheme == scheme && k.host == host && k.port == port;
            Ok(doc.known_hosts.iter().filter(matches).cloned().collect())
        })
    }

    /// Accepts a pinned key silently, and asks about new or changed ones.
    pub async fn verify_identity(&self, seen: KnownHost, session: Option<&str>, detail: &str) -> Result<()> {
        let host = seen.host.to_lowercase();
        let known = self.pinned(&seen.scheme, &host, seen.port)?;
        if known.iter().any(|k| k.fingerprint == seen.fingerprint) {
            return Ok(());
        }
        let prompt = Prompt::Identity {
            scheme: seen.scheme.clone(),
            host: host.clone(),
            port: seen.port,
            algorithm: seen.algorithm.clone(),
            fingerprint: seen.fingerprint.clone(),
            known: known.iter().map(|k| format!("{} {}", k.algorithm, k.fingerprint)).collect(),
            detail: detail.to_owned(),
        };
        let answer = self.prompter.ask(session, prompt).await?;
        match answer["decision"].as_str() {
            Some("once") => Ok(()),
            Some("always") => self.mutate(|doc| {
                doc.known_hosts.retain(|k| !(k.scheme == seen.scheme && k.host == host && k.port == seen.port));
                doc.known_hosts.push(KnownHost { id: new_id(), host, added_at: now(), ..seen });
                Ok(())
            }),
            _ => Err(Error::Cancelled),
        }
    }

    // History

    pub fn record_start(&self, node: &Node, username: &str) -> String {
        let entry = HistoryEntry {
            id: new_id(),
            node_id: node.id.clone(),
            name: node.name.clone(),
            protocol: node.protocol,
            target: if node.host.is_empty() { String::new() } else { format!("{}:{}", node.host, node.port_or_default()) },
            username: username.to_owned(),
            started_at: now(),
            ended_at: None,
            outcome: "connected".into(),
        };
        let id = entry.id.clone();
        let _ = self.mutate(|doc| {
            doc.history.insert(0, entry);
            doc.history.truncate(HISTORY_KEPT);
            Ok(())
        });
        id
    }

    pub fn record_end(&self, id: &str, outcome: &str) {
        let _ = self.mutate(|doc| {
            if let Some(entry) = doc.history.iter_mut().find(|h| h.id == id) {
                entry.ended_at = Some(now());
                entry.outcome = outcome.to_owned();
            }
            Ok(())
        });
    }

    // Clipboard

    /// Puts a secret on the system clipboard and takes it off again if it is still there.
    pub fn copy_secret(self: &Arc<Self>, value: &Secret) -> Result<u32> {
        let text = Zeroizing::new(value.expose().to_owned());
        set_clipboard(&text, true)?;
        let seconds = self.settings().clipboard_clear_seconds;
        if seconds > 0 {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(u64::from(seconds)));
                if let Ok(mut clipboard) = arboard::Clipboard::new()
                    && clipboard.get_text().is_ok_and(|now| now == *text)
                {
                    let _ = clipboard.clear();
                }
            });
        }
        Ok(seconds)
    }
}

/// `concealed` keeps the text out of clipboard history tools that honour the platform's marker.
pub fn set_clipboard(text: &str, concealed: bool) -> Result<()> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| Error::Io(format!("The clipboard is not available: {e}")))?;
    let mut set = clipboard.set();
    if concealed {
        #[cfg(target_os = "macos")]
        {
            use arboard::SetExtApple;
            set = set.exclude_from_history();
        }
        #[cfg(windows)]
        {
            use arboard::SetExtWindows;
            set = set.exclude_from_history().exclude_from_cloud().exclude_from_monitoring();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use arboard::SetExtLinux;
            set = set.exclude_from_history();
        }
    }
    set.text(text.to_owned()).map_err(|e| Error::Io(format!("The clipboard is not available: {e}")))
}

fn keychain_set(id: &str, key: &[u8; 32]) -> Result<()> {
    let encoded = Zeroizing::new(B64.encode(key));
    keyring::Entry::new(KEYCHAIN_SERVICE, id)
        .and_then(|e| e.set_password(&encoded))
        .map_err(|e| Error::Io(format!("The system keychain is not available: {e}")))
}

/// GUI apps on macOS start with a bare `PATH`, so the usual install locations are searched too.
pub fn find_program(name: &str) -> Option<PathBuf> {
    let given = Path::new(name);
    if given.is_absolute() {
        return given.is_file().then(|| given.to_owned());
    }
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(unix) {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/snap/bin"].map(PathBuf::from));
        dirs.extend(dirs::home_dir().map(|h| h.join(".local/bin")));
    }
    let names = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd"), name.to_owned()]
    } else {
        vec![name.to_owned()]
    };
    // Relative PATH entries would let the current directory supply the program.
    let candidates = dirs.iter().filter(|d| d.is_absolute()).flat_map(|d| names.iter().map(|n| d.join(n)));
    candidates.into_iter().find(|p| p.is_file())
}
