//! Shared vaults: connections, credentials and folders that several people have, kept in step by a server
//! that cannot read them. See `docs/develop/sharing.md` for how it works.

mod form;
mod link;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use postern_share::{
    Ask, Code, Entry, FEW, Identity, Item, Items, Key, Op, Person, Request, Role, Roster, Rotation, Signed, Standing,
    Ticket, Without, crypto, roster::key_context,
};
use serde_json::{Value, json};
use tokio::{sync::Notify, task::JoinHandle};

pub use form::{detach, make_personal, settle, trim};
use link::{Fail, Link, Trust};

use crate::{
    error::{Error, Result},
    model::*,
    secret::Secret,
    state::Core,
    vault::Origin,
};

/// The shared vaults that are being kept up to date right now.
#[derive(Default)]
pub struct Shares(Mutex<HashMap<String, Worker>>);

struct Worker {
    task: JoinHandle<()>,
    wake: Arc<Notify>,
    /// Only one round at a time, whoever starts it.
    turn: Arc<tokio::sync::Mutex<()>>,
    state: Value,
}

impl Shares {
    /// Something changed here that others may want to have.
    pub fn wake(&self) {
        self.0.lock().unwrap().values().for_each(|w| w.wake.notify_one());
    }

    pub fn stop(&self) {
        self.0.lock().unwrap().drain().for_each(|(_, w)| w.task.abort());
    }
}

/// What the server did not take.
#[derive(Default)]
struct Sent {
    /// Someone else was faster with these.
    outdated: HashSet<String>,
    /// Names, and what the server says.
    refused: Vec<(String, String)>,
}

/// What to do with a version from the server.
enum Found {
    /// We have it.
    Known,
    /// The text of the entry, empty if it was deleted.
    New(String),
    /// We have a later one, but the server lost it.
    Older(String),
    /// Genuine, but written with an old key after everything with that key had been read.
    Late,
    /// Damaged, or by someone without the right to do so.
    Broken,
    /// The key is newer than our member list, so there is something to read first.
    Ahead,
}

fn judge(share: &Share, item: &Item, again: bool) -> Found {
    let known = share.synced.get(&item.id);
    let same = known.is_some_and(|k| k.version == item.version && k.sig == item.sig);
    if same && !(again && known.is_some_and(|k| k.gap != Gap::None)) {
        return Found::Known;
    }
    if item.epoch > share.roster.epoch {
        return Found::Ahead;
    }
    let text = match open_item(share, item) {
        Ok(text) => text,
        Err(e) => {
            tracing::warn!("an entry of a shared vault was left out: {e}");
            return if same { Found::Known } else { Found::Broken };
        }
    };
    if same {
        return Found::New(text);
    }
    // Versions start again after a restore. The time is signed by the author, and only ever goes up.
    if known.is_some_and(|k| item.at < k.at) {
        return Found::Older(text);
    }
    // An older key than before means that someone who no longer has the new one wrote this.
    if item.epoch < share.read || known.is_some_and(|k| item.epoch < k.epoch) {
        return Found::Late;
    }
    Found::New(text)
}

/// How many entries of the member list are kept here.
const MAX_TAIL: usize = 100;

/// How a round ended.
#[derive(PartialEq)]
enum Round {
    Done,
    /// We are no longer part of it.
    Ended,
}

fn failed(e: postern_share::Error) -> Error {
    Error::Protocol(match e {
        postern_share::Error::Refused(why) => why.to_owned(),
        e => format!("The server sent something that is not genuine. {e}"),
    })
}

fn stored_key(key: &Secret) -> Result<Key> {
    Ok(Key::new(crypto::decode_key(key.expose()).map_err(failed)?))
}

impl Share {
    fn identity(&self) -> Result<Identity> {
        Identity::parse(self.seed.expose()).map_err(failed)
    }

    fn key(&self, epoch: u32) -> Result<Key> {
        stored_key(self.keys.get(&epoch).ok_or_else(|| Error::Protocol("The key of an entry is missing.".into()))?)
    }

    /// Follows the member list and collects the keys that are meant for us.
    fn follow(&mut self, entries: &[Signed]) -> Result<()> {
        let me = self.identity()?;
        let mut roster = self.roster.clone();
        let mut rotations: BTreeMap<u32, Rotation> = BTreeMap::new();
        for signed in entries {
            let entry = roster.apply(signed).map_err(|e| match e {
                postern_share::Error::Outdated => forked(),
                e => failed(e),
            })?;
            let (wrapped, rotation) = keys_in(&entry, &self.me);
            if let Some(wrapped) = wrapped {
                let context = key_context(&roster.space, roster.epoch, &self.me);
                let key = me.unwrap(&wrapped, &context).map_err(|_| {
                    Error::Protocol(
                        "The key that an owner made for you cannot be read. Ask them to add you again.".into(),
                    )
                })?;
                self.keys.insert(roster.epoch, Secret::new(crypto::encode(*key)));
            }
            if let Some(rotation) = rotation {
                rotations.insert(rotation.epoch, rotation);
            }
        }
        // Whoever joins later gets the current key, and with it all earlier ones.
        for (epoch, rotation) in rotations.iter().rev() {
            if let Some(key) = self.keys.get(epoch).filter(|_| !self.keys.contains_key(&(epoch - 1))) {
                let previous = Roster::previous_key(&roster.space, rotation, &stored_key(key)?).map_err(failed)?;
                self.keys.insert(epoch - 1, Secret::new(crypto::encode(*previous)));
            }
        }
        self.roster = roster;
        self.log.extend_from_slice(entries);
        let mut size = 0;
        let keep = self.log.iter().rev().take(MAX_TAIL).take_while(|e| {
            size += e.body.len();
            size < 512 * 1024
        });
        self.log.drain(..self.log.len() - keep.count());
        Ok(())
    }
}

