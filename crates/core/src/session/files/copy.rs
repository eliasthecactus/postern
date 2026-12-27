//! Transfers: they run in the background, report their progress and can be stopped.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    Child, Disk, Look, MAX_DEPTH, MAX_ENTRIES, Meta, Side, Source, Spot,
    desktop::{self, Haul},
    put,
    sync::{self, Order},
};
use crate::{
    error::{Error, Result},
    model::new_id,
    prompt::{Choice, Prompt},
    session::Session,
    state::Core,
};

/// What happens to files that exist already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Conflict {
    #[default]
    Ask,
    Replace,
    /// The new one gets a number: "report (2).pdf".
    Keep,
    Skip,
}

pub struct Job {
    pub from: Side,
    pub sources: Vec<String>,
    pub to: Side,
    pub target: String,
    pub conflict: Conflict,
    /// Take the sources away afterwards.
    pub cut: bool,
}

pub(super) enum Task {
    Copy(Job),
    Sync(Order),
    Haul(Haul),
    /// Into a temporary folder, and from there onto the clipboard of this computer.
    Take(Job),
}

impl Task {
    fn sides(&self) -> (&Side, &Side) {
        match self {
            Task::Copy(job) | Task::Take(job) => (&job.from, &job.to),
            Task::Sync(order) => order.sides(),
            Task::Haul(haul) => (&haul.from, &haul.to),
        }
    }
}

/// Reports a transfer to the interface.
pub(super) struct Progress<'a> {
    pub core: &'a Core,
    pub id: String,
    pub name: String,
    pub direction: &'static str,
    /// The sessions that take part. The first is the one where something changes.
    pub sessions: Vec<String>,
    pub done: u64,
    pub total: u64,
    pub last: Instant,
}

impl<'a> Progress<'a> {
    pub fn new(core: &'a Core, id: String, name: String, (from, to): (&Side, &Side)) -> Self {
        let direction = match (from, to) {
            (Side::Here, Side::There(_)) => "upload",
            (Side::There(_), Side::Here) => "download",
            _ => "copy",
        };
        let sessions = [to, from].iter().filter_map(|s| s.session()).map(|s| s.id.clone()).collect();
        Self { core, id, name, direction, sessions, done: 0, total: 0, last: Instant::now() }
    }

    pub fn report(&mut self, state: &str, message: &str) {
        self.last = Instant::now();
        (self.core.emit)(
            "transfer",
            json!({
                "id": self.id, "sessionIds": self.sessions, "name": self.name, "direction": self.direction,
                "done": self.done, "total": self.total, "state": state, "message": message,
            }),
        );
    }

    pub fn finish(&mut self, result: &Result<String>) {
        match result {
            Ok(message) => self.report("done", message),
            Err(Error::Cancelled) => self.report("cancelled", ""),
            Err(e) => self.report("failed", &e.to_string()),
        }
    }

    pub fn add(&mut self, bytes: usize) {
        self.done += bytes as u64;
        if self.last.elapsed() > Duration::from_millis(100) {
            self.report("running", "");
        }
    }
}

impl Core {
    /// Copies files or folders in the background. Progress arrives as `transfer` events.
    pub fn copy_files(self: &Arc<Self>, job: Job) -> String {
        self.transfer(name_of(&job.from, &job.sources), Task::Copy(job))
    }

