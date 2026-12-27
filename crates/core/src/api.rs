//! The one entry point the UI calls: a method name and JSON parameters.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use futures_util::{StreamExt, stream};
use russh::keys::{Algorithm, HashAlg, PrivateKey, ssh_key::LineEnding};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{
    error::{Error, Result},
    import,
    model::*,
    net,
    pam::Wish,
    secret::{self, Secret},
    session::{
        Input, cert,
        files::{self, Conflict, Job, Side},
        forward, run, serial,
    },
    state::{Core, Resolved},
    totp::Totp,
};

struct Params(Value);

impl Params {
    fn get<T: DeserializeOwned>(&self, key: &str) -> Result<T> {
        serde_json::from_value(self.0[key].clone())
            .map_err(|_| Error::Invalid(format!("The parameter {key:?} is missing or malformed.")))
    }
    fn text(&self, key: &str) -> Result<String> {
        self.get(key)
    }
}

impl Core {
    pub async fn call(self: &Arc<Self>, method: &str, params: Value) -> Result<Value> {
        let p = Params(params);
        let done = Ok(Value::Null);
        match method {
            "prompt.reply" => {
                self.prompter.reply(&p.text("id")?, p.get("answer")?);
                done
            }
            "session.close" => {
                self.close_session(&p.text("id")?);
                done
            }
            "session.resize" => {
                let input = Input::Resize { cols: p.get("cols")?, rows: p.get("rows")? };
                self.session(&p.text("id")?)?.send(input).await?;
                done
            }
            "session.record" => {
                self.require_unlocked()?;
                self.session(&p.text("id")?)?.record(self, p.get("on")?)?;
                done
            }
            // Reading a pile of files takes a moment.
            method if method.starts_with("recording.") => {
                self.require_unlocked()?;
                let (core, method, params) = (self.clone(), method.to_owned(), p.0.clone());
                let work = move || core.recording_call(&method, &params);
                tokio::task::spawn_blocking(work).await.map_err(|e| Error::Internal(e.to_string()))?
            }
            "session.ack" => {
                if let Ok(session) = self.session(&p.text("id")?) {
                    session.flow.ack(p.get("bytes")?);
                }
                done
            }
            "session.typePassword" => {
                self.require_unlocked()?;
                self.type_password(&p.text("id")?, p.0["enter"] == true).await?;
                done
            }
            "session.input" => {
                self.require_unlocked()?;
                self.session(&p.text("id")?)?.send(Input::Json(p.0["events"].clone())).await?;
                done
            }
            "forward.start" => {
                self.require_unlocked()?;
                let session = self.session(&p.text("id")?)?;
                forward::start(&session, &p.get::<Forward>("forward")?).await;
                done
            }
            "node.copy" => self.copy_login(&p.text("id")?, &p.text("field")?).await,
            "launch" => {
                let node = self.node(&p.text("id")?)?;
                self.launch(&node).await?;
                done
            }
            "provider.test" => Ok(self.pam_client(&p.text("id")?)?.test(&self.prompter).await?.into()),
            "provider.search" => {
                let client = self.pam_client(&p.text("id")?)?;
                if p.0["quiet"] == true && !client.is_ready().await {
                    return done;
                }
                Ok(json!(client.search(&p.text("query")?, &self.prompter).await?))
            }
            "provider.folders" => Ok(json!(self.pam_client(&p.text("id")?)?.folders(&self.prompter).await?)),
            "provider.secrets" => {
                let client = self.pam_client(&p.text("id")?)?;
                Ok(json!(client.secrets_in(&p.text("folder")?, &self.prompter).await?))
            }
            "provider.launch" => {
                let wish = Wish {
                    protocol: p.get("protocol")?,
                    files: p.0["files"] == true,
                    proxy: p.0["proxy"] == true,
                    host: p.get::<Option<String>>("host")?.unwrap_or_default(),
                    save: p.0["save"] == true,
                };
                let client = self.pam_client(&p.text("id")?)?;
                let (node, files) = client.launch(&p.text("secret")?, &wish, &self.prompter).await?;
                Ok(json!({ "node": node, "files": files }))
            }
            "provider.copy" => {
                let (client, field) = (self.pam_client(&p.text("id")?)?, p.text("field")?);
                let mut resolved = Resolved::default();
                if field == "username" {
                    resolved.login.username = client.account(&p.text("secret")?, &self.prompter).await?;
                } else {
                    resolved = client.fetch(&p.text("secret")?, &self.prompter, None).await?;
                }
                self.copy_field(resolved, &field)
            }
            "website.open" => Ok(json!(self.website_link(&p.text("link")?).await?)),
            "net.probe" => self.probe(p.get("ids")?).await,
            "net.wake" => {
                net::wake_on_lan(&self.node(&p.text("id")?)?.mac).await?;
                done
            }
            "key.install" => self.install_key(&p.text("sessionId")?, &p.text("credentialId")?).await,
            "snippet.run" => {
                self.require_unlocked()?;
                let answers = p.get::<Option<HashMap<String, String>>>("answers")?.unwrap_or_default();
                let seconds = p.get::<Option<u64>>("seconds")?.unwrap_or(60);
                Ok(self.run_on_many(p.get("ids")?, p.text("body")?, answers, seconds)?.into())
            }
            "snippet.stop" => {
                self.stop_transfer(&p.text("id")?);
                done
            }
            method if method.starts_with("share.") => self.share_call(method, &p.0).await,
            method if method.starts_with("platform.") => self.platform_call(method, &p.text("id")?, &p.0).await,
            method if method.starts_with("files.") => self.files_call(method, &p).await,
            _ => {
                // Key derivation, disk writes and the keychain block, so they leave the async threads.
                let (core, method) = (self.clone(), method.to_owned());
                tokio::task::spawn_blocking(move || core.call_blocking(&method, &p))
                    .await
                    .map_err(|e| Error::Internal(e.to_string()))?
            }
        }
    }

