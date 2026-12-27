//! Reading other tools' files, and Postern's own export format.

mod formats;
mod mremoteng;
pub(crate) mod xml;

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    error::{Error, Result},
    model::*,
    secret,
    vault::crypto::{self, Kdf, Sealed},
};

const EXPORT_AAD: &[u8] = b"postern-export|1";
const MAX_SIZE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Imported {
    pub format: &'static str,
    pub nodes: Vec<Node>,
    pub credentials: Vec<Credential>,
    pub providers: Vec<Provider>,
    pub snippets: Vec<Snippet>,
    pub notes: Vec<String>,
}

impl Imported {
    fn new(format: &'static str) -> Self {
        Self { format, ..Self::default() }
    }

    fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    /// Finds or creates nested folders and returns the innermost one's id.
    fn folder(&mut self, path: impl IntoIterator<Item = impl AsRef<str>>) -> Option<String> {
        let mut parent = None;
        for name in path {
            let name = name.as_ref().trim();
            if name.is_empty() {
                continue;
            }
            let existing =
                self.nodes.iter().find(|n| n.kind == NodeKind::Folder && n.parent == parent && n.name == name);
            parent = Some(match existing {
                Some(folder) => folder.id.clone(),
                None => {
                    let folder =
                        Node { id: new_id(), parent, kind: NodeKind::Folder, name: name.to_owned(), ..Node::default() };
                    let id = folder.id.clone();
                    self.nodes.push(folder);
                    id
                }
            });
        }
        parent
    }

