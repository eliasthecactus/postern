//! The vault file: one encrypted document with atomic saves, rotating backups and safe sharing.

pub mod crypto;

use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use self::crypto::{Kdf, Key, Sealed};
use crate::{
    error::{Error, Result},
    model::{Auth, Credential, CredentialSource, Document, Node, Protocol, new_id, now},
};

const FORMAT: &str = "postern-vault";
/// The newest version that this app understands, see [`version_for`].
const VERSION: u32 = 3;
/// The latest backups are all kept. Of the older ones, one of each day and then one of each month stays.
const BACKUPS_KEPT: usize = 10;
const DAILY_BACKUPS: i64 = 30;
const MONTHLY_BACKUPS: i64 = 366;
const BACKUP_INTERVAL: i64 = 3600;
pub const MIN_PASSWORD: usize = 10;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultFile {
    format: String,
    version: u32,
    id: String,
    revision: u64,
    saved_at: i64,
    kdf: Kdf,
    key: Sealed,
    payload: Sealed,
}

impl VaultFile {
    fn read(path: &Path) -> Result<Self> {
        let raw = fs::read(path).map_err(|e| Error::Io(format!("Cannot read {}: {e}", path.display())))?;
        let file: VaultFile = serde_json::from_slice(&raw).map_err(|_| Error::BadVault("unreadable header".into()))?;
        if file.format != FORMAT {
            return Err(Error::BadVault("unknown format".into()));
        }
        Ok(file)
    }

    fn supported(self) -> Result<Self> {
        if self.version > VERSION {
            return Err(Error::BadVault("it was saved by a newer version of Postern".into()));
        }
        Ok(self)
    }

    fn key_aad(id: &str, kdf: &Kdf) -> Vec<u8> {
        format!(
            "{FORMAT}|1|key|{id}|{}|{}|{}|{}|{}",
            kdf.algorithm, kdf.memory_kib, kdf.iterations, kdf.parallelism, kdf.salt
        )
        .into_bytes()
    }

    /// The contents vouch for the whole header. Someone who can write the file but does not know the key cannot
    /// slip in a cheaper key derivation or a damaged key.
    fn payload_aad(version: u32, id: &str, revision: u64, kdf: &Kdf, key: &Sealed) -> Vec<u8> {
        let mut header = Sha256::new();
        header.update(Self::key_aad(id, kdf));
        header.update(format!("|{}|{}", key.nonce, key.data));
        let header: String = header.finalize().iter().map(|b| format!("{b:02x}")).collect();
        format!("{FORMAT}|{version}|payload|{id}|{revision}|{header}").into_bytes()
    }

    fn decrypt(&self, key: &Key) -> Result<Option<Document>> {
        let aad = Self::payload_aad(self.version, &self.id, self.revision, &self.kdf, &self.key);
        let Some(plain) = crypto::open(key, &self.payload, &aad)? else {
            return Ok(None);
        };
        serde_json::from_slice(&plain).map(Some).map_err(|_| Error::BadVault("unreadable contents".into()))
    }
}

/// The oldest version of the format that can hold this. An app that does not know a feature would drop it when
/// it saves, so it must not open the file. Vaults without the feature stay open to it.
fn version_for(doc: &Document) -> u32 {
    // Since 0.4.0: workspaces, recordings, SSH certificates, what a remote desktop gets of this computer, containers and
    // more platforms. The trash is left out: it would shut an older app out after everything that is deleted.
    let certificate = |auth: &Auth| matches!(auth, Auth::Inline { login } if !login.certificate.is_empty());
    let new_node = |n: &Node| {
        certificate(&n.auth)
            || n.own_auth.as_ref().is_some_and(certificate)
            || !n.rdp.drives.is_empty()
            || (n.rdp.printers || n.rdp.smart_card || n.rdp.microphone || n.rdp.all_monitors || !n.rdp.clipboard_files)
            || matches!(n.protocol, Protocol::Container | Protocol::Hyperv)
            || n.platform.as_ref().is_some_and(|p| p.kind.runs_commands())
    };
    let new_credential =
        |c: &Credential| matches!(&c.source, CredentialSource::Login { login } if !login.certificate.is_empty());
    if doc.recorded
        || !doc.workspaces.is_empty()
        || doc.nodes.iter().any(new_node)
        || doc.credentials.iter().any(new_credential)
    {
        return 3;
    }
    // Since 0.2.0: shared vaults and platforms.
    if doc.shares.is_empty() && doc.nodes.iter().all(|n| n.platform.is_none()) { 1 } else { 2 }
}

