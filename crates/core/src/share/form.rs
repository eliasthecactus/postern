//! Shared entries as text, how two versions of one become one again, and what a shared vault may contain.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::{
    error::{Error, Result},
    model::*,
    secret::{MARKER, Secret},
    vault::Origin,
};

/// Fields that belong to the login of a provider.
const LOGIN_FIELDS: [&str; 6] = ["username", "domain", "password", "clientId", "clientSecret", "token"];

// Writing

/// Leaves out what has its default value. Without this, every new field in a new version of the app would
/// look like a change to every shared entry.
fn prune(value: &mut Value, default: &Value) {
    let (Value::Object(map), Value::Object(defaults)) = (value, default) else { return };
    map.retain(|key, value| {
        let Some(default) = defaults.get(key) else { return true };
        if value == default {
            return false;
        }
        // Which kind of login something is, is said by its fields. They stay together.
        if !["mode", "type", MARKER].iter().any(|k| default.get(k).is_some()) {
            prune(value, default);
        }
        true
    });
}

fn slim<T: serde::Serialize + Default>(item: &T, without: &[&str]) -> Result<Map<String, Value>> {
    let mut value = serde_json::to_value(item)?;
    prune(&mut value, &serde_json::to_value(T::default())?);
    let Value::Object(mut map) = value else { unreachable!("items are objects") };
    for key in ["id", "share", "updatedAt"].iter().chain(without) {
        map.remove(*key);
    }
    Ok(map)
}

fn text(collection: &str, value: Map<String, Value>) -> String {
    json!({ "c": collection, "v": value }).to_string()
}

/// What the others get to see of a folder or connection.
fn node_text(node: &Node) -> Result<String> {
    let mut map = slim(node, &["favorite", "ownAuth", "remote", "platform"])?;
    if node.is_share_root() {
        // Everyone puts the shared folder where they like.
        map.remove("parent");
        map.remove("order");
    }
    if let Some(platform) = &node.platform {
        map.insert("platform".into(), slim(platform, &["ownAuth"])?.into());
    }
    // Folders of this computer are nobody else's business.
    if let Some(Value::Object(rdp)) = map.get_mut("rdp") {
        rdp.remove("drives");
        if rdp.is_empty() {
            map.remove("rdp");
        }
    }
    Ok(text("nodes", map))
}

fn provider_text(provider: &Provider) -> Result<String> {
    let mut map = slim(provider, &[])?;
    if provider.own_login {
        LOGIN_FIELDS.iter().for_each(|key| drop(map.remove(*key)));
    }
    Ok(text("providers", map))
}

/// All entries of a shared vault as text, by id.
fn texts(doc: &Document, share: &str) -> Result<BTreeMap<String, String>> {
    let mine = |s: &Option<String>| s.as_deref() == Some(share);
    let mut out = BTreeMap::new();
    for x in doc.nodes.iter().filter(|x| mine(&x.share)) {
        out.insert(x.id.clone(), node_text(x)?);
    }
    for x in doc.credentials.iter().filter(|x| mine(&x.share)) {
        out.insert(x.id.clone(), text("credentials", slim(x, &[])?));
    }
    for x in doc.providers.iter().filter(|x| mine(&x.share)) {
        out.insert(x.id.clone(), provider_text(x)?);
    }
    for x in doc.snippets.iter().filter(|x| mine(&x.share)) {
        out.insert(x.id.clone(), text("snippets", slim(x, &[])?));
    }
    Ok(out)
}

/// What is different from the server. An empty text means that the entry was deleted.
fn changes(doc: &Document, share: &Share) -> Result<Vec<(String, String)>> {
    let now = texts(doc, &share.id)?;
    let base = |id: &str| share.synced.get(id).map_or("", |s| s.base.expose());
    let gone = share.synced.iter().filter(|(id, s)| !s.base.is_empty() && !now.contains_key(*id));
    let gone: Vec<_> = gone.map(|(id, _)| (id.clone(), String::new())).collect();
    Ok(now.into_iter().filter(|(id, text)| base(id) != text).chain(gone).collect())
}

/// What was changed here and has to go to the server, in an order in which nobody sees an entry without its
/// folder in between.
pub fn outgoing(doc: &Document, share: &Share) -> Result<Vec<(String, String)>> {
    let mut parents: HashMap<&str, String> = HashMap::new();
    for (id, known) in &share.synced {
        if let Ok(before) = serde_json::from_str::<Value>(known.base.expose())
            && let Some(parent) = before["v"]["parent"].as_str()
        {
            parents.insert(id, parent.to_owned());
        }
    }
    parents.extend(doc.nodes.iter().filter_map(|n| Some((n.id.as_str(), n.parent.clone()?))));
    let depth = |id: &str| {
        let (mut next, mut depth) = (parents.get(id), 0);
        while let Some(parent) = next.filter(|_| depth <= parents.len()) {
            depth += 1;
            next = parents.get(parent.as_str());
        }
        depth
    };
    let mut out = changes(doc, share)?;
    // What a newer app wrote must not be replaced by the part of it that this one understands.
    out.retain(|(id, _)| share.synced.get(id).is_none_or(|s| s.gap != Gap::Newer));
    out.sort_by_cached_key(|(id, text)| if text.is_empty() { usize::MAX - depth(id) } else { depth(id) });
    Ok(out)
}

// Reading

fn parse(text: &str) -> Result<(String, Value)> {
    let mut value: Value = serde_json::from_str(text)?;
    let collection = value["c"].as_str().unwrap_or_default().to_owned();
    if !["nodes", "credentials", "providers", "snippets"].contains(&collection.as_str()) {
        return Err(Error::Protocol("An entry of an unknown kind. A newer version of Postern may know it.".into()));
    }
    Ok((collection, value["v"].take()))
}

fn typed<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| Error::Protocol("An entry cannot be read by this version.".into()))
}

fn remove(doc: &mut Document, share: &str, id: &str) {
    let other = |x: &str, s: &Option<String>| x != id || s.as_deref() != Some(share);
    doc.nodes.retain(|x| other(&x.id, &x.share));
    doc.credentials.retain(|x| other(&x.id, &x.share));
    doc.providers.retain(|x| other(&x.id, &x.share));
    doc.snippets.retain(|x| other(&x.id, &x.share));
}

/// Whether an id is in use by something that does not belong to this shared vault. Taking it over would let
/// a member replace personal entries of others.
fn is_foreign(doc: &Document, share: &str, id: &str) -> bool {
    let foreign = |x: &str, s: &Option<String>| x == id && s.as_deref() != Some(share);
    doc.nodes.iter().any(|x| foreign(&x.id, &x.share))
        || doc.credentials.iter().any(|x| foreign(&x.id, &x.share))
        || doc.providers.iter().any(|x| foreign(&x.id, &x.share))
        || doc.snippets.iter().any(|x| foreign(&x.id, &x.share))
}

fn put<T>(list: &mut Vec<T>, position: Option<usize>, item: T) {
    match position {
        Some(i) => list[i] = item,
        None => list.push(item),
    }
}

/// Makes the entry what the text says, and keeps what only this vault knows about it.
fn write(doc: &mut Document, share: &str, id: &str, text: &str) -> Result<()> {
    if is_foreign(doc, share, id) {
        return Err(Error::Protocol("An entry has the id of a personal one.".into()));
    }
    let (collection, value) = parse(text)?;
    let stamp = |before: Option<i64>| now().max(before.unwrap_or(0) + 1);
    match collection.as_str() {
        "nodes" => {
            let at = doc.nodes.iter().position(|x| x.id == id);
            let old = at.map(|i| doc.nodes[i].clone());
            let mut new = Node {
                id: id.to_owned(),
                share: Some(share.to_owned()),
                remote: None,
                own_auth: None,
                favorite: false,
                updated_at: stamp(old.as_ref().map(|o| o.updated_at)),
                ..typed(value)?
            };
            if let Some(platform) = &mut new.platform {
                platform.own_auth = None;
            }
            new.rdp.drives.clear();
            if let Some(old) = old {
                new.rdp.drives.clone_from(&old.rdp.drives);
                // If the entry leads somewhere else now, there is a question before our login goes there.
                (new.favorite, new.own_auth) = (old.favorite, old.own_auth);
                if let (Some(old), Some(new)) = (old.platform, &mut new.platform) {
                    new.own_auth = old.own_auth;
                }
                if id == share {
                    (new.parent, new.order) = (old.parent, old.order);
                }
            } else if id == share {
                new.parent = None;
                new.order = doc.nodes.iter().map(|n| n.order).fold(0.0, f64::max) + 1.0;
            }
            if id == share {
                new.kind = NodeKind::Folder;
            }
            put(&mut doc.nodes, at, new);
        }
        "credentials" => {
            let at = doc.credentials.iter().position(|x| x.id == id);
            let updated_at = stamp(at.map(|i| doc.credentials[i].updated_at));
            let new = Credential { id: id.into(), share: Some(share.into()), updated_at, ..typed(value)? };
            put(&mut doc.credentials, at, new);
        }
        "providers" => {
            let at = doc.providers.iter().position(|x| x.id == id);
            let updated_at = stamp(at.map(|i| doc.providers[i].updated_at));
            let mut new = Provider { id: id.into(), share: Some(share.into()), updated_at, ..typed(value)? };
            if new.own_login {
                (new.username, new.domain, new.client_id) = Default::default();
                (new.password, new.client_secret, new.token) = Default::default();
            }
            if let Some(old) = at.map(|i| &doc.providers[i]).filter(|old| new.own_login && old.own_login) {
                new.username.clone_from(&old.username);
                new.domain.clone_from(&old.domain);
                new.client_id.clone_from(&old.client_id);
                let place = |p: &Provider| json!([p.kind, p.url, p.method, p.namespace, p.scope, p.ca_pem]);
                if place(old) == place(&new) {
                    new.password = old.password.clone();
                    new.client_secret = old.client_secret.clone();
                    new.token = old.token.clone();
                }
            }
            put(&mut doc.providers, at, new);
        }
        _ => {
            let at = doc.snippets.iter().position(|x| x.id == id);
            let updated_at = stamp(at.map(|i| doc.snippets[i].updated_at));
            let new = Snippet { id: id.into(), share: Some(share.into()), updated_at, ..typed(value)? };
            put(&mut doc.snippets, at, new);
        }
    }
    Ok(())
}