    fn require_unlocked(&self) -> Result<()> {
        if self.is_unlocked() { Ok(()) } else { Err(Error::Locked) }
    }

    fn call_blocking(self: &Arc<Self>, method: &str, p: &Params) -> Result<Value> {
        let done = Ok(Value::Null);
        match method {
            "app.status" => Ok(self.status()),
            "app.activity" => {
                self.touch();
                done
            }
            "app.invocations" => Ok(serde_json::to_value(self.take_invocations())?),
            "settings.get" => Ok(serde_json::to_value(self.settings())?),
            "settings.set" => {
                let patch: serde_json::Map<String, Value> = p.get("patch")?;
                // The rest of the settings is managed by the engine and not open to the UI.
                let open = [
                    "autoLockMinutes",
                    "lockWithComputer",
                    "clipboardClearSeconds",
                    "logDir",
                    "logsReadable",
                    "editor",
                    "ui",
                ];
                let mut current = serde_json::to_value(self.settings())?;
                for (key, value) in patch.into_iter().filter(|(k, _)| open.contains(&k.as_str())) {
                    current[key] = value;
                }
                let next = serde_json::from_value(current)?;
                Ok(serde_json::to_value(self.update_settings(|s| *s = next)?)?)
            }

            "vault.create" => {
                let password = Secret::new(p.text("password")?);
                self.create_vault(p.get("path")?, &p.text("name")?, password.expose())?;
                self.follow_shares();
                done
            }
            "vault.unlock" => {
                self.unlock(Secret::new(p.text("password")?).expose())?;
                self.follow_shares();
                done
            }
            "vault.unlockDevice" => {
                self.unlock_with_device()?;
                self.follow_shares();
                done
            }
            "vault.unlockBiometry" => {
                self.unlock_with_biometry()?;
                self.follow_shares();
                done
            }
            "vault.temporary" => {
                self.open_temporary()?;
                done
            }
            "vault.keep" => {
                let password = Secret::new(p.text("password")?);
                self.keep_vault(p.get("path")?, &p.text("name")?, password.expose())?;
                done
            }
            "vault.lock" => {
                self.lock();
                done
            }
            "vault.select" => {
                self.select_vault(p.get("path")?)?;
                done
            }
            "vault.changePassword" => {
                let (current, new) = (Secret::new(p.text("current")?), Secret::new(p.text("new")?));
                self.change_password(current.expose(), new.expose())?;
                done
            }
            "vault.quickUnlock" => {
                self.set_quick_unlock(&p.text("how")?)?;
                done
            }
            "vault.snapshot" => self.snapshot(),
            "vault.info" => self.with_vault(|v| Ok(json!({ "path": v.path(), "backups": v.backup_dir() }))),

            "item.save" => self.save_item(&p.text("collection")?, p.get("item")?),
            "item.delete" => Ok(json!(self.delete_items(&p.text("collection")?, &p.get::<Vec<String>>("ids")?)?)),
            "node.move" => {
                self.move_nodes(&p.get::<Vec<String>>("ids")?, p.get("parent")?, p.get("order")?)?;
                done
            }
            "node.duplicate" => self.duplicate(&p.text("id")?),
            "node.paste" => Ok(json!(self.paste_nodes(&p.get::<Vec<String>>("ids")?, p.get("parent")?)?)),
            "item.saveAll" => {
                self.save_nodes(p.get("items")?)?;
                done
            }
            "trash.restore" => Ok(json!(self.restore_trash(&p.text("id")?)?)),
            "trash.empty" => {
                self.empty_trash(true)?;
                done
            }
            "trash.delete" => {
                let id = p.text("id")?;
                self.mutate(|doc| {
                    doc.trash.retain(|t| t.id != id);
                    Ok(())
                })?;
                done
            }
            "snippet.fill" => {
                let session = self.session(&p.text("session")?)?;
                let answers = p.get::<Option<HashMap<String, String>>>("answers")?.unwrap_or_default();
                let user = (&*p.text("username")?, &*self.domain_of(&session.node));
                Ok(run::fill(&p.text("body")?, &session.node, user, &answers)?.into())
            }
            "history.clear" => {
                self.clear_history()?;
                done
            }
            "tabs.save" => {
                self.save_tabs(p.0["tabs"].clone())?;
                done
            }
            "tabs.load" => self.saved_tabs(),
            "backup.list" => Ok(serde_json::to_value(self.with_vault(|v| Ok(v.backups()))?)?),
            "backup.look" => {
                let password = p.get::<Option<String>>("password")?.map(Secret::new);
                self.look_at_backup(p.get("stamp")?, password.as_ref().map(Secret::expose))
            }
            "backup.restore" => {
                let password = p.get::<Option<String>>("password")?.map(Secret::new);
                let password = password.as_ref().map(Secret::expose);
                Ok(self.restore_backup(p.get("stamp")?, password, p.0["all"] == true)?.into())
            }

            // `share` asks for text to hand to a server unprompted, so a password copied from the vault is held back.
            "clipboard.read" if p.0["share"] == true => Ok(self.clipboard.read_to_share().into()),
            "clipboard.read" => Ok(self.clipboard.read().into()),
            // Files that were copied on this computer, to paste them on a server.
            "clipboard.files" => {
                self.require_unlocked()?;
                Ok(json!(self.clipboard.read_files()))
            }
            // Files that were copied on a remote desktop.
            "clipboard.fetch" => {
                self.require_unlocked()?;
                Ok(self.fetch_copied(&self.session(&p.text("id")?)?, p.get("folder")?)?.into())
            }
            "clipboard.write" => {
                self.clipboard.write(&p.text("text")?)?;
                done
            }
            "secret.reveal" => Ok(self.secret_at(p)?.expose().into()),
            "secret.copy" => Ok(json!({ "clearsIn": self.copy_secret(&self.secret_at(p)?)? })),
            "secret.totp" => {
                let totp = Totp::parse(self.secret_at(p)?.expose())?;
                Ok(json!({ "code": totp.now(), "secondsLeft": totp.seconds_left() }))
            }
            "key.generate" => self.generate_key(&p.text("name")?, &p.text("username")?, &p.text("algorithm")?),
            "key.read" => {
                let path = p.get::<PathBuf>("path")?;
                Ok(json!({ "key": import::read_key(&path)?, "certificate": import::read_certificate(&path) }))
            }
            "key.certificate" => cert::describe(&p.text("text")?),
            "host.trust" => {
                self.trust_authority(&p.text("hosts")?, &p.text("key")?)?;
                done
            }
            "key.public" => Ok(self.public_key(&p.text("credentialId")?)?.into()),
            "serial.ports" => serial::ports(),

            "import.read" => {
                let path: PathBuf = p.get("path")?;
                let password: Option<String> = p.get("password")?;
                let imported = import::read_file(&path, password.as_deref())?;
                let (token, preview) = (new_id(), imported.preview());
                let mut pending = self.imports.lock().unwrap();
                pending.clear();
                pending.insert(token.clone(), imported);
                Ok(json!({ "token": token, "preview": preview }))
            }
            "import.apply" => {
                let imported = self.imports.lock().unwrap().remove(&p.text("token")?);
                let imported = imported.ok_or_else(|| Error::NotFound("The import".into()))?;
                let parent: Option<String> = p.get("parent")?;
                Ok(self.mutate(|doc| Ok(imported.apply(doc, parent)))?.into())
            }
            "export.write" => {
                let (path, password): (PathBuf, Option<String>) = (p.get("path")?, p.get("password")?);
                let data = self.read(|doc| import::export(doc, password.as_deref()))?;
                crate::vault::write_atomic(&path, &data)?;
                done
            }
            _ => Err(Error::Invalid(format!("Unknown method {method:?}."))),
        }
    }

