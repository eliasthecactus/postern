//! The database: one file, and nothing in it that the server could read.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result};
use postern_share::{Item, MAX_BLOB, MAX_ITEMS, Op, PAGE, Request, Roster, Signed, crypto};
use rusqlite::{Connection, OptionalExtension, params};
use tokio::sync::watch;

const SCHEMA: &str = "
    PRAGMA journal_mode = WAL;
    PRAGMA synchronous = FULL;
    PRAGMA secure_delete = ON;
    CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS log (
        space TEXT NOT NULL, n INTEGER NOT NULL, body TEXT NOT NULL, sig TEXT NOT NULL, PRIMARY KEY (space, n)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS items (
        space TEXT NOT NULL, id TEXT NOT NULL, seq INTEGER NOT NULL, item TEXT NOT NULL, PRIMARY KEY (space, id)
    ) WITHOUT ROWID;
    CREATE UNIQUE INDEX IF NOT EXISTS items_by_seq ON items (space, seq);
    CREATE TABLE IF NOT EXISTS requests (
        space TEXT NOT NULL, id TEXT NOT NULL, request TEXT NOT NULL, PRIMARY KEY (space, id)
    ) WITHOUT ROWID;
";

/// Encrypted content one shared vault may take up.
const MAX_BYTES: usize = 256 * 1024 * 1024;
const MAX_REQUESTS: usize = 100;
/// A page of entries ends when it gets this large.
const PAGE_BYTES: usize = 4 * 1024 * 1024;

pub struct Store {
    db: Mutex<Connection>,
    spaces: Mutex<HashMap<String, Arc<Space>>>,
}

/// What is known about a shared vault without asking the database.
pub struct Space {
    pub id: String,
    pub state: Mutex<State>,
    /// Counts changes, so that everyone who is connected hears about them.
    pub news: watch::Sender<u64>,
}

pub struct State {
    pub roster: Roster,
    pub requests: Vec<Request>,
    pub seq: u64,
    items: usize,
    bytes: usize,
    /// The entry after which someone was no member any more.
    ended: HashMap<String, u64>,
}

/// Why something was not stored.
pub enum Denied {
    Outdated(&'static str),
    Refused(String),
    Broken(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Denied {
    fn from(e: E) -> Self {
        Denied::Broken(e.into())
    }
}

fn refused<T>(message: &str) -> Result<T, Denied> {
    Err(Denied::Refused(message.to_owned()))
}

/// Ids come from the apps. Everything else would only be somebody's experiment.
pub fn is_id(text: &str) -> bool {
    (8..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl State {
    fn apply(&mut self, entry: &Signed) -> Result<Op, postern_share::Error> {
        let entry = self.roster.apply(entry)?;
        match &entry.op {
            Op::Remove { id, .. } => drop(self.ended.insert(id.clone(), entry.n)),
            Op::Leave {} => drop(self.ended.insert(entry.by.clone(), entry.n)),
            Op::Add { person, .. } => drop(self.ended.remove(&person.id)),
            _ => {}
        }
        Ok(entry.op)
    }

    /// The last entry that a former member may read.
    pub fn last_for(&self, id: &str) -> u64 {
        self.ended.get(id).copied().unwrap_or(self.roster.next)
    }
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        crate::private_dir(dir).with_context(|| format!("{} cannot be created", dir.display()))?;
        let path = dir.join("postern.db");
        // SQLite gives the files next to it the same rights.
        crate::private(&path).with_context(|| format!("{} cannot be written", path.display()))?;
        let db = Connection::open(&path).with_context(|| format!("{} cannot be opened", path.display()))?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db: Mutex::new(db), spaces: Mutex::default() })
    }

    /// The key that allows creating shared vaults here. Made at the first start.
    pub fn server_key(&self) -> Result<String> {
        let db = self.db.lock().unwrap();
        let new = crypto::random::<10>().iter().map(|b| format!("{b:02X}")).collect::<String>();
        let new = new.as_bytes().chunks(5).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-");
        db.execute("INSERT OR IGNORE INTO meta VALUES ('server-key', ?1)", [new])?;
        Ok(db.query_row("SELECT value FROM meta WHERE name = 'server-key'", [], |row| row.get(0))?)
    }

    /// Writes a copy, and replaces the one before only when the new one is complete.
    pub fn backup(&self, to: &Path) -> Result<()> {
        let mut part = to.as_os_str().to_owned();
        part.push(".part");
        let part = Path::new(&part);
        let _ = std::fs::remove_file(part);
        crate::private(part).with_context(|| format!("{} cannot be written", part.display()))?;
        let copied = self.db.lock().unwrap().execute("VACUUM INTO ?1", [part.to_string_lossy()]);
        if let Err(e) = copied {
            let _ = std::fs::remove_file(part);
            return Err(e.into());
        }
        std::fs::OpenOptions::new().append(true).open(part)?.sync_all()?;
        std::fs::rename(part, to).with_context(|| format!("{} cannot be replaced", to.display()))
    }

    /// One line for each shared vault: its id, members and entries.
    pub fn overview(&self) -> Result<Vec<String>> {
        let ids: Vec<String> = {
            let db = self.db.lock().unwrap();
            let mut query = db.prepare("SELECT DISTINCT space FROM log")?;
            query.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            let Some(space) = self.space(&id)? else { continue };
            let state = space.state.lock().unwrap();
            let names = state.roster.members.values().filter(|m| m.active).map(|m| m.name.as_str());
            let closed = if state.roster.closed { ", deleted" } else { "" };
            out.push(format!(
                "{id}  {} entries, members: {}{closed}",
                state.items,
                names.collect::<Vec<_>>().join(", ")
            ));
        }
        Ok(out)
    }

    pub fn space(&self, id: &str) -> Result<Option<Arc<Space>>> {
        let mut spaces = self.spaces.lock().unwrap();
        if let Some(space) = spaces.get(id) {
            return Ok(Some(space.clone()));
        }
        let db = self.db.lock().unwrap();
        let mut query = db.prepare("SELECT body, sig FROM log WHERE space = ?1 ORDER BY n")?;
        let entries = query.query_map([id], |row| Ok(Signed { body: row.get(0)?, sig: row.get(1)? }))?;
        let entries = entries.collect::<Result<Vec<_>, _>>()?;
        let Some(first) = entries.first() else { return Ok(None) };
        let mut state = State::new(id, &author(first)?);
        for entry in &entries {
            state.apply(entry).with_context(|| format!("the member list of {id} is damaged"))?;
        }
        (state.seq, state.items, state.bytes) = db.query_row(
            "SELECT coalesce(max(seq), 0), count(*), coalesce(sum(length(CAST(item AS BLOB))), 0) FROM items WHERE space = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let mut query = db.prepare("SELECT request FROM requests WHERE space = ?1")?;
        for request in query.query_map([id], |row| row.get::<_, String>(0))? {
            state.requests.push(serde_json::from_str(&request?)?);
        }
        let space = Arc::new(Space { id: id.to_owned(), state: Mutex::new(state), news: watch::Sender::new(0) });
        spaces.insert(id.to_owned(), space.clone());
        Ok(Some(space))
    }

    pub fn create(&self, id: &str, first: &Signed) -> Result<Arc<Space>, Denied> {
        if !is_id(id) {
            return refused("This is not a usable id.");
        }
        let mut state = State::new(id, &author(first)?);
        state.apply(first).map_err(judged)?;
        let added = self
            .db
            .lock()
            .unwrap()
            .execute("INSERT OR IGNORE INTO log VALUES (?1, 0, ?2, ?3)", params![id, first.body, first.sig])?;
        if added == 0 {
            return refused("This shared vault exists already.");
        }
        let space = Arc::new(Space { id: id.to_owned(), state: Mutex::new(state), news: watch::Sender::new(0) });
        self.spaces.lock().unwrap().insert(id.to_owned(), space.clone());
        Ok(space)
    }

    pub fn log(&self, space: &Space, from: u64, to: u64) -> Result<Vec<Signed>> {
        let db = self.db.lock().unwrap();
        let mut query = db
            .prepare_cached("SELECT body, sig FROM log WHERE space = ?1 AND n BETWEEN ?2 AND ?3 ORDER BY n LIMIT ?4")?;
        let mut rows = query.query(params![space.id, from, to, PAGE])?;
        let (mut out, mut size) = (Vec::new(), 0);
        while let Some(row) = rows.next()? {
            let entry = Signed { body: row.get(0)?, sig: row.get(1)? };
            size += entry.body.len();
            out.push(entry);
            if size > PAGE_BYTES {
                break;
            }
        }
        Ok(out)
    }

    pub fn append(&self, space: &Space, entry: &Signed) -> Result<(), Denied> {
        let mut state = space.state.lock().unwrap();
        let (n, before) = (state.roster.next, (state.roster.clone(), state.ended.clone()));
        let op = state.apply(entry).map_err(judged)?;
        // Who asked with an invite that ended waits for nothing.
        let over = |r: &Request| !state.roster.invites.get(&r.invite).is_some_and(|i| i.is_open(crate::now()));
        let over: Vec<String> = state.requests.iter().filter(|r| over(r)).map(|r| r.person.id.clone()).collect();
        let stored = (|| {
            let mut db = self.db.lock().unwrap();
            let change = db.transaction()?;
            change.execute("INSERT INTO log VALUES (?1, ?2, ?3, ?4)", params![space.id, n, entry.body, entry.sig])?;
            match &op {
                Op::Add { person, .. } => {
                    change.execute("DELETE FROM requests WHERE space = ?1 AND id = ?2", [&space.id, &person.id])?;
                }
                Op::Close {} => {
                    change.execute("DELETE FROM items WHERE space = ?1", [&space.id])?;
                    change.execute("DELETE FROM requests WHERE space = ?1", [&space.id])?;
                }
                _ => {}
            }
            for id in &over {
                change.execute("DELETE FROM requests WHERE space = ?1 AND id = ?2", [&space.id, id])?;
            }
            change.commit()
        })();
        if let Err(e) = stored {
            (state.roster, state.ended) = before;
            return Err(e.into());
        }
        state.requests.retain(|r| !over.contains(&r.person.id));
        match &op {
            Op::Add { person, .. } => state.requests.retain(|r| r.person.id != person.id),
            Op::Close {} => (state.requests, state.items, state.bytes) = (Vec::new(), 0, 0),
            _ => {}
        }
        drop(state);
        space.news.send_modify(|n| *n += 1);
        Ok(())
    }

    pub fn items(&self, space: &Space, after: u64) -> Result<(Vec<Item>, u64, bool)> {
        let db = self.db.lock().unwrap();
        let mut query =
            db.prepare_cached("SELECT seq, item FROM items WHERE space = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3")?;
        let mut rows = query.query(params![space.id, after, PAGE + 1])?;
        let (mut out, mut seq, mut size) = (Vec::new(), after, 0);
        while let Some(row) = rows.next()? {
            if out.len() == PAGE || size > PAGE_BYTES {
                return Ok((out, seq, true));
            }
            let text: String = row.get(1)?;
            size += text.len();
            out.push(serde_json::from_str(&text)?);
            seq = row.get(0)?;
        }
        Ok((out, seq, false))
    }

    pub fn get(&self, space: &Space, ids: &[String]) -> Result<Vec<Item>> {
        let db = self.db.lock().unwrap();
        let mut query = db.prepare_cached("SELECT item FROM items WHERE space = ?1 AND id = ?2")?;
        let mut out = Vec::new();
        for id in ids {
            let text: Option<String> = query.query_row([&space.id, id], |row| row.get(0)).optional()?;
            out.extend(text.as_deref().map(serde_json::from_str::<Item>).transpose()?);
        }
        Ok(out)
    }

    /// Stores an item whose signature and author were checked. The version must follow the stored one.
    pub fn put(&self, space: &Space, item: &Item) -> Result<u64, Denied> {
        if !is_id(&item.id) {
            return refused("This is not a usable id.");
        }
        if item.blob.len() > MAX_BLOB {
            return refused("This entry is too large. An entry can hold about 380 kB.");
        }
        let mut state = space.state.lock().unwrap();
        if item.epoch != state.roster.epoch {
            return Err(Denied::Outdated("The key has changed in the meantime."));
        }
        let db = self.db.lock().unwrap();
        let old: Option<String> = db
            .prepare_cached("SELECT item FROM items WHERE space = ?1 AND id = ?2")?
            .query_row([&space.id, &item.id], |row| row.get(0))
            .optional()?;
        let version = old.as_deref().map(serde_json::from_str::<Item>).transpose()?.map_or(0, |i| i.version);
        if item.version != version + 1 {
            return Err(Denied::Outdated("Someone else changed this entry."));
        }
        let text = serde_json::to_string(item)?;
        let items = state.items + usize::from(old.is_none());
        let bytes = (state.bytes + text.len()).saturating_sub(old.map_or(0, |o| o.len()));
        if items > MAX_ITEMS || bytes > MAX_BYTES {
            return refused("This shared vault is full.");
        }
        let seq = state.seq + 1;
        db.prepare_cached("INSERT OR REPLACE INTO items VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![space.id, item.id, seq, text])?;
        (state.seq, state.items, state.bytes) = (seq, items, bytes);
        drop((db, state));
        space.news.send_modify(|n| *n += 1);
        Ok(seq)
    }

    pub fn request(&self, space: &Space, request: Request) -> Result<(), Denied> {
        let mut state = space.state.lock().unwrap();
        state.requests.retain(|r| r.person.id != request.person.id);
        if state.requests.len() >= MAX_REQUESTS {
            return refused("Too many people are waiting already.");
        }
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO requests VALUES (?1, ?2, ?3)",
            params![space.id, request.person.id, serde_json::to_string(&request)?],
        )?;
        state.requests.push(request);
        drop(state);
        space.news.send_modify(|n| *n += 1);
        Ok(())
    }

    pub fn refuse(&self, space: &Space, id: &str) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM requests WHERE space = ?1 AND id = ?2", [&space.id, id])?;
        space.state.lock().unwrap().requests.retain(|r| r.person.id != id);
        space.news.send_modify(|n| *n += 1);
        Ok(())
    }
}

impl State {
    fn new(space: &str, root: &str) -> Self {
        let roster = Roster::new(space, root);
        Self { roster, requests: Vec::new(), seq: 0, items: 0, bytes: 0, ended: HashMap::new() }
    }
}

/// Who wrote the first entry. The server has nobody to ask, the apps know it from the invite.
fn author(first: &Signed) -> Result<String> {
    Ok(serde_json::from_str::<postern_share::Entry>(&first.body)?.by)
}

fn judged(e: postern_share::Error) -> Denied {
    match e {
        postern_share::Error::Outdated => Denied::Outdated("The member list has changed in the meantime."),
        e => Denied::Refused(e.to_string()),
    }
}
