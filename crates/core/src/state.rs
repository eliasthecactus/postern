//! The engine's shared state: the open vault, settings, prompts, sessions and PAM logins.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicI64, Ordering},
    },
};

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{
    args::Invocation,
    beside::Beside,
    clipboard::Clipboard,
    error::{Error, Result},
    events::Emit,
    model::*,
    pam::{Lease, PamClient, Proxied},
    platform::PlatformClient,
    prompt::{Field, Prompt, Prompter},
    secret,
    session::{Session, files::Plans, ssh::SshConn},
    share::Shares,
    vault::{Origin, Vault, write_atomic},
};

const KEYCHAIN_SERVICE: &str = "io.github.eliasthecactus.postern";
/// So long a deleted entry can come back.
const TRASH_DAYS: i64 = 30;

/// Preferences that must be readable before the vault is open. Nothing here is secret.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub vault_path: Option<PathBuf>,
    pub recent_vaults: Vec<PathBuf>,
    /// Vault ids whose key is in this device's keychain.
    pub device_unlock: Vec<String>,
    /// Keys by vault id, sealed so that only Touch ID or Windows Hello on this computer opens them.
    pub biometric_unlock: BTreeMap<String, String>,
    /// Zero turns automatic locking off.
    pub auto_lock_minutes: u32,
    /// Lock when the computer sleeps or its own screen is locked.
    pub lock_with_computer: bool,
    pub clipboard_clear_seconds: u32,
    pub log_dir: Option<PathBuf>,
    /// Write recordings as plain text files instead of encrypted ones.
    pub logs_readable: bool,
    /// The program for editing files of a server. Empty for the usual one.
    pub editor: String,
    /// Hashes of external commands the user has agreed to run.
    pub trusted_programs: Vec<String>,
    /// Whether the links of a Secret Server's website are for us.
    pub website_launcher: WebsiteLauncher,
    /// Appearance and behaviour owned by the UI.
    pub ui: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WebsiteLauncher {
    pub on: bool,
    /// Who had the links before, in the words of the operating system. They get them back.
    pub before: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            vault_path: None,
            recent_vaults: Vec::new(),
            device_unlock: Vec::new(),
            biometric_unlock: BTreeMap::new(),
            auto_lock_minutes: 15,
            lock_with_computer: true,
            clipboard_clear_seconds: 30,
            log_dir: None,
            logs_readable: false,
            editor: String::new(),
            trusted_programs: Vec::new(),
            website_launcher: WebsiteLauncher::default(),
            ui: json!({}),
        }
    }
}

pub struct Core {
    pub emit: Emit,
    pub prompter: Prompter,
    pub clipboard: Arc<Clipboard>,
    config_dir: PathBuf,
    vault: RwLock<Option<Vault>>,
    settings: Mutex<Settings>,
    pub(crate) sessions: Mutex<HashMap<String, Arc<Session>>>,
    pub(crate) connections: Mutex<HashMap<String, std::sync::Weak<SshConn>>>,
    pam: Mutex<HashMap<String, Arc<PamClient>>>,
    pub(crate) platforms: Mutex<HashMap<String, Arc<PlatformClient>>>,
    pub(crate) imports: Mutex<HashMap<String, crate::import::Imported>>,
    pub(crate) shares: Shares,
    pub(crate) beside: Mutex<Beside>,
    /// The transfers that are running, to stop them.
    pub(crate) transfers: Mutex<HashMap<String, CancellationToken>>,
    pub(crate) plans: Plans,
    owner: Mutex<Owner>,
    invocations: Mutex<Vec<Invocation>>,
    last_activity: AtomicI64,
}

/// The vault that the open sessions belong to. They outlive its lock, but not the opening of another vault:
/// anyone at the lock screen can create one of their own.
#[derive(Default)]
struct Owner {
    /// Known by a hash of the key, since the id is readable in the file and could be copied.
    vault: Option<[u8; 32]>,
    /// Counts the owners, so that the UI knows when to let go of its tabs.
    count: u64,
}

fn fingerprint(vault: &Vault) -> [u8; 32] {
    Sha256::digest(vault.data_key().as_ref()).into()
}