    // Stored items

    fn save_item(&self, collection: &str, mut item: Value) -> Result<Value> {
        if item["id"].as_str().is_none_or(str::is_empty) {
            item["id"] = new_id().into();
        }
        item["updatedAt"] = now().into();
        let id = item["id"].as_str().unwrap().to_owned();
        self.mutate(|doc| {
            macro_rules! put {
                ($list:expr) => {{
                    let position = $list.iter().position(|x| x.id == id);
                    let stored = position.map(|i| serde_json::to_value(&$list[i])).transpose()?;
                    secret::restore(&mut item, stored.as_ref());
                    let mut next = serde_json::from_value(item)?;
                    // Two saves within one second must still look different to the connection cache.
                    if let Some(i) = position {
                        bump(&mut next, $list[i].updated_at);
                        $list[i] = next;
                    } else {
                        $list.push(next);
                    }
                }};
            }
            trait Stamped {
                fn stamp(&mut self) -> &mut i64;
            }
            macro_rules! stamped { ($($t:ty)*) => { $(impl Stamped for $t { fn stamp(&mut self) -> &mut i64 { &mut self.updated_at } })* } }
            stamped!(Node Credential Provider Snippet Workspace);
            fn bump(item: &mut impl Stamped, before: i64) {
                let stamp = item.stamp();
                *stamp = (*stamp).max(before + 1);
            }
            match collection {
                "nodes" => {
                    check_parent(doc, &id, item["parent"].as_str())?;
                    put!(doc.nodes);
                }
                "credentials" => put!(doc.credentials),
                "providers" => put!(doc.providers),
                "snippets" => put!(doc.snippets),
                "workspaces" => put!(doc.workspaces),
                _ => return Err(Error::invalid("Unknown collection.")),
            }
            Ok(())
        })?;
        Ok(id.into())
    }

