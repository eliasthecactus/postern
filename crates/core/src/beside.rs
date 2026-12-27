//! What this computer remembers for a vault without writing it into the vault: the history and the open tabs.
//!
//! Both change all the time. In the vault, every session would be a new revision of the whole file, with a
//! backup, and with a conflict wherever the file is synchronised. So they are in a file of their own, encrypted
//! with a key that only the vault has.

use std::path::PathBuf;

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::{
    error::{Error, Result},
    model::*,
    secret::Secret,
    state::Core,
    vault::{
        Origin,
        crypto::{self, Key, Sealed},
        write_atomic,
    },
};

const HISTORY_KEPT: usize = 500;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    history: Vec<HistoryEntry>,
    tabs: Value,
}

#[derive(Default)]
pub(crate) struct Beside {
    /// What is in the file. `None` until it was read, and again after the vault was locked.
    saved: Option<Saved>,
    /// What still has to go there. Sessions also end while the vault is locked.
    fresh: Vec<HistoryEntry>,
}

/// Puts entries into a list. Both have the latest first, and each id is in it once.
fn put(list: &mut Vec<HistoryEntry>, entries: Vec<HistoryEntry>) {
    for entry in entries.into_iter().rev() {
        match list.iter_mut().find(|h| h.id == entry.id) {
            Some(known) => *known = entry,
            // In front, because several can start within a second.
            None => list.insert(0, entry),
        }
    }
    list.sort_by_key(|h| std::cmp::Reverse(h.started_at));
    list.truncate(HISTORY_KEPT);
}

impl Core {
    /// The key for the files outside the vault. The first use puts it into the vault.
    pub(crate) fn files_key(&self) -> Result<Key> {
        let mut text = self.read(|doc| Ok(doc.files_key.clone()))?;
        if text.is_empty() {
            let new = Secret::from(B64.encode(crypto::random_key()?.as_ref()));
            text = self.mutate_from(Origin::Server, |doc| {
                // Another computer may have been faster.
                if doc.files_key.is_empty() {
                    doc.files_key = new;
                }
                Ok(doc.files_key.clone())
            })?;
        }
        let raw = Zeroizing::new(B64.decode(text.expose()).unwrap_or_default());
        let key = raw.as_slice().try_into().map_err(|_| Error::BadVault("a damaged key for its files".into()))?;
        Ok(Zeroizing::new(key))
    }

    /// `None` for a vault that is never written down.
    fn beside_file(&self) -> Result<Option<(PathBuf, String)>> {
        let id = self.with_vault(|v| Ok((!v.is_temporary()).then(|| v.id().to_owned())))?;
        // The id comes from a file that anyone may have written.
        let id = id.filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        Ok(id.map(|id| (self.config_dir().join("beside").join(format!("{id}.json")), format!("postern-beside|1|{id}"))))
    }

    /// Changes the file, if the vault is open and has one.
    fn beside<T>(&self, change: impl FnOnce(&mut Saved) -> T) -> Result<Option<T>> {
        let Some((path, aad)) = self.beside_file()? else { return Ok(None) };
        let key = self.files_key()?;
        let mut beside = self.beside.lock().unwrap();
        let mut saved = match beside.saved.take() {
            Some(saved) => saved,
            // A file that cannot be opened belongs to an earlier life of this vault.
            None => std::fs::read(&path)
                .ok()
                .and_then(|raw| serde_json::from_slice::<Sealed>(&raw).ok())
                .and_then(|sealed| crypto::open(&key, &sealed, aad.as_bytes()).ok().flatten())
                .and_then(|plain| serde_json::from_slice(&plain).ok())
                .unwrap_or_default(),
        };
        let before = serde_json::to_vec(&saved)?;
        let result = change(&mut saved);
        put(&mut saved.history, beside.fresh.clone());
        let after = Zeroizing::new(serde_json::to_vec(&saved)?);
        beside.saved = Some(saved);
        if before != *after {
            std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
            write_atomic(&path, &serde_json::to_vec(&crypto::seal(&key, &after, aad.as_bytes())?)?)?;
        }
        beside.fresh.clear();
        Ok(Some(result))
    }

