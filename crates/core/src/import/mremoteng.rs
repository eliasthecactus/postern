//! mRemoteNG `confCons.xml`, including encrypted passwords and fully encrypted files.

use std::cell::Cell;

use aes_gcm::{
    AesGcm, KeyInit,
    aead::{Aead, Payload, consts::U16},
    aes::Aes256,
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use pbkdf2::pbkdf2_hmac;
use sha1::Sha1;

use super::{Imported, needs_password, xml, xml::Element};
use crate::{
    error::{Error, Result},
    model::*,
};

/// What mRemoteNG uses when no password is set.
const DEFAULT_PASSWORD: &str = "mR3m";

/// mRemoteNG itself offers up to 50'000 rounds. The limits keep a hostile file from blocking the app for hours.
const MAX_ITERATIONS: u32 = 1_000_000;
const MAX_WORK: u64 = 300_000_000;

struct Cipher<'a> {
    password: &'a str,
    iterations: u32,
    /// Rounds left for the whole file. Every password has its own salt, so each one costs the full number.
    budget: Cell<u64>,
}

impl Cipher<'_> {
    /// Layout: 16 bytes salt, 16 bytes nonce, ciphertext, 16 bytes tag. The salt is also the AAD.
    fn decrypt(&self, text: &str) -> Option<String> {
        let raw = B64.decode(text.trim()).ok().filter(|r| r.len() >= 48)?;
        self.budget.set(self.budget.get().checked_sub(self.iterations.into())?);
        let (salt, rest) = raw.split_at(16);
        let (nonce, data) = rest.split_at(16);
        let mut key = [0u8; 32];
        pbkdf2_hmac::<Sha1>(self.password.as_bytes(), salt, self.iterations, &mut key);
        let nonce: [u8; 16] = nonce.try_into().ok()?;
        let plain =
            AesGcm::<Aes256, U16>::new(&key.into()).decrypt(&nonce.into(), Payload { msg: data, aad: salt }).ok()?;
        String::from_utf8(plain).ok()
    }
}

pub fn read(root: &Element, password: Option<&str>) -> Result<Imported> {
    let engine = (root.attr("EncryptionEngine"), root.attr("BlockCipherMode"));
    if !matches!(engine, ("AES" | "", "GCM" | "")) {
        return Err(Error::Import(format!(
            "The file is encrypted with {}-{}. Switch mRemoteNG to AES-GCM under Options, Security, and save again.",
            engine.0, engine.1
        )));
    }
    let iterations = root.attr("KdfIterations").parse().unwrap_or(1000).max(1);
    if iterations > MAX_ITERATIONS {
        return Err(Error::Import(format!(
            "The file asks for {iterations} rounds per password, which is not plausible."
        )));
    }
    let cipher = Cipher { password: password.unwrap_or(DEFAULT_PASSWORD), iterations, budget: Cell::new(MAX_WORK) };
    // "Protected" holds a known text, which tells whether the password is right.
    let protected = root.attr("Protected");
    if !protected.is_empty() && cipher.decrypt(protected).is_none() {
        return Err(if password.is_some() { Error::WrongPassword } else { needs_password() });
    }
    let mut out = Imported::new("mRemoteNG");
    if root.attr("FullFileEncryption").eq_ignore_ascii_case("true") {
        let inner = cipher.decrypt(&root.text).ok_or_else(needs_password)?;
        let wrapped = xml::parse(&format!("<Nodes>{inner}</Nodes>"))?;
        walk(&wrapped, None, &cipher, &mut out);
    } else {
        walk(root, None, &cipher, &mut out);
    }
    link_tunnels(&mut out);
    if cipher.budget.get() < iterations.into() {
        return Err(Error::Import("Decrypting this file would take too long.".into()));
    }
    Ok(out)
}

fn walk(element: &Element, parent: Option<&str>, cipher: &Cipher<'_>, out: &mut Imported) {
    for item in element.children.iter().filter(|c| c.name == "Node") {
        let is_folder = item.attr("Type") == "Container";
        let mut node = Node {
            id: new_id(),
            parent: parent.map(str::to_owned),
            kind: if is_folder { NodeKind::Folder } else { NodeKind::Connection },
            name: item.attr("Name").to_owned(),
            notes: item.attr("Descr").to_owned(),
            host: item.attr("Hostname").trim().to_owned(),
            port: item.attr("Port").parse().ok(),
            mac: item.attr("MacAddress").to_owned(),
            auth: auth(item, cipher, out),
            ..Node::default()
        };
        if !is_folder {
            node.protocol = match item.attr("Protocol") {
                "RDP" => Protocol::Rdp,
                "SSH1" | "SSH2" => Protocol::Ssh,
                "VNC" | "ARD" => Protocol::Vnc,
                "Telnet" | "Rlogin" | "RAW" => Protocol::Telnet,
                "HTTP" | "HTTPS" => Protocol::Web,
                other => {
                    out.note(format!("{}: the {other} protocol is not supported and was skipped.", node.name));
                    continue;
                }
            };
        }
        if node.protocol == Protocol::Web {
            let scheme = item.attr("Protocol").to_lowercase();
            let has_scheme = node.host.contains("://");
            let port = node.port.filter(|p| !matches!(p, 80 | 443)).map(|p| format!(":{p}")).unwrap_or_default();
            node.web.url = if has_scheme { node.host.clone() } else { format!("{scheme}://{}{port}", node.host) };
        }
        if item.attr("RDGatewayUsageMethod") != "Never" {
            node.rdp.gateway.host = item.attr("RDGatewayHostname").to_owned();
            node.rdp.gateway.prefer_direct = item.attr("RDGatewayUsageMethod") == "Detect";
        }
        node.rdp.admin_session = item.attr("ConnectToConsole").eq_ignore_ascii_case("true");
        // Resolved by name once every node is known.
        let tunnel = item.attr("SSHTunnelConnectionName");
        if !tunnel.is_empty() {
            node.via = Via::Ssh { connection_id: tunnel.to_owned() };
        }
        let id = node.id.clone();
        out.nodes.push(node);
        walk(item, Some(&id), cipher, out);
    }
}