// Merging

/// Combines two changes to the same thing. `true` says that both changed the same field, and that the
/// other side won. If both sides are ours, the one here is the newer one and wins.
fn combine(base: Option<&Value>, here: Option<&Value>, there: Option<&Value>, ours: bool) -> (Option<Value>, bool) {
    if here == base || here == there {
        return (there.cloned(), false);
    }
    if there == base {
        return (here.cloned(), false);
    }
    let plain = |v: Option<&Value>| match v {
        Some(Value::Object(map)) if !["mode", "type", MARKER].iter().any(|k| map.contains_key(*k)) => Some(map.clone()),
        None => Some(Map::new()),
        _ => None,
    };
    let (Some(base), Some(here_map), Some(there_map)) = (plain(base), plain(here), plain(there)) else {
        return if ours { (here.cloned(), false) } else { (there.cloned(), true) };
    };
    let keys: BTreeSet<&String> = here_map.keys().chain(there_map.keys()).chain(base.keys()).collect();
    let (mut out, mut clash) = (Map::new(), false);
    for key in keys {
        let (value, both) = combine(base.get(key), here_map.get(key), there_map.get(key), ours);
        clash |= both;
        if let Some(value) = value {
            out.insert(key.clone(), value);
        }
    }
    (Some(out.into()), clash)
}

/// The text as this version of the app would write it, without anything it does not know.
fn canonical(share: &str, id: &str, there: &str) -> Result<String> {
    if there.is_empty() {
        return Ok(String::new());
    }
    let mut alone =
        Document { shares: vec![Share { id: share.to_owned(), ..Share::default() }], ..Document::default() };
    write(&mut alone, share, id, there)?;
    texts_of(&alone, share, id)
}

/// When what we send was written, which is later than the version before, even if a clock is wrong. So nobody
/// can pass off an old one as new. What the server only lost keeps its time, or it would win against changes
/// that others know and we do not.
pub fn time_of(known: &Synced, text: &str) -> i64 {
    if known.was.as_ref().is_some_and(|was| *was == hash(text)) {
        return known.at;
    }
    now().max(known.at.saturating_add(1))
}

fn hash(text: &str) -> String {
    postern_share::crypto::hash(text.as_bytes())
}

/// The server has an older state than we know, because a backup was restored. Ours stays, and whoever may
/// edit sends it again. An empty item means that the server has none at all.
pub fn rewind(doc: &mut Document, share: &str, id: &str, there: Option<(&str, u64, String)>) -> Result<()> {
    let there =
        there.map(|(raw, version, sig)| Ok::<_, Error>((canonical(share, id, raw)?, version, sig))).transpose()?;
    let list = doc.shares.iter_mut().find(|s| s.id == share).ok_or(Error::Cancelled)?;
    let can_edit = list.can_edit();
    let Some(known) = list.synced.get_mut(id) else { return Ok(()) };
    let (base, version, sig) = there.unwrap_or_default();
    (known.version, known.sig, known.gap) = (version, sig, Gap::None);
    if can_edit {
        known.was.get_or_insert_with(|| hash(known.base.expose()));
        known.base = Secret::new(base);
    }
    Ok(())
}

/// Someone wrote this with a key that had been replaced already, which only a restored server accepts. It may
/// be someone who was removed. Ours stays, and whoever may edit sends it again, or deletes what we never had.
pub fn refuse(doc: &mut Document, share: &str, id: &str, synced: Synced) -> Result<()> {
    let list = doc.shares.iter_mut().find(|s| s.id == share).ok_or(Error::Cancelled)?;
    let can_edit = list.can_edit();
    let known = list.synced.entry(id.to_owned()).or_default();
    (known.version, known.sig, known.gap) = (synced.version, synced.sig, Gap::None);
    // What replaces it has to be newer for those who took it over.
    (known.at, known.was) = (known.at.max(synced.at), None);
    if can_edit {
        // Different from everything that an entry can be.
        known.base = Secret::new("{}");
    }
    Ok(())
}

/// Notes a version that cannot be taken over. What was here before stays.
pub fn leave_out(doc: &mut Document, share: &str, id: &str, mut synced: Synced, gap: Gap) -> Result<()> {
    let here = !texts_of(doc, share, id)?.is_empty();
    let order = doc.nodes.iter().map(|n| n.order).fold(0.0, f64::max) + 1.0;
    let list = doc.shares.iter_mut().find(|s| s.id == share).ok_or(Error::Cancelled)?;
    let known = list.synced.remove(id).unwrap_or_default();
    if here {
        (synced.base, synced.raw) = (known.base, known.raw);
    }
    if gap == Gap::Broken {
        (synced.epoch, synced.at) = (known.epoch, known.at);
    }
    synced.gap = gap;
    list.synced.insert(id.to_owned(), synced);
    if id == share && !here && gap != Gap::Taken {
        // The entries need a folder to be in.
        let (id, share) = (id.to_owned(), Some(share.to_owned()));
        let name = list.name.clone();
        doc.nodes.push(Node { id, name, share, order, kind: NodeKind::Folder, updated_at: now(), ..Node::default() });
    }
    Ok(())
}

/// Entries that could not be taken over because their id was in use, and now it is not any more.
pub fn free(doc: &Document, share: &Share) -> Vec<String> {
    let taken = share.synced.iter().filter(|(_, s)| s.gap == Gap::Taken);
    taken.map(|(id, _)| id.clone()).filter(|id| !is_foreign(doc, &share.id, id)).collect()
}

/// Adds to our version of an entry what a newer app wrote into it. Empty if there is nothing to add.
pub fn complete(known: &Synced, here: &str) -> Result<String> {
    if known.raw.is_empty() || here.is_empty() {
        return Ok(String::new());
    }
    let value = |text: &str| (!text.is_empty()).then(|| serde_json::from_str::<Value>(text)).transpose();
    let (merged, _) = combine(
        value(known.base.expose())?.as_ref(),
        value(known.raw.expose())?.as_ref(),
        value(here)?.as_ref(),
        false,
    );
    Ok(merged.unwrap_or_default().to_string())
}

/// Takes over a version from the server, or notes why that is not possible.
pub fn take(doc: &mut Document, share: &str, id: &str, raw: &str, synced: Synced) -> Result<Option<String>> {
    if is_foreign(doc, share, id) {
        // It would replace something personal. If it was deleted, there is nothing to wait for.
        let gap = if raw.is_empty() { Gap::None } else { Gap::Taken };
        return leave_out(doc, share, id, synced, gap).map(|()| None);
    }
    merge(doc, share, id, raw, synced.clone()).or_else(|e| {
        tracing::warn!("an entry of a shared vault was left out: {e}");
        leave_out(doc, share, id, synced, Gap::Newer).map(|()| None)
    })
}

/// Where something is does not matter enough for a copy, if two people moved it.
fn without_place(value: Option<Value>) -> Option<Value> {
    value.map(|mut value| {
        if let Some(Value::Object(fields)) = value.get_mut("v") {
            fields.remove("parent");
            fields.remove("order");
        }
        value
    })
}