    /// Saves many entries as one change. Either all of them are changed or none.
    fn save_nodes(&self, items: Vec<Value>) -> Result<()> {
        self.mutate(|doc| {
            for mut item in items {
                let id = item["id"].as_str().unwrap_or_default().to_owned();
                let at = doc.nodes.iter().position(|n| n.id == id);
                let at = at.ok_or_else(|| Error::NotFound("One of the connections".into()))?;
                check_parent(doc, &id, item["parent"].as_str())?;
                secret::restore(&mut item, Some(&serde_json::to_value(&doc.nodes[at])?));
                let mut next: Node = serde_json::from_value(item)?;
                next.updated_at = now().max(doc.nodes[at].updated_at + 1);
                doc.nodes[at] = next;
            }
            Ok(())
        })
    }

    /// Moves things to the trash and returns what they are called there. Pinned hosts are gone at once.
    fn delete_items(&self, collection: &str, ids: &[String]) -> Result<Option<String>> {
        self.mutate(|doc| {
            fn take<T: Clone>(list: &mut Vec<T>, gone: impl Fn(&T) -> bool) -> Vec<T> {
                let (out, kept) = std::mem::take(list).into_iter().partition(|x| gone(x));
                *list = kept;
                out
            }
            let mut trashed = Trashed { id: new_id(), at: now(), ..Trashed::default() };
            let mut gone: HashSet<String> = ids.iter().cloned().collect();
            match collection {
                "nodes" => {
                    // Folders take their contents with them.
                    loop {
                        let before = gone.len();
                        for node in &doc.nodes {
                            if node.parent.as_ref().is_some_and(|p| gone.contains(p)) {
                                gone.insert(node.id.clone());
                            }
                        }
                        if gone.len() == before {
                            break;
                        }
                    }
                    trashed.nodes = take(&mut doc.nodes, |x| gone.contains(&x.id));
                    let about = |subject: &str| gone.contains(subject.split('/').next().unwrap_or_default());
                    trashed.agreed =
                        doc.agreed.iter().filter(|(s, _)| about(s)).map(|(s, d)| (s.clone(), d.clone())).collect();
                }
                "credentials" => trashed.credentials = take(&mut doc.credentials, |x| gone.contains(&x.id)),
                "providers" => trashed.providers = take(&mut doc.providers, |x| gone.contains(&x.id)),
                "snippets" => trashed.snippets = take(&mut doc.snippets, |x| gone.contains(&x.id)),
                "workspaces" => trashed.workspaces = take(&mut doc.workspaces, |x| gone.contains(&x.id)),
                "knownHosts" => {
                    doc.known_hosts.retain(|x| !gone.contains(&x.id));
                    return Ok(None);
                }
                _ => return Err(Error::invalid("Unknown collection.")),
            }
            // What was empty needs no place in the trash.
            if trashed.summary()["count"] == 0 {
                return Ok(None);
            }
            let id = trashed.id.clone();
            doc.trash.push(trashed);
            Ok(Some(id))
        })
    }