/// Credentials ready to use, plus the PAM check-out to hand back afterwards.
#[derive(Default)]
pub struct Resolved {
    pub login: Login,
    pub lease: Option<Lease>,
}

pub(crate) fn needs_a_vault() -> Error {
    Error::invalid("This needs a vault. Save what you have as one first.")
}

fn already_open() -> Error {
    Error::invalid("Another vault is open already.")
}

fn foreign(what: &str) -> Error {
    Error::Invalid(format!("This entry of a shared vault refers to a {what} that is not part of the shared vault."))
}

impl Core {
    pub fn new(config_dir: PathBuf, emit: Emit, clipboard: Arc<Clipboard>) -> Arc<Self> {
        let settings = std::fs::read(config_dir.join("settings.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Arc::new(Self {
            prompter: Prompter::new(emit.clone()),
            emit,
            clipboard,
            config_dir,
            vault: RwLock::default(),
            settings: Mutex::new(settings),
            sessions: Mutex::default(),
            connections: Mutex::default(),
            pam: Mutex::default(),
            platforms: Mutex::default(),
            imports: Mutex::default(),
            shares: Shares::default(),
            beside: Mutex::default(),
            transfers: Mutex::default(),
            plans: Plans::default(),
            owner: Mutex::default(),
            invocations: Mutex::default(),
            last_activity: AtomicI64::new(now()),
        })
    }

    /// Hands what the command line asked for to the window, now or as soon as it is there.
    pub fn invoke(&self, invocation: Invocation) {
        self.invocations.lock().unwrap().push(invocation);
        (self.emit)("invocation", json!({}));
    }