    pub fn preview(&self) -> Value {
        let mut protocols: HashMap<Protocol, usize> = HashMap::new();
        for node in self.nodes.iter().filter(|n| n.kind == NodeKind::Connection) {
            *protocols.entry(node.protocol).or_default() += 1;
        }
        let secrets = |v: &Value| {
            v.to_string().matches(r#""$secret":""#).count() - v.to_string().matches(r#""$secret":"""#).count()
        };
        json!({
            "format": self.format,
            "connections": protocols.values().sum::<usize>(),
            "folders": self.nodes.iter().filter(|n| n.kind == NodeKind::Folder).count(),
            "credentials": self.credentials.len(),
            "providers": self.providers.len(),
            "snippets": self.snippets.len(),
            "secrets": secrets(&json!([self.nodes, self.credentials, self.providers])),
            "protocols": protocols.iter().map(|(p, n)| json!({ "protocol": p, "count": n })).collect::<Vec<_>>(),
            "sample": self.nodes.iter().filter(|n| n.kind == NodeKind::Connection).take(8)
                .map(|n| json!({ "name": n.name, "protocol": n.protocol, "host": n.host })).collect::<Vec<_>>(),
            "notes": self.notes,
        })
    }

    /// Makes the content safe to add: the file may come from someone else.
    fn finish(mut self) -> Self {
        // An export names the ids of the vault it came from. A file that is sent back with other hosts under those
        // ids would otherwise get the saved logins that belong to them.
        let nodes: HashSet<String> = self.nodes.iter().map(|n| n.id.clone()).collect();
        let credentials: HashSet<String> = self.credentials.iter().map(|c| c.id.clone()).collect();
        let providers: HashSet<String> = self.providers.iter().map(|p| p.id.clone()).collect();
        let platforms: HashSet<String> =
            self.nodes.iter().filter(|n| n.platform.is_some()).map(|n| n.id.clone()).collect();
        let mut missing = 0;
        let mut orphans = 0;
        self.nodes.retain_mut(|node| {
            if node.remote.as_ref().is_none_or(|r| platforms.contains(&r.platform_id)) {
                return true;
            }
            // Without its platform a machine is a normal connection, and a console is nothing.
            node.remote = None;
            let console = crate::agree::is_console(node.protocol);
            orphans += usize::from(console);
            !console || node.kind == NodeKind::Folder
        });
        if orphans > 0 {
            self.note(format!("Consoles left out because their platform is not in the file: {orphans}"));
        }
        for node in &mut self.nodes {
            // These have a meaning only in the vault they were made in. A login in here would escape the check below.
            (node.share, node.own_auth) = (None, None);
            if let Some(platform) = &mut node.platform {
                platform.own_auth = None;
            }
            let unknown = |auth: &Auth| match auth {
                Auth::Saved { credential_id } => !credentials.contains(credential_id),
                Auth::Pam { secret } => !providers.contains(&secret.provider_id),
                _ => false,
            };
            if unknown(&node.auth) {
                node.auth = Auth::Prompt { username: String::new() };
                missing += 1;
            }
            if let Some(platform) = &mut node.platform {
                // Signing in there by itself would send a login to an address nobody has looked at yet.
                platform.auto_refresh = false;
                if unknown(&platform.auth) {
                    platform.auth = Auth::Prompt { username: String::new() };
                    missing += 1;
                }
                // This stays as it is. Without a server the program would run here, which is something else.
                missing += usize::from(platform.run_on.as_ref().is_some_and(|id| !nodes.contains(id)));
            }
            if matches!(&node.via, Via::Ssh { connection_id } if !nodes.contains(connection_id)) {
                node.via = Via::Inherit;
                missing += 1;
            }
            let gateway = &mut node.rdp.gateway.credential_id;
            if !gateway.is_empty() && !credentials.contains(gateway.as_str()) {
                gateway.clear();
                missing += 1;
            }
        }
        for credential in &mut self.credentials {
            if let CredentialSource::Pam { secret } = &mut credential.source
                && !providers.contains(&secret.provider_id)
            {
                secret.provider_id.clear();
                missing += 1;
            }
        }
        if missing > 0 {
            self.note(format!(
                "Logins and jump hosts that are not in the file, to be chosen after importing: {missing}"
            ));
        }

        // What will happen by itself later belongs in the preview.
        let count = |f: &dyn Fn(&Node) -> bool| self.nodes.iter().filter(|n| f(n)).count();
        let own_forwards = |n: &Node, f: &dyn Fn(&Forward) -> bool| n.ssh.forwards.iter().any(|x| x.auto_start && f(x));
        let open =
            |f: &Forward| !matches!(f.bind_host.as_str(), "" | "localhost" | "::1") && !f.bind_host.starts_with("127.");
        let found = [
            (count(&|n| !n.ssh.startup_command.trim().is_empty()), "run a command on the server after signing in"),
            (count(&|n| own_forwards(n, &|_| true)), "start SSH tunnels by themselves"),
            (count(&|n| own_forwards(n, &open)), "have tunnels that other computers can use"),
            (count(&|n| n.ssh.agent_forwarding), "let the server use your SSH agent"),
            (count(&|n| n.ssh.legacy_algorithms), "allow outdated encryption"),
            (
                count(&|n| !n.app.program.is_empty() || !n.local.shell.is_empty()),
                "start a program on this computer (you are asked before its first start)",
            ),
        ];
        let platforms = self.nodes.iter().filter_map(|n| n.platform.as_ref()).map(|p| p.url.clone());
        let addresses = self.providers.iter().map(|p| p.url.clone()).chain(platforms);
        let addresses: Vec<String> = addresses.filter(|u| !u.is_empty()).collect();
        for (n, what) in found.into_iter().filter(|(n, _)| *n > 0) {
            self.note(format!("Connections that {what}: {n}"));
        }
        if !addresses.is_empty() {
            self.note(format!("Logins are used at or requested from {}.", addresses.join(", ")));
        }
        self
    }

    /// Adds everything below `parent`, with fresh ids so nothing existing is touched.
    pub fn apply(self, doc: &mut Document, parent: Option<String>) -> usize {
        let mut ids: HashMap<String, String> = HashMap::new();
        for id in (self.nodes.iter().map(|n| &n.id))
            .chain(self.credentials.iter().map(|c| &c.id))
            .chain(self.providers.iter().map(|p| &p.id))
        {
            ids.insert(id.clone(), new_id());
        }
        let map = |id: &mut String| {
            if let Some(new) = ids.get(id.as_str()) {
                id.clone_from(new);
            }
        };
        let map_pam = |secret: &mut PamRef| map(&mut secret.provider_id);
        let count = self.nodes.iter().filter(|n| n.kind == NodeKind::Connection).count();
        for (index, mut node) in self.nodes.into_iter().enumerate() {
            map(&mut node.id);
            node.parent = match node.parent.take() {
                Some(mut id) if ids.contains_key(&id) => {
                    map(&mut id);
                    Some(id)
                }
                _ => parent.clone(),
            };
            let map_auth = |auth: &mut Auth| match auth {
                Auth::Saved { credential_id } => map(credential_id),
                Auth::Pam { secret } => map_pam(secret),
                _ => {}
            };
            map_auth(&mut node.auth);
            if let Some(platform) = &mut node.platform {
                map_auth(&mut platform.auth);
                platform.run_on.iter_mut().for_each(&map);
            }
            if let Some(remote) = &mut node.remote {
                map(&mut remote.platform_id);
            }
            if let Via::Ssh { connection_id } = &mut node.via {
                map(connection_id);
            }
            map(&mut node.rdp.gateway.credential_id);
            if node.order == 0.0 {
                node.order = index as f64 + 1.0;
            }
            node.updated_at = now();
            doc.nodes.push(node);
        }
        let share = parent.and_then(|p| doc.nodes.iter().find(|n| n.id == p)?.share.clone());
        for mut credential in self.credentials {
            credential.share.clone_from(&share);
            map(&mut credential.id);
            if let CredentialSource::Pam { secret } = &mut credential.source {
                map_pam(secret);
            }
            credential.updated_at = now();
            doc.credentials.push(credential);
        }
        for mut provider in self.providers {
            // Others get to know the system, but not the account that is used there.
            (provider.share, provider.own_login) = (share.clone(), share.is_some());
            map(&mut provider.id);
            provider.updated_at = now();
            doc.providers.push(provider);
        }
        for snippet in self.snippets {
            doc.snippets.push(Snippet { id: new_id(), updated_at: now(), share: share.clone(), ..snippet });
        }
        count
    }
}

pub fn read_file(path: &Path, password: Option<&str>) -> Result<Imported> {
    if std::fs::metadata(path)?.len() > MAX_SIZE {
        return Err(Error::Import("The file is larger than 64 MB.".into()));
    }
    let raw = std::fs::read(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    parse(&decode_text(&raw), &name, &stem, password)
}

/// Windows tools save UTF-16 with a byte order mark.
fn decode_text(raw: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&raw[2..].as_chunks().0.iter().map(|c| f(*c)).collect::<Vec<_>>())
    };
    match raw {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(raw).into_owned(),
    }
}