    fn move_nodes(&self, ids: &[String], parent: Option<String>, order: f64) -> Result<()> {
        self.mutate(|doc| {
            for (index, id) in ids.iter().enumerate() {
                check_parent(doc, id, parent.as_deref())?;
                let node = doc.nodes.iter_mut().find(|n| &n.id == id);
                let node = node.ok_or_else(|| Error::NotFound("This connection".into()))?;
                node.parent.clone_from(&parent);
                node.order = order + index as f64 * 1e-6;
            }
            Ok(())
        })
    }

    fn duplicate(&self, id: &str) -> Result<Value> {
        let copy = Node { id: new_id(), updated_at: now(), ..self.node(id)? };
        // A console exists only on its platform. Anything else can be a connection of its own.
        let remote = copy.remote.clone().filter(|_| crate::agree::is_console(copy.protocol));
        if remote.is_some() {
            return Err(Error::invalid("This entry comes from a platform and exists once."));
        }
        let copy =
            Node { name: format!("{} copy", copy.name), order: copy.order + 1e-5, favorite: false, remote, ..copy };
        let new = copy.id.clone();
        self.mutate(|doc| {
            doc.nodes.push(copy);
            Ok(())
        })?;
        Ok(new.into())
    }

    /// Puts copies of entries into a folder, with everything that is inside of them, and returns their ids.
    fn paste_nodes(&self, ids: &[String], parent: Option<String>) -> Result<Vec<String>> {
        self.mutate(|doc| {
            let folders = |id: &str| doc.nodes.iter().any(|n| n.id == id && n.kind == NodeKind::Folder);
            if parent.as_deref().is_some_and(|id| !folders(id)) {
                return Err(Error::NotFound("The target folder".into()));
            }
            let mut picked: HashSet<&str> = ids.iter().map(String::as_str).collect();
            loop {
                let inside = |n: &&Node| n.parent.as_deref().is_some_and(|p| picked.contains(p));
                let more: Vec<&str> = doc.nodes.iter().filter(inside).map(|n| n.id.as_str()).collect();
                let before = picked.len();
                picked.extend(more);
                if picked.len() == before {
                    break;
                }
            }
            // A console exists only on its platform, and the machines of a platform come with its next refresh.
            let own = |n: &&Node| {
                let again = n.remote.as_ref().is_some_and(|r| picked.contains(r.platform_id.as_str()));
                picked.contains(n.id.as_str()) && !again && !crate::agree::is_console(n.protocol)
            };
            let from: Vec<Node> = doc.nodes.iter().filter(own).cloned().collect();
            if from.is_empty() {
                return Err(Error::invalid("There is nothing to paste. Consoles exist only on their platform."));
            }
            let new: HashMap<String, String> = from.iter().map(|n| (n.id.clone(), new_id())).collect();
            let taken: HashSet<&str> =
                doc.nodes.iter().filter(|n| n.parent == parent).map(|n| n.name.as_str()).collect();
            let last = doc.nodes.iter().filter(|n| n.parent == parent).map(|n| n.order).fold(0.0, f64::max);
            let (mut top, mut copies) = (Vec::new(), Vec::new());
            for old in &from {
                let mut copy = Node { id: new[&old.id].clone(), updated_at: now(), ..old.clone() };
                (copy.favorite, copy.remote) = (false, None);
                crate::share::relink(&mut copy, &new);
                if !old.parent.as_ref().is_some_and(|p| new.contains_key(p)) {
                    top.push(copy.id.clone());
                    copy.parent.clone_from(&parent);
                    copy.order = last + top.len() as f64;
                    if taken.contains(copy.name.as_str()) {
                        copy.name.push_str(" copy");
                    }
                }
                copies.push(copy);
            }
            doc.nodes.extend(copies);
            Ok(top)
        })
    }