/// Where a change comes from. Our own changes to shared entries need the right to make them, and only they
/// count as something that we have seen and want.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Here,
    /// Others, through a shared vault.
    Server,
    /// A system that reports its machines.
    Platform,
    /// The trash or a backup. It needs the same rights as a change of ours, but others may have had their hands on
    /// it in the meantime, so it does not count as seen.
    Restored,
}

/// An earlier state of the vault.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    pub stamp: i64,
    pub size: u64,
}

/// An unlocked vault. Dropping it wipes the key.
pub struct Vault {
    /// `None` for one that lives in memory only and is gone when it is closed.
    path: Option<PathBuf>,
    id: String,
    revision: u64,
    kdf: Kdf,
    wrapped: Sealed,
    key: Key,
    pub doc: Document,
}

impl Vault {
    pub fn create(path: &Path, name: &str, password: &str) -> Result<Self> {
        Self::create_with(path, name, password, Kdf::generate()?)
    }

    pub fn create_with(path: &Path, name: &str, password: &str, kdf: Kdf) -> Result<Self> {
        let mut vault = Self::temporary()?;
        vault.keep_with(path, name, password, kdf)?;
        Ok(vault)
    }

    /// A vault without a file and without a password. Nothing in it is ever written down.
    pub fn temporary() -> Result<Self> {
        let (kdf, key) = (Kdf::generate()?, crypto::random_key()?);
        // Nobody can open it again, so its key is encrypted with one that is thrown away.
        let wrapped = crypto::seal(&crypto::random_key()?, key.as_ref(), b"")?;
        Ok(Self { path: None, id: new_id(), revision: 0, kdf, wrapped, key, doc: Document::default() })
    }

    pub fn is_temporary(&self) -> bool {
        self.path.is_none()
    }

    /// Gives a temporary vault a file and a password.
    pub fn keep(&mut self, path: &Path, name: &str, password: &str) -> Result<()> {
        self.keep_with(path, name, password, Kdf::generate()?)
    }

