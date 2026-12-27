//! Files that were copied on a remote desktop, on their way to this computer.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

use tokio_util::sync::CancellationToken;

use super::{
    Disk, Look, MAX_DEPTH, Side, Source, Spot,
    copy::{Conflict, Job, Progress, Task, free_name, name_of, unless},
    put,
};
use crate::{
    error::{Error, Result},
    model::new_id,
    session::{
        Session,
        rdp::clip::{ClipboardShare, Copied, is_folder, parts},
    },
    state::Core,
};

/// Files that nobody pasted anywhere are removed when others are copied, but not on the same day.
const KEEP: Duration = Duration::from_secs(24 * 3600);

pub(super) struct Haul {
    pub from: Side,
    pub to: Side,
    clipboard: Arc<ClipboardShare>,
    copied: Copied,
    /// Without a folder they go to a temporary one, and then to our clipboard.
    folder: Option<String>,
}

impl Core {
    /// Brings the files that were copied on the desktop here: into a folder, or onto the clipboard of this computer.
    pub fn fetch_copied(self: &Arc<Self>, session: &Arc<Session>, folder: Option<String>) -> Result<String> {
        let clipboard = session.clipboard.lock().unwrap().clone();
        let clipboard = clipboard.ok_or_else(|| Error::invalid("This connection does not share the clipboard."))?;
        let copied = clipboard.copied()?;
        let name = match copied.files.as_slice() {
            [one] => one.name.clone(),
            many => format!("{} items", many.len()),
        };
        let from = Side::There(session.clone());
        Ok(self.transfer(name, Task::Haul(Haul { from, to: Side::Here, clipboard, copied, folder })))
    }
}

impl Core {
    /// Puts files onto the clipboard of this computer, so that every program can paste them. Those of a server are
    /// fetched first, which is a transfer.
    pub fn take_files(self: &Arc<Self>, from: Side, sources: Vec<String>) -> Result<Option<String>> {
        if sources.is_empty() {
            return Err(Error::invalid("Choose some files first."));
        }
        if matches!(from, Side::Here) {
            self.clipboard.write_files(&sources.iter().map(PathBuf::from).collect::<Vec<_>>())?;
            return Ok(None);
        }
        let name = name_of(&from, &sources);
        let target = scratch()?.to_string_lossy().into_owned();
        let job = Job { from, sources, to: Side::Here, target, conflict: Conflict::Keep, cut: false };
        Ok(Some(self.transfer(name, Task::Take(job))))
    }
}

/// The last step for files of a server that go to the clipboard.
pub(super) fn hand_over(core: &Core, folder: &str) -> Result<String> {
    let mut files =
        std::fs::read_dir(folder)?.map(|f| f.map(|f| f.path())).collect::<std::io::Result<Vec<PathBuf>>>()?;
    files.sort();
    core.clipboard.write_files(&files)?;
    Ok(READY.into())
}

const READY: &str = "Ready to be pasted on this computer.";

/// A folder for files that are only on the clipboard. Nobody else may look into it.
fn scratch() -> Result<PathBuf> {
    let all = std::env::temp_dir().join("postern-copied");
    for old in std::fs::read_dir(&all).into_iter().flatten().flatten() {
        let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
        if age.is_some_and(|age| age > KEEP) {
            let _ = std::fs::remove_dir_all(old.path());
        }
    }
    let dir = all.join(new_id());
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir)?;
    Ok(dir)
}

pub(super) async fn fetch(haul: &Haul, stop: &CancellationToken, progress: &mut Progress<'_>) -> Result<String> {
    let base = match &haul.folder {
        Some(folder) => PathBuf::from(folder),
        None => scratch()?,
    };
    let files = &haul.copied.files;
    progress.total = files.iter().filter_map(|f| f.file_size).fold(0, u64::saturating_add);
    // Names that are taken already get a number. Whatever is in a copied folder goes where the folder went.
    let mut tops: HashMap<&str, Spot> = HashMap::new();
    let base = Spot::Here(base);
    let taken: Vec<String> = Disk::Here.children(&base).await?.into_iter().map(|c| c.name.to_lowercase()).collect();
    for (index, file) in files.iter().enumerate() {
        let parts = parts(file);
        if parts.len() > MAX_DEPTH {
            return Err(Error::invalid("The copied folders are nested too deeply."));
        }
        let (first, rest) = (parts[0], &parts[1..]);
        let new = !tops.contains_key(first);
        if new {
            // The check of the name comes first: it is the server's.
            let wanted = base.child(first)?;
            let used = |name: &str| {
                let name = name.to_lowercase();
                taken.contains(&name) || tops.values().any(|t: &Spot| t.name().to_lowercase() == name)
            };
            let spot = if used(first) { base.child(&free_name(first, used))? } else { wanted };
            tops.insert(first, spot);
        }
        let mut spot = tops[first].clone();
        if rest.is_empty() && !new {
            return Err(Error::Protocol(format!("The desktop sent {first} twice.")));
        }
        for (depth, part) in rest.iter().enumerate() {
            if (depth > 0 || new) && Disk::Here.find(&spot).await?.is_none() {
                Disk::Here.make_dir(&spot).await?;
            }
            spot = spot.child(part)?;
        }
        if is_folder(file) {
            if Disk::Here.find(&spot).await?.is_none() {
                Disk::Here.make_dir(&spot).await?;
            }
            continue;
        }
        let source = Source::Desktop(&haul.clipboard, &haul.copied, index);
        let modified =
            file.last_write_time.and_then(|t| i64::try_from(t / 10_000_000).ok()).map(|t| t - 11_644_473_600);
        let look = Look { mode: None, modified: modified.filter(|t| *t > 0) };
        unless(stop, put(&source, (Disk::Here, &spot, None), look, stop, &mut |n| progress.add(n))).await?;
    }
    if haul.folder.is_some() {
        return Ok(String::new());
    }
    let mut paths: Vec<PathBuf> =
        tops.into_values().filter_map(|t| if let Spot::Here(path) = t { Some(path) } else { None }).collect();
    paths.sort();
    haul.clipboard.took_files(&paths)?;
    Ok(READY.into())
}