    // Secrets

    fn secret_at(&self, p: &Params) -> Result<Secret> {
        let (collection, id, path) = (p.text("collection")?, p.text("id")?, p.text("path")?);
        self.read(|doc| {
            let item = match collection.as_str() {
                "nodes" => doc.nodes.iter().find(|x| x.id == id).map(serde_json::to_value),
                "credentials" => doc.credentials.iter().find(|x| x.id == id).map(serde_json::to_value),
                "providers" => doc.providers.iter().find(|x| x.id == id).map(serde_json::to_value),
                _ => None,
            };
            let item = item.transpose()?.ok_or_else(|| Error::NotFound("This item".into()))?;
            let value = path.split('.').fold(&item, |v, key| &v[key]);
            let secret = value[secret::MARKER].as_str().filter(|s| !s.is_empty());
            secret.map(Secret::from).ok_or_else(|| Error::NotFound("A stored secret".into()))
        })
    }

    fn copy_secret(&self, value: &Secret) -> Result<u32> {
        let seconds = self.settings().clipboard_clear_seconds;
        self.clipboard.write_secret(value.expose().to_owned().into(), seconds)?;
        Ok(seconds)
    }

    /// Copies part of the login a connection would use, wherever it is stored.
    async fn copy_login(self: &Arc<Self>, id: &str, field: &str) -> Result<Value> {
        let resolved = self.stored_login(&self.node(id)?, None).await?;
        self.copy_field(resolved, field)
    }

