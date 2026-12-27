//! Files on servers and on this computer: the browser, and everything that copies between the two.

mod copy;
mod desktop;
mod edit;
mod sync;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use russh_sftp::{
    client::{SftpSession, error::Error as SftpError, fs::File as RemoteFile},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

pub use self::{
    copy::{Conflict, Job},
    sync::Plans,
};
use super::{
    Session,
    rdp::clip::{ClipboardShare, Copied},
    ssh::SshConn,
};
use crate::{
    error::{Error, Result},
    model::new_id,
};

const EDIT_LIMIT: u64 = 2 * 1024 * 1024;
/// A hostile server could otherwise invent folders without an end.
const MAX_ENTRIES: usize = 500_000;
const MAX_DEPTH: usize = 100;
const CHUNK: usize = 128 * 1024;
/// So long a server may take to clean up after a transfer that ended early.
const PATIENCE: Duration = Duration::from_secs(5);

impl From<SftpError> for Error {
    fn from(e: SftpError) -> Self {
        Error::Io(match e {
            SftpError::Status(s) if !s.error_message.to_string().is_empty() => s.error_message.to_string(),
            other => other.to_string(),
        })
    }
}

/// Where files are: on this computer, or on the server of a session.
#[derive(Clone)]
pub enum Side {
    Here,
    There(Arc<Session>),
}

impl Side {
    async fn disk(&self) -> Result<Disk<'_>> {
        Ok(match self {
            Side::Here => Disk::Here,
            Side::There(session) => Disk::There(channel(session).await?),
        })
    }

    fn session(&self) -> Option<&Arc<Session>> {
        match self {
            Side::Here => None,
            Side::There(session) => Some(session),
        }
    }

    /// Whether both are the same disk, as far as we know.
    fn is(&self, other: &Side) -> bool {
        self.session().map(|s| &s.id) == other.session().map(|s| &s.id)
    }

    fn spot(&self, path: &str) -> Spot {
        match self {
            Side::Here => Spot::Here(PathBuf::from(path)),
            Side::There(_) => Spot::There(path.to_owned()),
        }
    }
}

/// A path on one of the sides.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Spot {
    Here(PathBuf),
    There(String),
}

impl Spot {
    fn text(&self) -> String {
        match self {
            Spot::Here(path) => path.to_string_lossy().into_owned(),
            Spot::There(path) => path.clone(),
        }
    }

    fn name(&self) -> String {
        match self {
            Spot::Here(path) => path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            Spot::There(path) => path.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned(),
        }
    }

    /// Something in this folder. The name often comes from the other side, so it must not lead out of the folder.
    fn child(&self, name: &str) -> Result<Self> {
        Ok(match self {
            Spot::Here(dir) => Spot::Here(dir.join(safe_name(name)?)),
            Spot::There(dir) => Spot::There(join(dir, plain_name(name)?)),
        })
    }

    fn parent(&self) -> Option<Self> {
        match self {
            Spot::Here(path) => path.parent().map(|p| Spot::Here(p.to_owned())),
            Spot::There(path) => {
                let path = path.trim_end_matches('/');
                let (parent, _) = path.rsplit_once('/')?;
                Some(Spot::There(if parent.is_empty() { "/".into() } else { parent.to_owned() }))
            }
        }
    }