    pub(super) fn transfer(self: &Arc<Self>, name: String, task: Task) -> String {
        let id = new_id();
        let (core, transfer) = (self.clone(), id.clone());
        let stop = CancellationToken::new();
        self.transfers.lock().unwrap().insert(id.clone(), stop.clone());
        tokio::spawn(async move {
            let (from, to) = task.sides();
            let mut progress = Progress::new(&core, transfer.clone(), name, (from, to));
            progress.report("running", "");
            let over = async |side: &Side| match side.session() {
                Some(session) => session.cancel.cancelled().await,
                None => std::future::pending().await,
            };
            let result = {
                // The work cleans up after itself when it is told to stop. It is not just dropped.
                let work = async {
                    match &task {
                        Task::Copy(job) => copy(job, &stop, &mut progress).await,
                        Task::Sync(order) => sync::carry_out(order, &stop, &mut progress).await,
                        Task::Haul(haul) => desktop::fetch(haul, &stop, &mut progress).await,
                        Task::Take(job) => {
                            copy(job, &stop, &mut progress).await?;
                            desktop::hand_over(&core, &job.target)
                        }
                    }
                };
                tokio::pin!(work);
                tokio::select! {
                    result = &mut work => result,
                    () = over(from) => { stop.cancel(); work.await }
                    () = over(to) => { stop.cancel(); work.await }
                }
            };
            progress.finish(&result);
            core.transfers.lock().unwrap().remove(&transfer);
        });
        id
    }

    pub fn stop_transfer(&self, id: &str) {
        if let Some(stop) = self.transfers.lock().unwrap().get(id) {
            stop.cancel();
        }
    }
}

pub(super) fn name_of(side: &Side, paths: &[String]) -> String {
    match paths {
        [one] => side.spot(one).name(),
        many => format!("{} items", many.len()),
    }
}

struct Item {
    from: Spot,
    to: Spot,
    meta: Meta,
    /// What is in its place now.
    old: Option<Meta>,
    /// Which of the sources it belongs to.
    source: usize,
}

struct Folder {
    from: Spot,
    to: Spot,
    exists: bool,
    depth: usize,
    source: usize,
}

/// Something that must not wait for a server that does not answer any more.
pub(super) async fn unless<T>(stop: &CancellationToken, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::select! {
        biased;
        () = stop.cancelled() => Err(Error::Cancelled),
        result = work => result,
    }
}

pub(super) fn by_name(children: Vec<Child>) -> HashMap<String, Meta> {
    children.into_iter().map(|c| (c.name, c.meta)).collect()
}

fn other_kind(name: &str) -> Error {
    Error::Invalid(format!("{name} is a folder on one side and a file on the other. Rename one of them first."))
}