    pub(crate) fn take_invocations(&self) -> Vec<Invocation> {
        let mut taken = std::mem::take(&mut *self.invocations.lock().unwrap());
        // The same file can be written in several ways. The window knows it by the one in the settings.
        let current = self.vault_path();
        for path in taken.iter_mut().filter_map(|i| i.vault.as_mut()) {
            if current.canonicalize().is_ok_and(|c| path.canonicalize().is_ok_and(|p| p == c)) {
                path.clone_from(&current);
            }
        }
        taken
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

    pub(crate) fn config_dir(&self) -> &Path {
        &self.config_dir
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
        let known = !settings.device_unlock.is_empty() || !settings.biometric_unlock.is_empty();
        let id = if known { vault_id(&path).unwrap_or_default() } else { String::new() };
        let biometry = postern_biometry::name();
        json!({
            "vaultPath": path,
            "vaultExists": path.exists(),
            "unlocked": vault.is_some(),
            "temporary": vault.as_ref().is_some_and(Vault::is_temporary),
            "owner": self.owner.lock().unwrap().count,
            "deviceUnlock": settings.device_unlock.contains(&id),
            "biometry": biometry,
            "biometricUnlock": biometry.is_some() && settings.biometric_unlock.contains_key(&id),
            "recentVaults": settings.recent_vaults.iter().filter(|p| p.exists()).collect::<Vec<_>>(),
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
        })
    }

    pub fn create_vault(&self, path: Option<PathBuf>, name: &str, password: &str) -> Result<()> {
        if self.is_unlocked() {
            return Err(already_open());
        }
        let path = path.unwrap_or_else(|| self.vault_path());
        let vault = Vault::create(&path, name, password)?;
        self.adopt(vault)
    }

    pub fn unlock(&self, password: &str) -> Result<()> {
        self.adopt(Vault::unlock(&self.vault_path(), password)?)
    }

    /// Opens a vault that is never written down, to connect without having one.
    pub fn open_temporary(&self) -> Result<()> {
        self.adopt(Vault::temporary()?)
    }

    /// Turns the temporary vault into a real one. Its sessions go on.
    pub fn keep_vault(&self, path: Option<PathBuf>, name: &str, password: &str) -> Result<()> {
        let path = path.unwrap_or_else(|| self.vault_path());
        self.vault.write().unwrap().as_mut().ok_or(Error::Locked)?.keep(&path, name, password)?;
        self.remember(path)?;
        self.catch_up();
        (self.emit)("vault-changed", json!({}));
        Ok(())
    }

    fn adopt(&self, vault: Vault) -> Result<()> {
        let path = vault.path().map(Path::to_owned);
        {
            let mut guard = self.vault.write().unwrap();
            // Someone may answer the question for their finger when another vault has long been opened. That one
            // stays, together with its sessions.
            if let Some(open) = guard.as_ref() {
                return if fingerprint(open) == fingerprint(&vault) { Ok(()) } else { Err(already_open()) };
            }
            self.own(Some(fingerprint(&vault)));
            *guard = Some(vault);
        }
        self.touch();
        path.map_or(Ok(()), |path| self.remember(path))?;
        self.catch_up();
        self.empty_trash(false).or_else(|e| {
            // A vault on a read-only disk can still be used.
            tracing::warn!("the trash could not be cleared: {e}");
            Ok(())
        })
    }

    /// Ends every session when the vault that comes is not the one they belong to.
    fn own(&self, vault: Option<[u8; 32]>) {
        let mut owner = self.owner.lock().unwrap();
        if owner.vault == vault {
            return;
        }
        for (_, session) in self.sessions.lock().unwrap().drain() {
            session.cancel.cancel();
        }
        self.connections.lock().unwrap().clear();
        self.close_beside(true);
        *owner = Owner { vault, count: owner.count + 1 };
    }

    fn remember(&self, path: PathBuf) -> Result<()> {
        self.update_settings(|s| {
            s.recent_vaults.retain(|p| p != &path);
            s.recent_vaults.insert(0, path.clone());
            s.recent_vaults.truncate(8);
            s.vault_path = Some(path);
        })
        .map(drop)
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
        // Nobody can come back to a temporary vault, so what was opened with it ends too.
        let ended = self.vault.write().unwrap().take().is_some_and(|v| v.is_temporary());
        if ended {
            self.own(None);
        }
        self.close_beside(false);
        self.plans.clear();
        for session in self.sessions.lock().unwrap().values() {
            session.forget_password();
        }
        self.shares.stop();
        let clients = std::mem::take(&mut *self.pam.lock().unwrap());
        clients.values().for_each(|client| client.close());
        self.platforms.lock().unwrap().clear();
        self.imports.lock().unwrap().clear();
        self.prompter.cancel_all();
        (self.emit)("locked", json!({ "ended": ended }));
    }

    pub fn is_temporary(&self) -> bool {
        self.vault.read().unwrap().as_ref().is_some_and(Vault::is_temporary)
    }

    pub fn is_unlocked(&self) -> bool {
        self.vault.read().unwrap().is_some()
    }

    pub fn touch(&self) {
        self.last_activity.store(now(), Ordering::Relaxed);
    }

    /// Locks after the configured idle time. Called every few seconds by the host application.
    /// Without a password there would be no way back into a temporary vault.
    fn lockable(&self) -> bool {
        self.is_unlocked() && !self.is_temporary()
    }

    /// The computer goes to sleep, or its screen was locked.
    pub fn left_alone(&self) {
        if self.settings().lock_with_computer && self.lockable() {
            self.lock();
        }
    }

    pub fn tick(&self) {
        let minutes = i64::from(self.settings().auto_lock_minutes);
        let sessions: Vec<_> = self.sessions.lock().unwrap().values().cloned().collect();
        sessions.iter().for_each(|s| s.flush_recording());
        if minutes > 0 && self.lockable() && now() - self.last_activity.load(Ordering::Relaxed) >= minutes * 60 {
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
        self.owner.lock().unwrap().vault = Some(fingerprint(vault));
        let (id, key, settings) = (vault.id().to_owned(), vault.data_key().clone(), self.settings());
        // Windows asks a person for the next step, and the vault must not wait for them.
        drop(guard);
        if settings.device_unlock.contains(&id) {
            keychain_set(&id, &key)?;
        }
        // The old key opens nothing any more. If the new one cannot be kept, the master password still works.
        if settings.biometric_unlock.contains_key(&id) {
            let sealed = postern_biometry::seal(&id, &key).ok();
            self.update_settings(|s| match sealed {
                Some(sealed) => drop(s.biometric_unlock.insert(id, B64.encode(sealed))),
                None => drop(s.biometric_unlock.remove(&id)),
            })?;
        }
        Ok(())
    }

    /// Chooses how the vault opens without the master password: `off`, `device` for whoever uses this account,
    /// or `biometric` after a check of the person. Only one at a time, since the weaker one would decide.
    pub fn set_quick_unlock(&self, how: &str) -> Result<()> {
        let (id, key) = self.with_vault(|vault| {
            if vault.is_temporary() {
                return Err(needs_a_vault());
            }
            Ok((vault.id().to_owned(), vault.data_key().clone()))
        })?;
        let sealed = match how {
            "off" => None,
            "device" => {
                keychain_set(&id, &key)?;
                None
            }
            "biometric" => Some(postern_biometry::seal(&id, &key).map_err(biometry_failed)?),
            _ => return Err(Error::invalid("Unknown way to unlock.")),
        };
        if how != "device"
            && let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, &id)
        {
            let _ = entry.delete_credential();
        }
        if sealed.is_none() && self.settings().biometric_unlock.contains_key(&id) {
            postern_biometry::forget(&id);
        }
        self.update_settings(|s| {
            s.device_unlock.retain(|d| d != &id);
            s.biometric_unlock.remove(&id);
            match sealed {
                Some(sealed) => drop(s.biometric_unlock.insert(id, B64.encode(sealed))),
                None if how == "device" => s.device_unlock.push(id),
                None => {}
            }
        })
        .map(drop)
    }

    pub fn unlock_with_device(&self) -> Result<()> {
        let path = self.vault_path();
        let id = vault_id(&path)?;
        let stored = keyring::Entry::new(KEYCHAIN_SERVICE, &id)
            .and_then(|e| e.get_password())
            .map(Zeroizing::new)
            .map_err(|e| Error::Auth(format!("The system keychain did not return the key: {e}")))?;
        let raw = Zeroizing::new(B64.decode(stored.as_bytes()).unwrap_or_default());
        let key: [u8; 32] =
            raw.as_slice().try_into().map_err(|_| Error::Auth("The key in the system keychain is damaged.".into()))?;
        self.unlock_with_key(&path, Zeroizing::new(key))
    }

    /// Asks for the finger or face and waits for it.
    pub fn unlock_with_biometry(&self) -> Result<()> {
        let path = self.vault_path();
        let id = vault_id(&path)?;
        let sealed = self.settings().biometric_unlock.get(&id).and_then(|s| B64.decode(s).ok());
        let sealed = sealed.ok_or_else(|| Error::NotFound("A key for this vault".into()))?;
        let key = postern_biometry::open(&id, &sealed, "unlock your vault").map_err(biometry_failed)?;
        self.unlock_with_key(&path, key)
    }

    fn unlock_with_key(&self, path: &Path, key: Zeroizing<[u8; 32]>) -> Result<()> {
        self.adopt(Vault::unlock_with_key(path, key).map_err(|e| match e {
            Error::WrongPassword => Error::Auth(
                "The master password was changed on another computer. Use it once, then turn this on again.".into(),
            ),
            other => other,
        })?)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Document) -> Result<T>) -> Result<T> {
        f(&self.vault.read().unwrap().as_ref().ok_or(Error::Locked)?.doc)
    }