    fn sibling(&self, name: &str) -> Self {
        match self {
            Spot::Here(path) => Spot::Here(path.with_file_name(name)),
            Spot::There(path) => Spot::There(match path.trim_end_matches('/').rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{name}"),
                None => name.to_owned(),
            }),
        }
    }

    fn holds(&self, other: &Spot) -> bool {
        match (self, other) {
            (Spot::Here(a), Spot::Here(b)) => b.starts_with(a),
            (Spot::There(a), Spot::There(b)) => {
                b == a || b.strip_prefix(a.trim_end_matches('/')).is_some_and(|rest| rest.starts_with('/'))
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Meta {
    /// `dir`, `file`, `link` or `other`.
    kind: &'static str,
    size: u64,
    modified: Option<i64>,
    mode: Option<u32>,
    ids: Option<(u32, u32)>,
    owner: String,
}

impl From<&FileAttributes> for Meta {
    fn from(a: &FileAttributes) -> Self {
        Self {
            kind: match a.permissions.map(|m| m & 0o170_000) {
                Some(0o040_000) => "dir",
                Some(0o120_000) => "link",
                Some(0o100_000) | None => "file",
                Some(_) => "other",
            },
            size: a.size.unwrap_or(0),
            modified: a.mtime.map(i64::from),
            mode: a.permissions.map(|m| m & 0o7777),
            ids: a.uid.zip(a.gid),
            owner: a.user.clone().or(a.uid.map(|u| u.to_string())).unwrap_or_default(),
        }
    }
}

impl From<&std::fs::Metadata> for Meta {
    fn from(m: &std::fs::Metadata) -> Self {
        let kind = m.file_type();
        #[cfg(unix)]
        let (mode, ids) = {
            use std::os::unix::fs::MetadataExt;
            (Some(m.mode() & 0o7777), Some((m.uid(), m.gid())))
        };
        #[cfg(not(unix))]
        let (mode, ids) = (None, None);
        Self {
            kind: if kind.is_dir() {
                "dir"
            } else if kind.is_symlink() {
                "link"
            } else if kind.is_file() {
                "file"
            } else {
                "other"
            },
            size: m.len(),
            modified: m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64),
            mode,
            ids,
            owner: String::new(),
        }
    }
}

#[derive(Clone)]
struct Child {
    name: String,
    spot: Spot,
    meta: Meta,
}

enum Writer {
    Here(tokio::fs::File),
    There(Box<RemoteFile>),
}

impl Writer {
    async fn write(&mut self, data: &[u8]) -> Result<()> {
        match self {
            Writer::Here(file) => file.write_all(data).await?,
            Writer::There(file) => file.write_all(data).await?,
        }
        Ok(())
    }

    /// Only after this it is certain that everything has arrived.
    async fn finish(self) -> Result<()> {
        match self {
            Writer::Here(file) => file.sync_all().await?,
            Writer::There(file) => file.close().await?,
        }
        Ok(())
    }
}

/// One of the two kinds of disks, ready to use.
#[derive(Clone, Copy)]
enum Disk<'a> {
    Here,
    There(&'a SftpSession),
}

/// A path never gets to the disk of the other side.
fn mixed_up() -> Error {
    Error::Internal("a path of the wrong side".into())
}

impl Disk<'_> {
    async fn meta(&self, spot: &Spot, follow: bool) -> Result<Meta> {
        Ok(match (self, spot) {
            (Disk::Here, Spot::Here(path)) if follow => Meta::from(&tokio::fs::metadata(path).await?),
            (Disk::Here, Spot::Here(path)) => Meta::from(&tokio::fs::symlink_metadata(path).await?),
            (Disk::There(sftp), Spot::There(path)) if follow => Meta::from(&sftp.metadata(path.as_str()).await?),
            (Disk::There(sftp), Spot::There(path)) => Meta::from(&sftp.symlink_metadata(path.as_str()).await?),
            _ => return Err(mixed_up()),
        })
    }

    /// What is there, if anything. Links are not followed.
    async fn find(&self, spot: &Spot) -> Result<Option<Meta>> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) => match tokio::fs::symlink_metadata(path).await {
                Ok(meta) => Ok(Some(Meta::from(&meta))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            },
            (Disk::There(sftp), Spot::There(path)) => match sftp.symlink_metadata(path.as_str()).await {
                Ok(meta) => Ok(Some(Meta::from(&meta))),
                Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
                Err(e) => Err(e.into()),
            },
            _ => Err(mixed_up()),
        }
    }

    /// The absolute path without links. An empty one is the home folder.
    async fn real(&self, spot: &Spot) -> Result<Spot> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) if path.as_os_str().is_empty() => {
                Ok(Spot::Here(dirs::home_dir().unwrap_or_else(|| "/".into())))
            }
            (Disk::Here, Spot::Here(path)) => {
                let path = tokio::fs::canonicalize(path).await?;
                // Windows puts a prefix there that people do not expect and many programs do not understand.
                let text = path.to_string_lossy();
                let plain = text.strip_prefix(r"\\?\").filter(|t| !t.starts_with("UNC")).map(PathBuf::from);
                Ok(Spot::Here(plain.unwrap_or_else(|| path.clone())))
            }
            (Disk::There(sftp), Spot::There(path)) => {
                let path = if path.is_empty() { "." } else { path };
                Ok(Spot::There(sftp.canonicalize(path).await?.to_string()))
            }
            _ => Err(mixed_up()),
        }
    }

    async fn children(&self, dir: &Spot) -> Result<Vec<Child>> {
        let mut children = Vec::new();
        match (self, dir) {
            (Disk::Here, Spot::Here(path)) => {
                let mut items = tokio::fs::read_dir(path).await?;
                while let Some(item) = items.next_entry().await? {
                    // Something that is gone by now, or that nobody may look at, is no reason to show nothing.
                    let Ok(meta) = item.metadata().await else { continue };
                    children.push(Child {
                        name: item.file_name().to_string_lossy().into_owned(),
                        spot: Spot::Here(item.path()),
                        meta: Meta::from(&meta),
                    });
                }
            }
            (Disk::There(sftp), Spot::There(path)) => {
                for item in sftp.read_dir(path.as_str()).await? {
                    let name = item.file_name().to_string();
                    let spot = Spot::There(join(path, &name));
                    children.push(Child { name, spot, meta: Meta::from(&item.metadata()) });
                }
            }
            _ => return Err(mixed_up()),
        }
        Ok(children)
    }

    async fn make_dir(&self, spot: &Spot) -> Result<()> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) => Ok(tokio::fs::create_dir(path).await?),
            (Disk::There(sftp), Spot::There(path)) => Ok(sftp.create_dir(path.as_str()).await?),
            _ => Err(mixed_up()),
        }
    }

    /// Fails if there is something with the new name. Some servers would silently replace it.
    async fn rename(&self, from: &Spot, to: &Spot) -> Result<()> {
        let found = self.find(to).await?;
        // On some disks "Notes" and "notes" are the same file, and that change of the name is all right.
        let same = from.text().to_lowercase() == to.text().to_lowercase() && from != to;
        if found.is_some() && !same {
            return Err(Error::Invalid(format!("{} already exists.", to.text())));
        }
        match (self, from, to) {
            (Disk::Here, Spot::Here(from), Spot::Here(to)) => Ok(tokio::fs::rename(from, to).await?),
            (Disk::There(sftp), Spot::There(from), Spot::There(to)) => {
                Ok(sftp.rename(from.as_str(), to.as_str()).await?)
            }
            _ => Err(mixed_up()),
        }
    }

    /// On a server that is final. Here it goes to the trash. Links are removed, never followed.
    async fn remove(&self, spot: &Spot) -> Result<()> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) => {
                let path = path.clone();
                let moved = tokio::task::spawn_blocking(move || to_trash(&path)).await;
                moved.map_err(|e| Error::Internal(e.to_string()))?
            }
            (Disk::There(sftp), Spot::There(path)) => {
                let mut folders = Vec::new();
                let mut queue = vec![(path.clone(), Meta::from(&sftp.symlink_metadata(path.as_str()).await?).kind)];
                while let Some((path, kind)) = queue.pop() {
                    if kind != "dir" {
                        sftp.remove_file(path.as_str()).await?;
                        continue;
                    }
                    for item in sftp.read_dir(path.as_str()).await? {
                        let name = item.file_name().to_string();
                        queue.push((join(&path, plain_name(&name)?), Meta::from(&item.metadata()).kind));
                    }
                    folders.push(path);
                }
                for folder in folders.into_iter().rev() {
                    sftp.remove_dir(folder.as_str()).await?;
                }
                Ok(())
            }
            _ => Err(mixed_up()),
        }
    }

    async fn read(&self, spot: &Spot) -> Result<Box<dyn AsyncRead + Send + Unpin>> {
        Ok(match (self, spot) {
            (Disk::Here, Spot::Here(path)) => Box::new(tokio::fs::File::open(path).await?),
            (Disk::There(sftp), Spot::There(path)) => Box::new(sftp.open(path.as_str()).await?),
            _ => return Err(mixed_up()),
        })
    }

    async fn create(&self, spot: &Spot, mode: u32) -> Result<Writer> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) => {
                let mut options = tokio::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                options.mode(mode);
                Ok(Writer::Here(options.open(path).await?))
            }
            (Disk::There(sftp), Spot::There(path)) => {
                let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
                let attributes = FileAttributes { permissions: Some(mode), ..FileAttributes::empty() };
                let file = sftp.open_with_flags_and_attributes(path.as_str(), flags, attributes).await?;
                Ok(Writer::There(Box::new(file)))
            }
            _ => Err(mixed_up()),
        }
    }

    /// Opens a file that exists, to write over it.
    async fn open(&self, spot: &Spot, empty: bool) -> Result<Writer> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) => {
                Ok(Writer::Here(tokio::fs::OpenOptions::new().write(true).truncate(empty).open(path).await?))
            }
            (Disk::There(sftp), Spot::There(path)) => {
                let flags = if empty { OpenFlags::WRITE | OpenFlags::TRUNCATE } else { OpenFlags::WRITE };
                let file = sftp.open_with_flags(path.as_str(), flags).await?;
                Ok(Writer::There(Box::new(file)))
            }
            _ => Err(mixed_up()),
        }
    }

    async fn set_owner(&self, spot: &Spot, (uid, gid): (u32, u32)) -> Result<()> {
        match (self, spot) {
            #[cfg(unix)]
            (Disk::Here, Spot::Here(path)) => Ok(std::os::unix::fs::chown(path, Some(uid), Some(gid))?),
            (Disk::There(sftp), Spot::There(path)) => {
                let attributes = FileAttributes { uid: Some(uid), gid: Some(gid), ..FileAttributes::empty() };
                Ok(sftp.set_metadata(path.as_str(), attributes).await?)
            }
            _ => Err(mixed_up()),
        }
    }

    async fn set_mode(&self, spot: &Spot, mode: u32) -> Result<()> {
        match (self, spot) {
            #[cfg(unix)]
            (Disk::Here, Spot::Here(path)) => {
                let mode = std::os::unix::fs::PermissionsExt::from_mode(mode & 0o7777);
                Ok(tokio::fs::set_permissions(path, mode).await?)
            }
            (Disk::There(sftp), Spot::There(path)) => {
                let attributes = FileAttributes { permissions: Some(mode & 0o7777), ..FileAttributes::empty() };
                Ok(sftp.set_metadata(path.as_str(), attributes).await?)
            }
            _ => Err(Error::invalid("Permissions like these do not exist on this computer.")),
        }
    }

    async fn set_modified(&self, spot: &Spot, at: i64) -> Result<()> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) => {
                let at = SystemTime::UNIX_EPOCH + Duration::from_secs(at.max(0) as u64);
                Ok(std::fs::OpenOptions::new().write(true).open(path)?.set_modified(at)?)
            }
            (Disk::There(sftp), Spot::There(path)) => {
                let at = u32::try_from(at).ok();
                let attributes = FileAttributes { atime: at, mtime: at, ..FileAttributes::empty() };
                Ok(sftp.set_metadata(path.as_str(), attributes).await?)
            }
            _ => Err(mixed_up()),
        }
    }

    async fn remove_file(&self, spot: &Spot) -> Result<()> {
        match (self, spot) {
            (Disk::Here, Spot::Here(path)) => Ok(tokio::fs::remove_file(path).await?),
            (Disk::There(sftp), Spot::There(path)) => Ok(sftp.remove_file(path.as_str()).await?),
            _ => Err(mixed_up()),
        }
    }

    /// Gives a finished file its name. What had the name before is there until the very moment.
    async fn put_in_place(&self, part: &Spot, target: &Spot, exists: bool) -> Result<()> {
        let (sftp, from, to) = match (self, part, target) {
            (Disk::Here, Spot::Here(part), Spot::Here(target)) => return Ok(tokio::fs::rename(part, target).await?),
            (Disk::There(sftp), Spot::There(part), Spot::There(target)) => (sftp, part.as_str(), target.as_str()),
            _ => return Err(mixed_up()),
        };
        if sftp.posix_rename(from, to).await? {
            return Ok(());
        }
        if !exists {
            return Ok(sftp.rename(from, to).await?);
        }
        // This server cannot replace a file in one step.
        let Spot::There(aside) = target.sibling(&format!(".{}.old", new_id())) else { return Err(mixed_up()) };
        sftp.rename(to, aside.as_str()).await?;
        if let Err(e) = sftp.rename(from, to).await {
            let _ = sftp.rename(aside.as_str(), to).await;
            return Err(e.into());
        }
        let _ = sftp.remove_file(aside.as_str()).await;
        Ok(())
    }
}