async fn copy(job: &Job, stop: &CancellationToken, progress: &mut Progress<'_>) -> Result<String> {
    let (from, to) = unless(stop, async { Ok((job.from.disk().await?, job.to.disk().await?)) }).await?;
    let one_disk = job.from.is(&job.to);
    let target = unless(stop, to.real(&job.to.spot(&job.target))).await?;
    let there = unless(stop, async { Ok(by_name(to.children(&target).await?)) }).await?;

    let mut items: Vec<Item> = Vec::new();
    let mut folders: Vec<Folder> = Vec::new();
    let mut new_dirs: Vec<Spot> = Vec::new();
    // Sources that did not make it as a whole stay where they are.
    let mut complete = vec![true; job.sources.len()];
    let mut to_remove: Vec<(usize, Spot)> = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();

    unless(stop, async {
        for (source, path) in job.sources.iter().enumerate() {
            let spot = job.from.spot(path);
            // What was picked may be a link. Links inside of folders are left out, because they can lead in circles.
            let meta = from.meta(&spot, true).await?;
            let mut name = spot.name();
            let mut place = target.child(&name)?;
            // The target is a real path, so the source has to be one too before they can be compared.
            let real = if one_disk { Some(from.real(&spot).await?) } else { None };
            let here = real.as_ref() == Some(&place) || (one_disk && spot == place);
            if here && job.cut {
                continue;
            }
            if here {
                // A copy next to the original.
                name = free_name(&name, |n| there.contains_key(n) || taken.contains(n));
                place = target.child(&name)?;
            }
            if meta.kind == "dir" && real.is_some_and(|real| real.holds(&target)) {
                return Err(Error::Invalid(format!("{name} cannot be copied into itself.")));
            }
            let mut old = match to {
                // Some disks do not care about upper and lower case, so the list of names is not enough.
                Disk::Here => to.find(&place).await?,
                Disk::There(_) => there.get(&name).cloned(),
            };
            if taken.contains(&name) {
                // Two sources with the same name, from different folders.
                name = free_name(&name, |n| there.contains_key(n) || taken.contains(n));
                place = target.child(&name)?;
                old = to.find(&place).await?;
            }
            taken.insert(name.clone());
            if job.cut {
                // Within a disk that is one step. It fails between two file systems of the same server.
                if one_disk && old.is_none() && from.rename(&spot, &place).await.is_ok() {
                    continue;
                }
                to_remove.push((source, spot.clone()));
            }
            match meta.kind {
                "dir" => {
                    let exists = is_dir(&to, &place, old.as_ref()).await?;
                    if old.is_some() && !exists {
                        return Err(other_kind(&name));
                    }
                    folders.push(Folder { from: spot, to: place, exists, depth: 0, source });
                }
                "file" => {
                    if old.as_ref().is_some_and(|m| m.kind == "dir") {
                        return Err(other_kind(&name));
                    }
                    items.push(Item { from: spot, to: place, meta, old, source });
                }
                _ => return Err(Error::Invalid(format!("{name} is neither a file nor a folder."))),
            }
        }
        let mut seen = items.len();
        while let Some(folder) = folders.pop() {
            let there = match (folder.exists, &to) {
                (true, Disk::There(_)) => by_name(to.children(&folder.to).await?),
                _ => HashMap::new(),
            };
            if !folder.exists {
                new_dirs.push(folder.to.clone());
            }
            for child in from.children(&folder.from).await? {
                seen += 1;
                if seen > MAX_ENTRIES || folder.depth > MAX_DEPTH {
                    return Err(Error::invalid("This folder is too large or too deep to copy in one go."));
                }
                let place = folder.to.child(&child.name)?;
                let old = match to {
                    Disk::Here if folder.exists => to.find(&place).await?,
                    _ => there.get(&child.name).cloned(),
                };
                match child.meta.kind {
                    "dir" => {
                        let exists = is_dir(&to, &place, old.as_ref()).await?;
                        if old.is_some() && !exists {
                            return Err(other_kind(&child.name));
                        }
                        let (from, source) = (child.spot, folder.source);
                        folders.push(Folder { from, to: place, exists, depth: folder.depth + 1, source });
                    }
                    "file" if old.as_ref().is_some_and(|m| m.kind == "dir") => return Err(other_kind(&child.name)),
                    "file" => {
                        items.push(Item { from: child.spot, to: place, meta: child.meta, old, source: folder.source });
                    }
                    _ => complete[folder.source] = false,
                }
            }
        }
        Ok(())
    })
    .await?;

    let clashes: Vec<&Item> = items.iter().filter(|i| i.old.is_some()).collect();
    let mut conflict = job.conflict;
    if conflict == Conflict::Ask && !clashes.is_empty() {
        let session = job.to.session().or(job.from.session()).map(|s| s.id.as_str());
        let question = ask(progress.core, session, &clashes, &target, items.len());
        conflict = unless(stop, question).await?;
    }
    if conflict == Conflict::Skip {
        for item in items.extract_if(.., |i| i.old.is_some()) {
            complete[item.source] = false;
        }
    }
    progress.total = items.iter().map(|i| i.meta.size).sum();
    unless(stop, async {
        for dir in &new_dirs {
            // It may have come into being since we looked, or be there with other letters.
            if let Err(e) = to.make_dir(dir).await
                && !is_dir(&to, dir, to.find(dir).await?.as_ref()).await?
            {
                return Err(e);
            }
        }
        Ok(())
    })
    .await?;
    for mut item in items {
        if let (Conflict::Keep, Some(_)) = (conflict, &item.old) {
            item.to = unless(stop, free_spot(&to, &item.to)).await?;
            item.old = None;
        } else if item.old.is_none() && unless(stop, to.find(&item.to)).await?.is_some() {
            return Err(Error::Invalid(format!("{} already exists. Nobody asked to replace it.", item.to.text())));
        }
        let look = Look { mode: item.meta.mode, modified: item.meta.modified };
        // Programs from a server do not become programs here by themselves.
        let look = if matches!(to, Disk::Here) && !one_disk { Look { mode: None, ..look } } else { look };
        let source = Source::File(from, &item.from);
        put(&source, (to, &item.to, item.old.as_ref()), look, stop, &mut |n| progress.add(n)).await?;
    }
    let mut stayed = false;
    for (source, spot) in to_remove {
        if complete[source] {
            unless(stop, from.remove(&spot)).await?;
        } else {
            stayed = true;
        }
    }
    Ok(if stayed { "Some files were not copied, so the originals are still there.".into() } else { String::new() })
}