    /// Changes the document, saves it, and tells the UI to refresh.
    pub fn mutate<T>(&self, f: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
        let result = self.mutate_from(Origin::Here, f)?;
        self.shares.wake();
        Ok(result)
    }

    /// Takes over what somebody or something else changed.
    pub(crate) fn mutate_from<T>(&self, origin: Origin, f: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
        let result = self.vault.write().unwrap().as_mut().ok_or(Error::Locked)?.mutate_as(origin, f)?;
        (self.emit)("vault-changed", json!({}));
        Ok(result)
    }

    /// The document as the UI may see it: every secret reduced to "set" or "empty".
    pub fn snapshot(&self) -> Result<Value> {
        let history = self.history()?;
        let mut view = self.read(|doc| {
            let mut view = serde_json::to_value(doc)?;
            view["trash"] = doc.trash.iter().rev().map(Trashed::summary).collect();
            view["workspaces"] = serde_json::to_value(&doc.workspaces)?;
            Ok(view)
        })?;
        view["history"] = serde_json::to_value(history)?;
        crate::share::trim(&mut view);
        secret::redact(&mut view);
        Ok(view)
    }

    /// Ids of the history entries whose sessions are still open.
    pub(crate) fn live_history(&self) -> HashSet<String> {
        self.sessions.lock().unwrap().values().filter_map(|s| s.history_id()).collect()
    }