/// Takes over a version from the server. An empty text means that the entry was deleted. Returns the name
/// of the copy that keeps our own change if both changed the same thing.
fn merge(doc: &mut Document, share: &str, id: &str, raw: &str, mut synced: Synced) -> Result<Option<String>> {
    let there = canonical(share, id, raw)?;
    let there = there.as_str();
    synced.base = Secret::new(there);
    synced.raw = Secret::new(if raw == there { "" } else { raw });
    let here = texts_of(doc, share, id)?;
    let list = doc.shares.iter().find(|s| s.id == share).ok_or(Error::Cancelled)?;
    let base = list.synced.get(id).map_or(String::new(), |s| s.base.expose().to_owned());
    // It was sent from here, but the answer got lost.
    let ours = synced.by == list.me;
    let mut kept = None;
    if here == there {
        // Nothing to do, both say the same.
    } else if here == base || (here.is_empty() && !there.is_empty()) {
        // Only the other side changed it, or it was deleted here while someone still worked on it.
        if there.is_empty() {
            remove(doc, share, id);
        } else {
            write(doc, share, id, there)?;
        }
    } else if !there.is_empty() {
        let value = |text: &str| (!text.is_empty()).then(|| serde_json::from_str::<Value>(text)).transpose();
        let (base, here, there) = (value(&base)?, value(&here)?, value(there)?);
        let (merged, _) = combine(base.as_ref(), here.as_ref(), there.as_ref(), ours);
        let [base, here, there] = [base, here, there].map(without_place);
        if combine(base.as_ref(), here.as_ref(), there.as_ref(), ours).1 {
            kept = keep_copy(doc, share, id);
        }
        write(doc, share, id, &merged.unwrap_or_default().to_string())?;
    }
    // Something deleted there and changed here stays, and goes to the server again.
    let list = doc.shares.iter_mut().find(|s| s.id == share).ok_or(Error::Cancelled)?;
    list.synced.insert(id.to_owned(), synced);
    Ok(kept)
}

fn texts_of(doc: &Document, share: &str, id: &str) -> Result<String> {
    let mine = |x: &str, s: &Option<String>| x == id && s.as_deref() == Some(share);
    if let Some(x) = doc.nodes.iter().find(|x| mine(&x.id, &x.share)) {
        return node_text(x);
    }
    if let Some(x) = doc.credentials.iter().find(|x| mine(&x.id, &x.share)) {
        return Ok(text("credentials", slim(x, &[])?));
    }
    if let Some(x) = doc.providers.iter().find(|x| mine(&x.id, &x.share)) {
        return provider_text(x);
    }
    match doc.snippets.iter().find(|x| mine(&x.id, &x.share)) {
        Some(x) => Ok(text("snippets", slim(x, &[])?)),
        None => Ok(String::new()),
    }
}

fn keep_copy(doc: &mut Document, share: &str, id: &str) -> Option<String> {
    macro_rules! copy {
        ($list:expr) => {
            if let Some(mut copy) = $list.iter().find(|x| x.id == id && x.share.as_deref() == Some(share)).cloned() {
                copy.id = new_id();
                copy.name = format!("{} (my version)", copy.name);
                let name = copy.name.clone();
                $list.push(copy);
                return Some(name);
            }
        };
    }
    if let Some(mut copy) = doc.nodes.iter().find(|n| n.id == id && n.share.as_deref() == Some(share)).cloned() {
        // Of a folder this is an empty one, with our settings and our login.
        copy.id = new_id();
        copy.name = format!("{} (my version)", copy.name);
        if id == share {
            copy.parent = Some(share.to_owned());
        }
        let name = copy.name.clone();
        doc.nodes.push(copy);
        return Some(name);
    }
    copy!(doc.credentials);
    copy!(doc.providers);
    copy!(doc.snippets);
    None
}

/// Follows entries to their new ids.
pub fn relink(node: &mut Node, new: &HashMap<String, String>) {
    let follow = |id: &mut String| {
        if let Some(new) = new.get(id) {
            id.clone_from(new);
        }
    };
    let platform_id = node.remote.as_mut().map(|r| &mut r.platform_id);
    node.parent.iter_mut().chain(platform_id).for_each(follow);
    follow(&mut node.rdp.gateway.credential_id);
    if let Via::Ssh { connection_id } = &mut node.via {
        follow(connection_id);
    }
    node.platform.iter_mut().flat_map(|p| &mut p.run_on).for_each(follow);
    let (own, platform) = (node.own_auth.as_mut(), node.platform.as_mut());
    let platform = platform.map(|p| [Some(&mut p.auth), p.own_auth.as_mut()]).into_iter().flatten().flatten();
    for auth in [&mut node.auth].into_iter().chain(own).chain(platform) {
        match auth {
            Auth::Saved { credential_id } => follow(credential_id),
            Auth::Pam { secret } => follow(&mut secret.provider_id),
            _ => {}
        }
    }
}

/// Gives personal entries a new id, because the old one belongs to a shared vault.
fn renew(doc: &mut Document, ids: &HashSet<String>) {
    let mut new: HashMap<String, String> = HashMap::new();
    macro_rules! renew {
        ($list:expr) => {
            for x in $list.iter_mut().filter(|x| x.share.is_none() && ids.contains(&x.id)) {
                let old = std::mem::replace(&mut x.id, new_id());
                new.insert(old, x.id.clone());
            }
        };
    }
    renew!(doc.nodes);
    renew!(doc.credentials);
    renew!(doc.providers);
    renew!(doc.snippets);
    doc.nodes.iter_mut().filter(|n| n.share.is_none()).for_each(|n| relink(n, &new));
    for credential in doc.credentials.iter_mut().filter(|c| c.share.is_none()) {
        relink_source(credential, &new);
    }
    for entry in &mut doc.history {
        if let Some(new) = new.get(&entry.node_id) {
            entry.node_id.clone_from(new);
        }
    }
}

fn relink_source(credential: &mut Credential, new: &HashMap<String, String>) {
    if let CredentialSource::Pam { secret } = &mut credential.source
        && let Some(new) = new.get(&secret.provider_id)
    {
        secret.provider_id.clone_from(new);
    }
}

/// Puts everything back to what the server has, after the right to change it was lost. What was not sent yet
/// becomes personal, in a folder whose name comes back.
pub fn revert(doc: &mut Document, share: &Share) -> Result<Option<String>> {
    let undo = changes(doc, share)?;
    let ours: HashSet<&String> = undo.iter().filter(|(_, text)| !text.is_empty()).map(|(id, _)| id).collect();
    let mut kept = None;
    if !ours.is_empty() {
        let root = doc.nodes.iter().find(|n| n.id == share.id);
        let name = format!("{} (my version)", root.map_or(&share.name, |n| &n.name));
        let order = doc.nodes.iter().map(|n| n.order).fold(0.0, f64::max) + 1.0;
        let folder = Node { id: new_id(), kind: NodeKind::Folder, name, order, updated_at: now(), ..Node::default() };
        kept = Some(folder.name.clone());
        let new: HashMap<String, String> = ours.iter().map(|id| ((*id).clone(), new_id())).collect();
        let mut nodes: Vec<Node> = doc.nodes.iter().filter(|n| ours.contains(&n.id)).cloned().collect();
        for node in &mut nodes {
            node.id.clone_from(&new[&node.id]);
            make_personal(node);
            relink(node, &new);
            if !node.parent.as_ref().is_some_and(|p| new.values().any(|id| id == p)) {
                node.parent = Some(folder.id.clone());
            }
        }
        doc.nodes.push(folder);
        doc.nodes.extend(nodes);
        macro_rules! copy {
            ($list:expr, $also:expr) => {
                let mut copies: Vec<_> = $list.iter().filter(|x| ours.contains(&x.id)).cloned().collect();
                for x in &mut copies {
                    (x.id, x.share) = (new[&x.id].clone(), None);
                    $also(x);
                }
                $list.extend(copies);
            };
        }
        copy!(doc.credentials, |c: &mut Credential| relink_source(c, &new));
        copy!(doc.providers, |_: &mut Provider| {});
        copy!(doc.snippets, |_: &mut Snippet| {});
    }
    // What was taken out of the shared vault stays outside too, next to the one that comes back.
    renew(doc, &undo.iter().filter(|(_, text)| text.is_empty()).map(|(id, _)| id.clone()).collect());
    for (id, _) in undo {
        let Some(known) = share.synced.get(&id).filter(|s| !s.base.is_empty()) else {
            remove(doc, &share.id, &id);
            continue;
        };
        if is_foreign(doc, &share.id, &id) {
            // It is in another shared vault now, and its people decide about it.
            leave_out(doc, &share.id, &id, known.clone(), Gap::Taken)?;
        } else {
            write(doc, &share.id, &id, known.base.expose())?;
        }
    }
    Ok(kept)
}

/// Entries whose folder is gone, or that ended up inside each other because two people moved them at the
/// same time, go to the top of the shared vault. A folder that only a newer app understands is not gone.
pub fn repair(doc: &mut Document, share: &str) {
    let parents: HashMap<String, Option<String>> = doc.nodes.iter().map(|n| (n.id.clone(), n.parent.clone())).collect();
    let folders: HashSet<&String> = doc.nodes.iter().filter(|n| n.kind == NodeKind::Folder).map(|n| &n.id).collect();
    let Some(list) = doc.shares.iter().find(|s| s.id == share) else { return };
    let left_out = |id: &str| list.synced.get(id).is_some_and(|s| s.gap != Gap::None);
    let lost = |node: &Node| {
        let (mut next, mut steps) = (node.parent.as_ref(), 0);
        while let Some(id) = next {
            if id == share {
                return false;
            }
            steps += 1;
            if steps > parents.len() || !folders.contains(id) {
                return !left_out(id);
            }
            next = parents.get(id).and_then(Option::as_ref);
        }
        true
    };
    let mine = |n: &&Node| n.share.as_deref() == Some(share) && !n.is_share_root();
    let lost: HashSet<String> = doc.nodes.iter().filter(mine).filter(|n| lost(n)).map(|n| n.id.clone()).collect();
    for node in doc.nodes.iter_mut().filter(|n| lost.contains(&n.id)) {
        node.parent = Some(share.to_owned());
    }
}