/// The key for a member or invite in an entry, and the new key that the entry brings for all.
fn keys_in(entry: &Entry, id: &str) -> (Option<String>, Option<Rotation>) {
    match &entry.op {
        Op::Create { person, key, .. } | Op::Add { person, key, .. } if person.id == id => (Some(key.clone()), None),
        Op::Invite { id: invite, key, .. } if invite == id => (key.clone(), None),
        Op::Revoke { rotation: Some(r), .. }
        | Op::Role { rotation: Some(r), .. }
        | Op::Remove { rotation: r, .. }
        | Op::Rotate { rotation: r } => (r.keys.get(id).cloned(), Some(r.clone())),
        _ => (None, None),
    }
}

fn share_of<'a>(doc: &'a Document, id: &str) -> Result<&'a Share> {
    doc.shares.iter().find(|s| s.id == id).ok_or_else(|| Error::NotFound("This shared vault".into()))
}

fn share_of_mut<'a>(doc: &'a mut Document, id: &str) -> Result<&'a mut Share> {
    doc.shares.iter_mut().find(|s| s.id == id).ok_or_else(|| Error::NotFound("This shared vault".into()))
}

/// The name that everyone sees, which is the one of the folder.
fn name_of(doc: &Document, share: &Share) -> String {
    doc.nodes.iter().find(|n| n.id == share.id).map_or(&share.name, |n| &n.name).clone()
}

impl Core {
    fn share(&self, id: &str) -> Result<Share> {
        self.read(|doc| share_of(doc, id).cloned())
    }

    // Keeping up to date

    /// Starts to follow all shared vaults of the open vault.
    pub(crate) fn follow_shares(self: &Arc<Self>) {
        let ids = self.read(|doc| Ok(doc.shares.iter().map(|s| s.id.clone()).collect::<Vec<_>>()));
        ids.into_iter().flatten().for_each(|id| self.follow_share(&id));
    }

    fn follow_share(self: &Arc<Self>, id: &str) {
        let mut workers = self.shares.0.lock().unwrap();
        if workers.get(id).is_some_and(|w| !w.task.is_finished()) {
            workers[id].wake.notify_one();
            return;
        }
        let (wake, turn) = (Arc::new(Notify::new()), Arc::default());
        let task = tokio::spawn(work(self.clone(), id.to_owned(), wake.clone()));
        let state = json!({ "id": id, "state": "connecting" });
        workers.insert(id.to_owned(), Worker { task, wake, turn, state });
    }

    fn share_state(&self, id: &str, state: &str, message: &str) {
        self.share_news(id, |s| {
            s["state"] = state.into();
            s["message"] = message.into();
        });
    }

    /// Tells the interface, if there is something to tell.
    fn share_news(&self, id: &str, change: impl FnOnce(&mut Value)) {
        let mut workers = self.shares.0.lock().unwrap();
        let Some(worker) = workers.get_mut(id) else { return };
        let before = worker.state.clone();
        change(&mut worker.state);
        if worker.state != before {
            let state = worker.state.clone();
            drop(workers);
            (self.emit)("share", state);
        }
    }

    fn share_turn(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.shares.0.lock().unwrap().get(id).map(|w| w.turn.clone()).unwrap_or_default()
    }

