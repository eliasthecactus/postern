//! The remote file browser and its transfers.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use russh_sftp::{client::SftpSession, protocol::FileAttributes};
use serde::Serialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Session, ssh::SshConn};
use crate::{
    error::{Error, Result},
    model::new_id,
    state::Core,
};

const EDIT_LIMIT: u64 = 2 * 1024 * 1024;
/// A hostile server could otherwise invent folders without an end.
const MAX_ENTRIES: usize = 500_000;
const MAX_DEPTH: usize = 100;
const CHUNK: usize = 128 * 1024;

impl From<russh_sftp::client::error::Error> for Error {
    fn from(e: russh_sftp::client::error::Error) -> Self {
        Error::Io(match e {
            russh_sftp::client::error::Error::Status(s) if !s.error_message.to_string().is_empty() => {
                s.error_message.to_string()
            }
            other => other.to_string(),
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    /// `dir`, `file`, `link` or `other`.
    pub kind: &'static str,
    pub size: u64,
    pub modified: Option<u32>,
    pub mode: Option<u32>,
    pub owner: String,
}

pub async fn start(session: &Session, conn: &SshConn) -> Result<()> {
    session.sftp.get_or_try_init(|| connect(conn)).await.map(drop)
}

async fn connect(conn: &SshConn) -> Result<SftpSession> {
    let channel = conn.open_channel().await?;
    channel.request_subsystem(true, "sftp").await?;
    SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| Error::Protocol(format!("The server offers no SFTP access: {e}")))
}

/// The SFTP channel of a session. Terminal tabs open one the first time files are browsed.
async fn channel(session: &Session) -> Result<&SftpSession> {
    let conn = session.ssh.get().ok_or_else(|| Error::Protocol("The session is not connected yet.".into()))?;
    session.sftp.get_or_try_init(|| connect(conn)).await
}

pub async fn list(session: &Session, path: &str) -> Result<serde_json::Value> {
    let sftp = channel(session).await?;
    let path = sftp.canonicalize(if path.is_empty() { "." } else { path }).await?.to_string();
    let mut entries = Vec::new();
    for item in sftp.read_dir(path.as_str()).await? {
        let meta = item.metadata();
        let name = item.file_name().to_string();
        let kind = kind_of(&meta);
        entries.push(Entry {
            path: join(&path, &name),
            name,
            kind,
            size: meta.size.unwrap_or(0),
            modified: meta.mtime,
            mode: meta.permissions.map(|m| m & 0o7777),
            owner: meta.user.clone().or(meta.uid.map(|u| u.to_string())).unwrap_or_default(),
        });
    }
    Ok(json!({ "path": path, "entries": entries }))
}

fn kind_of(meta: &FileAttributes) -> &'static str {
    match meta.permissions.map(|m| m & 0o170_000) {
        Some(0o040_000) => "dir",
        Some(0o120_000) => "link",
        Some(0o100_000) | None => "file",
        Some(_) => "other",
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub async fn make_dir(session: &Session, path: &str) -> Result<()> {
    Ok(channel(session).await?.create_dir(path).await?)
}

pub async fn rename(session: &Session, from: &str, to: &str) -> Result<()> {
    let sftp = channel(session).await?;
    // Plain SFTP rename may silently replace the target on some servers.
    if sftp.symlink_metadata(to).await.is_ok() {
        return Err(Error::invalid(format!("{to} already exists.")));
    }
    Ok(sftp.rename(from, to).await?)
}

pub async fn set_mode(session: &Session, path: &str, mode: u32) -> Result<()> {
    let attributes = FileAttributes { permissions: Some(mode & 0o7777), ..FileAttributes::empty() };
    Ok(channel(session).await?.set_metadata(path, attributes).await?)
}

/// Deletes files, and folders with everything in them. Links are removed, never followed.
pub async fn remove(session: &Session, paths: &[String]) -> Result<()> {
    let sftp = channel(session).await?;
    for path in paths {
        let mut folders = Vec::new();
        let mut queue = vec![path.clone()];
        while let Some(path) = queue.pop() {
            if kind_of(&sftp.symlink_metadata(path.as_str()).await?) != "dir" {
                sftp.remove_file(path.as_str()).await?;
                continue;
            }
            for item in sftp.read_dir(path.as_str()).await? {
                queue.push(join(&path, &item.file_name().to_string()));
            }
            folders.push(path);
        }
        for folder in folders.into_iter().rev() {
            sftp.remove_dir(folder.as_str()).await?;
        }
    }
    Ok(())
}

pub async fn read_text(session: &Session, path: &str) -> Result<serde_json::Value> {
    let sftp = channel(session).await?;
    let meta = sftp.metadata(path).await?;
    // The size the server names is only a claim.
    let mut raw = Vec::new();
    sftp.open(path).await?.take(EDIT_LIMIT + 1).read_to_end(&mut raw).await?;
    if raw.len() as u64 > EDIT_LIMIT {
        return Err(Error::invalid("Files over 2 MB have to be downloaded."));
    }
    let text =
        String::from_utf8(raw).map_err(|_| Error::invalid("This is not a UTF-8 text file. Download it instead."))?;
    Ok(json!({ "text": text, "modified": meta.mtime }))
}

pub async fn write_text(session: &Session, path: &str, text: &str, modified: Option<u32>) -> Result<serde_json::Value> {
    let sftp = channel(session).await?;
    if let (Some(expected), Ok(meta)) = (modified, sftp.metadata(path).await)
        && meta.mtime.is_some_and(|m| m != expected)
    {
        return Err(Error::invalid("The file changed on the server since it was opened."));
    }
    let mut file = sftp.create(path).await?;
    file.write_all(text.as_bytes()).await?;
    file.close().await?;
    Ok(json!({ "modified": sftp.metadata(path).await?.mtime }))
}

/// Accepts only a plain file name. A hostile server could otherwise write outside the chosen folder.
fn safe_name(name: &str) -> Result<&str> {
    let reserved = cfg!(windows) && reserved_on_windows(name);
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', '\0']) || reserved {
        return Err(Error::invalid(format!("The server sent an unsafe file name: {name:?}")));
    }
    Ok(name)
}

/// Names Windows gives a meaning of its own: `CON` is the console, `a:b` a hidden stream, and `x.` is `x`.
fn reserved_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| "123456789¹²³".contains(c)))
    };
    name.contains([':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(char::is_control)
        || name.ends_with(['.', ' '])
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || numbered("COM")
        || numbered("LPT")
}

struct Progress<'a> {
    core: &'a Core,
    session: &'a Session,
    id: String,
    name: String,
    upload: bool,
    done: u64,
    total: u64,
    last: Instant,
}