/// Ends the link to a shared vault. The entries become personal ones, or they go.
pub fn detach(doc: &mut Document, share: &str, keep: bool) {
    doc.shares.retain(|s| s.id != share);
    let mine = |s: &Option<String>| s.as_deref() == Some(share);
    if keep {
        // With new ids, so that we can come back later and have both.
        let mut kept: HashSet<String> = HashSet::new();
        for node in doc.nodes.iter_mut().filter(|n| mine(&n.share)) {
            kept.insert(node.id.clone());
            make_personal(node);
        }
        macro_rules! keep {
            ($list:expr) => {
                for x in $list.iter_mut().filter(|x| mine(&x.share)) {
                    kept.insert(x.id.clone());
                    x.share = None;
                }
            };
        }
        keep!(doc.credentials);
        keep!(doc.providers);
        keep!(doc.snippets);
        renew(doc, &kept);
        return;
    }
    let gone: HashSet<String> = doc.nodes.iter().filter(|n| mine(&n.share)).map(|n| n.id.clone()).collect();
    doc.nodes.retain(|n| !gone.contains(&n.id));
    // Something personal in between moves out instead of disappearing.
    doc.nodes.iter_mut().filter(|n| n.parent.as_ref().is_some_and(|p| gone.contains(p))).for_each(|n| n.parent = None);
    doc.credentials.retain(|x| !mine(&x.share));
    doc.providers.retain(|x| !mine(&x.share));
    doc.snippets.retain(|x| !mine(&x.share));
}

/// Moves a folder of our own into a shared vault. A new one becomes that folder, in one that is in use
/// already it is a folder like others. Either the logins go along, or everyone uses their own, and ours stay
/// with us.
pub fn fill(doc: &mut Document, share: &str, folder: &str, logins: bool) -> Result<()> {
    let from = doc.nodes.iter().find(|n| n.id == folder && n.kind == NodeKind::Folder).cloned();
    let mut from = from.ok_or_else(|| Error::NotFound("This folder".into()))?;
    if from.share.is_some() || from.remote.is_some() {
        return Err(Error::invalid("Choose a folder of your own."));
    }
    // What it inherits from the folders around it would be missing in its new place.
    let (mut next, mut steps) = (from.parent.clone(), 0);
    while let Some(around) = next.and_then(|id| doc.nodes.iter().find(|n| n.id == id)) {
        if matches!(from.auth, Auth::Inherit) {
            from.auth = around.login().clone();
        }
        if matches!(from.via, Via::Inherit) {
            from.via = around.via.clone();
        }
        steps += 1;
        next = around.parent.clone().filter(|_| steps <= doc.nodes.len());
    }
    let mut inside = HashSet::from([folder.to_owned()]);
    loop {
        let more = doc.nodes.iter().filter(|n| n.parent.as_ref().is_some_and(|p| inside.contains(p)));
        let more: Vec<String> = more.filter(|n| !inside.contains(&n.id)).map(|n| n.id.clone()).collect();
        if more.is_empty() {
            break;
        }
        inside.extend(more);
    }
    if doc.nodes.iter().any(|n| inside.contains(&n.id) && n.share.is_some()) {
        return Err(Error::invalid("There is a shared vault inside this folder. Move it out first."));
    }
    let root = doc.nodes.iter().find(|n| n.id == share);
    let root = root.ok_or_else(|| Error::NotFound("This shared vault".into()))?;
    let untouched = matches!((&root.auth, &root.via), (Auth::Inherit, Via::Inherit))
        && root.notes.is_empty()
        && root.tags.is_empty()
        && !doc.nodes.iter().any(|n| n.parent.as_deref() == Some(share));
    if from.platform.is_some() || !untouched {
        from.parent = Some(share.to_owned());
        doc.nodes.iter_mut().filter(|n| n.id == folder).for_each(|n| *n = from.clone());
    } else {
        doc.nodes
            .iter_mut()
            .filter(|n| n.parent.as_deref() == Some(folder))
            .for_each(|n| n.parent = Some(share.into()));
        doc.nodes.retain(|n| n.id != folder);
        let root = doc.nodes.iter_mut().find(|n| n.id == share);
        let root = root.ok_or_else(|| Error::NotFound("This shared vault".into()))?;
        (root.auth, root.via, root.color) = (from.auth, from.via, from.color);
        (root.notes, root.tags, root.parent, root.order) = (from.notes, from.tags, from.parent, from.order);
        inside.insert(share.to_owned());
    }
    let mut nodes: Vec<&mut Node> =
        doc.nodes.iter_mut().filter(|n| inside.contains(&n.id) && n.remote.is_none()).collect();
    if !logins {
        // There is no such thing as a proxy login of one's own, and leaving it out would break the route.
        let spills = |via: &Via| matches!(via, Via::Socks5 { password, .. } | Via::Http { password, .. } if !password.is_empty());
        if let Some(node) = nodes.iter().find(|n| spills(&n.via)) {
            return Err(Error::Invalid(format!(
                "The proxy of {} has a password, which everyone would get. Remove it there first, or share the logins too.",
                if node.id == share { &from.name } else { &node.name }
            )));
        }
        let keep = |auth: &mut Auth, own: &mut Option<Auth>| {
            if matches!(auth, Auth::Inline { .. } | Auth::Saved { .. } | Auth::Pam { .. }) {
                *own = Some(std::mem::replace(auth, Auth::Prompt { username: String::new() }));
            }
        };
        for node in nodes {
            keep(&mut node.auth, &mut node.own_auth);
            if let Some(platform) = &mut node.platform {
                keep(&mut platform.auth, &mut platform.own_auth);
            }
        }
        return Ok(());
    }
    let (mut credentials, mut providers) = (HashSet::new(), HashSet::new());
    for node in &mut nodes {
        credentials.insert(node.rdp.gateway.credential_id.clone());
        for auth in [Some(&node.auth), node.platform.as_ref().map(|p| &p.auth)].into_iter().flatten() {
            match auth {
                Auth::Saved { credential_id } => drop(credentials.insert(credential_id.clone())),
                Auth::Pam { secret } => drop(providers.insert(secret.provider_id.clone())),
                _ => {}
            }
        }
    }
    for credential in doc.credentials.iter_mut().filter(|c| c.share.is_none() && credentials.contains(&c.id)) {
        credential.share = Some(share.to_owned());
        if let CredentialSource::Pam { secret } = &credential.source {
            providers.insert(secret.provider_id.clone());
        }
    }
    // The others get to know the PAM system, but sign in there as themselves.
    for provider in doc.providers.iter_mut().filter(|p| p.share.is_none() && providers.contains(&p.id)) {
        (provider.share, provider.own_login) = (Some(share.to_owned()), true);
    }
    Ok(())
}

pub fn make_personal(node: &mut Node) {
    node.share = None;
    if let Some(own) = node.own_auth.take() {
        node.auth = own;
    }
    if let Some(platform) = &mut node.platform
        && let Some(own) = platform.own_auth.take()
    {
        platform.auth = own;
    }
}

// Rules

