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

/// What was changed here and is not on the server yet. An empty text means that the entry was deleted.
pub fn outgoing(doc: &Document, share: &Share) -> Result<Vec<(String, String)>> {
    let now = texts(doc, &share.id)?;
    let base = |id: &str| share.synced.get(id).map_or("", |s| s.base.expose());
    let gone = share.synced.iter().filter(|(id, s)| !s.base.is_empty() && !now.contains_key(*id));
    let gone: Vec<_> = gone.map(|(id, _)| (id.clone(), String::new())).collect();
    Ok(now.into_iter().filter(|(id, text)| base(id) != text).chain(gone).collect())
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
            if let Some(old) = old {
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
/// other side won.
fn combine(base: Option<&Value>, here: Option<&Value>, there: Option<&Value>) -> (Option<Value>, bool) {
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
    let (Some(base), Some(here), Some(there_map)) = (plain(base), plain(here), plain(there)) else {
        return (there.cloned(), true);
    };
    let keys: BTreeSet<&String> = here.keys().chain(there_map.keys()).chain(base.keys()).collect();
    let (mut out, mut clash) = (Map::new(), false);
    for key in keys {
        let (value, both) = combine(base.get(key), here.get(key), there_map.get(key));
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

/// The server has an older state than we know, because a backup was restored. Ours stays, and whoever may
/// edit sends it again. An empty item means that the server has none at all.
pub fn rewind(doc: &mut Document, share: &str, id: &str, there: Option<(&str, u64, String)>) -> Result<()> {
    let there =
        there.map(|(raw, version, sig)| Ok::<_, Error>((canonical(share, id, raw)?, version, sig))).transpose()?;
    let list = doc.shares.iter_mut().find(|s| s.id == share).ok_or(Error::Cancelled)?;
    let can_edit = list.can_edit();
    let Some(known) = list.synced.get_mut(id) else { return Ok(()) };
    let (base, version, sig) = there.unwrap_or_default();
    (known.version, known.sig) = (version, sig);
    if can_edit {
        known.base = Secret::new(base);
    }
    Ok(())
}

/// Adds to our version of an entry what a newer app wrote into it. Empty if there is nothing to add.
pub fn complete(known: &Synced, here: &str) -> Result<String> {
    if known.raw.is_empty() || here.is_empty() {
        return Ok(String::new());
    }
    let value = |text: &str| (!text.is_empty()).then(|| serde_json::from_str::<Value>(text)).transpose();
    let (merged, _) =
        combine(value(known.base.expose())?.as_ref(), value(known.raw.expose())?.as_ref(), value(here)?.as_ref());
    Ok(merged.unwrap_or_default().to_string())
}

/// Takes over a version from the server. An empty text means that the entry was deleted. Returns the name
/// of the copy that keeps our own change if both changed the same thing.
pub fn merge(doc: &mut Document, share: &str, id: &str, raw: &str, mut synced: Synced) -> Result<Option<String>> {
    let there = canonical(share, id, raw)?;
    let there = there.as_str();
    synced.base = Secret::new(there);
    synced.raw = Secret::new(if raw == there { "" } else { raw });
    let here = texts_of(doc, share, id)?;
    let known = doc.shares.iter().find(|s| s.id == share).and_then(|s| s.synced.get(id));
    let base = known.map_or(String::new(), |s| s.base.expose().to_owned());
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
        let (merged, clash) = combine(value(&base)?.as_ref(), value(&here)?.as_ref(), value(there)?.as_ref());
        if clash {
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
    // A second folder with nothing in it would help nobody.
    if doc.nodes.iter().any(|n| n.id == id && n.kind == NodeKind::Folder) {
        return None;
    }
    copy!(doc.nodes);
    copy!(doc.credentials);
    copy!(doc.providers);
    copy!(doc.snippets);
    None
}

/// Puts everything back to what the server has, after the right to change it was lost.
pub fn revert(doc: &mut Document, share: &Share) -> Result<()> {
    for (id, _) in outgoing(doc, share)? {
        match share.synced.get(&id).map(|s| s.base.expose()).filter(|b| !b.is_empty()) {
            Some(base) => write(doc, &share.id, &id, base)?,
            None => remove(doc, &share.id, &id),
        }
    }
    Ok(())
}

/// Entries whose folder is gone, or that ended up inside each other because two people moved them at the
/// same time, go to the top of the shared vault.
pub fn repair(doc: &mut Document, share: &str) {
    let parents: HashMap<String, Option<String>> = doc.nodes.iter().map(|n| (n.id.clone(), n.parent.clone())).collect();
    let folders: HashSet<&String> = doc.nodes.iter().filter(|n| n.kind == NodeKind::Folder).map(|n| &n.id).collect();
    let lost = |node: &Node| {
        let (mut next, mut steps) = (node.parent.as_ref(), 0);
        while let Some(id) = next {
            if id == share {
                return false;
            }
            steps += 1;
            if steps > parents.len() || !folders.contains(id) {
                return true;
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
        for node in doc.nodes.iter_mut().filter(|n| mine(&n.share)) {
            make_personal(node);
        }
        doc.credentials.iter_mut().filter(|x| mine(&x.share)).for_each(|x| x.share = None);
        doc.providers.iter_mut().filter(|x| mine(&x.share)).for_each(|x| x.share = None);
        doc.snippets.iter_mut().filter(|x| mine(&x.share)).for_each(|x| x.share = None);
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
        let spills =
            |via: &Via| matches!(via, Via::Socks5 { password, .. } | Via::Http { password, .. } if !password.is_empty());
        if let Some(node) = nodes.iter().find(|n| spills(&n.via)) {
            return Err(Error::Invalid(format!(
                "The proxy of {} has a password, which everyone would get. Remove it there first, or share the logins too.",
                node.name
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
        let (mut next, mut steps, mut found) = (Some(node.id.as_str()), 0, None);
        while let Some(id) = next {
            let Some((parent, remote)) = parents.get(id) else { break };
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
        // While changes arrive in pages, a folder may still be on its way.
        if origin == Origin::Server && found.is_none() && node.remote.is_none() && known(&node.share) {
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

    for share in doc.shares.iter().filter(|s| s.synced.contains_key(&s.id)) {
        if !doc.nodes.iter().any(|n| n.id == share.id && n.kind == NodeKind::Folder) {
            return Err(Error::invalid("This folder is a shared vault. Leave it under Settings, Shared vaults."));
        }
    }
    check_references(doc, before)?;
    for share in doc.shares.iter().filter(|s| !s.can_edit()) {
        if !outgoing(doc, share)?.is_empty() {
            let name = doc.nodes.iter().find(|n| n.id == share.id).map_or(&share.name, |n| &n.name);
            return Err(Error::Invalid(format!("You may use what is in {name}, but not change it.")));
        }
    }
    Ok(())
}

/// Looks only at what was just changed here. A login that the others do not have becomes our own login for
/// this entry. A jump host that they do not have would leave them without a way, so that is an error.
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
            let platform = n.platform.as_ref().map(|p| &p.auth);
            json!([n.share, n.auth, n.via, n.rdp.gateway.credential_id, platform])
        };
        if !moved && old.get(node.id.as_str()).is_some_and(|old| links(old) == links(node)) {
            continue;
        }
        let personal = |auth: &Auth| match auth {
            Auth::Saved { credential_id } => credentials.get(credential_id).is_some_and(|s| *s != share),
            Auth::Pam { secret } => providers.get(&secret.provider_id).is_some_and(|s| *s != share),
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
            && let Some((_, jump)) = nodes.get(connection_id).filter(|(s, _)| *s != share)
        {
            return Err(Error::Invalid(format!(
                "{} goes through {jump}, which is not in this shared vault. Move {jump} there first, or choose another route.",
                node.name
            )));
        }
        let gateway = &node.rdp.gateway.credential_id;
        if credentials.get(gateway).is_some_and(|s| *s != share) {
            return Err(Error::Invalid(format!(
                "{} uses a credential for its gateway that is not in this shared vault. Share the credential first.",
                node.name
            )));
        }
    }
    for credential in doc.credentials.iter().filter(|c| c.share.as_ref().is_some_and(|s| editable.contains(s))) {
        if let CredentialSource::Pam { secret } = &credential.source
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
        outgoing(doc, &doc.shares[0]).unwrap().into_iter().map(|(id, _)| id).collect()
    }

    fn arrives(doc: &mut Document, id: &str, edit: impl FnOnce(&mut Value)) -> Option<String> {
        let mut value: Value = serde_json::from_str(doc.shares[0].synced[id].base.expose()).unwrap();
        edit(&mut value["v"]);
        let text = value.to_string();
        let kept = merge(doc, "s", id, &text, Synced { version: 9, ..Synced::default() }).unwrap();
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
    fn lost_rights_undo_what_was_not_sent() {
        let mut d = doc(Role::Editor);
        change(&mut d, |d| d.nodes.push(node("a", Some("s")))).unwrap();
        sent(&mut d);
        change(&mut d, |d| {
            d.nodes[1].host = "changed".into();
            d.nodes.push(node("b", Some("s")));
        })
        .unwrap();
        let share = d.shares[0].clone();
        revert(&mut d, &share).unwrap();
        assert!(ids(&d).is_empty() && find(&d, "a").host == "a.lan" && d.nodes.len() == 2);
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
}