pub fn parse(text: &str, file_name: &str, stem: &str, password: Option<&str>) -> Result<Imported> {
    let head: String = text.trim_start().chars().take(4096).collect();
    let imported = if head.contains("postern-export") {
        own_format(text, password)?
    } else if head.starts_with('<') {
        let root = xml::parse(text)?;
        match root.name.as_str() {
            "Connections" => mremoteng::read(&root, password)?,
            "ArrayOfConnection" | "RDMExport" => formats::rdm_xml(&root),
            _ => formats::royal_xml(&root)?,
        }
    } else if head.starts_with(['{', '[']) {
        formats::json(text)?
    } else if file_name.ends_with(".reg") || head.contains("SimonTatham") {
        formats::putty(text)
    } else if file_name.ends_with(".rdp") || head.contains("full address:s:") {
        formats::rdp(text, stem)
    } else if file_name.ends_with(".csv") {
        formats::csv(text)?
    } else if head.lines().any(|l| l.trim_start().to_lowercase().starts_with("host ")) {
        formats::ssh_config(text, dirs::home_dir().as_deref())
    } else {
        return Err(Error::Import(
            "This file is not recognised. Supported: mRemoteNG, Royal TS, Remote Desktop Manager, PuTTY, OpenSSH config, .rdp, CSV and Postern exports.".into(),
        ));
    };
    if imported.nodes.is_empty() && imported.credentials.is_empty() && imported.snippets.is_empty() {
        return Err(Error::Import("The file was read, but it contains no connections.".into()));
    }
    Ok(imported.finish())
}