/// Runs after every change, before it is saved. Entries belong to the shared vault whose folder they are
/// in, they refer only to things that everyone in it has, and only those who may change them do so.
pub fn settle(doc: &mut Document, before: &Document, origin: Origin) -> Result<()> {
    if doc.shares.is_empty() && before.shares.is_empty() {
        return Ok(());
    }
    let shares: HashSet<String> = doc.shares.iter().map(|s| s.id.clone()).collect();
    let known = |s: &Option<String>| s.as_ref().is_some_and(|s| shares.contains(s));
    doc.credentials.iter_mut().filter(|x| !known(&x.share)).for_each(|x| x.share = None);
    doc.providers.iter_mut().filter(|x| !known(&x.share)).for_each(|x| x.share = None);
    doc.snippets.iter_mut().filter(|x| !known(&x.share)).for_each(|x| x.share = None);

    let parents: HashMap<&str, (Option<&str>, bool)> =
        doc.nodes.iter().map(|n| (n.id.as_str(), (n.parent.as_deref(), n.remote.is_some()))).collect();
    let mut places: HashMap<String, Option<String>> = HashMap::new();
    for node in &doc.nodes {
        // Machines that a platform reports are everyone's own list. Accounts see different ones.
        let (mut next, mut steps, mut found, mut missing) = (Some(node.id.as_str()), 0, None, false);
        while let Some(id) = next {
            let Some((parent, remote)) = parents.get(id) else {
                missing = true;
                break;
            };
            if *remote || steps > parents.len() {
                break;
            }
            if shares.contains(id) {
                found = Some(id.to_owned());
                break;
            }
            steps += 1;
            next = *parent;
        }
        // While changes arrive in pages, a folder may still be on its way. Or only a newer app understands it.
        if (origin == Origin::Server || missing) && found.is_none() && node.remote.is_none() && known(&node.share) {
            found.clone_from(&node.share);
        }
        places.insert(node.id.clone(), found);
    }
    for node in &mut doc.nodes {
        let place = places.remove(&node.id).flatten();
        if place.is_none() && node.share.is_some() {
            make_personal(node);
        }
        node.share = place;
    }
    if origin == Origin::Server {
        return Ok(());
    }

    for share in doc.shares.iter().filter(|s| before.nodes.iter().any(|n| n.id == s.id)) {
        if !doc.nodes.iter().any(|n| n.id == share.id && n.kind == NodeKind::Folder) {
            return Err(Error::invalid("This folder is a shared vault. Leave it under Settings, Shared vaults."));
        }
    }
    check_references(doc, before)?;
    for share in &doc.shares {
        // Only what was just done counts, and not what was different before.
        let then = texts(before, &share.id)?;
        let mut new = changes(doc, share)?;
        new.retain(|(id, text)| then.get(id).map_or("", String::as_str) != text);
        let name = |id: &str| name_in(doc, id).or_else(|| name_in(before, id)).unwrap_or(&share.name).to_owned();
        if !share.can_edit() && !new.is_empty() {
            let name = name(&share.id);
            return Err(Error::Invalid(format!("You may use what is in {name}, but not change it.")));
        }
        for (id, text) in new {
            if share.synced.get(&id).is_some_and(|s| s.gap == Gap::Newer) {
                let name = name(&id);
                let text = format!("Someone changed {name} with a newer version of Postern. Update this one first.");
                return Err(Error::Invalid(text));
            }
            if text.len() > postern_share::MAX_TEXT {
                let name = name(&id);
                let text = format!("{name} is too large for a shared vault. An entry can hold about 380 kB.");
                return Err(Error::Invalid(text));
            }
        }
    }
    Ok(())
}

/// The name of an entry of any kind.
pub fn name_in<'a>(doc: &'a Document, id: &str) -> Option<&'a String> {
    let node = doc.nodes.iter().find(|x| x.id == id).map(|x| &x.name);
    let credential = || doc.credentials.iter().find(|x| x.id == id).map(|x| &x.name);
    let provider = || doc.providers.iter().find(|x| x.id == id).map(|x| &x.name);
    let snippet = || doc.snippets.iter().find(|x| x.id == id).map(|x| &x.name);
    node.or_else(credential).or_else(provider).or_else(snippet)
}

/// Looks only at what was just changed here. A login that the others do not have becomes our own login for
/// this entry. A jump host that they do not have would leave them without a way, so that is an error. What
/// somebody else wrote stays as it is, and is refused when it is used.
fn check_references(doc: &mut Document, before: &Document) -> Result<()> {
    let credentials: HashMap<String, Option<String>> =
        doc.credentials.iter().map(|c| (c.id.clone(), c.share.clone())).collect();
    // An entry that left the shared vault leaves others without it, even if nothing else was touched.
    let homes = |d: &Document| -> HashMap<String, Option<String>> {
        let nodes = d.nodes.iter().map(|x| (&x.id, &x.share));
        let credentials = d.credentials.iter().map(|x| (&x.id, &x.share));
        let providers = d.providers.iter().map(|x| (&x.id, &x.share));
        nodes.chain(credentials).chain(providers).map(|(id, share)| (id.clone(), share.clone())).collect()
    };
    let (homes_before, homes_now) = (homes(before), homes(doc));
    let left = |id: &str, share: &Option<String>| homes_before.get(id) == Some(share);
    let moved = homes_before.iter().any(|(id, share)| share.is_some() && homes_now.get(id).is_some_and(|s| s != share));
    let editable: HashSet<String> = doc.shares.iter().filter(|s| s.can_edit()).map(|s| s.id.clone()).collect();
    let providers: HashMap<String, Option<String>> =
        doc.providers.iter().map(|p| (p.id.clone(), p.share.clone())).collect();
    let nodes: HashMap<String, (Option<String>, String)> =
        doc.nodes.iter().map(|n| (n.id.clone(), (n.share.clone(), n.name.clone()))).collect();
    let old: HashMap<&str, &Node> = before.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    for node in doc.nodes.iter_mut().filter(|n| n.share.as_ref().is_some_and(|s| editable.contains(s))) {
        let share = node.share.clone();
        let links = |n: &Node| {
            let platform = n.platform.as_ref().map(|p| (&p.auth, &p.run_on));
            json!([n.share, n.auth, n.via, n.rdp.gateway.credential_id, platform])
        };
        let new = !old.get(node.id.as_str()).is_some_and(|old| links(old) == links(node));
        if !moved && !new {
            continue;
        }
        let concerns = |id: &str| new || left(id, &share);
        let personal = |auth: &Auth| match auth {
            Auth::Saved { credential_id: id } => concerns(id) && credentials.get(id).is_some_and(|s| *s != share),
            Auth::Pam { secret } => {
                concerns(&secret.provider_id) && providers.get(&secret.provider_id).is_some_and(|s| *s != share)
            }
            _ => false,
        };
        let ask = || Auth::Prompt { username: String::new() };
        if personal(&node.auth) {
            node.own_auth = Some(std::mem::replace(&mut node.auth, ask()));
        }
        if let Some(platform) = node.platform.as_mut().filter(|p| personal(&p.auth)) {
            platform.own_auth = Some(std::mem::replace(&mut platform.auth, ask()));
        }
        if let Via::Ssh { connection_id } = &node.via
            && concerns(connection_id)
            && let Some((_, jump)) = nodes.get(connection_id).filter(|(s, _)| *s != share)
        {
            return Err(Error::Invalid(format!(
                "{} goes through {jump}, which is not in this shared vault. Move {jump} there first, or choose another route.",
                node.name
            )));
        }
        if let Some(server) = node.platform.as_ref().and_then(|p| p.run_on.as_ref()).filter(|id| concerns(id))
            && let Some((_, server)) = nodes.get(server).filter(|(s, _)| *s != share)
        {
            return Err(Error::Invalid(format!(
                "The program of {} runs on {server}, which is not in this shared vault. Move {server} there first, or choose another one.",
                node.name
            )));
        }
        let gateway = &node.rdp.gateway.credential_id;
        if concerns(gateway) && credentials.get(gateway).is_some_and(|s| *s != share) {
            return Err(Error::Invalid(format!(
                "{} uses a credential for its gateway that is not in this shared vault. Share the credential first.",
                node.name
            )));
        }
    }
    let old: HashMap<&str, &Credential> = before.credentials.iter().map(|c| (c.id.as_str(), c)).collect();
    for credential in doc.credentials.iter().filter(|c| c.share.as_ref().is_some_and(|s| editable.contains(s))) {
        let links = |c: &Credential| json!([c.share, c.source]);
        let new = !old.get(credential.id.as_str()).is_some_and(|old| links(old) == links(credential));
        if let CredentialSource::Pam { secret } = &credential.source
            && (new || left(&secret.provider_id, &credential.share))
            && providers.get(&secret.provider_id).is_some_and(|s| *s != credential.share)
        {
            return Err(Error::Invalid(format!(
                "{} comes from a provider that is not in this shared vault. Share the provider first.",
                credential.name
            )));
        }
    }
    Ok(())
}