impl Progress<'_> {
    fn report(&mut self, state: &str, message: &str) {
        self.last = Instant::now();
        (self.core.emit)(
            "transfer",
            json!({
                "id": self.id, "sessionId": self.session.id, "name": self.name,
                "direction": if self.upload { "upload" } else { "download" },
                "done": self.done, "total": self.total, "state": state, "message": message,
            }),
        );
    }

    fn add(&mut self, bytes: usize) {
        self.done += bytes as u64;
        if self.last.elapsed() > Duration::from_millis(100) {
            self.report("running", "");
        }
    }
}

/// Copies files or folders in the background. Progress arrives as `transfer` events.
pub fn transfer(core: &Arc<Core>, session: Arc<Session>, upload: bool, sources: Vec<String>, target: String) -> String {
    let id = new_id();
    let (core, transfer_id) = (core.clone(), id.clone());
    tokio::spawn(async move {
        let name = match sources.as_slice() {
            [one] => one.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(one).to_owned(),
            many => format!("{} items", many.len()),
        };
        let mut progress = Progress {
            core: &core,
            session: &session,
            id: transfer_id,
            name,
            upload,
            done: 0,
            total: 0,
            last: Instant::now(),
        };
        progress.report("running", "");
        let result = tokio::select! {
            () = session.cancel.cancelled() => Err(Error::Cancelled),
            result = async {
                if upload {
                    put_all(&session, &sources, &target, &mut progress).await
                } else {
                    get_all(&session, &sources, Path::new(&target), &mut progress).await
                }
            } => result,
        };
        match result {
            Ok(()) => progress.report("done", ""),
            Err(e) => progress.report("failed", &e.to_string()),
        }
    });
    id
}