fn to_trash(path: &Path) -> Result<()> {
    #[allow(unused_mut, reason = "it is changed on macOS only")]
    let mut trash = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    {
        // The other way remote-controls the Finder, and macOS asks for permission.
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        trash.set_delete_method(DeleteMethod::NsFileManager);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    trash.delete(path).map_err(|e| Error::Io(format!("{name} could not be moved to the trash: {e}")))
}

/// Where the content of a file comes from. It can be read a second time.
enum Source<'a> {
    File(Disk<'a>, &'a Spot),
    Text(&'a [u8]),
    /// One of the files that were copied on a remote desktop.
    Desktop(&'a ClipboardShare, &'a Copied, usize),
}

impl Source<'_> {
    async fn pour(&self, into: &mut Writer, moved: &mut (dyn FnMut(usize) + Send)) -> Result<u64> {
        let (disk, spot) = match self {
            Source::File(disk, spot) => (disk, spot),
            Source::Text(text) => {
                into.write(text).await?;
                moved(text.len());
                return Ok(text.len() as u64);
            }
            Source::Desktop(clipboard, copied, index) => {
                let size = clipboard.size(copied, *index).await?;
                let mut position = 0;
                while position < size {
                    let piece = clipboard.piece(copied, *index, position, size).await?;
                    into.write(&piece).await?;
                    position += piece.len() as u64;
                    moved(piece.len());
                }
                return Ok(size);
            }
        };
        let mut from = disk.read(spot).await?;
        let mut buffer = vec![0u8; CHUNK];
        let mut total = 0;
        loop {
            let n = from.read(&mut buffer).await?;
            if n == 0 {
                return Ok(total);
            }
            into.write(&buffer[..n]).await?;
            total += n as u64;
            moved(n);
        }
    }
}

