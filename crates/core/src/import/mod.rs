//! Reading other tools' files, and Postern's own export format.

mod formats;
mod mremoteng;
mod xml;

use std::{collections::HashMap, path::Path};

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
                    let folder = Node {
                        id: new_id(),
                        parent,
                        kind: NodeKind::Folder,
                        name: name.to_owned(),
                        ..Node::default()
                    };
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
        let secrets = |v: &Value| v.to_string().matches(r#""$secret":""#).count() - v.to_string().matches(r#""$secret":"""#).count();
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
            match &mut node.auth {
                Auth::Saved { credential_id } => map(credential_id),
                Auth::Pam { secret } => map_pam(secret),
                _ => {}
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
        for mut credential in self.credentials {
            map(&mut credential.id);
            if let CredentialSource::Pam { secret } = &mut credential.source {
                map_pam(secret);
            }
            credential.updated_at = now();
            doc.credentials.push(credential);
        }
        for mut provider in self.providers {
            map(&mut provider.id);
            provider.updated_at = now();
            doc.providers.push(provider);
        }
        for snippet in self.snippets {
            doc.snippets.push(Snippet { id: new_id(), updated_at: now(), ..snippet });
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
        String::from_utf16_lossy(&raw[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>())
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
    Ok(imported)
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
    let shared = Document { known_hosts: Vec::new(), history: Vec::new(), ..doc.clone() };
    let mut file =
        ExportFile { format: "postern-export".into(), version: 1, kdf: None, payload: None, document: None };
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