    /// Writes down what happened while that was not possible.
    pub(crate) fn catch_up(&self) {
        if !self.beside.lock().unwrap().fresh.is_empty()
            && let Err(e) = self.beside(|_| ())
            && !matches!(e, Error::Locked)
        {
            tracing::warn!("the history could not be saved: {e}");
        }
    }

    fn note(&self, entry: HistoryEntry) {
        put(&mut self.beside.lock().unwrap().fresh, vec![entry]);
        self.catch_up();
        if self.is_unlocked() {
            (self.emit)("vault-changed", json!({}));
        }
    }

    pub(crate) fn record_start(&self, node: &Node, username: &str) -> HistoryEntry {
        let entry = HistoryEntry {
            id: new_id(),
            node_id: node.id.clone(),
            name: node.name.clone(),
            protocol: node.protocol,
            target: if node.host.is_empty() {
                String::new()
            } else {
                format!("{}:{}", node.host, node.port_or_default())
            },
            username: username.to_owned(),
            started_at: now(),
            ended_at: None,
            outcome: "connected".into(),
        };
        self.note(entry.clone());
        entry
    }

    pub(crate) fn record_end(&self, entry: HistoryEntry, outcome: &str) {
        self.note(HistoryEntry { ended_at: Some(now()), outcome: outcome.to_owned(), ..entry });
    }

    /// Something that opened outside, where nobody sees when it ends.
    pub fn record_opened(&self, node: &Node, username: &str) {
        let entry = self.record_start(node, username);
        self.note(HistoryEntry { outcome: "opened".into(), ..entry });
    }

    /// The history of this computer, together with what older versions wrote into the vault.
    pub(crate) fn history(&self) -> Result<Vec<HistoryEntry>> {
        let mut all = self.read(|doc| Ok(doc.history.clone()))?;
        if let Some(saved) = self.beside(|saved| saved.history.clone())? {
            put(&mut all, saved);
        }
        put(&mut all, self.beside.lock().unwrap().fresh.clone());
        // Postern was closed, or crashed, before it could write down the end.
        let live = self.live_history();
        for entry in all.iter_mut().filter(|h| h.outcome == "connected" && h.ended_at.is_none()) {
            if !live.contains(&entry.id) {
                entry.outcome = "unknown".into();
            }
        }
        Ok(all)
    }

    pub(crate) fn clear_history(&self) -> Result<()> {
        self.beside.lock().unwrap().fresh.clear();
        self.beside(|saved| saved.history.clear())?;
        if self.read(|doc| Ok(!doc.history.is_empty()))? {
            self.mutate(|doc| {
                doc.history.clear();
                Ok(())
            })?;
        }
        (self.emit)("vault-changed", json!({}));
        Ok(())
    }

    pub(crate) fn save_tabs(&self, tabs: Value) -> Result<()> {
        self.beside(|saved| saved.tabs = tabs).map(drop)
    }

    pub(crate) fn saved_tabs(&self) -> Result<Value> {
        Ok(self.beside(|saved| saved.tabs.clone())?.unwrap_or_default())
    }

    /// Keeps only what is not in the file yet, or nothing when another vault takes over.
    pub(crate) fn close_beside(&self, foreign: bool) {
        let mut beside = self.beside.lock().unwrap();
        beside.saved = None;
        if foreign {
            beside.fresh.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_comes_first_and_each_one_once() {
        let entry = |id: &str, at| HistoryEntry { id: id.into(), started_at: at, ..HistoryEntry::default() };
        let mut list = vec![entry("b", 2), entry("a", 1)];
        put(&mut list, vec![entry("c", 3), HistoryEntry { ended_at: Some(9), ..entry("a", 1) }]);
        let seen: Vec<_> = list.iter().map(|h| (h.id.as_str(), h.ended_at)).collect();
        assert_eq!(seen, [("c", None), ("b", None), ("a", Some(9))]);
        put(&mut list, (0..HISTORY_KEPT as i64).map(|i| entry(&format!("n{i}"), 10 + i)).collect());
        assert!(list.len() == HISTORY_KEPT && !list.iter().any(|h| h.id == "a"));
    }
}