/// What a new file should look like.
#[derive(Clone, Copy, Default)]
struct Look {
    mode: Option<u32>,
    modified: Option<i64>,
}

/// Writes a file so that it is either complete or not there at all, and a file that it replaces stays as it is until
/// then. The owner and the permissions of a replaced file are kept.
async fn put(
    source: &Source<'_>,
    (to, target, old): (Disk<'_>, &Spot, Option<&Meta>),
    look: Look,
    stop: &CancellationToken,
    moved: &mut (dyn FnMut(usize) + Send),
) -> Result<()> {
    // A link stays a link, and the file behind it changes.
    let (mut target, mut old) = (target.clone(), old.cloned());
    if old.as_ref().is_some_and(|m| m.kind == "link") {
        target = to.real(&target).await?;
        old = to.find(&target).await?;
    }
    if old.is_some() {
        // A file that we may not change could still be replaced by a new one. That would get around its protection.
        to.open(&target, false).await?.finish().await?;
    }
    let part = target.sibling(&format!(".{}.part", new_id()));
    let mode = if old.is_some() { 0o600 } else { look.mode.unwrap_or(0o666) & 0o777 };
    let mut writer = match to.create(&part, mode).await {
        Ok(writer) => writer,
        // Some folders let us change the files in them, but not add any.
        Err(_) if old.is_some() => {
            let mut writer = to.open(&target, true).await?;
            tokio::select! {
                biased;
                () = stop.cancelled() => return Err(Error::Cancelled),
                result = source.pour(&mut writer, moved) => result?,
            };
            return writer.finish().await;
        }
        Err(e) => return Err(e),
    };
    let mut rescue = false;
    let work = async {
        let size = source.pour(&mut writer, moved).await?;
        writer.finish().await?;
        let new = to.meta(&part, false).await?;
        if new.size != size {
            return Err(Error::Io(format!("Only {} of {size} bytes of {} arrived.", new.size, target.name())));
        }
        if let Some(old) = &old {
            if let (Some(ids), Some(ours)) = (old.ids, new.ids)
                && ids != ours
                && to.set_owner(&part, ids).await.is_err()
            {
                // It belongs to someone else, and only they could give a new file to themselves. So the content
                // changes and the file stays. The new content is next to it until that is done.
                rescue = true;
                let mut writer = to.open(&target, true).await?;
                Source::File(to, &part).pour(&mut writer, &mut |_| {}).await?;
                writer.finish().await?;
                rescue = false;
                return to.remove_file(&part).await;
            }
            if let Some(mode) = old.mode {
                let _ = to.set_mode(&part, mode).await;
            }
        }
        if let Some(at) = look.modified {
            let _ = to.set_modified(&part, at).await;
        }
        to.put_in_place(&part, &target, old.is_some()).await
    };
    let result = tokio::select! {
        biased;
        () = stop.cancelled() => Err(Error::Cancelled),
        result = work => result,
    };
    match result {
        Err(e) if rescue => Err(Error::Io(format!(
            "{} is incomplete. The new version is next to it, in {}. {e}",
            target.name(),
            part.name()
        ))),
        Err(e) => {
            let _ = tokio::time::timeout(PATIENCE, to.remove_file(&part)).await;
            Err(e)
        }
        Ok(()) => Ok(()),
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
    pub modified: Option<i64>,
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

pub async fn list(side: &Side, path: &str) -> Result<Value> {
    let disk = side.disk().await?;
    if cfg!(windows) && matches!(side, Side::Here) && path == "/" {
        return Ok(json!({ "path": "/", "parent": null, "entries": drives() }));
    }
    let path = disk.real(&side.spot(path)).await?;
    let entries: Vec<Entry> = disk
        .children(&path)
        .await?
        .into_iter()
        .map(|c| Entry {
            name: c.name,
            path: c.spot.text(),
            kind: c.meta.kind,
            size: c.meta.size,
            modified: c.meta.modified,
            mode: c.meta.mode,
            owner: c.meta.owner,
        })
        .collect();
    let parent = path.parent().map(|p| p.text()).filter(|p| !p.is_empty());
    let parent = parent.or_else(|| (cfg!(windows) && matches!(side, Side::Here)).then(|| "/".to_owned()));
    Ok(json!({ "path": path.text(), "parent": parent.filter(|p| *p != path.text()), "entries": entries }))
}

/// Windows has no folder above its drives, so they are shown in one that does not exist.
fn drives() -> Vec<Entry> {
    ('A'..='Z')
        .map(|letter| format!("{letter}:\\"))
        .filter(|path| Path::new(path).exists())
        .map(|path| Entry {
            name: path.clone(),
            path,
            kind: "dir",
            size: 0,
            modified: None,
            mode: None,
            owner: String::new(),
        })
        .collect()
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub async fn make_dir(side: &Side, dir: &str, name: &str) -> Result<()> {
    side.disk().await?.make_dir(&side.spot(dir).child(name)?).await
}

/// Gives something another name in the same folder.
pub async fn rename(side: &Side, path: &str, name: &str) -> Result<()> {
    let from = side.spot(path);
    let dir = from.parent().ok_or_else(|| Error::invalid("This cannot be renamed."))?;
    side.disk().await?.rename(&from, &dir.child(name)?).await
}

pub async fn set_mode(side: &Side, path: &str, mode: u32) -> Result<()> {
    side.disk().await?.set_mode(&side.spot(path), mode).await
}

pub async fn remove(side: &Side, paths: &[String]) -> Result<()> {
    let disk = side.disk().await?;
    for path in paths {
        disk.remove(&side.spot(path)).await?;
    }
    Ok(())
}

pub async fn read_text(side: &Side, path: &str) -> Result<Value> {
    let (disk, spot) = (side.disk().await?, side.spot(path));
    let meta = disk.meta(&spot, true).await?;
    // The size the server names is only a claim.
    let mut raw = Vec::new();
    disk.read(&spot).await?.take(EDIT_LIMIT + 1).read_to_end(&mut raw).await?;
    if raw.len() as u64 > EDIT_LIMIT {
        return Err(Error::invalid("Files over 2 MB do not open here. Use your own editor, or download the file."));
    }
    let text =
        String::from_utf8(raw).map_err(|_| Error::invalid("This is not a UTF-8 text file. Download it instead."))?;
    Ok(json!({ "text": text, "modified": meta.modified }))
}

pub async fn write_text(side: &Side, path: &str, text: &str, modified: Option<i64>) -> Result<Value> {
    let (disk, spot) = (side.disk().await?, side.spot(path));
    if let (Some(expected), Ok(meta)) = (modified, disk.meta(&spot, true).await)
        && meta.modified.is_some_and(|m| m != expected)
    {
        return Err(Error::invalid("The file changed since it was opened."));
    }
    let old = disk.find(&spot).await?;
    let stop = side.session().map_or_else(CancellationToken::new, |s| s.cancel.child_token());
    put(&Source::Text(text.as_bytes()), (disk, &spot, old.as_ref()), Look::default(), &stop, &mut |_| {}).await?;
    Ok(json!({ "modified": disk.meta(&spot, true).await?.modified }))
}

/// Accepts only a plain file name. A hostile server could otherwise get at files outside of the folder.
fn plain_name(name: &str) -> Result<&str> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\0']) {
        return Err(Error::Invalid(format!("This is no name for a file: {name:?}")));
    }
    Ok(name)
}

/// The same for this computer, where a name can mean more.
fn safe_name(name: &str) -> Result<&str> {
    if name.contains('\\') || cfg!(windows) && reserved_on_windows(name) {
        return Err(Error::Invalid(format!("This computer cannot have a file with the name {name:?}.")));
    }
    plain_name(name)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_are_refused() {
        for bad in ["", ".", "..", "../.ssh/authorized_keys", "a/b", "..\\evil.exe", "nul\0"] {
            assert!(safe_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(safe_name("notes (1).txt").unwrap(), "notes (1).txt");
        // Between two servers a backslash is a letter like any other.
        assert!(plain_name("a\\b").is_ok() && plain_name("../a").is_err());
        for bad in ["CON", "nul.txt", "Com1.log", "lpt9", "a:b", "report.", "report ", "aux .c"] {
            assert!(reserved_on_windows(bad), "{bad:?}");
        }
        for good in ["console.log", "com10", "common", "null", "a.con", ".profile"] {
            assert!(!reserved_on_windows(good), "{good:?}");
        }
    }

    #[test]
    fn paths_on_a_server() {
        let spot = |p: &str| Spot::There(p.into());
        assert_eq!(spot("/a/b/").name(), "b");
        assert_eq!(spot("/a").parent(), Some(spot("/")));
        assert_eq!(spot("/a/b").sibling("c"), spot("/a/c"));
        assert_eq!(spot("/a").sibling("c"), spot("/c"));
        assert!(spot("/").parent().is_none());
        assert!(spot("/a").holds(&spot("/a/b")) && spot("/").holds(&spot("/a")) && !spot("/a").holds(&spot("/ab")));
    }

    async fn write(target: &Spot, source: Source<'_>) -> Result<()> {
        let old = Disk::Here.find(target).await?;
        put(&source, (Disk::Here, target, old.as_ref()), Look::default(), &CancellationToken::new(), &mut |_| {}).await
    }

    #[tokio::test]
    async fn a_file_is_replaced_completely_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "old").unwrap();
        let target = Spot::Here(path.clone());
        // The source goes away, so nothing changes, and nothing is left over.
        let missing = Spot::Here(dir.path().join("missing"));
        assert!(write(&target, Source::File(Disk::Here, &missing)).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        let stop = CancellationToken::new();
        stop.cancel();
        let from = Spot::Here(path.clone());
        let to = Spot::Here(dir.path().join("b.txt"));
        let source = Source::File(Disk::Here, &from);
        let stopped = put(&source, (Disk::Here, &to, None), Look::default(), &stop, &mut |_| {}).await;
        assert!(matches!(stopped, Err(Error::Cancelled)));
        write(&target, Source::Text(b"new")).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn links_permissions_and_protection_survive() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let (file, link) = (dir.path().join("real"), dir.path().join("link"));
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o640)).unwrap();
        symlink("real", &link).unwrap();
        write(&Spot::Here(link.clone()), Source::Text(b"new")).await.unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o440)).unwrap();
        // Root may write to everything.
        if std::fs::OpenOptions::new().write(true).open(&file).is_err() {
            assert!(write(&Spot::Here(file.clone()), Source::Text(b"no")).await.is_err());
        }
    }
}