    // Trash and backups

    /// Throws away what was deleted long ago, or everything.
    pub(crate) fn empty_trash(&self, all: bool) -> Result<()> {
        let old = |t: &Trashed| all || now() - t.at > TRASH_DAYS * 86_400;
        if self.read(|doc| Ok(doc.trash.iter().any(old)))? {
            self.mutate(|doc| {
                doc.trash.retain(|t| !old(t));
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Puts things back that were deleted together. What the folder around them was is gone sometimes. Then they
    /// go to the top.
    pub(crate) fn restore_trash(&self, id: &str) -> Result<Vec<String>> {
        let back = self.mutate_from(Origin::Restored, |doc| {
            let at = doc.trash.iter().position(|t| t.id == id);
            let batch = doc.trash.remove(at.ok_or_else(|| Error::NotFound("This in the trash".into()))?);
            Ok(bring_back(doc, batch))
        })?;
        self.shares.wake();
        Ok(back)
    }

    /// Goes back to a backup: to all of it, or only to what is not in the vault any more. Shared vaults are left
    /// out, because their server knows better.
    pub(crate) fn restore_backup(&self, stamp: i64, password: Option<&str>, all: bool) -> Result<usize> {
        let old = self.with_vault(|v| v.read_backup(stamp, password))?;
        self.with_vault(Vault::back_up_now)?;
        let count = self.mutate_from(Origin::Restored, |doc| {
            let mut batch = Trashed {
                nodes: old.nodes,
                credentials: old.credentials,
                providers: old.providers,
                snippets: old.snippets,
                workspaces: old.workspaces,
                agreed: old.agreed,
                ..Trashed::default()
            };
            batch.nodes.retain(|n| n.share.is_none());
            batch.credentials.retain(|c| c.share.is_none());
            batch.providers.retain(|p| p.share.is_none());
            batch.snippets.retain(|s| s.share.is_none());
            if all {
                doc.name = old.name;
                doc.nodes.retain(|n| n.share.is_some());
                doc.credentials.retain(|c| c.share.is_some());
                doc.providers.retain(|p| p.share.is_some());
                doc.snippets.retain(|s| s.share.is_some());
                doc.workspaces.clear();
                doc.known_hosts = old.known_hosts;
            }
            Ok(bring_back(doc, batch).len())
        })?;
        self.shares.wake();
        Ok(count)
    }

    /// How a backup differs from the vault, so that nobody has to guess what they get.
    pub(crate) fn look_at_backup(&self, stamp: i64, password: Option<&str>) -> Result<Value> {
        self.with_vault(|vault| {
            let old = vault.read_backup(stamp, password)?;
            let here: HashSet<&str> = vault.doc.nodes.iter().map(|n| n.id.as_str()).collect();
            let own = |n: &&Node| n.share.is_none() && n.kind == NodeKind::Connection;
            let missing: Vec<&str> = old
                .nodes
                .iter()
                .filter(own)
                .filter(|n| !here.contains(n.id.as_str()))
                .map(|n| n.name.as_str())
                .collect();
            Ok(json!({
                "connections": old.nodes.iter().filter(own).count(),
                "credentials": old.credentials.iter().filter(|c| c.share.is_none()).count(),
                "missing": missing.len(),
                "names": missing.iter().take(8).collect::<Vec<_>>(),
            }))
        })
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
                // Whoever may edit a shared vault could otherwise point an entry at a server of theirs and
                // collect the personal logins that it inherits from the folders around.
                if folder.is_share_root() {
                    break;
                }
                parent = folder.parent.clone();
            }
            Ok(None)
        })
    }

    pub fn effective_auth(&self, node: &Node) -> Result<Auth> {
        let found = self.inherited(node, |n| {
            let shared = n.own_auth.is_none().then(|| n.share.clone()).flatten();
            (!matches!(n.login(), Auth::Inherit)).then(|| (n.login().clone(), shared))
        })?;
        let Some((auth, share)) = found else { return Ok(Auth::None) };
        self.check_reach(share.as_deref(), &auth)?;
        Ok(auth)
    }

    pub fn effective_via(&self, node: &Node) -> Result<Via> {
        let found =
            self.inherited(node, |n| (!matches!(n.via, Via::Inherit)).then(|| (n.via.clone(), n.share.clone())))?;
        let Some((via, share)) = found else { return Ok(Via::Direct) };
        if let Via::Ssh { connection_id } = &via
            && share.is_some()
            && self.node(connection_id)?.share != share
        {
            return Err(foreign("jump host"));
        }
        Ok(via)
    }

    /// An entry of a shared vault uses only credentials that are in it too. Otherwise someone who may edit
    /// it, and knows the id of a personal credential, could have it sent to a server of theirs.
    pub fn check_reach(&self, share: Option<&str>, auth: &Auth) -> Result<()> {
        let Some(share) = share else { return Ok(()) };
        self.read(|doc| {
            let home = match auth {
                Auth::Saved { credential_id } => {
                    doc.credentials.iter().find(|c| c.id == *credential_id).map(|c| &c.share)
                }
                Auth::Pam { secret } => doc.providers.iter().find(|p| p.id == secret.provider_id).map(|p| &p.share),
                _ => None,
            };
            if home.is_some_and(|home| home.as_deref() != Some(share)) { Err(foreign("credential")) } else { Ok(()) }
        })
    }

    pub fn credential_login(&self, id: &str) -> Result<CredentialSource> {
        let found = self.read(|doc| {
            let found = doc.credentials.iter().find(|c| c.id == id);
            found.cloned().ok_or_else(|| Error::NotFound("The saved credential".into()))
        })?;
        if let CredentialSource::Pam { secret } = &found.source {
            self.check_reach(found.share.as_deref(), &Auth::Pam { secret: secret.clone() })?;
        }
        Ok(found.source)
    }

    /// The login for a connection that is being made now.
    pub async fn resolve_login(&self, node: &Node, session: Option<&str>) -> Result<Resolved> {
        self.agree(node, false, session, false).await?;
        self.stored_login(node, session).await
    }

    /// The same for ourselves, who may see it in any case.
    pub async fn stored_login(&self, node: &Node, session: Option<&str>) -> Result<Resolved> {
        self.resolve_auth(&self.effective_auth(node)?, &node.name, node.protocol == Protocol::Rdp, session).await
    }

    /// Whether a login is stored here in full, so that using it needs nobody at the keyboard.
    pub fn is_silent(&self, auth: &Auth) -> Result<bool> {
        Ok(match auth {
            Auth::Inline { login } => !login.password.is_empty(),
            Auth::Saved { credential_id } => {
                matches!(self.credential_login(credential_id)?, CredentialSource::Login { login } if !login.password.is_empty())
            }
            _ => false,
        })
    }

    pub async fn resolve_auth(&self, auth: &Auth, name: &str, domain: bool, session: Option<&str>) -> Result<Resolved> {
        match auth.clone() {
            Auth::Inherit | Auth::None => Ok(Resolved::default()),
            Auth::Prompt { username } => {
                let mut fields = vec![Field::text("username", "User name", &username)];
                if domain {
                    fields.push(Field::text("domain", "Domain", "").optional());
                }
                fields.push(Field::secret("password", "Password").optional());
                let answer = self.prompter.fields(session, &format!("Sign in to {name}"), "", fields).await?;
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

    /// The secret of an entry that goes through the proxy of Secret Server.
    fn proxied(&self, node: &Node) -> Result<Option<PamRef>> {
        let secret = match self.effective_auth(node)? {
            Auth::Pam { secret } => secret,
            Auth::Saved { credential_id } => match self.credential_login(&credential_id)? {
                CredentialSource::Pam { secret } => secret,
                CredentialSource::Login { .. } => return Ok(None),
            },
            _ => return Ok(None),
        };
        Ok(Some(secret).filter(|s| s.proxy))
    }

    pub fn is_proxied(&self, node: &Node) -> Result<bool> {
        Ok(self.proxied(node)?.is_some())
    }

    /// Where to connect to, and with which login, when the login of an entry is a secret that goes through the proxy
    /// of Secret Server.
    pub async fn through_proxy(&self, node: &Node, session: Option<&str>) -> Result<Option<Proxied>> {
        let Some(secret) = self.proxied(node)? else { return Ok(None) };
        self.agree(node, false, session, false).await?;
        let client = self.pam_client(&secret.provider_id)?;
        client.proxy(&secret.secret_id, node, &self.prompter, session).await.map(Some)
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
        if let Some(old) = clients.insert(id.to_owned(), client.clone()) {
            old.close();
        }
        Ok(client)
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
}

/// Adds what is not there, and returns the ids of it.
fn bring_back(doc: &mut Document, batch: Trashed) -> Vec<String> {
    fn add<T>(list: &mut Vec<T>, items: Vec<T>, id: impl Fn(&T) -> &str) -> Vec<String> {
        let known: HashSet<String> = list.iter().map(|x| id(x).to_owned()).collect();
        let new: Vec<T> = items.into_iter().filter(|x| !known.contains(id(x))).collect();
        let ids = new.iter().map(|x| id(x).to_owned()).collect();
        list.extend(new);
        ids
    }
    let mut back = add(&mut doc.nodes, batch.nodes, |n| &n.id);
    back.extend(add(&mut doc.credentials, batch.credentials, |c| &c.id));
    back.extend(add(&mut doc.providers, batch.providers, |p| &p.id));
    back.extend(add(&mut doc.snippets, batch.snippets, |s| &s.id));
    back.extend(add(&mut doc.workspaces, batch.workspaces, |w| &w.id));
    let folders: HashSet<String> =
        doc.nodes.iter().filter(|n| n.kind == NodeKind::Folder).map(|n| n.id.clone()).collect();
    for node in doc.nodes.iter_mut().filter(|n| back.contains(&n.id)) {
        if node.parent.as_ref().is_some_and(|p| !folders.contains(p)) {
            node.parent = None;
        }
        // The connections that are cached for an entry go by this number.
        node.updated_at = now().max(node.updated_at + 1);
    }
    for (subject, digests) in batch.agreed {
        doc.agreed.entry(subject).or_insert(digests);
    }
    back
}

/// The id of a vault, which is readable without opening it.
fn vault_id(path: &Path) -> Result<String> {
    let file: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    file["id"].as_str().map(str::to_owned).ok_or_else(|| Error::BadVault("unreadable header".into()))
}

fn biometry_failed(failure: postern_biometry::Failure) -> Error {
    use postern_biometry::Failure;
    let name = postern_biometry::name().unwrap_or("The check of your finger or face");
    match failure {
        Failure::Cancelled => Error::Cancelled,
        Failure::LockedOut => {
            Error::Auth(format!("{name} is blocked after too many tries. Use the master password this time."))
        }
        Failure::Refused => Error::Auth(format!(
            "{name} does not open this vault any more. That happens after fingerprints were added or removed. Use the master password, then turn it on again."
        )),
    }
}

fn keychain_set(id: &str, key: &[u8; 32]) -> Result<()> {
    let encoded = Zeroizing::new(B64.encode(key));
    keyring::Entry::new(KEYCHAIN_SERVICE, id)
        .and_then(|e| e.set_password(&encoded))
        .map_err(|e| Error::Io(format!("The system keychain is not available: {e}")))
}

/// GUI apps on macOS start with a bare `PATH`, so the usual install locations are searched too.
fn program_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(unix) {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/snap/bin"].map(PathBuf::from));
        dirs.extend(dirs::home_dir().map(|h| h.join(".local/bin")));
    }
    // Relative PATH entries would let the current directory supply the program.
    dirs.retain(|d| d.is_absolute());
    let mut seen = HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

/// `PATH` for programs that start others, such as `kubectl` with its helpers for signing in.
pub fn program_path() -> std::ffi::OsString {
    std::env::join_paths(program_dirs()).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    let given = Path::new(name);
    if given.is_absolute() {
        return given.is_file().then(|| given.to_owned());
    }
    let names = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd"), name.to_owned()]
    } else {
        vec![name.to_owned()]
    };
    program_dirs().iter().flat_map(|d| names.iter().map(|n| d.join(n))).find(|p| p.is_file())
}