    /// Reads what is new, and sends what was changed here.
    async fn round(self: &Arc<Self>, id: &str, link: &mut Link) -> Result<Round, Fail> {
        let turn = self.share_turn(id);
        let _turn = turn.lock().await;
        // A refusal may mean that our rights ended a moment ago. Then the member list says so.
        let mut refused = false;
        let mut again = HashSet::new();
        // Every pass answers to a change that someone else made in between.
        for _ in 0..20 {
            link.news = false;
            let share = self.share(id)?;
            if let Some((next, head)) = link.list.take() {
                Self::mend_list(&share, link, next, &head).await?;
            }
            let mut entries: Vec<Signed> = Vec::new();
            loop {
                let from = share.roster.next + entries.len() as u64;
                let page: Vec<Signed> = link.ask_for(Ask::Log { from }).await?;
                if page.is_empty() {
                    break;
                }
                entries.extend(page);
            }
            if !entries.is_empty() {
                let undone = self.mutate_from(Origin::Server, |doc| {
                    let start = share.roster.next;
                    let share = share_of_mut(doc, id)?;
                    let could = share.can_edit();
                    // A second window of the app may have read some of it already.
                    let known = usize::try_from(share.roster.next - start).unwrap_or(0).min(entries.len());
                    share.follow(&entries[known..])?;
                    share.waiting &= share.role().is_none();
                    if could && !share.can_edit() && share.role().is_some() {
                        let share = share.clone();
                        return Ok(Some((name_of(doc, &share), form::revert(doc, &share)?)));
                    }
                    Ok(None)
                })?;
                if let Some((name, folder)) = undone {
                    (self.emit)("share-undone", json!({ "id": id, "name": name, "folder": folder }));
                }
            }
            let share = self.share(id)?;
            if share.role().is_none() || share.roster.closed {
                return Ok(Round::Ended);
            }
            if share.roster.stale && share.role() == Some(Role::Owner) {
                let (rotation, _) =
                    share.roster.rotation(now(), Without::Nobody, &share.key(share.roster.epoch)?).map_err(failed)?;
                let entry = share.roster.sign(&share.identity()?, now(), Op::Rotate { rotation });
                match link.ask(Ask::Append { entry }).await {
                    Err(e) if !e.is(Code::Outdated) => return Err(e),
                    _ => continue,
                }
            }
            match self.pull(id, link, &std::mem::take(&mut again)).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) if e.is(Code::Refused) && !refused => {
                    refused = true;
                    continue;
                }
                Err(e) => return Err(e),
            }
            let sent = self.push(id, link).await?;
            if !sent.refused.is_empty() && !refused {
                refused = true;
                continue;
            }
            if !sent.outdated.is_empty() {
                again = sent.outdated;
                continue;
            }
            match self.requests(id, link).await {
                Err(e) if e.is(Code::Refused) && !refused => {
                    refused = true;
                    continue;
                }
                result => result?,
            }
            // One entry that the server does not take is no reason to stop with everything else.
            let stuck = sent.refused.first().map_or(String::new(), |(name, why)| match sent.refused.len() {
                1 => format!("{name} could not be sent. {why}"),
                n => format!("{name} and {} more could not be sent. {why}", n - 1),
            });
            self.share_news(id, |s| s["stuck"] = stuck.into());
            return Ok(Round::Done);
        }
        Err(Error::Network("The shared vault changes faster than it can be read.".into()).into())
    }

    /// Gives the server back what it lost of the member list.
    async fn mend_list(share: &Share, link: &mut Link, next: u64, head: &str) -> Result<(), Fail> {
        let ours = share.roster.next;
        if next > ours || (next == ours && head == share.roster.head) {
            return Ok(());
        }
        let missing = usize::try_from(ours - next).ok().and_then(|n| share.log.len().checked_sub(n));
        let Some(missing) = missing.filter(|_| next < ours) else { return Err(forked().into()) };
        // Since we entered, another connection of ours may have added something.
        let there: Vec<Signed> = link.ask_for(Ask::Log { from: next }).await?;
        if there.iter().zip(&share.log[missing..]).any(|(a, b)| a != b) {
            return Err(forked().into());
        }
        let missing = (missing + there.len()).min(share.log.len());
        if missing == share.log.len() {
            return Ok(());
        }
        if share.role() != Some(Role::Owner) {
            let text = "The server lost the latest changes to the member list. They come back as soon as an owner is connected.";
            return Err(Error::Network(text.into()).into());
        }
        for entry in &share.log[missing..] {
            match link.ask(Ask::Append { entry: entry.clone() }).await {
                Err(e) if e.is(Code::Outdated) => return Err(forked().into()),
                result => drop(result?),
            }
        }
        Ok(())
    }

    /// Reads the entries that changed, and those in `again` in any case. `false` says that the member list has
    /// to be read first.
    async fn pull(self: &Arc<Self>, id: &str, link: &mut Link, again: &HashSet<String>) -> Result<bool, Fail> {
        // After a restart the server may know less than before, and after an update this app may know more.
        let run = format!("{}/{}", link.run, env!("CARGO_PKG_VERSION"));
        let share = self.share(id)?;
        let (full, epoch) = (share.run != run, share.roster.epoch);
        let (mut after, mut seen) = (if full { 0 } else { share.seq }, HashSet::new());
        drop(share);
        loop {
            let page: Items = link.ask_for(Ask::Items { after }).await?;
            seen.extend(page.items.iter().map(|i| i.id.clone()));
            let last = !page.more;
            let share = self.share(id)?;
            let must = last && (full || page.seq != share.seq || epoch != share.read);
            let end = |doc: &mut Document| {
                if last {
                    if full {
                        let lost = share_of(doc, id)?.synced.keys().filter(|k| !seen.contains(*k)).cloned();
                        for item in lost.collect::<Vec<_>>() {
                            form::rewind(doc, id, &item, None)?;
                        }
                    }
                    let share = share_of_mut(doc, id)?;
                    (share.seq, share.run, share.read) = (page.seq, run.clone(), epoch);
                    if share.can_edit() {
                        form::repair(doc, id);
                    }
                } else if !full {
                    share_of_mut(doc, id)?.seq = page.seq;
                }
                Ok(())
            };
            if !self.take_over(share, &page.items, full, must, end)? {
                return Ok(false);
            }
            if last {
                break;
            }
            after = page.seq;
        }
        let mut wanted = again.clone();
        wanted.extend(self.read(|doc| Ok(form::free(doc, share_of(doc, id)?)))?);
        let wanted: Vec<String> = wanted.into_iter().collect();
        for ids in wanted.chunks(FEW) {
            let found: Items = link.ask_for(Ask::Get { ids: ids.to_vec() }).await?;
            let lost: Vec<_> = ids.iter().filter(|id| !found.items.iter().any(|i| i.id == **id)).collect();
            let end = |doc: &mut Document| lost.iter().try_for_each(|item| form::rewind(doc, id, item, None));
            if !self.take_over(self.share(id)?, &found.items, true, !lost.is_empty(), end)? {
                return Ok(false);
            }
        }
        // Something that was moved out of this one may be what another one is waiting for.
        if self.read(|doc| Ok(doc.shares.iter().any(|s| s.id != id && !form::free(doc, s).is_empty())))? {
            self.shares.wake();
        }
        Ok(true)
    }

    /// Puts what the server sent into the vault, and does `end` in the same step. `again` is for entries that
    /// may be older than what we know, or that could not be read before. `false` says that something else has
    /// to be read first.
    fn take_over(
        &self,
        share: Share,
        items: &[Item],
        again: bool,
        must: bool,
        end: impl FnOnce(&mut Document) -> Result<()>,
    ) -> Result<bool> {
        let id = share.id.as_str();
        let mut found = Vec::new();
        for item in items {
            match judge(&share, item, again) {
                Found::Known => {}
                Found::Ahead => return Ok(false),
                Found::Older(_) if !again => {
                    // Nobody who knows what we know would write this. Everything is compared once more, also
                    // if the connection is lost before that is done.
                    self.mutate_from(Origin::Server, |doc| {
                        share_of_mut(doc, id)?.run.clear();
                        Ok(())
                    })?;
                    return Ok(false);
                }
                other => found.push((item, other)),
            }
        }
        if found.is_empty() && !must {
            return Ok(true);
        }
        let (mut kept, mut complete) = (Vec::new(), true);
        self.mutate_from(Origin::Server, |doc| {
            for (item, what) in &found {
                // A second window of the app may have been faster.
                let state = |s: &Share| s.synced.get(&item.id).map(|s| (s.version, s.sig.clone(), s.gap));
                if state(share_of(doc, id)?) != state(&share) {
                    complete = false;
                    continue;
                }
                let (version, epoch, at) = (item.version, item.epoch, item.at);
                let (sig, by) = (item.sig.clone(), item.by.clone());
                let synced = Synced { version, epoch, sig, by, at, ..Synced::default() };
                match what {
                    Found::New(text) => kept.extend(form::take(doc, id, &item.id, text, synced)?),
                    Found::Older(text) => {
                        let there = Some((text.as_str(), version, item.sig.clone()));
                        form::rewind(doc, id, &item.id, there)
                            .or_else(|_| form::leave_out(doc, id, &item.id, synced, Gap::Newer))?;
                    }
                    Found::Late => form::refuse(doc, id, &item.id, synced)?,
                    _ => form::leave_out(doc, id, &item.id, synced, Gap::Broken)?,
                }
            }
            end(doc)
        })?;
        for name in kept {
            (self.emit)("share-kept", json!({ "id": id, "name": name }));
        }
        Ok(complete)
    }

    /// Sends what was changed here.
    async fn push(self: &Arc<Self>, id: &str, link: &mut Link) -> Result<Sent, Fail> {
        let share = self.share(id)?;
        let mut sent = Sent::default();
        if !share.can_edit() {
            return Ok(sent);
        }
        let changes = self.read(|doc| form::outgoing(doc, share_of(doc, id)?))?;
        let (me, epoch) = (share.identity()?, share.roster.epoch);
        let key = share.key(epoch)?;
        let (mut done, mut problem) = (Vec::new(), None);
        for (item, text) in changes {
            let known = share.synced.get(&item).cloned().unwrap_or_default();
            let version = known.version + 1;
            let raw = form::complete(&known, &text)?;
            let full_text = if raw.is_empty() { &text } else { &raw };
            let at = form::time_of(&known, &text);
            let sealed = Item::seal(&me, &key, id, epoch, &item, version, at, full_text.as_bytes());
            let (by, at, sig) = (sealed.by.clone(), sealed.at, sealed.sig.clone());
            match link.ask(Ask::Put { item: sealed }).await {
                Ok(_) => {
                    let (base, raw) = (Secret::new(text), Secret::new(raw));
                    done.push((item, Synced { version, epoch, sig, base, raw, by, at, ..Synced::default() }));
                }
                Err(e) if e.is(Code::Outdated) => drop(sent.outdated.insert(item)),
                Err(Fail::Refused(refusal)) if refusal.code == Code::Refused => {
                    let name = self.read(|doc| Ok(form::name_in(doc, &item).cloned()))?;
                    sent.refused.push((name.unwrap_or_else(|| "A deleted entry".into()), refusal.message));
                }
                Err(e) => {
                    problem = Some(e);
                    break;
                }
            }
        }
        if !done.is_empty() {
            self.mutate_from(Origin::Server, |doc| {
                share_of_mut(doc, id)?.synced.extend(done);
                Ok(())
            })?;
        }
        problem.map_or(Ok(sent), Err)
    }

    /// Who waits for an owner to say yes.
    async fn requests(self: &Arc<Self>, id: &str, link: &mut Link) -> Result<(), Fail> {
        let share = self.share(id)?;
        let mut waiting: Vec<Request> = Vec::new();
        if share.role() == Some(Role::Owner) {
            waiting = link.ask_for(Ask::Requests {}).await?;
            waiting.retain(|r| {
                let invite = share.roster.invites.get(&r.invite);
                invite.is_some_and(|i| i.approval && i.is_open(now())) && r.verify(id).is_ok()
            });
        }
        let shown = waiting.iter().map(|r| {
            json!({ "id": r.person.id, "name": r.person.name, "at": r.at, "code": crypto::code(&r.person.id),
                "role": share.roster.invites[&r.invite].role })
        });
        let shown: Vec<Value> = shown.collect();
        self.share_news(id, |s| s["requests"] = shown.into());
        Ok(())
    }

    // What people do

    pub(crate) async fn share_call(self: &Arc<Self>, method: &str, params: &Value) -> Result<Value> {
        let text = |key: &str| {
            let value = params[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
            value.ok_or_else(|| Error::Invalid(format!("The parameter {key:?} is missing.")))
        };
        let role = || -> Result<Role> {
            serde_json::from_value(params["role"].clone()).map_err(|_| Error::invalid("Choose a role."))
        };
        if matches!(method, "share.create" | "share.join") && self.is_temporary() {
            return Err(crate::state::needs_a_vault());
        }
        match method {
            "share.states" => {
                self.read(|_| Ok(()))?;
                return Ok(self.shares.0.lock().unwrap().values().map(|w| w.state.clone()).collect());
            }
            "share.create" => {
                return self.create_share(&text("server")?, &text("key")?, &text("name")?, &text("me")?).await;
            }
            "share.read" => {
                let ticket = read_ticket(&text("code")?)?;
                return Ok(json!({ "name": ticket.name, "server": ticket.server }));
            }
            "share.join" => return self.join_share(&text("code")?, &text("me")?).await,
            _ => {}
        }
        let id = text("id")?;
        let done = Ok(Value::Null);
        match method {
            "share.connect" => {
                // With someone there to look at a new certificate.
                Link::open(self, &self.share(&id)?.server, Trust::Ask).await?;
                self.follow_share(&id);
                done
            }
            "share.fill" => {
                let (folder, logins) = (text("folder")?, params["logins"] == true);
                self.mutate(|doc| form::fill(doc, &id, &folder, logins))?;
                done
            }
            "share.about" => {
                let share = self.share(&id)?;
                let item = share.synced.get(&text("item")?);
                if params["debug"] == true {
                    return Ok(json!(format!(
                        "{:?} base={}",
                        item.map(|i| (
                            i.version,
                            i.epoch,
                            i.at,
                            i.gap,
                            i.sig.get(..6).map(str::to_owned),
                            i.was.clone()
                        )),
                        item.map_or("", |i| i.base.expose())
                    )));
                }
                Ok(item.map_or(
                    Value::Null,
                    |s| json!({ "by": share.roster.members.get(&s.by).map(|m| &m.name), "at": s.at }),
                ))
            }
            "share.activity" => {
                let (_, mut link) = self.share_link(&id).await?;
                let share = self.share(&id)?;
                let mut roster = Roster::new(&id, &share.root);
                let mut out = Vec::new();
                loop {
                    let page: Vec<Signed> = link.ask_for(Ask::Log { from: roster.next }).await?;
                    if page.is_empty() {
                        return Ok(out.into());
                    }
                    for signed in page {
                        let names = roster.clone();
                        let entry = roster.apply(&signed).map_err(failed)?;
                        out.push(told(&entry, &names, &roster));
                    }
                }
            }
            "share.invite" => {
                let (role, approval) = (role()?, params["approval"] == true);
                let uses = u32::try_from(params["uses"].as_u64().unwrap_or(1)).unwrap_or(0);
                let days = params["days"].as_i64().unwrap_or(7).clamp(0, 3650);
                self.invite(&id, role, approval, uses, days).await.map(Value::from)
            }
            "share.code" => {
                let share = self.share(&id)?;
                let seed = share.invites.get(&text("invite")?).cloned();
                let seed =
                    seed.ok_or_else(|| Error::NotFound("The code of an invite that someone else made".into()))?;
                self.ticket(&share, &seed).map(Value::from)
            }
            "share.revoke" => {
                let invite = text("invite")?;
                self.change_members(&id, |share, at| {
                    let known = share.roster.invites.get(&invite);
                    let known = known.ok_or_else(|| Error::NotFound("This invite".into()))?;
                    let rotation =
                        (!known.approval).then(|| rotation(share, at, Without::Invite(&invite))).transpose()?;
                    Ok(Op::Revoke { id: invite.clone(), rotation })
                })
                .await?;
                self.mutate_from(Origin::Server, |doc| {
                    share_of_mut(doc, &id)?.invites.remove(&invite);
                    Ok(())
                })?;
                done
            }
            "share.approve" => {
                let (person, role) = (text("person")?, role()?);
                let (_, mut link) = self.share_link(&id).await?;
                let requests: Vec<Request> = link.ask_for(Ask::Requests {}).await?;
                let request = requests.into_iter().find(|r| r.person.id == person);
                let request = request.ok_or_else(|| Error::NotFound("This request".into()))?;
                request.verify(&id).map_err(failed)?;
                self.change_members(&id, |share, _| {
                    let (roster, person) = (&share.roster, request.person.clone());
                    let context = key_context(&id, roster.epoch, &person.id);
                    let key = crypto::wrap(&share.key(roster.epoch)?, &person.lock, &context).map_err(failed)?;
                    Ok(Op::Add { person, role, invite: request.invite.clone(), key })
                })
                .await?;
                done
            }
            "share.refuse" => {
                let (_, mut link) = self.share_link(&id).await?;
                link.ask(Ask::Refuse { id: text("person")? }).await?;
                self.requests(&id, &mut link).await?;
                done
            }
            "share.role" => {
                let (person, role) = (text("person")?, role()?);
                self.change_members(&id, |share, at| {
                    let needed = share.roster.needs_rotation(&person, role);
                    let rotation = needed.then(|| rotation(share, at, Without::Rights(&person))).transpose()?;
                    Ok(Op::Role { id: person.clone(), role, rotation })
                })
                .await?;
                done
            }
            "share.remove" => {
                let person = text("person")?;
                self.change_members(&id, |share, at| {
                    Ok(Op::Remove { id: person.clone(), rotation: rotation(share, at, Without::Member(&person))? })
                })
                .await?;
                done
            }
            "share.leave" | "share.delete" => {
                let keep = params["keep"] == true;
                let waiting = self.share(&id)?.waiting;
                // Otherwise it would notice the end, and clear away what should perhaps be kept.
                let worker = self.shares.0.lock().unwrap().remove(&id);
                if let Some(worker) = worker {
                    worker.task.abort();
                    let _ = worker.task.await;
                }
                // Without the server only our side can end. The others see us until an owner removes us.
                if params["force"] != true && !waiting {
                    let delete = method == "share.delete";
                    let op = |_: &Share, _| Ok(if delete { Op::Close {} } else { Op::Leave {} });
                    // The answer may get lost. Whoever finds out later that it is over has to know this.
                    self.mutate_from(Origin::Server, |doc| {
                        share_of_mut(doc, &id)?.keep = keep;
                        Ok(())
                    })?;
                    if let Err(e) = self.change_members(&id, op).await {
                        self.follow_share(&id);
                        return Err(e);
                    }
                }
                self.end_share(&id, keep)?;
                done
            }
            _ => Err(Error::Invalid(format!("Unknown method {method:?}."))),
        }
    }

    fn end_share(&self, id: &str, keep: bool) -> Result<()> {
        if let Some(worker) = self.shares.0.lock().unwrap().remove(id) {
            worker.task.abort();
        }
        self.mutate_from(Origin::Server, |doc| {
            let keep = keep || share_of(doc, id).is_ok_and(|s| s.keep);
            detach(doc, id, keep);
            Ok(())
        })?;
        (self.emit)("share", json!({ "id": id, "state": "ended" }));
        Ok(())
    }

    /// A connection of its own, already introduced and up to date.
    async fn share_link(self: &Arc<Self>, id: &str) -> Result<(Standing, Link)> {
        let share = self.share(id)?;
        let mut link = Link::open(self, &share.server, Trust::Ask).await?;
        let standing = link.enter(id, &share.identity()?).await?;
        Ok((standing, link))
    }

    /// Adds an entry to the member list. If someone else was faster, it is made again from the new state.
    async fn change_members(self: &Arc<Self>, id: &str, make: impl Fn(&Share, i64) -> Result<Op>) -> Result<()> {
        let (_, mut link) = self.share_link(id).await?;
        for _ in 0..5 {
            if self.round(id, &mut link).await? == Round::Ended {
                return Err(Error::NotFound("This shared vault".into()));
            }
            let share = self.share(id)?;
            let at = now();
            let entry = share.roster.sign(&share.identity()?, at, make(&share, at)?);
            // Judged here first, for a better answer than the server could give.
            share.roster.clone().apply(&entry).map_err(failed)?;
            match link.ask(Ask::Append { entry }).await {
                Ok(_) => {
                    // It is done. If the news cannot be read now, there is a next round.
                    let _ = self.round(id, &mut link).await;
                    return Ok(());
                }
                Err(e) if e.is(Code::Outdated) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(Error::Network("Someone else is changing the member list. Try again.".into()))
    }

    async fn create_share(self: &Arc<Self>, server: &str, key: &str, name: &str, me: &str) -> Result<Value> {
        let id = new_id();
        let identity = Identity::generate();
        let first_key = crypto::random_key();
        let wrapped =
            crypto::wrap(&first_key, &identity.lock(), &key_context(&id, 1, &identity.id())).map_err(failed)?;
        let person = Person::new(&id, &identity, me);
        person.verify(&id).map_err(failed)?;
        let roster = Roster::new(&id, &identity.id());
        let first = roster.sign(&identity, now(), Op::Create { space: id.clone(), person, key: wrapped });
        let mut share = Share {
            id: id.clone(),
            name: name.to_owned(),
            server: link::address(server)?.to_string(),
            root: identity.id(),
            me: identity.id(),
            seed: Secret::new(identity.seed().as_str()),
            roster,
            ..Share::default()
        };
        share.follow(std::slice::from_ref(&first))?;
        let mut link = Link::open(self, server, Trust::Ask).await?;
        link.ask(Ask::Create { space: id.clone(), server_key: key.to_owned(), first }).await?;
        self.mutate_from(Origin::Server, |doc| {
            let order = doc.nodes.iter().map(|n| n.order).fold(0.0, f64::max) + 1.0;
            doc.shares.push(share);
            doc.nodes.push(Node {
                id: id.clone(),
                kind: NodeKind::Folder,
                name: name.to_owned(),
                share: Some(id.clone()),
                order,
                updated_at: now(),
                ..Node::default()
            });
            Ok(())
        })?;
        self.follow_share(&id);
        Ok(id.into())
    }

    async fn join_share(self: &Arc<Self>, code: &str, me: &str) -> Result<Value> {
        let ticket = read_ticket(code)?;
        let (id, invite) = (ticket.space.clone(), Identity::parse(&ticket.seed).map_err(failed)?);
        if self.read(|doc| Ok(doc.shares.iter().any(|s| s.id == id) || doc.nodes.iter().any(|n| n.id == id)))? {
            return Err(Error::invalid("You are in this shared vault already."));
        }
        let identity = Identity::generate();
        let person = Person::new(&id, &identity, me);
        person.verify(&id).map_err(failed)?;
        let mut share = Share {
            id: id.clone(),
            name: ticket.name.clone(),
            server: link::address(&ticket.server)?.to_string(),
            root: ticket.root.clone(),
            me: identity.id(),
            seed: Secret::new(identity.seed().as_str()),
            roster: Roster::new(&id, &ticket.root),
            ..Share::default()
        };
        let trust = if ticket.fingerprint.is_empty() { Trust::Ask } else { Trust::Expect(&ticket.fingerprint) };
        let mut link = Link::open(self, &ticket.server, trust).await?;
        let gone = || Error::Protocol("This invite is not valid any more. Ask for a new one.".into());
        match link.enter(&id, &invite).await {
            Ok(Standing::Invited) => {}
            Err(Fail::Lost(e)) => return Err(e),
            _ => return Err(gone()),
        }
        // The invite reads the member list with its own keys, to find the key of the vault in it.
        let mut view = Share { me: invite.id(), seed: Secret::new(ticket.seed.as_str()), ..share.clone() };
        for _ in 0..5 {
            loop {
                let page: Vec<Signed> = link.ask_for(Ask::Log { from: view.roster.next }).await?;
                if page.is_empty() {
                    break;
                }
                view.follow(&page)?;
            }
            let terms = view.roster.invites.get(&invite.id()).filter(|i| i.is_open(now())).ok_or_else(gone)?;
            if terms.approval {
                let request = Request::new(&id, &invite, person.clone(), now());
                link.ask(Ask::Request { request }).await?;
                share.waiting = true;
                break;
            }
            let epoch = view.roster.epoch;
            let context = key_context(&id, epoch, &person.id);
            let key = crypto::wrap(&view.key(epoch)?, &person.lock, &context).map_err(failed)?;
            let op = Op::Add { person: person.clone(), role: terms.role, invite: invite.id(), key };
            match link.ask(Ask::Append { entry: view.roster.sign(&invite, now(), op) }).await {
                Ok(_) => break,
                Err(e) if e.is(Code::Outdated) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let waiting = share.waiting;
        self.mutate_from(Origin::Server, |doc| {
            doc.shares.push(share);
            Ok(())
        })?;
        self.follow_share(&id);
        Ok(json!({ "id": id, "waiting": waiting, "code": crypto::code(&identity.id()) }))
    }

    async fn invite(self: &Arc<Self>, id: &str, role: Role, approval: bool, uses: u32, days: i64) -> Result<String> {
        let invite = Identity::generate();
        self.change_members(id, |share, at| {
            let epoch = share.roster.epoch;
            let context = key_context(id, epoch, &invite.id());
            let key = (!approval).then(|| crypto::wrap(&share.key(epoch)?, &invite.lock(), &context).map_err(failed));
            let expires = if days == 0 { 0 } else { at + days * 86_400 };
            Ok(Op::Invite {
                id: invite.id(),
                lock: invite.lock(),
                role,
                approval,
                uses,
                expires,
                key: key.transpose()?,
            })
        })
        .await?;
        let seed = Secret::new(invite.seed().as_str());
        self.mutate_from(Origin::Server, |doc| {
            share_of_mut(doc, id)?.invites.insert(invite.id(), seed.clone());
            Ok(())
        })?;
        self.ticket(&self.share(id)?, &seed)
    }

    fn ticket(&self, share: &Share, seed: &Secret) -> Result<String> {
        let (host, port) = link::place(&link::address(&share.server)?);
        let known = self.pinned("https", &host, port)?;
        let ticket = Ticket {
            server: share.server.clone(),
            fingerprint: known.into_iter().next().map(|k| k.fingerprint).unwrap_or_default(),
            space: share.id.clone(),
            root: share.root.clone(),
            seed: seed.expose().to_owned(),
            name: self.read(|doc| Ok(name_of(doc, share)))?,
        };
        Ok(ticket.write())
    }
}

fn read_ticket(code: &str) -> Result<Ticket> {
    Ticket::read(code).map_err(|_| Error::invalid("This is not an invite code, or a part of it is missing."))
}

/// Someone changed the member list of a restored server before the lost entries were back.
fn forked() -> Error {
    Error::Protocol(
        "The member list on the server is not the one that this computer knows. Perhaps an older backup was restored there. The documentation about shared vaults says what to do."
            .into(),
    )
}

fn rotation(share: &Share, at: i64, without: Without) -> Result<Rotation> {
    let current = share.key(share.roster.epoch)?;
    Ok(share.roster.rotation(at, without, &current).map_err(failed)?.0)
}

fn open_item(share: &Share, item: &Item) -> Result<String> {
    item.verify(&share.id).map_err(failed)?;
    if !share.roster.may_have_written(&item.by, item.epoch) {
        return Err(Error::Protocol("It was written by someone without the right to do so.".into()));
    }
    let plain = item.open(&share.key(item.epoch)?, &share.id).map_err(failed)?;
    String::from_utf8(plain.to_vec()).map_err(|_| Error::Protocol("It is not text.".into()))
}

/// An entry of the member list in the words of the interface: who did what to whom.
fn told(entry: &Entry, before: &Roster, after: &Roster) -> Value {
    let name = |id: &str| before.members.get(id).or_else(|| after.members.get(id)).map(|m| m.name.clone());
    let (what, whom, role) = match &entry.op {
        Op::Create { .. } => ("create", None, None),
        Op::Invite { role, .. } => ("invite", None, Some(*role)),
        Op::Revoke { .. } => ("revoke", None, None),
        Op::Add { person, role, .. } => ("add", Some(person.name.clone()), Some(*role)),
        Op::Role { id, role, .. } => ("role", name(id), Some(*role)),
        Op::Remove { id, .. } => ("remove", name(id), None),
        Op::Leave {} => ("leave", None, None),
        Op::Rotate { .. } => ("rotate", None, None),
        Op::Close {} => ("close", None, None),
    };
    json!({ "at": entry.at, "by": name(&entry.by), "what": what, "whom": whom, "role": role })
}

/// Follows one shared vault as long as the vault is open.
async fn work(core: Arc<Core>, id: String, wake: Arc<Notify>) {
    let mut pause = 1;
    loop {
        let result = session(&core, &id, &wake, &mut pause).await;
        let (state, message) = match result {
            Ok(()) => return,
            Err(Fail::Lost(Error::Locked | Error::NotFound(_))) => return,
            Err(Fail::Lost(e @ Error::Network(_))) => ("offline", e.to_string()),
            Err(e) => ("problem", Error::from(e).to_string()),
        };
        // An unknown certificate or a refusal does not get better by asking every second.
        if state == "problem" {
            pause = 300;
        }
        core.share_state(&id, state, &message);
        // Being woken by a change here is a reason to try again, but not in a tight loop.
        let _ = tokio::time::timeout(Duration::from_secs(pause), wake.notified()).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        pause = (pause * 2).min(60);
    }
}

async fn session(core: &Arc<Core>, id: &str, wake: &Notify, pause: &mut u64) -> Result<(), Fail> {
    let share = core.share(id)?;
    let me = share.identity()?;
    let mut link = Link::open(core, &share.server, Trust::Known).await?;
    loop {
        match link.enter(id, &me).await {
            Ok(Standing::Waiting) => {
                core.share_state(id, "waiting", "");
                *pause = 1;
                link.news = false;
                link.wait().await?;
                continue;
            }
            Err(e) if core.share(id)?.waiting && e.is(Code::Unknown) => {
                core.share_state(id, "refused", "An owner declined the request, or took back the invite.");
                std::future::pending::<()>().await;
            }
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        loop {
            if core.round(id, &mut link).await? == Round::Ended {
                let (name, keep) = core.read(|doc| {
                    let share = share_of(doc, id)?;
                    Ok((name_of(doc, share), share.keep))
                })?;
                if !keep {
                    (core.emit)("share-lost", json!({ "id": id, "name": name }));
                }
                // Ends this task too, so it has to be the last thing.
                core.end_share(id, false)?;
                return Ok(());
            }
            core.share_state(id, "online", "");
            if core.read(|doc| Ok(share_of(doc, id)?.keep))? {
                // We wanted to leave, but the server never heard of it.
                core.mutate_from(Origin::Server, |doc| {
                    share_of_mut(doc, id)?.keep = false;
                    Ok(())
                })?;
            }
            *pause = 1;
            tokio::select! {
                result = link.wait() => result?,
                () = wake.notified() => {}
            }
            // Changes often come in groups.
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}
