//! The vault file: one encrypted document with atomic saves, rotating backups and safe sharing.

pub mod crypto;

use std::{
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
    model::{Document, new_id, now},
};

const FORMAT: &str = "postern-vault";
/// The newest version that this app understands, see [`version_for`].
const VERSION: u32 = 2;
const BACKUPS_KEPT: usize = 20;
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
}

/// An unlocked vault. Dropping it wipes the key.
pub struct Vault {
    path: PathBuf,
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
        check_password(password)?;
        if path.exists() {
            return Err(Error::invalid(format!("{} already exists.", path.display())));
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let id = new_id();
        let key = crypto::random_key()?;
        let wrapped = crypto::seal(&kdf.derive(password)?, key.as_ref(), &VaultFile::key_aad(&id, &kdf))?;
        let doc = Document { name: name.to_owned(), ..Document::default() };
        let mut vault = Self { path: path.to_owned(), id, revision: 0, kdf, wrapped, key, doc };
        let _guard = vault.lock_file()?;
        vault.write()?;
        Ok(vault)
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
            path: path.to_owned(),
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

    pub fn path(&self) -> &Path {
        &self.path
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
        let result = change(&mut self.doc)
            .and_then(|value| {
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
        let Ok(file) = VaultFile::read(&self.path) else {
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
        self.back_up()?;
        write_atomic(&self.path, &serde_json::to_vec(&file)?)?;
        self.revision = revision;
        Ok(())
    }

    fn lock_file(&self) -> Result<Option<File>> {
        let path = self.path.with_extension("postern.lock");
        // Some network shares have no lock support. Saving still works there, just without the guard.
        let Ok(file) = OpenOptions::new().create(true).truncate(false).write(true).open(path) else {
            return Ok(None);
        };
        Ok(file.lock().is_ok().then_some(file))
    }

    pub fn backup_dir(&self) -> PathBuf {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        self.path.with_file_name(format!("{stem}-backups"))
    }

    fn back_up(&self) -> Result<()> {
        if !self.path.exists() {
            return Ok(());
        }
        let dir = self.backup_dir();
        fs::create_dir_all(&dir)?;
        let mut stamps: Vec<i64> =
            fs::read_dir(&dir)?.flatten().filter_map(|e| e.path().file_stem()?.to_str()?.parse().ok()).collect();
        stamps.sort_unstable();
        if stamps.last().is_some_and(|last| now() - last < BACKUP_INTERVAL) {
            return Ok(());
        }
        fs::copy(&self.path, dir.join(format!("{}.postern", now())))?;
        let excess = (stamps.len() + 1).saturating_sub(BACKUPS_KEPT);
        for stamp in stamps.iter().take(excess) {
            let _ = fs::remove_file(dir.join(format!("{stamp}.postern")));
        }
        Ok(())
    }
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
    fn short_passwords_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Vault::create(&dir.path().join("a.postern"), "x", "short").is_err());
    }
}