async fn is_dir(disk: &Disk<'_>, spot: &Spot, found: Option<&Meta>) -> Result<bool> {
    Ok(match found.map(|m| m.kind) {
        None => false,
        Some("link") => disk.meta(spot, true).await.is_ok_and(|m| m.kind == "dir"),
        Some(kind) => kind == "dir",
    })
}

async fn ask(core: &Core, session: Option<&str>, clashes: &[&Item], target: &Spot, total: usize) -> Result<Conflict> {
    let base = target.text();
    let mut lines: Vec<String> = clashes
        .iter()
        .take(10)
        .map(|item| {
            let path = item.to.text();
            let path = path.strip_prefix(base.as_str()).unwrap_or(&path).trim_start_matches(['/', '\\']).to_owned();
            let newer = item.old.as_ref().and_then(|m| m.modified) > item.meta.modified;
            if newer { format!("{path} (the existing one is newer)") } else { path }
        })
        .collect();
    if clashes.len() > lines.len() {
        lines.push(format!("and {} more", clashes.len() - lines.len()));
    }
    let prompt = Prompt::Choice {
        title: if clashes.len() == 1 { "Replace this file?" } else { "Replace these files?" }.into(),
        message: match clashes {
            [one] => format!("{} is already in {base}.", one.to.name()),
            many => format!("{} of the {total} files are already in {base}.", many.len()),
        },
        detail: lines.join("\n"),
        choices: vec![Choice::new("replace", "Replace"), Choice::new("keep", "Keep both"), Choice::new("skip", "Skip")],
    };
    match serde_json::from_value(core.prompter.ask(session, prompt).await?)? {
        Conflict::Ask => Err(Error::Cancelled),
        answer => Ok(answer),
    }
}

/// `report.pdf` becomes `report (2).pdf`.
fn numbered(name: &str, n: usize) -> String {
    match name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) {
        Some((stem, extension)) => format!("{stem} ({n}).{extension}"),
        None => format!("{name} ({n})"),
    }
}

pub(super) fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut names = (2..).map(|n| numbered(name, n));
    names.find(|n| !taken(n)).unwrap_or_default()
}

async fn free_spot(disk: &Disk<'_>, spot: &Spot) -> Result<Spot> {
    let name = spot.name();
    let mut n = 2;
    loop {
        let candidate = spot.sibling(&numbered(&name, n));
        if disk.find(&candidate).await?.is_none() {
            return Ok(candidate);
        }
        n += 1;
    }
}

/// The session that a file belongs to, for messages about it.
pub(super) fn note(core: &Core, session: &Session, kind: &str, text: &str) {
    (core.emit)("notice", json!({ "sessionId": session.id, "kind": kind, "text": text }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_get_a_number() {
        assert_eq!(numbered("report.pdf", 2), "report (2).pdf");
        assert_eq!(numbered("archive.tar.gz", 3), "archive.tar (3).gz");
        assert_eq!(numbered(".profile", 2), ".profile (2)");
        assert_eq!(numbered("notes", 2), "notes (2)");
        assert_eq!(free_name("a", |n| n == "a (2)"), "a (3)");
    }
}