    fn copy_field(&self, resolved: Resolved, field: &str) -> Result<Value> {
        let login = resolved.login;
        let value = match field {
            "username" => {
                self.clipboard.write(&login.username)?;
                return Ok(json!({ "clearsIn": 0 }));
            }
            "password" => login.password,
            "totp" if login.totp.is_empty() => login.totp,
            "totp" => Secret::from(Totp::parse(login.totp.expose())?.now()),
            _ => return Err(Error::invalid("Unknown field.")),
        };
        if value.is_empty() {
            return Err(Error::NotFound(format!("A stored {}", if field == "totp" { "one-time code" } else { field })));
        }
        // Handing it back could change the password that is about to be used.
        if let Some(lease) = resolved.lease {
            lease.keep();
        }
        Ok(json!({ "clearsIn": self.copy_secret(&value)? }))
    }

    // SSH keys

    fn generate_key(&self, name: &str, username: &str, algorithm: &str) -> Result<Value> {
        let algorithm = match algorithm {
            "rsa" => Algorithm::Rsa { hash: Some(HashAlg::Sha512) },
            _ => Algorithm::Ed25519,
        };
        let failed = |e: russh::keys::ssh_key::Error| Error::Internal(format!("The key could not be created: {e}"));
        let mut key = PrivateKey::random(&mut russh::keys::key::safe_rng(), algorithm).map_err(failed)?;
        key.set_comment(name);
        let login = Login {
            username: username.to_owned(),
            private_key: Secret::new(key.to_openssh(LineEnding::LF).map_err(failed)?.as_str()),
            ..Login::default()
        };
        let credential = Credential {
            id: new_id(),
            name: name.to_owned(),
            source: CredentialSource::Login { login },
            updated_at: now(),
            ..Credential::default()
        };
        let id = credential.id.clone();
        self.mutate(|doc| {
            doc.credentials.push(credential);
            Ok(())
        })?;
        Ok(json!({ "id": id, "publicKey": key.public_key().to_openssh().map_err(failed)? }))
    }

    fn public_key(&self, credential: &str) -> Result<String> {
        let CredentialSource::Login { login } = self.credential_login(credential)? else {
            return Err(Error::invalid("This credential lives in an external vault."));
        };
        let text = login.private_key.some().ok_or_else(|| Error::NotFound("A private key".into()))?;
        let key = russh::keys::decode_secret_key(text, login.passphrase.some())
            .map_err(|e| Error::Auth(format!("The private key could not be read: {e}")))?;
        key.public_key().to_openssh().map_err(|e| Error::Internal(e.to_string()))
    }

    /// `ssh-copy-id` over a session that is already signed in.
    async fn install_key(&self, session: &str, credential: &str) -> Result<Value> {
        let public = self.public_key(credential)?;
        let session = self.session(session)?;
        let conn = session.ssh.get().ok_or_else(|| Error::Protocol("The session is not connected yet.".into()))?;
        let mut channel = conn.open_channel().await?;
        // The key travels on standard input, so nothing in it is ever parsed by the remote shell.
        channel.exec(true, "umask 077; mkdir -p ~/.ssh && cat >> ~/.ssh/authorized_keys").await?;
        channel.data_bytes(format!("{}\n", public.trim()).into_bytes()).await?;
        channel.eof().await?;
        let mut status = None;
        while let Some(message) = channel.wait().await {
            if let russh::ChannelMsg::ExitStatus { exit_status } = message {
                status = Some(exit_status);
            }
        }
        match status {
            Some(0) => Ok(public.into()),
            _ => Err(Error::Protocol("The server did not accept the key file.".into())),
        }
    }