    fn keep_with(&mut self, path: &Path, name: &str, password: &str, kdf: Kdf) -> Result<()> {
        if !self.is_temporary() {
            return Err(Error::invalid("This vault has a file already."));
        }
        check_password(password)?;
        if path.exists() {
            return Err(Error::invalid(format!("{} already exists.", path.display())));
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let wrapped = crypto::seal(&kdf.derive(password)?, self.key.as_ref(), &VaultFile::key_aad(&self.id, &kdf))?;
        let before = (
            self.path.replace(path.to_owned()),
            std::mem::replace(&mut self.kdf, kdf),
            std::mem::replace(&mut self.wrapped, wrapped),
            std::mem::replace(&mut self.doc.name, name.to_owned()),
        );
        let saved = self.lock_file().and_then(|_guard| self.write());
        if saved.is_err() {
            (self.path, self.kdf, self.wrapped, self.doc.name) = before;
        }
        saved
    }

    pub fn unlock(path: &Path, password: &str) -> Result<Self> {
        let file = VaultFile::read(path)?.supported()?;
        let kek = file.kdf.derive(password)?;
        let plain =
            crypto::open(&kek, &file.key, &VaultFile::key_aad(&file.id, &file.kdf))?.ok_or(Error::WrongPassword)?;
        let key: [u8; 32] = plain.as_slice().try_into().map_err(|_| Error::BadVault("bad key length".into()))?;
        Self::open_file(path, file, Zeroizing::new(key))?.ok_or(Error::BadVault("contents were altered".into()))
    }

    /// Opens with the data key itself, as kept in the operating system's keychain.
    pub fn unlock_with_key(path: &Path, key: Key) -> Result<Self> {
        let file = VaultFile::read(path)?.supported()?;
        Self::open_file(path, file, key)?.ok_or(Error::WrongPassword)
    }

    fn open_file(path: &Path, file: VaultFile, key: Key) -> Result<Option<Self>> {
        Ok(file.decrypt(&key)?.map(|doc| Self {
            path: Some(path.to_owned()),
            id: file.id,
            revision: file.revision,
            kdf: file.kdf,
            wrapped: file.key,
            key,
            doc,
        }))
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn data_key(&self) -> &Key {
        &self.key
    }

    pub fn verify_password(&self, password: &str) -> Result<bool> {
        let kek = self.kdf.derive(password)?;
        Ok(crypto::open(&kek, &self.wrapped, &VaultFile::key_aad(&self.id, &self.kdf))?.is_some())
    }

    /// Applies one change and saves it.
    ///
    /// The file is locked and, when another device or colleague saved in the meantime, reloaded
    /// first, so concurrent edits to different entries both survive. If the change or the save
    /// fails, memory goes back to what is on disk.
    pub fn mutate<T>(&mut self, change: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
        self.mutate_as(Origin::Here, change)
    }

    pub fn mutate_as<T>(&mut self, origin: Origin, change: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
        let _guard = self.lock_file()?;
        self.reload_if_changed()?;
        let before = self.doc.clone();
        let result = change(&mut self.doc).and_then(|value| {
            crate::platform::tidy(&mut self.doc);
            crate::share::settle(&mut self.doc, &before, origin)?;
            crate::agree::settle(&mut self.doc, &before, origin);
            self.write()?;
            Ok(value)
        });
        if result.is_err() {
            self.doc = before;
        }
        result
    }

    /// Picks up a newer revision written elsewhere. Returns whether anything changed.
    pub fn reload_if_changed(&mut self) -> Result<bool> {
        let Some(path) = &self.path else { return Ok(false) };
        let Ok(file) = VaultFile::read(path) else {
            // Missing or half-synced: keep what is in memory, the next save writes a complete file.
            return Ok(false);
        };
        if file.id != self.id {
            return Err(Error::BadVault("another vault was put in its place".into()));
        }
        if file.revision <= self.revision {
            return Ok(false);
        }
        // Saving over it would lose what we do not understand.
        let file = file.supported()?;
        self.doc = file.decrypt(&self.key)?.ok_or(Error::Locked)?;
        self.revision = file.revision;
        self.kdf = file.kdf;
        self.wrapped = file.key;
        Ok(true)
    }

    /// Sets a new master password and re-encrypts everything under a fresh data key.
    pub fn change_password(&mut self, current: &str, new: &str) -> Result<()> {
        if !self.verify_password(current)? {
            return Err(Error::WrongPassword);
        }
        check_password(new)?;
        let _guard = self.lock_file()?;
        self.reload_if_changed()?;
        let kdf = Kdf::generate()?;
        let key = crypto::random_key()?;
        let wrapped = crypto::seal(&kdf.derive(new)?, key.as_ref(), &VaultFile::key_aad(&self.id, &kdf))?;
        let old = (
            std::mem::replace(&mut self.kdf, kdf),
            std::mem::replace(&mut self.key, key),
            std::mem::replace(&mut self.wrapped, wrapped),
        );
        if let Err(e) = self.write() {
            (self.kdf, self.key, self.wrapped) = old;
            return Err(e);
        }
        Ok(())
    }

    fn write(&mut self) -> Result<()> {
        let (version, revision) = (version_for(&self.doc), self.revision + 1);
        let Some(path) = self.path.clone() else {
            self.revision = revision;
            return Ok(());
        };
        let plain = Zeroizing::new(serde_json::to_vec(&self.doc)?);
        let file = VaultFile {
            format: FORMAT.into(),
            version,
            id: self.id.clone(),
            revision,
            saved_at: now(),
            kdf: self.kdf.clone(),
            key: self.wrapped.clone(),
            payload: crypto::seal(
                &self.key,
                &plain,
                &VaultFile::payload_aad(version, &self.id, revision, &self.kdf, &self.wrapped),
            )?,
        };
        back_up(&path, false)?;
        write_atomic(&path, &serde_json::to_vec(&file)?)?;
        self.revision = revision;
        Ok(())
    }

    fn lock_file(&self) -> Result<Option<File>> {
        let Some(path) = self.path.as_ref().map(|p| p.with_extension("postern.lock")) else { return Ok(None) };
        // Some network shares have no lock support. Saving still works there, just without the guard.
        let Ok(file) = OpenOptions::new().create(true).truncate(false).write(true).open(path) else {
            return Ok(None);
        };
        Ok(file.lock().is_ok().then_some(file))
    }

    pub fn backup_dir(&self) -> Option<PathBuf> {
        self.path.as_deref().map(backup_dir)
    }

    /// The backups there are, the latest first.
    pub fn backups(&self) -> Vec<Backup> {
        let Some(dir) = self.backup_dir() else { return Vec::new() };
        let size = |stamp| fs::metadata(backup_file(&dir, stamp)).map_or(0, |m| m.len());
        stamps(&dir).into_iter().rev().map(|stamp| Backup { stamp, size: size(stamp) }).collect()
    }

    /// Keeps the current state, however recent the last backup is.
    pub fn back_up_now(&self) -> Result<()> {
        self.path.as_deref().map_or(Ok(()), |path| back_up(path, true))
    }

    /// What a backup holds. One from before a change of the master password needs the password of that time.
    pub fn read_backup(&self, stamp: i64, password: Option<&str>) -> Result<Document> {
        let dir = self.backup_dir().ok_or_else(|| Error::NotFound("The backup".into()))?;
        let file = VaultFile::read(&backup_file(&dir, stamp))?.supported()?;
        if file.id != self.id {
            return Err(Error::BadVault("this is a backup of another vault".into()));
        }
        if let Some(doc) = file.decrypt(&self.key)? {
            return Ok(doc);
        }
        let kek = file.kdf.derive(password.ok_or(Error::WrongPassword)?)?;
        let plain =
            crypto::open(&kek, &file.key, &VaultFile::key_aad(&file.id, &file.kdf))?.ok_or(Error::WrongPassword)?;
        let key: [u8; 32] = plain.as_slice().try_into().map_err(|_| Error::BadVault("bad key length".into()))?;
        file.decrypt(&Zeroizing::new(key))?.ok_or(Error::BadVault("contents were altered".into()))
    }
}

fn backup_file(dir: &Path, stamp: i64) -> PathBuf {
    dir.join(format!("{stamp}.postern"))
}

/// When the backups in a folder were made, the oldest first.
fn stamps(dir: &Path) -> Vec<i64> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut stamps: Vec<i64> = files.filter_map(|e| e.path().file_stem()?.to_str()?.parse().ok()).collect();
    stamps.sort_unstable();
    stamps
}

/// The backups that are not needed any more. A busy day must not push out the state of last week.
fn excess(stamps: &[i64], now: i64) -> Vec<i64> {
    let (mut days, mut months) = (HashSet::new(), HashSet::new());
    let mut gone = Vec::new();
    for (index, stamp) in stamps.iter().rev().enumerate() {
        let age = (now - stamp) / 86_400;
        // The latest of a day stands for it. Both sets are filled in any case, so that the recent ones count too.
        let new_day = days.insert(stamp / 86_400);
        let new_month = months.insert(stamp / (30 * 86_400));
        let kept = index < BACKUPS_KEPT || (new_day && age <= DAILY_BACKUPS) || (new_month && age <= MONTHLY_BACKUPS);
        if !kept {
            gone.push(*stamp);
        }
    }
    gone
}

fn backup_dir(vault: &Path) -> PathBuf {
    let stem = vault.file_stem().unwrap_or_default().to_string_lossy();
    vault.with_file_name(format!("{stem}-backups"))
}

fn back_up(vault: &Path, always: bool) -> Result<()> {
    if !vault.exists() {
        return Ok(());
    }
    let dir = backup_dir(vault);
    fs::create_dir_all(&dir)?;
    let mut stamps = stamps(&dir);
    let last = stamps.last().copied().unwrap_or(0);
    if !always && now() - last < BACKUP_INTERVAL {
        return Ok(());
    }
    let stamp = now().max(last + 1);
    fs::copy(vault, backup_file(&dir, stamp))?;
    stamps.push(stamp);
    for old in excess(&stamps, now()) {
        let _ = fs::remove_file(backup_file(&dir, old));
    }
    Ok(())
}

fn check_password(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(Error::invalid(format!("Use at least {MIN_PASSWORD} characters for the master password.")));
    }
    Ok(())
}