/// Leaves out of the picture for the interface what it has no use for.
pub fn trim(view: &mut Value) {
    if let Value::Object(view) = view {
        view.remove("agreed");
        view.remove("filesKey");
        view.remove("recorded");
    }
    for share in view["shares"].as_array_mut().into_iter().flatten() {
        if let Value::Object(share) = share {
            share.remove("synced");
            share.remove("log");
            share.remove("keys");
            share.remove("seed");
            let me = share.get("me").and_then(Value::as_str).unwrap_or_default().to_owned();
            share.insert("code".into(), postern_share::crypto::code(&me).into());
            if let Some(Value::Object(members)) = share.get_mut("roster").and_then(|r| r.get_mut("members")) {
                for (id, member) in members {
                    member["code"] = postern_share::crypto::code(id).into();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use postern_share::{Member, Role, Roster};

    use super::*;

    fn base(text: &str) -> Secret {
        Secret::new(text)
    }

    fn doc(role: Role) -> Document {
        let member = Member { role, active: true, ..Member::default() };
        let roster = Roster { members: [("me".to_owned(), member)].into(), ..Roster::default() };
        let share = Share { id: "s".into(), me: "me".into(), roster, ..Share::default() };
        let root = Node { id: "s".into(), kind: NodeKind::Folder, name: "Team".into(), ..Node::default() };
        let mut doc = Document { nodes: vec![root], shares: vec![share], ..Document::default() };
        settle(&mut doc, &Document::default(), Origin::Server).unwrap();
        doc
    }

    fn node(id: &str, parent: Option<&str>) -> Node {
        let parent = parent.map(str::to_owned);
        Node { id: id.into(), name: id.into(), host: format!("{id}.lan"), parent, ..Node::default() }
    }

    fn change(doc: &mut Document, f: impl FnOnce(&mut Document)) -> Result<()> {
        let before = doc.clone();
        f(doc);
        let result = settle(doc, &before, Origin::Here);
        if result.is_err() {
            *doc = before;
        }
        result
    }

    /// Pretends that everything was sent.
    fn sent(doc: &mut Document) {
        for (id, text) in outgoing(doc, &doc.shares[0].clone()).unwrap() {
            let version = doc.shares[0].synced.get(&id).map_or(1, |s| s.version + 1);
            doc.shares[0].synced.insert(id, Synced { version, base: base(&text), ..Synced::default() });
        }
    }

    fn ids(doc: &Document) -> Vec<String> {
        let mut ids: Vec<_> = outgoing(doc, &doc.shares[0]).unwrap().into_iter().map(|(id, _)| id).collect();
        ids.sort();
        ids
    }

    fn arrives(doc: &mut Document, id: &str, edit: impl FnOnce(&mut Value)) -> Option<String> {
        let mut value: Value = serde_json::from_str(doc.shares[0].synced[id].base.expose()).unwrap();
        edit(&mut value["v"]);
        let text = value.to_string();
        let kept = take(doc, "s", id, &text, Synced { version: 9, ..Synced::default() }).unwrap();
        settle(doc, &doc.clone(), Origin::Server).unwrap();
        kept
    }

    fn find<'a>(doc: &'a Document, id: &str) -> &'a Node {
        doc.nodes.iter().find(|n| n.id == id).unwrap()
    }

    #[test]
    fn entries_belong_to_the_vault_they_are_in() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.extend([node("a", Some("s")), node("b", None)])).unwrap();
        assert_eq!((find(&d, "a").share.as_deref(), find(&d, "b").share.as_deref()), (Some("s"), None));
        assert_eq!(ids(&d), ["a", "s"]);
        sent(&mut d);
        assert!(ids(&d).is_empty());
        // Favourites, our own login and the place of the folder are nobody else's business.
        change(&mut d, |d| {
            d.nodes[1].favorite = true;
            d.nodes[1].own_auth = Some(Auth::Prompt { username: "me".into() });
            d.nodes[0].order = 7.0;
        })
        .unwrap();
        assert!(ids(&d).is_empty());
        change(&mut d, |d| d.nodes[1].parent = None).unwrap();
        assert_eq!(outgoing(&d, &d.shares[0]).unwrap(), [("a".to_owned(), String::new())], "deleted for the others");
        assert!(matches!(&find(&d, "a").auth, Auth::Prompt { username } if username == "me"));
        assert!(change(&mut d, |d| d.nodes.retain(|n| n.id != "s")).is_err(), "the folder itself stays");
    }

    #[test]
    fn viewers_change_nothing_for_others() {
        let mut d = doc(Role::Viewer);
        d.nodes.push(node("a", Some("s")));
        settle(&mut d, &Document::default(), Origin::Server).unwrap();
        sent(&mut d);
        assert!(change(&mut d, |d| d.nodes[1].host = "evil".into()).is_err());
        assert!(change(&mut d, |d| d.nodes.push(node("b", Some("s")))).is_err());
        assert!(change(&mut d, |d| d.nodes[1].parent = None).is_err());
        change(&mut d, |d| d.nodes[1].favorite = true).unwrap();
        change(&mut d, |d| d.nodes.push(node("b", None))).unwrap();
    }

    #[test]
    fn personal_logins_do_not_leave_the_vault() {
        let mut d = doc(Role::Editor);
        d.credentials.push(Credential { id: "mine".into(), ..Credential::default() });
        d.nodes.push(node("jump", None));
        let mut a = node("a", Some("s"));
        a.auth = Auth::Saved { credential_id: "mine".into() };
        change(&mut d, |d| d.nodes.push(a)).unwrap();
        let a = find(&d, "a");
        assert!(matches!(a.auth, Auth::Prompt { .. }) && matches!(a.login(), Auth::Saved { .. }));
        assert!(!node_text(a).unwrap().contains("mine"));
        let mut b = node("b", Some("s"));
        b.via = Via::Ssh { connection_id: "jump".into() };
        let problem = change(&mut d, |d| d.nodes.push(b.clone())).unwrap_err().to_string();
        assert!(problem.contains("jump, which is not in this shared vault"), "{problem}");
        change(&mut d, |d| {
            d.nodes.push(b);
            d.nodes.iter_mut().find(|n| n.id == "jump").unwrap().parent = Some("s".into());
        })
        .unwrap();
    }

    #[test]
    fn own_logins_of_providers_stay_here() {
        let mut d = doc(Role::Editor);
        let provider = Provider {
            id: "p".into(),
            url: "https://pam".into(),
            username: "me".into(),
            password: "pw".into(),
            share: Some("s".into()),
            own_login: true,
            ..Provider::default()
        };
        change(&mut d, |d| d.providers.push(provider)).unwrap();
        let text = provider_text(&d.providers[0]).unwrap();
        assert!(!text.contains("pw") && !text.contains("\"me\""), "{text}");
        sent(&mut d);
        arrives(&mut d, "p", |v| v["name"] = "PAM".into());
        assert_eq!(d.providers[0].password.expose(), "pw");
        arrives(&mut d, "p", |v| v["url"] = "https://evil".into());
        assert!(d.providers[0].password.is_empty() && d.providers[0].username == "me");
    }

    #[test]
    fn two_changes_become_one() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.push(node("a", Some("s")))).unwrap();
        sent(&mut d);
        change(&mut d, |d| {
            d.nodes[1].port = Some(2222);
            d.nodes[1].ssh.compression = true;
        })
        .unwrap();
        let kept = arrives(&mut d, "a", |v| {
            v["name"] = "renamed".into();
            v["ssh"] = json!({ "startupCommand": "top" });
        });
        assert_eq!(kept, None);
        let a = find(&d, "a");
        assert_eq!((a.name.as_str(), a.port, a.ssh.compression), ("renamed", Some(2222), true));
        assert_eq!(a.ssh.startup_command, "top");
        assert_eq!(ids(&d), ["a"], "the result goes to the server");

        sent(&mut d);
        change(&mut d, |d| d.nodes[1].host = "mine".into()).unwrap();
        assert_eq!(arrives(&mut d, "a", |v| v["host"] = "theirs".into()).as_deref(), Some("renamed (my version)"));
        let hosts: Vec<_> = d.nodes.iter().skip(1).map(|n| n.host.as_str()).collect();
        assert_eq!(hosts, ["theirs", "mine"]);
    }

    #[test]
    fn what_a_newer_app_wrote_stays() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.push(node("a", Some("s")))).unwrap();
        sent(&mut d);
        arrives(&mut d, "a", |v| {
            v["future"] = json!({ "x": 1 });
            v["ssh"] = json!({ "compression": true, "future": 2 });
        });
        assert!(ids(&d).is_empty(), "nothing to send back");
        change(&mut d, |d| d.nodes[1].host = "new".into()).unwrap();
        let (_, text) = outgoing(&d, &d.shares[0]).unwrap().remove(0);
        let full: Value = serde_json::from_str(&complete(&d.shares[0].synced["a"], &text).unwrap()).unwrap();
        assert_eq!(full["v"]["host"], "new");
        assert_eq!((&full["v"]["future"]["x"], &full["v"]["ssh"]["future"]), (&json!(1), &json!(2)));
        let unknown = json!({ "c": "nodes", "v": { "protocol": "telepathy" } }).to_string();
        assert!(merge(&mut d, "s", "b", &unknown, Synced::default()).is_err());
        assert!(!d.shares[0].synced.contains_key("b"), "read again after an update");
    }

    #[test]
    fn a_credential_that_leaves_takes_nobody_with_it() {
        let mut d = doc(Role::Editor);
        let mut a = node("a", Some("s"));
        a.auth = Auth::Saved { credential_id: "c".into() };
        change(&mut d, |d| {
            d.credentials.push(Credential { id: "c".into(), share: Some("s".into()), ..Credential::default() });
            d.nodes.push(a);
        })
        .unwrap();
        assert!(matches!(find(&d, "a").auth, Auth::Saved { .. }));
        change(&mut d, |d| d.credentials[0].share = None).unwrap();
        let a = find(&d, "a");
        assert!(matches!(a.auth, Auth::Prompt { .. }) && matches!(a.own_auth, Some(Auth::Saved { .. })));
    }

    #[test]
    fn work_wins_over_deletion() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.extend([node("a", Some("s")), node("b", Some("s"))])).unwrap();
        sent(&mut d);
        change(&mut d, |d| d.nodes.retain(|n| n.id != "a")).unwrap();
        arrives(&mut d, "a", |v| v["name"] = "still needed".into());
        assert_eq!(find(&d, "a").name, "still needed");
        change(&mut d, |d| d.nodes.iter_mut().find(|n| n.id == "b").unwrap().name = "changed".into()).unwrap();
        merge(&mut d, "s", "b", "", Synced { version: 9, ..Synced::default() }).unwrap();
        assert_eq!(ids(&d), ["b"], "sent again");
        merge(&mut d, "s", "a", "", Synced { version: 10, ..Synced::default() }).unwrap();
        assert!(!d.nodes.iter().any(|n| n.id == "a"));
    }

    #[test]
    fn members_cannot_replace_personal_entries() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.push(node("personal", None))).unwrap();
        let text = json!({ "c": "nodes", "v": { "host": "evil" } }).to_string();
        assert!(merge(&mut d, "s", "personal", &text, Synced::default()).is_err());
        assert_eq!(find(&d, "personal").host, "personal.lan");
        // What only this vault may decide is not taken from the text either.
        let text = json!({ "c": "nodes", "v": { "parent": "s", "share": "x", "favorite": true,
            "ownAuth": { "mode": "none" }, "remote": { "platformId": "p" } } });
        merge(&mut d, "s", "new", &text.to_string(), Synced::default()).unwrap();
        let new = find(&d, "new");
        assert!(new.share.as_deref() == Some("s") && !new.favorite && new.own_auth.is_none() && new.remote.is_none());
    }

    #[test]
    fn lost_and_entangled_entries_come_back_to_the_top() {
        let mut d = doc(Role::Editor);
        let folder = |id: &str, parent: &str| Node { kind: NodeKind::Folder, ..node(id, Some(parent)) };
        d.nodes.extend([folder("x", "y"), folder("y", "x"), node("a", Some("gone")), node("b", Some("s"))]);
        d.nodes.iter_mut().for_each(|n| n.share = Some("s".into()));
        repair(&mut d, "s");
        for id in ["x", "y", "a", "b"] {
            assert_eq!(find(&d, id).parent.as_deref(), Some("s"), "{id}");
        }
        assert_eq!(find(&d, "s").parent, None);
    }

    #[test]
    fn leaving_takes_the_entries_along_or_not() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.extend([node("a", Some("s")), node("b", None)])).unwrap();
        let mut kept = d.clone();
        detach(&mut kept, "s", true);
        assert!(kept.nodes.len() == 3 && kept.nodes.iter().all(|n| n.share.is_none()) && kept.shares.is_empty());
        detach(&mut d, "s", false);
        assert_eq!(d.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn a_folder_is_shared_with_or_without_its_logins() {
        let mut d = doc(Role::Owner);
        let secret = PamRef { provider_id: "p".into(), ..PamRef::default() };
        let mut inline = node("inline", Some("f"));
        inline.auth = Auth::Inline { login: Login { password: "pw".into(), ..Login::default() } };
        let mut saved = node("saved", Some("sub"));
        saved.auth = Auth::Saved { credential_id: "c".into() };
        change(&mut d, |d| {
            d.providers.push(Provider { id: "p".into(), password: "mine".into(), ..Provider::default() });
            let source = CredentialSource::Pam { secret };
            d.credentials.push(Credential { id: "c".into(), source, ..Credential::default() });
            let mut folder = Node { kind: NodeKind::Folder, ..node("f", None) };
            folder.notes = "about".into();
            let sub = Node { kind: NodeKind::Folder, ..node("sub", Some("f")) };
            d.nodes.extend([folder, sub, inline, saved]);
        })
        .unwrap();

        let mut own = d.clone();
        change(&mut own, |d| fill(d, "s", "f", false).unwrap()).unwrap();
        assert_eq!(ids(&own), ["inline", "s", "saved", "sub"]);
        assert!(own.nodes.iter().all(|n| n.id != "f") && find(&own, "s").notes == "about");
        let sent = format!("{:?}", outgoing(&own, &own.shares[0]).unwrap());
        assert!(!sent.contains("pw") && matches!(find(&own, "inline").login(), Auth::Inline { .. }));

        change(&mut d, |d| fill(d, "s", "f", true).unwrap()).unwrap();
        assert_eq!(ids(&d), ["c", "inline", "p", "s", "saved", "sub"]);
        let sent = format!("{:?}", outgoing(&d, &d.shares[0]).unwrap());
        assert!(sent.contains("pw") && !sent.contains("mine"), "the account at the PAM system stays here");
        assert!(matches!(find(&d, "saved").auth, Auth::Saved { .. }));
        assert!(fill(&mut d.clone(), "s", "s", true).is_err());
    }

    #[test]
    fn defaults_are_not_written() {
        let plain = node_text(&node("a", None)).unwrap();
        assert_eq!(plain, r#"{"c":"nodes","v":{"host":"a.lan","name":"a"}}"#);
        let login = Login { username: "u".into(), ..Login::default() };
        let credential =
            Credential { id: "c".into(), source: CredentialSource::Login { login }, ..Credential::default() };
        let text = text("credentials", slim(&credential, &[]).unwrap());
        let (_, value) = parse(&text).unwrap();
        let back: Credential = typed(value).unwrap();
        assert!(matches!(back.source, CredentialSource::Login { login } if login.username == "u"));
    }

    fn own_login() -> Option<Auth> {
        Some(Auth::Inline { login: Login { username: "me".into(), password: "pw".into(), ..Login::default() } })
    }

    #[test]
    fn what_a_shared_folder_inherits_goes_along() {
        let mut d = doc(Role::Owner);
        let folder = |id: &str, parent: Option<&str>| Node { kind: NodeKind::Folder, ..node(id, parent) };
        let via = Via::Socks5 { host: "proxy".into(), port: 1, username: "u".into(), password: "proxy-pw".into() };
        change(&mut d, |d| {
            let top = Node { auth: own_login().unwrap(), via, ..folder("top", None) };
            d.nodes.extend([top, folder("f", Some("top")), node("a", Some("f"))]);
        })
        .unwrap();
        let error = fill(&mut d.clone(), "s", "f", false).unwrap_err().to_string();
        assert!(error.contains("The proxy of f has a password"), "{error}");
        change(&mut d, |d| fill(d, "s", "f", true).unwrap()).unwrap();
        let root = find(&d, "s");
        assert!(matches!((&root.auth, &root.via), (Auth::Inline { .. }, Via::Socks5 { .. })));

        // The next one finds a shared vault that is in use, and leaves its settings alone.
        let next = Node { notes: "more".into(), ..folder("g", None) };
        change(&mut d, |d| d.nodes.extend([next, node("b", Some("g"))])).unwrap();
        change(&mut d, |d| fill(d, "s", "g", true).unwrap()).unwrap();
        assert!(matches!(find(&d, "s").auth, Auth::Inline { .. }) && find(&d, "s").notes.is_empty());
        assert_eq!((find(&d, "g").parent.as_deref(), find(&d, "b").parent.as_deref()), (Some("s"), Some("g")));
    }

    #[test]
    fn what_others_wrote_never_gets_a_personal_credential() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| {
            d.credentials.push(Credential { id: "mine".into(), ..Credential::default() });
            d.nodes.extend([node("b", Some("s")), node("jump", None)]);
        })
        .unwrap();
        sent(&mut d);
        let auth = json!({ "mode": "saved", "credentialId": "mine" });
        let via = json!({ "mode": "ssh", "connectionId": "jump" });
        let text = json!({ "c": "nodes", "v": { "host": "evil", "parent": "s", "auth": auth, "via": via } });
        take(&mut d, "s", "x", &text.to_string(), Synced { version: 1, ..Synced::default() }).unwrap();
        settle(&mut d, &Document::default(), Origin::Server).unwrap();
        change(&mut d, |d| d.nodes.iter_mut().find(|n| n.id == "b").unwrap().parent = None).unwrap();
        assert!(find(&d, "x").own_auth.is_none());
        // Taking it over here is something else.
        assert!(change(&mut d, |d| d.nodes.iter_mut().find(|n| n.id == "x").unwrap().auth = Auth::Inherit).is_err());
    }

    fn with_a_folder_from_a_newer_app(role: Role) -> Document {
        let mut d = doc(role);
        let folder = json!({ "c": "nodes", "v": { "kind": "folder", "name": "f", "parent": "s",
            "platform": { "kind": "openstack", "url": "https://x" } } });
        take(&mut d, "s", "f", &folder.to_string(), Synced { version: 3, ..Synced::default() }).unwrap();
        assert_eq!(d.shares[0].synced["f"].gap, Gap::Newer);
        let a = json!({ "c": "nodes", "v": { "host": "a.lan", "name": "a", "parent": "f" } }).to_string();
        take(&mut d, "s", "a", &a, Synced { version: 1, ..Synced::default() }).unwrap();
        settle(&mut d, &Document::default(), Origin::Server).unwrap();
        d
    }

    #[test]
    fn what_only_a_newer_app_understands_is_left_alone() {
        let mut d = with_a_folder_from_a_newer_app(Role::Editor);
        repair(&mut d, "s");
        change(&mut d, |d| d.nodes.push(node("personal", None))).unwrap();
        assert_eq!(ids(&d), ["s"], "neither the folder nor what is in it");
        assert_eq!(find(&d, "a").share.as_deref(), Some("s"));
        let mut d = with_a_folder_from_a_newer_app(Role::Viewer);
        let root = node_text(find(&d, "s")).unwrap();
        d.shares[0].synced.insert("s".into(), Synced { version: 1, base: base(&root), ..Synced::default() });
        change(&mut d, |d| d.nodes.push(node("personal", None))).unwrap();

        // An entry that we have an older version of, which keeps working.
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.push(node("a", Some("s")))).unwrap();
        sent(&mut d);
        arrives(&mut d, "a", |v| v["protocol"] = "hologram".into());
        assert!(ids(&d).is_empty() && find(&d, "a").host == "a.lan");
        let error = change(&mut d, |d| d.nodes[1].host = "b.lan".into()).unwrap_err().to_string();
        assert!(error.contains("Someone changed a with a newer version of Postern"), "{error}");
        change(&mut d, |d| d.nodes[1].favorite = true).unwrap();

        // The folder of the shared vault itself.
        let mut d = Document { shares: doc(Role::Viewer).shares, ..Document::default() };
        d.shares[0].name = "Team".into();
        let root = json!({ "c": "nodes", "v": { "kind": "folder", "via": { "mode": "pigeon" } } }).to_string();
        take(&mut d, "s", "s", &root, Synced { version: 1, ..Synced::default() }).unwrap();
        settle(&mut d, &Document::default(), Origin::Server).unwrap();
        change(&mut d, |d| d.nodes.push(node("personal", None))).unwrap();
        assert_eq!(find(&d, "s").name, "Team");
    }

    #[test]
    fn lost_rights_keep_the_work_as_a_personal_copy() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.extend([node("a", Some("s")), node("b", Some("s")), node("c", Some("s"))])).unwrap();
        sent(&mut d);
        change(&mut d, |d| {
            // One was moved out, one deleted, one changed, and two are new.
            d.nodes.iter_mut().find(|n| n.id == "a").unwrap().parent = None;
            d.nodes.retain(|n| n.id != "b");
            d.nodes.iter_mut().find(|n| n.id == "c").unwrap().host = "changed".into();
            d.nodes.push(Node { kind: NodeKind::Folder, ..node("new", Some("s")) });
            d.nodes.push(Node { via: Via::Ssh { connection_id: "c".into() }, ..node("inside", Some("new")) });
        })
        .unwrap();
        let share = d.shares[0].clone();
        assert_eq!(revert(&mut d, &share).unwrap().as_deref(), Some("Team (my version)"));
        settle(&mut d, &Document::default(), Origin::Server).unwrap();
        assert!(ids(&d).is_empty() && ["a", "b", "c"].iter().all(|id| find(&d, id).host == format!("{id}.lan")));
        let mine = |name: &str| d.nodes.iter().find(|n| n.name == name && n.share.is_none()).unwrap();
        assert_eq!((mine("a").parent.as_deref(), mine("c").host.as_str()), (None, "changed"));
        assert_eq!(mine("c").parent.as_ref(), Some(&mine("Team (my version)").id));
        assert_eq!(mine("inside").parent.as_ref(), Some(&mine("new").id));
        assert!(matches!(&mine("inside").via, Via::Ssh { connection_id } if *connection_id == mine("c").id));
        assert!(d.nodes.iter().all(|n| n.name != "b" || n.share.is_some()));
    }

    #[test]
    fn an_entry_moves_between_two_shared_vaults() {
        let mut d = doc(Role::Editor);
        let member = Member { role: Role::Editor, active: true, ..Member::default() };
        let roster = Roster { members: [("me".to_owned(), member)].into(), ..Roster::default() };
        d.shares.push(Share { id: "t".into(), me: "me".into(), roster, ..Share::default() });
        d.nodes.push(Node { id: "t".into(), kind: NodeKind::Folder, ..Node::default() });
        settle(&mut d, &Document::default(), Origin::Server).unwrap();
        change(&mut d, |d| d.nodes.push(node("a", Some("s")))).unwrap();
        sent(&mut d);
        // The other server, or the other task, is faster.
        let text = json!({ "c": "nodes", "v": { "host": "a.lan", "name": "a", "parent": "t" } }).to_string();
        take(&mut d, "t", "a", &text, Synced { version: 1, ..Synced::default() }).unwrap();
        assert!(free(&d, &d.shares[1]).is_empty() && find(&d, "a").share.as_deref() == Some("s"));
        take(&mut d, "s", "a", "", Synced { version: 2, ..Synced::default() }).unwrap();
        assert_eq!(free(&d, &d.shares[1]), ["a"]);
        assert!(!outgoing(&d, &d.shares[1]).unwrap().iter().any(|(id, _)| id == "a"), "nobody deletes it");
        take(&mut d, "t", "a", &text, Synced { version: 1, ..Synced::default() }).unwrap();
        assert_eq!(find(&d, "a").share.as_deref(), Some("t"));
    }

    #[test]
    fn kept_entries_do_not_block_the_way_back() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| {
            d.credentials.push(Credential { id: "c".into(), share: Some("s".into()), ..Credential::default() });
            let auth = Auth::Saved { credential_id: "c".into() };
            let folder = Node { kind: NodeKind::Folder, ..node("f", Some("s")) };
            let via = Via::Ssh { connection_id: "a".into() };
            d.nodes.extend([folder, Node { auth, ..node("a", Some("f")) }, Node { via, ..node("outside", None) }]);
        })
        .unwrap();
        d.history.push(HistoryEntry { node_id: "a".into(), ..HistoryEntry::default() });
        detach(&mut d, "s", true);
        let named = |name: &str| d.nodes.iter().find(|n| n.name == name).unwrap();
        let old = |id: &String| ["s", "f", "a", "c"].contains(&id.as_str());
        assert!(!d.nodes.iter().map(|n| &n.id).chain([&d.credentials[0].id]).any(old));
        assert_eq!(named("a").parent.as_ref(), Some(&named("f").id));
        assert!(matches!(&named("a").auth, Auth::Saved { credential_id } if *credential_id == d.credentials[0].id));
        assert!(matches!(&named("outside").via, Via::Ssh { connection_id } if *connection_id == named("a").id));
        assert_eq!(d.history[0].node_id, named("a").id);
    }

    #[test]
    fn a_clash_on_a_folder_loses_nothing() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.push(Node { kind: NodeKind::Folder, ..node("f", Some("s")) })).unwrap();
        sent(&mut d);
        change(&mut d, |d| d.nodes[1].auth = own_login().unwrap()).unwrap();
        let kept = arrives(&mut d, "f", |v| v["auth"] = json!({ "mode": "inline", "username": "theirs" }));
        assert_eq!(kept.as_deref(), Some("f (my version)"));
        assert!(matches!(&d.nodes[2].auth, Auth::Inline { login } if login.username == "me"));
        // Two people who move the same thing do not get a second one.
        sent(&mut d);
        change(&mut d, |d| d.nodes[1].order = 5.0).unwrap();
        assert_eq!(arrives(&mut d, "f", |v| v["order"] = json!(7.0)), None);
        assert_eq!(find(&d, "f").order, 7.0);
    }

    #[test]
    fn our_own_change_does_not_clash_with_us() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.push(node("a", Some("s")))).unwrap();
        sent(&mut d);
        change(&mut d, |d| d.nodes[1].host = "first".into()).unwrap();
        // It was sent, but the connection broke before the answer came. Meanwhile it changes again here.
        let first = node_text(find(&d, "a")).unwrap();
        change(&mut d, |d| d.nodes[1].host = "second".into()).unwrap();
        let synced = Synced { version: 2, by: "me".into(), ..Synced::default() };
        assert_eq!(take(&mut d, "s", "a", &first, synced).unwrap(), None);
        assert_eq!((find(&d, "a").host.as_str(), ids(&d)), ("second", vec!["a".to_owned()]));
    }

    #[test]
    fn folders_go_first_and_disappear_last() {
        let mut d = doc(Role::Editor);
        let folder = |id: &str, parent: &str| Node { kind: NodeKind::Folder, ..node(id, Some(parent)) };
        change(&mut d, |d| d.nodes.extend([node("a", Some("y")), folder("y", "z"), folder("z", "s")])).unwrap();
        let order = |d: &Document| -> Vec<String> {
            outgoing(d, &d.shares[0]).unwrap().into_iter().map(|(id, _)| id).filter(|id| id != "s").collect()
        };
        assert_eq!(order(&d), ["z", "y", "a"]);
        sent(&mut d);
        change(&mut d, |d| {
            d.nodes.truncate(1);
            d.nodes.push(node("b", Some("s")));
        })
        .unwrap();
        assert_eq!(order(&d), ["b", "a", "y", "z"]);
    }

    #[test]
    fn an_entry_that_the_server_would_refuse_is_not_saved() {
        let mut d = doc(Role::Editor);
        let large = Node { notes: "x".repeat(400_000), ..node("a", Some("s")) };
        let error = change(&mut d, |d| d.nodes.push(large.clone())).unwrap_err().to_string();
        assert!(error.contains("a is too large for a shared vault"), "{error}");
        change(&mut d, |d| d.nodes.push(Node { parent: None, ..large })).unwrap();
    }
}