/// Reads a private key file. The path may come from an imported config, so it must be a small, ordinary file: a
/// pipe would block, and on Windows a network path would sign in to a foreign server.
pub fn read_key(path: &Path) -> Result<String> {
    let text = path.to_string_lossy();
    if text.starts_with("\\\\") || text.starts_with("//") {
        return Err(Error::invalid("Keys are not read from network paths. Copy the file first."));
    }
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return Err(Error::invalid("That is not a private key."));
    }
    let key = std::fs::read_to_string(path).map_err(|_| Error::invalid("That is not a private key."))?;
    if !key.contains("PRIVATE KEY") && !key.starts_with("PuTTY-User-Key-File") {
        return Err(Error::invalid("That is not a private key."));
    }
    Ok(key)
}

/// The certificate that OpenSSH keeps next to a private key: `id_ed25519-cert.pub` for `id_ed25519`.
pub fn read_certificate(key: &Path) -> Option<String> {
    let mut name = key.file_name()?.to_owned();
    name.push("-cert.pub");
    let path = key.with_file_name(name);
    let small = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024);
    let text = small.then(|| std::fs::read_to_string(&path).ok()).flatten()?;
    crate::session::cert::parse(&text).ok().map(|_| text.trim().to_owned())
}

#[derive(Serialize, Deserialize)]
struct ExportFile {
    format: String,
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    kdf: Option<Kdf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<Sealed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    document: Option<Value>,
}

/// With a password the export is encrypted and complete. Without one, secrets are left out.
pub fn export(doc: &Document, password: Option<&str>) -> Result<Vec<u8>> {
    // Membership in a shared vault stays here. Its entries go along like all others.
    let mut shared =
        Document { known_hosts: Vec::new(), history: Vec::new(), agreed: Default::default(), ..doc.clone() };
    for id in doc.shares.iter().map(|s| &s.id) {
        crate::share::detach(&mut shared, id, true);
    }
    let mut file = ExportFile { format: "postern-export".into(), version: 1, kdf: None, payload: None, document: None };
    if let Some(password) = password {
        if password.chars().count() < crate::vault::MIN_PASSWORD {
            return Err(Error::invalid(format!("Use at least {} characters.", crate::vault::MIN_PASSWORD)));
        }
        let kdf = Kdf::generate()?;
        let plain = zeroize::Zeroizing::new(serde_json::to_vec(&shared)?);
        file.payload = Some(crypto::seal(&kdf.derive(password)?, &plain, EXPORT_AAD)?);
        file.kdf = Some(kdf);
    } else {
        let mut value = serde_json::to_value(&shared)?;
        secret::redact(&mut value);
        secret::restore(&mut value, None);
        file.document = Some(value);
    }
    Ok(serde_json::to_vec_pretty(&file)?)
}

fn own_format(text: &str, password: Option<&str>) -> Result<Imported> {
    let file: ExportFile = serde_json::from_str(text)?;
    let doc: Document = match (file.kdf, file.payload, file.document) {
        (Some(kdf), Some(payload), _) => {
            let password = password.ok_or_else(needs_password)?;
            let plain = crypto::open(&kdf.derive(password)?, &payload, EXPORT_AAD)?.ok_or(Error::WrongPassword)?;
            serde_json::from_slice(&plain)?
        }
        (_, _, Some(document)) => serde_json::from_value(document)?,
        _ => return Err(Error::Import("The export file is incomplete.".into())),
    };
    let mut out = Imported::new("Postern");
    (out.nodes, out.credentials) = (doc.nodes, doc.credentials);
    (out.providers, out.snippets) = (doc.providers, doc.snippets);
    Ok(out)
}