fn auth(item: &Element, cipher: &Cipher<'_>, out: &mut Imported) -> Auth {
    let inherits = |field: &str| item.attr(&format!("Inherit{field}")).eq_ignore_ascii_case("true");
    if inherits("Username") && inherits("Password") {
        return Auth::Inherit;
    }
    let stored = item.attr("Password");
    let password = if stored.is_empty() { None } else { cipher.decrypt(stored) };
    if !stored.is_empty() && password.is_none() {
        out.note("Some passwords could not be decrypted and were left empty.");
    }
    let login = Login {
        username: item.attr("Username").to_owned(),
        domain: item.attr("Domain").to_owned(),
        password: password.unwrap_or_default().into(),
        ..Login::default()
    };
    if login.username.is_empty() && login.password.is_empty() {
        return if item.attr("Type") == "Container" { Auth::Inherit } else { Auth::None };
    }
    Auth::Inline { login }
}

fn link_tunnels(out: &mut Imported) {
    let ids: Vec<(String, String)> = out
        .nodes
        .iter()
        .filter(|n| n.protocol == Protocol::Ssh && n.kind == NodeKind::Connection)
        .map(|n| (n.name.clone(), n.id.clone()))
        .collect();
    let mut missing = Vec::new();
    for node in &mut out.nodes {
        if let Via::Ssh { connection_id } = &mut node.via {
            match ids.iter().find(|(name, _)| name == connection_id) {
                Some((_, id)) => connection_id.clone_from(id),
                None => {
                    missing.push(format!("{}: its SSH tunnel {connection_id:?} was not found.", node.name));
                    node.via = Via::Inherit;
                }
            }
        }
    }
    missing.into_iter().for_each(|m| out.note(m));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt(password: &str, plain: &str) -> String {
        let (salt, nonce) = ([3u8; 16], [5u8; 16]);
        let mut key = [0u8; 32];
        pbkdf2_hmac::<Sha1>(password.as_bytes(), &salt, 1000, &mut key);
        let data = AesGcm::<Aes256, U16>::new(&key.into())
            .encrypt(&nonce.into(), Payload { msg: plain.as_bytes(), aad: &salt })
            .unwrap();
        B64.encode([&salt[..], &nonce, &data].concat())
    }

    fn file(password: &str) -> String {
        let marker = encrypt(password, "ThisIsProtected");
        let secret = encrypt(password, "p&ss");
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" EncryptionEngine="AES" BlockCipherMode="GCM" KdfIterations="1000" FullFileEncryption="false" Protected="{marker}" ConfVersion="2.6">
  <Node Name="Servers &amp; more" Type="Container" Username="admin" Password="{secret}" Domain="CORP">
    <Node Name="dc1" Type="Connection" Hostname="dc1.corp" Protocol="RDP" Port="3389" InheritUsername="true" InheritPassword="true" RDGatewayUsageMethod="Always" RDGatewayHostname="gw.corp" SSHTunnelConnectionName="jump"/>
    <Node Name="jump" Type="Connection" Hostname="jump.corp" Protocol="SSH2" Port="2222" Username="ops" Password="{secret}"/>
    <Node Name="panel" Type="Connection" Hostname="panel.corp" Protocol="HTTPS" Port="8443"/>
    <Node Name="tool" Type="Connection" Hostname="x" Protocol="IntApp"/>
  </Node>
</mrng:Connections>"#
        )
    }

    #[test]
    fn reads_folders_inheritance_tunnels_and_passwords() {
        let out = super::super::parse(&file(DEFAULT_PASSWORD), "confcons.xml", "confCons", None).unwrap();
        let get = |name: &str| out.nodes.iter().find(|n| n.name == name).unwrap();
        let folder = get("Servers & more");
        assert!(
            matches!(&folder.auth, Auth::Inline { login } if login.password.expose() == "p&ss" && login.domain == "CORP")
        );
        let dc1 = get("dc1");
        assert!(matches!(dc1.auth, Auth::Inherit));
        assert_eq!(dc1.rdp.gateway.host, "gw.corp");
        assert!(matches!(&dc1.via, Via::Ssh { connection_id } if *connection_id == get("jump").id));
        assert_eq!(get("jump").port, Some(2222));
        assert_eq!(get("panel").web.url, "https://panel.corp:8443");
        assert!(out.notes.iter().any(|n| n.contains("IntApp")));
    }

    #[test]
    fn asks_for_a_custom_password() {
        let text = file("own password");
        let read = |password| super::super::parse(&text, "confcons.xml", "confCons", password);
        assert!(matches!(read(None), Err(Error::Import(m)) if m == "password-required"));
        assert!(matches!(read(Some("nope")), Err(Error::WrongPassword)));
        assert_eq!(read(Some("own password")).unwrap().nodes.len(), 4);
    }
}