    async fn probe(self: &Arc<Self>, ids: Vec<String>) -> Result<Value> {
        let mut targets = Vec::new();
        for id in ids {
            let node = self.node(&id)?;
            // Hosts behind a jump host cannot be judged from here.
            let direct = matches!(self.effective_via(&node)?, Via::Direct | Via::Inherit);
            if direct && !node.host.is_empty() && node.port_or_default() > 0 {
                targets.push((id, node.host.clone(), node.port_or_default()));
            }
        }
        let probes = targets
            .into_iter()
            .map(|(id, host, port)| async move { json!({ "id": id, "ms": net::probe(&host, port).await }) });
        Ok(stream::iter(probes).buffer_unordered(32).collect::<Vec<_>>().await.into())
    }

    /// A session, or this computer if there is no id.
    fn side(&self, id: Option<String>) -> Result<Side> {
        Ok(match id {
            None => Side::Here,
            Some(id) => Side::There(self.session(&id)?),
        })
    }

    async fn files_call(self: &Arc<Self>, method: &str, p: &Params) -> Result<Value> {
        self.require_unlocked()?;
        let done = Ok(Value::Null);
        match method {
            "files.copy" => {
                let job = Job {
                    from: self.side(p.get("from")?)?,
                    sources: p.get("sources")?,
                    to: self.side(p.get("to")?)?,
                    target: p.text("target")?,
                    conflict: p.get::<Option<Conflict>>("conflict")?.unwrap_or_default(),
                    cut: p.0["cut"] == true,
                };
                return Ok(self.copy_files(job).into());
            }
            "files.take" => {
                return Ok(json!(self.take_files(self.side(p.get("id")?)?, p.get("paths")?)?));
            }
            "files.compare" => {
                let (from, to) = (self.side(p.get("from")?)?, self.side(p.get("to")?)?);
                return self.compare_folders(&from, &p.text("source")?, &to, &p.text("target")?).await;
            }
            "files.sync" => {
                return Ok(self.sync_folders(&p.text("plan")?, p.0["delete"] == true, p.0["older"] == true)?.into());
            }
            "files.edit" => {
                self.edit_outside(self.session(&p.text("id")?)?, &p.text("path")?).await?;
                return done;
            }
            "files.stop" => {
                self.stop_transfer(&p.text("id")?);
                return done;
            }
            _ => {}
        }
        let side = self.side(p.get("id")?)?;
        match method {
            "files.list" => files::list(&side, &p.text("path")?).await,
            "files.mkdir" => files::make_dir(&side, &p.text("dir")?, &p.text("name")?).await.and(done),
            "files.rename" => files::rename(&side, &p.text("path")?, &p.text("name")?).await.and(done),
            "files.chmod" => files::set_mode(&side, &p.text("path")?, p.get("mode")?).await.and(done),
            "files.remove" => files::remove(&side, &p.get::<Vec<String>>("paths")?).await.and(done),
            "files.read" => files::read_text(&side, &p.text("path")?).await,
            "files.write" => files::write_text(&side, &p.text("path")?, &p.text("text")?, p.get("modified")?).await,
            _ => Err(Error::Invalid(format!("Unknown method {method:?}."))),
        }
    }
}

fn check_parent(doc: &Document, id: &str, parent: Option<&str>) -> Result<()> {
    let mut next = parent;
    let mut steps = 0;
    while let Some(current) = next {
        if current == id || steps > doc.nodes.len() {
            return Err(Error::invalid("A folder cannot be moved into itself."));
        }
        steps += 1;
        let folder = doc.nodes.iter().find(|n| n.id == current && n.kind == NodeKind::Folder);
        next = folder.ok_or_else(|| Error::NotFound("The target folder".into()))?.parent.as_deref();
    }
    Ok(())
}