/// The UI reacts to this wording's code by asking for a password and trying again.
fn needs_password() -> Error {
    Error::Import("password-required".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::Secret;

    fn sample() -> Document {
        let login = Login { username: "root".into(), password: Secret::new("tops3cret"), ..Login::default() };
        let credential = Credential {
            id: "c1".into(),
            name: "Root".into(),
            source: CredentialSource::Login { login },
            ..Credential::default()
        };
        let folder = Node { id: "f1".into(), kind: NodeKind::Folder, name: "Prod".into(), ..Node::default() };
        let node = Node {
            id: "n1".into(),
            parent: Some("f1".into()),
            name: "db".into(),
            host: "db.lan".into(),
            auth: Auth::Saved { credential_id: "c1".into() },
            ..Node::default()
        };
        Document { nodes: vec![folder, node], credentials: vec![credential], ..Document::default() }
    }

    #[test]
    fn plain_export_has_no_secrets() {
        let raw = String::from_utf8(export(&sample(), None).unwrap()).unwrap();
        assert!(!raw.contains("tops3cret"));
        let back = parse(&raw, "x.json", "x", None).unwrap();
        assert_eq!(back.preview()["secrets"], 0);
        assert_eq!(back.preview()["connections"], 1);
    }

    #[test]
    fn platforms_keep_their_machines_and_wait_for_the_first_refresh() {
        let saved = || Auth::Saved { credential_id: "c1".into() };
        let platform = Platform { url: "https://pve".into(), auth: saved(), auto_refresh: true, ..Platform::default() };
        let machine = |id: &str, platform: &str, protocol| Node {
            id: id.into(),
            name: id.into(),
            protocol,
            remote: Some(Remote { platform_id: platform.into(), ..Remote::default() }),
            ..Node::default()
        };
        let mut doc = sample();
        doc.nodes[0].platform = Some(platform);
        doc.nodes.push(machine("here", "f1", Protocol::Proxmox));
        doc.nodes.push(machine("console", "elsewhere", Protocol::Proxmox));
        doc.nodes.push(machine("server", "elsewhere", Protocol::Ssh));
        let raw = String::from_utf8(export(&doc, None).unwrap()).unwrap();
        let imported = parse(&raw, "x.json", "x", None).unwrap();
        assert!(imported.preview()["notes"].to_string().contains("https://pve"));

        let mut doc = Document::default();
        imported.apply(&mut doc, None);
        let find = |name: &str| doc.nodes.iter().find(|n| n.name == name);
        let folder = find("Prod").unwrap();
        let platform = folder.platform.as_ref().unwrap();
        assert!(!platform.auto_refresh, "an imported file must not send a login anywhere by itself");
        assert!(matches!(&platform.auth, Auth::Saved { credential_id } if *credential_id == doc.credentials[0].id));
        assert_eq!(find("here").unwrap().remote.as_ref().unwrap().platform_id, folder.id);
        assert!(find("console").is_none(), "a console without its platform is nothing");
        assert!(find("server").unwrap().remote.is_none());
    }

    #[test]
    fn encrypted_export_round_trips_with_new_ids() {
        let raw = String::from_utf8(export(&sample(), Some("a long password")).unwrap()).unwrap();
        assert!(!raw.contains("tops3cret") && !raw.contains("db.lan"));
        assert!(matches!(parse(&raw, "x", "x", None), Err(Error::Import(m)) if m == "password-required"));
        assert!(matches!(parse(&raw, "x", "x", Some("wrong password")), Err(Error::WrongPassword)));
        let imported = parse(&raw, "x", "x", Some("a long password")).unwrap();
        assert_eq!(imported.preview()["secrets"], 1);
        let mut doc = sample();
        assert_eq!(imported.apply(&mut doc, None), 1);
        let copy = doc.nodes.iter().filter(|n| n.name == "db").nth(1).unwrap();
        assert_ne!(copy.id, "n1");
        let Auth::Saved { credential_id } = &copy.auth else { panic!() };
        assert_eq!(credential_id, &doc.credentials[1].id);
        assert_eq!(copy.parent.as_ref(), Some(&doc.nodes[2].id));
    }
}