/// Writes next to the target and renames over it, so a crash leaves either the old or the new file.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp = tempfile::Builder::new().prefix(".postern-").tempfile_in(dir)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| Error::Io(format!("Cannot save {}: {}", path.display(), e.error)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Auth, Login, Node},
        secret::Secret,
    };

    const PASSWORD: &str = "correct horse battery";

    fn fresh() -> (tempfile::TempDir, PathBuf, Vault) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.postern");
        let vault = Vault::create_with(&path, "Test", PASSWORD, Kdf::with_cost(64, 1, 1).unwrap()).unwrap();
        (dir, path, vault)
    }

    fn node(name: &str) -> Node {
        let login = Login { password: Secret::new("s3cr3t-value"), ..Login::default() };
        Node { id: new_id(), name: name.into(), auth: Auth::Inline { login }, ..Node::default() }
    }

    #[test]
    fn saves_and_reopens() {
        let (_dir, path, mut vault) = fresh();
        vault
            .mutate(|d| {
                d.nodes.push(node("web-01"));
                Ok(())
            })
            .unwrap();
        let again = Vault::unlock(&path, PASSWORD).unwrap();
        assert_eq!(again.doc.nodes[0].name, "web-01");
        assert!(
            matches!(&again.doc.nodes[0].auth, Auth::Inline { login } if login.password.expose() == "s3cr3t-value")
        );
        assert!(matches!(Vault::unlock(&path, "wrong password"), Err(Error::WrongPassword)));
    }

    #[test]
    fn a_changed_header_is_refused() {
        let (_dir, path, mut vault) = fresh();
        let mut other = Vault::unlock(&path, PASSWORD).unwrap();
        other
            .mutate(|d| {
                d.name = "from the other device".into();
                Ok(())
            })
            .unwrap();
        let honest = fs::read(&path).unwrap();
        let mut file: serde_json::Value = serde_json::from_slice(&honest).unwrap();
        file["kdf"]["memoryKib"] = 8.into();
        fs::write(&path, file.to_string()).unwrap();
        // A running app neither takes the header over nor saves it back.
        assert!(
            vault
                .mutate(|d| {
                    d.name = "mine".into();
                    Ok(())
                })
                .is_err()
        );
        assert!(vault.change_password(PASSWORD, "another password").is_err());
        fs::write(&path, honest).unwrap();
        vault.change_password(PASSWORD, "another password").unwrap();
        let file: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(file["kdf"]["memoryKib"], 128 * 1024, "a new password always gets the full cost");
        assert_eq!(Vault::unlock(&path, "another password").unwrap().doc.name, "from the other device");
    }

    #[test]
    fn everything_that_is_new_asks_for_the_newest_app() {
        use crate::model::{Drive, Login, Platform, PlatformKind, RdpOptions, Workspace};
        let with = |node: Node| Document { nodes: vec![node], ..Document::default() };
        let rdp = |change: fn(&mut RdpOptions)| {
            let mut n = node("desktop");
            change(&mut n.rdp);
            with(n)
        };
        let on = |kind| with(Node { platform: Some(Platform { kind, ..Platform::default() }), ..node("p") });
        let login = || Login { certificate: "ssh-ed25519-cert-v01@openssh.com AAAA".into(), ..Login::default() };
        let signed = CredentialSource::Login { login: login() };
        let new = [
            Document { recorded: true, ..Document::default() },
            Document { workspaces: vec![Workspace::default()], ..Document::default() },
            Document {
                credentials: vec![Credential { source: signed, ..Credential::default() }],
                ..Document::default()
            },
            with(Node { auth: Auth::Inline { login: login() }, ..node("s") }),
            with(Node { own_auth: Some(Auth::Inline { login: login() }), ..node("s") }),
            with(Node { protocol: Protocol::Container, ..node("c") }),
            with(Node { protocol: Protocol::Hyperv, ..node("h") }),
            rdp(|r| r.drives.push(Drive::default())),
            rdp(|r| r.printers = true),
            rdp(|r| r.smart_card = true),
            rdp(|r| r.microphone = true),
            rdp(|r| r.all_monitors = true),
            rdp(|r| r.clipboard_files = false),
            on(PlatformKind::Docker),
            on(PlatformKind::Kubernetes),
            on(PlatformKind::Hyperv),
            on(PlatformKind::Aws),
            on(PlatformKind::Azure),
            on(PlatformKind::Gcloud),
        ];
        for (i, doc) in new.iter().enumerate() {
            assert_eq!(version_for(doc), 3, "number {i}");
        }
        assert_eq!(version_for(&with(node("plain"))), 1);
        assert_eq!(version_for(&on(PlatformKind::Proxmox)), 2);

        // It survives the way to the disk and back, and the number goes down again when the last of it is gone.
        let (_dir, path, mut vault) = fresh();
        let change = |vault: &mut Vault, workspaces: Vec<Workspace>| {
            vault
                .mutate(|d| {
                    d.workspaces = workspaces;
                    Ok(())
                })
                .unwrap();
        };
        change(&mut vault, vec![Workspace { name: "Morning".into(), ..Workspace::default() }]);
        assert_eq!(VaultFile::read(&path).unwrap().version, 3);
        assert_eq!(Vault::unlock(&path, PASSWORD).unwrap().doc.workspaces[0].name, "Morning");
        change(&mut vault, Vec::new());
        assert_eq!(VaultFile::read(&path).unwrap().version, 1);
        assert!(Vault::unlock(&path, PASSWORD).is_ok());
    }

    #[test]
    fn older_apps_stay_away_from_what_they_would_lose() {
        let (_dir, path, mut vault) = fresh();
        assert_eq!(VaultFile::read(&path).unwrap().version, 1);
        let platform = Some(crate::model::Platform::default());
        vault
            .mutate(|d| {
                d.nodes.push(Node { platform, ..node("proxmox") });
                Ok(())
            })
            .unwrap();
        let mut file = VaultFile::read(&path).unwrap();
        assert_eq!(file.version, 2);
        Vault::unlock(&path, PASSWORD).unwrap();
        // The number cannot be lowered from outside.
        file.version = 1;
        fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(Vault::unlock(&path, PASSWORD).is_err());
        // The same goes for us and whatever comes later, even with the vault open.
        (file.version, file.revision) = (VERSION + 1, file.revision + 1);
        let newer = serde_json::to_vec(&file).unwrap();
        fs::write(&path, &newer).unwrap();
        let result = vault.mutate(|d| {
            d.nodes.clear();
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("newer version"));
        assert_eq!(fs::read(&path).unwrap(), newer);
        assert_eq!(vault.doc.nodes.len(), 1);
    }

    #[test]
    fn nothing_readable_on_disk() {
        let (dir, _path, mut vault) = fresh();
        vault
            .mutate(|d| {
                d.nodes.push(node("very-identifiable-host"));
                Ok(())
            })
            .unwrap();
        for entry in fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.path().is_file()) {
            let raw = String::from_utf8_lossy(&fs::read(entry.path()).unwrap()).into_owned();
            assert!(!raw.contains("very-identifiable-host") && !raw.contains("s3cr3t-value"));
        }
    }

    #[test]
    fn a_rolled_back_or_edited_header_is_refused() {
        let (_dir, path, _vault) = fresh();
        let mut file = VaultFile::read(&path).unwrap();
        file.revision += 5;
        fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(matches!(Vault::unlock(&path, PASSWORD), Err(Error::BadVault(_))));
        file.kdf.iterations += 1;
        fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(matches!(Vault::unlock(&path, PASSWORD), Err(Error::WrongPassword)));
    }

    #[test]
    fn edits_from_two_devices_both_survive() {
        let (_dir, path, mut a) = fresh();
        let mut b = Vault::unlock(&path, PASSWORD).unwrap();
        a.mutate(|d| {
            d.nodes.push(node("from-a"));
            Ok(())
        })
        .unwrap();
        b.mutate(|d| {
            d.nodes.push(node("from-b"));
            Ok(())
        })
        .unwrap();
        assert!(a.reload_if_changed().unwrap());
        let names: Vec<_> = a.doc.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["from-a", "from-b"]);
    }

    #[test]
    fn a_failed_change_leaves_no_trace() {
        let (_dir, path, mut vault) = fresh();
        let result: Result<()> = vault.mutate(|d| {
            d.nodes.push(node("half-done"));
            Err(Error::invalid("no"))
        });
        assert!(result.is_err() && vault.doc.nodes.is_empty());
        assert!(Vault::unlock(&path, PASSWORD).unwrap().doc.nodes.is_empty());
    }

    #[test]
    fn changing_the_password_rotates_the_key() {
        let (_dir, path, mut vault) = fresh();
        let old_key = vault.data_key().clone();
        assert!(matches!(vault.change_password("nope nope nope", "another long one"), Err(Error::WrongPassword)));
        vault.change_password(PASSWORD, "another long one").unwrap();
        assert!(matches!(Vault::unlock(&path, PASSWORD), Err(Error::WrongPassword)));
        assert!(matches!(Vault::unlock_with_key(&path, old_key), Err(Error::WrongPassword)));
        Vault::unlock(&path, "another long one").unwrap();
    }

    #[test]
    fn a_temporary_vault_writes_nothing_until_it_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("kept.postern");
        let mut vault = Vault::temporary().unwrap();
        vault
            .mutate(|d| {
                d.nodes.push(node("typed-in"));
                Ok(())
            })
            .unwrap();
        assert!(!vault.reload_if_changed().unwrap() && vault.backup_dir().is_none());
        assert!(vault.change_password("", "another long one").is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(vault.keep(&path, "Kept", "short").is_err() && vault.is_temporary());

        vault.keep(&path, "Kept", PASSWORD).unwrap();
        assert!(vault.keep(&dir.path().join("twice.postern"), "Kept", PASSWORD).is_err());
        let again = Vault::unlock(&path, PASSWORD).unwrap();
        assert_eq!((again.doc.name.as_str(), again.doc.nodes[0].name.as_str()), ("Kept", "typed-in"));
        // Neither somebody's existing file nor the open vault suffers from a name that is taken.
        let mut other = Vault::temporary().unwrap();
        assert!(other.keep(&path, "Other", PASSWORD).is_err() && other.is_temporary());
        assert_eq!(Vault::unlock(&path, PASSWORD).unwrap().doc.name, "Kept");
    }

    #[test]
    fn short_passwords_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Vault::create(&dir.path().join("a.postern"), "x", "short").is_err());
    }
}