async fn get_all(session: &Session, sources: &[String], target: &Path, progress: &mut Progress<'_>) -> Result<()> {
    let sftp = channel(session).await?;
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut queue: Vec<(String, PathBuf, bool)> = Vec::new();
    for source in sources {
        let name = safe_name(source.trim_end_matches('/').rsplit('/').next().unwrap_or_default())?;
        queue.push((source.clone(), target.join(name), true));
    }
    let mut seen = 0;
    while let Some((remote, local, picked)) = queue.pop() {
        seen += 1;
        if seen + queue.len() > MAX_ENTRIES || local.components().count() > target.components().count() + MAX_DEPTH {
            return Err(Error::invalid("This folder is too large or too deep to download in one go."));
        }
        // What the user picked may be a link. Links found inside folders are skipped, they can loop.
        let meta = sftp.symlink_metadata(remote.as_str()).await?;
        let meta = if kind_of(&meta) == "link" && picked { sftp.metadata(remote.as_str()).await? } else { meta };
        match kind_of(&meta) {
            "dir" => {
                tokio::fs::create_dir_all(&local).await?;
                for item in sftp.read_dir(remote.as_str()).await? {
                    let name = item.file_name().to_string();
                    let name = safe_name(&name)?;
                    queue.push((join(&remote, name), local.join(name), false));
                }
            }
            "file" => {
                progress.total += meta.size.unwrap_or(0);
                files.push((remote, local));
            }
            _ => {}
        }
    }
    let mut buffer = vec![0u8; CHUNK];
    for (remote, local) in files {
        let local = free_path(local).await;
        let mut from = sftp.open(remote.as_str()).await?;
        // The final name appears only once the content is complete.
        let part = local.with_file_name(format!(".{}.part", new_id()));
        let mut to = tokio::fs::File::create_new(&part).await?;
        let copied: Result<()> = async {
            loop {
                let n = from.read(&mut buffer).await?;
                if n == 0 {
                    break;
                }
                to.write_all(&buffer[..n]).await?;
                progress.add(n);
            }
            to.sync_all().await?;
            Ok(())
        }
        .await;
        drop(to);
        if let Err(e) = copied {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
        tokio::fs::rename(&part, &local).await?;
    }
    Ok(())
}

/// `report.pdf` becomes `report (2).pdf` instead of replacing an existing file.
async fn free_path(path: PathBuf) -> PathBuf {
    let mut candidate = path.clone();
    let mut n = 2;
    while tokio::fs::try_exists(&candidate).await.unwrap_or(false) {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        candidate = path.with_file_name(format!("{stem} ({n}){extension}"));
        n += 1;
    }
    candidate
}

async fn put_all(session: &Session, sources: &[String], target: &str, progress: &mut Progress<'_>) -> Result<()> {
    let sftp = channel(session).await?;
    let mut files = Vec::new();
    let mut queue: Vec<(PathBuf, String)> = Vec::new();
    for source in sources {
        let path = PathBuf::from(source);
        let name = path.file_name().ok_or_else(|| Error::invalid("Choose a file or folder."))?;
        queue.push((path.clone(), join(target, &name.to_string_lossy())));
    }
    while let Some((local, remote)) = queue.pop() {
        let meta = tokio::fs::metadata(&local).await?;
        if meta.is_dir() {
            if sftp.metadata(remote.as_str()).await.is_err() {
                sftp.create_dir(remote.as_str()).await?;
            }
            let mut dir = tokio::fs::read_dir(&local).await?;
            while let Some(item) = dir.next_entry().await? {
                if !item.file_type().await?.is_symlink() {
                    queue.push((item.path(), join(&remote, &item.file_name().to_string_lossy())));
                }
            }
        } else {
            progress.total += meta.len();
            files.push((local, remote));
        }
    }
    let mut buffer = vec![0u8; CHUNK];
    for (local, remote) in files {
        let mut from = tokio::fs::File::open(&local).await?;
        let mut to = sftp.create(remote.as_str()).await?;
        loop {
            let n = from.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            to.write_all(&buffer[..n]).await?;
            progress.add(n);
        }
        to.close().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_are_refused() {
        for bad in ["", ".", "..", "../.ssh/authorized_keys", "a/b", "..\\evil.exe", "nul\0"] {
            assert!(safe_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(safe_name("notes (1).txt").unwrap(), "notes (1).txt");
        for bad in ["CON", "nul.txt", "Com1.log", "lpt9", "a:b", "report.", "report ", "aux .c"] {
            assert!(reserved_on_windows(bad), "{bad:?}");
        }
        for good in ["console.log", "com10", "common", "null", "a.con", ".profile"] {
            assert!(!reserved_on_windows(good), "{good:?}");
        }
    }

    #[tokio::test]
    async fn existing_files_are_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        assert_eq!(free_path(dir.path().join("a.txt")).await, dir.path().join("a (2).txt"));
        assert_eq!(free_path(dir.path().join("b.txt")).await, dir.path().join("b.txt"));
    }
}
