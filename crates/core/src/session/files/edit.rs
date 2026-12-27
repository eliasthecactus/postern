//! Editing a file of a server in a program on this computer. Whatever that program saves goes back to the server.

use std::{path::PathBuf, sync::Arc, time::Duration};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{
    Disk, Look, Meta, Side, Source, Spot,
    copy::{Progress, note},
    put,
};
use crate::{
    error::{Error, Result},
    launch::spawn,
    model::new_id,
    prompt::Prompt,
    session::Session,
    state::{Core, find_program},
};

/// Larger files are for downloading. Every save sends the whole file.
const LIMIT: u64 = 100 * 1024 * 1024;
const LOOK_EVERY: Duration = Duration::from_millis(700);
/// Programs for text that come with Linux desktops.
const LINUX_EDITORS: [&str; 8] =
    ["gnome-text-editor", "gedit", "kate", "kwrite", "xed", "mousepad", "pluma", "featherpad"];

/// Opens a file in the editor. The system's choice for the kind of file is not used, because it runs scripts.
async fn show(core: &Core, session: &Session, path: &std::path::Path) -> Result<()> {
    let file = path.to_string_lossy().into_owned();
    let editor = core.settings().editor;
    let editor = editor.trim();
    if !editor.is_empty() {
        core.confirm_program(editor, &["{file}".into()], None, "", Some(&session.id)).await?;
        if cfg!(target_os = "macos") && editor.trim_end_matches('/').ends_with(".app") {
            return spawn("/usr/bin/open", &["-a".into(), editor.into(), file]);
        }
        return spawn(editor, &[file]);
    }
    if cfg!(target_os = "macos") {
        return spawn("/usr/bin/open", &["-t".into(), file]);
    }
    if cfg!(windows) {
        return spawn("notepad.exe", &[file]);
    }
    let known = LINUX_EDITORS.iter().find(|p| find_program(p).is_some());
    spawn(known.ok_or_else(|| Error::invalid("No editor was found. Choose one in the settings."))?, &[file])
}

struct Edit {
    core: Arc<Core>,
    session: Arc<Session>,
    /// On the server.
    path: Spot,
    /// Here.
    file: Spot,
    /// The state of the file on the server that ours is based on.
    base: Meta,
    /// Of the content that the server has.
    saved: [u8; 32],
}

fn digest(path: &std::path::Path) -> Option<[u8; 32]> {
    std::fs::read(path).ok().map(|raw| Sha256::digest(raw).into())
}

impl Core {
    /// Opens a file of a server in the editor of this computer, and sends it back each time it is saved.
    pub async fn edit_outside(self: &Arc<Self>, session: Arc<Session>, path: &str) -> Result<()> {
        let open = session.edits.lock().unwrap().get(path).cloned();
        if let Some(file) = open {
            return show(self, &session, &file).await;
        }
        let side = Side::There(session.clone());
        let disk = side.disk().await?;
        let spot = Spot::There(path.to_owned());
        let base = disk.meta(&spot, true).await?;
        if base.kind != "file" {
            return Err(Error::invalid("Only files can be edited."));
        }
        if base.size > LIMIT {
            return Err(Error::invalid("This file is larger than 100 MB. Download it instead."));
        }
        // Only we can look into this folder.
        let dir = tempfile::Builder::new().prefix("postern-").tempdir()?;
        let file = Spot::Here(dir.path().to_owned()).child(&spot.name())?;
        let look = Look { mode: Some(0o600), modified: None };
        let stop = session.cancel.child_token();
        put(&Source::File(disk, &spot), (Disk::Here, &file, None), look, &stop, &mut |_| {}).await?;
        let Spot::Here(local) = file.clone() else { return Ok(()) };
        show(self, &session, &local).await?;
        session.edits.lock().unwrap().insert(path.to_owned(), local.clone());
        let saved = digest(&local).unwrap_or_default();
        let edit = Edit { core: self.clone(), session: session.clone(), path: spot, file, base, saved };
        tokio::spawn(edit.watch(dir, local));
        Ok(())
    }
}

impl Edit {
    async fn watch(mut self, dir: tempfile::TempDir, local: PathBuf) {
        let state = |path: &PathBuf| std::fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()));
        let mut seen = state(&local);
        let mut handled = seen;
        loop {
            tokio::select! {
                () = self.session.cancel.cancelled() => break,
                () = tokio::time::sleep(LOOK_EVERY) => {}
            }
            let now = state(&local);
            // Two looks with the same result: the editor is done with writing. A locked vault takes no input.
            let quiet = now == seen;
            seen = now;
            if !quiet || now.is_none() || now == handled || !self.core.is_unlocked() {
                continue;
            }
            handled = now;
            let Some(content) = digest(&local).filter(|d| *d != self.saved) else { continue };
            match self.send().await {
                Ok(()) => self.saved = content,
                Err(Error::Cancelled) => {}
                Err(e) => {
                    let text = format!("{} was not saved on the server: {e}", self.path.name());
                    note(&self.core, &self.session, "error", &text);
                }
            }
        }
        if digest(&local).is_some_and(|d| d != self.saved) {
            let kept = dir.keep();
            let text = format!(
                "The connection ended before your last changes to {} were on the server. They are still in {}.",
                self.path.name(),
                kept.display()
            );
            note(&self.core, &self.session, "error", &text);
        }
    }

    async fn send(&mut self) -> Result<()> {
        let side = Side::There(self.session.clone());
        let disk = side.disk().await?;
        let old = disk.find(&self.path).await?;
        let now = match &old {
            Some(_) => Some(disk.meta(&self.path, true).await?),
            None => None,
        };
        if now.as_ref().is_none_or(|m| (m.size, m.modified) != (self.base.size, self.base.modified)) {
            let name = self.path.name();
            let prompt = Prompt::Confirm {
                title: "Replace the newer version?".into(),
                message: format!("Someone changed or removed {name} on the server since you opened it."),
                detail: self.path.text(),
                confirm: "Save mine".into(),
            };
            if self.core.prompter.ask(Some(&self.session.id), prompt).await? != Value::Bool(true) {
                return Err(Error::Cancelled);
            }
        }
        let size = self.file_size();
        let mut progress = Progress::new(&self.core, new_id(), self.path.name(), (&Side::Here, &side));
        progress.direction = "edit";
        progress.total = size;
        let stop: CancellationToken = self.session.cancel.child_token();
        let target = (disk, &self.path, old.as_ref());
        let source = Source::File(Disk::Here, &self.file);
        let result = put(&source, target, Look::default(), &stop, &mut |n| progress.add(n)).await;
        progress.finish(&result.as_ref().map(|()| String::new()).map_err(|e| Error::Io(e.to_string())));
        result?;
        self.base = disk.meta(&self.path, true).await?;
        Ok(())
    }

    fn file_size(&self) -> u64 {
        match &self.file {
            Spot::Here(path) => std::fs::metadata(path).map_or(0, |m| m.len()),
            Spot::There(_) => 0,
        }
    }
}
