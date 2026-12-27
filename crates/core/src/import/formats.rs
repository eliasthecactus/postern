//! Royal TS, Remote Desktop Manager, PuTTY, OpenSSH, .rdp and CSV.

use std::{collections::HashMap, path::Path};

use serde_json::Value;

use super::{Imported, xml::Element};
use crate::{
    error::{Error, Result},
    model::*,
    secret::Secret,
};

fn login(username: &str, domain: &str, password: &str) -> Auth {
    if username.is_empty() && password.is_empty() {
        return Auth::Inherit;
    }
    let (domain, username) = username.split_once('\\').unwrap_or((domain, username));
    let login =
        Login { username: username.into(), domain: domain.into(), password: Secret::new(password), ..Login::default() };
    Auth::Inline { login }
}

/// Splits `host:port`, leaving IPv6 addresses alone.
fn host_port(address: &str) -> (String, Option<u16>) {
    match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') || host.ends_with(']') => match port.parse() {
            Ok(port) => (crate::net::bare(host).to_owned(), Some(port)),
            Err(_) => (address.to_owned(), None),
        },
        _ => (crate::net::bare(address).to_owned(), None),
    }
}

fn guess_protocol(text: &str) -> Option<Protocol> {
    let text = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    Some(if has(&["sftp", "filetransfer", "ftp"]) {
        Protocol::Sftp
    } else if has(&["rdp", "rds", "remotedesktop"]) {
        Protocol::Rdp
    } else if has(&["vnc", "ard", "appleremote"]) {
        Protocol::Vnc
    } else if has(&["telnet"]) {
        Protocol::Telnet
    } else if has(&["ssh", "terminal", "putty"]) {
        Protocol::Ssh
    } else if has(&["web", "http"]) {
        Protocol::Web
    } else if has(&["serial"]) {
        Protocol::Serial
    } else {
        return None;
    })
}

// Royal TS / TSX

/// `.rtsz` documents list flat objects that point to their parent. Passwords are encrypted with a
/// key only Royal TS has, so they stay behind.
pub fn royal_xml(root: &Element) -> Result<Imported> {
    let mut out = Imported::new("Royal TS");
    let objects: Vec<&Element> = root.children.iter().filter(|c| c.name.starts_with("Royal")).collect();
    if objects.is_empty() {
        return Err(Error::Import(
            "This XML file is not a known export. Encrypted Royal TS documents have to be saved without a document password first.".into(),
        ));
    }
    for object in &objects {
        let (id, name) = (object.get("ID").to_owned(), object.get("Name").to_owned());
        let parent = Some(object.get("ParentID").to_owned()).filter(|p| !p.is_empty());
        if id.is_empty() || object.name == "RoyalDocument" {
            continue;
        }
        if object.name == "RoyalCredential" {
            let login = Login { username: object.get("UserName").to_owned(), ..Login::default() };
            out.credentials.push(Credential {
                id,
                name,
                source: CredentialSource::Login { login },
                ..Credential::default()
            });
            out.note("Royal TS passwords cannot be read. Saved credentials were imported with an empty password.");
            continue;
        }
        let mut node = Node {
            id,
            parent,
            name,
            notes: object.get("Description").to_owned(),
            color: Some(object.get("Color").to_owned()).filter(|c| c.starts_with('#')),
            ..Node::default()
        };
        if object.name == "RoyalFolder" {
            node.kind = NodeKind::Folder;
        } else {
            let kind = format!("{}{}", object.name, object.get("TerminalConnectionType"));
            let Some(protocol) = guess_protocol(&kind) else { continue };
            node.protocol = protocol;
            let uri = object.get("URI");
            if protocol == Protocol::Web {
                node.web.url = if uri.contains("://") { uri.to_owned() } else { format!("https://{uri}") };
            } else {
                (node.host, node.port) = host_port(uri);
                node.port =
                    node.port.or(["RDPPort", "Port", "VNCPort"].iter().find_map(|p| object.get(p).parse().ok()));
            }
        }
        let credential = object.get("CredentialID");
        if !credential.is_empty() {
            node.auth = Auth::Saved { credential_id: credential.to_owned() };
        } else if !object.get("CredentialUsername").is_empty() {
            node.auth = login(object.get("CredentialUsername"), "", "");
        }
        out.nodes.push(node);
    }
    Ok(out)
}

/// The documented JSON format of Royal TS dynamic folders.
fn royal_json(objects: &[Value], parent: Option<&str>, out: &mut Imported) {
    for object in objects {
        let get = |key: &str| object[key].as_str().unwrap_or_default().to_owned();
        let kind = get("Type");
        let id = Some(get("ID")).filter(|i| !i.is_empty()).unwrap_or_else(new_id);
        if kind == "Credential" {
            let Auth::Inline { login } = login(&get("Username"), "", &get("Password")) else { continue };
            out.credentials.push(Credential {
                id,
                name: get("Name"),
                source: CredentialSource::Login { login },
                ..Credential::default()
            });
            continue;
        }
        let mut node = Node {
            id: id.clone(),
            parent: parent.map(str::to_owned),
            name: get("Name"),
            notes: get("Description"),
            auth: login(&get("Username"), "", &get("Password")),
            ..Node::default()
        };
        if !get("CredentialID").is_empty() {
            node.auth = Auth::Saved { credential_id: get("CredentialID") };
        }
        if kind == "Folder" {
            node.kind = NodeKind::Folder;
        } else if let Some(protocol) = guess_protocol(&format!("{kind}{}", get("TerminalConnectionType"))) {
            node.protocol = protocol;
            if protocol == Protocol::Web {
                node.web.url = get("URL");
            } else {
                (node.host, node.port) = host_port(&get("ComputerName"));
                node.port = node.port.or(object["Port"].as_u64().and_then(|p| p.try_into().ok()));
            }
        } else {
            continue;
        }
        out.nodes.push(node);
        royal_json(object["Objects"].as_array().map_or(&[], Vec::as_slice), Some(&id), out);
    }
}

pub fn json(text: &str) -> Result<Imported> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| Error::Import(format!("The file is not valid JSON: line {}", e.line())))?;
    if let Some(objects) = value["Objects"].as_array() {
        let mut out = Imported::new("Royal TS");
        royal_json(objects, None, &mut out);
        return Ok(out);
    }
    let items = value["Connections"].as_array().or(value.as_array());
    let items = items.ok_or_else(|| Error::Import("This JSON file is not a known export.".into()))?;
    let mut out = Imported::new("Remote Desktop Manager");
    for item in items {
        rdm(
            &|path: &[&str]| {
                let found = path.iter().fold(item, |v, key| &v[*key]);
                found.as_str().map(str::to_owned).or_else(|| found.as_u64().map(|n| n.to_string())).unwrap_or_default()
            },
            &mut out,
        );
    }
    Ok(out)
}

// Remote Desktop Manager

pub fn rdm_xml(root: &Element) -> Imported {
    let mut out = Imported::new("Remote Desktop Manager");
    let list = root.child("Connections").unwrap_or(root);
    for item in list.children.iter().filter(|c| c.name == "Connection") {
        rdm(
            &|path: &[&str]| {
                let found = path.iter().try_fold(item, |e, key| e.child(key));
                found.map_or(String::new(), |e| e.text.trim().to_owned())
            },
            &mut out,
        );
    }
    out
}

fn rdm(get: &dyn Fn(&[&str]) -> String, out: &mut Imported) {
    let kind = get(&["ConnectionType"]);
    let first = |paths: &[&[&str]]| paths.iter().map(|p| get(p)).find(|v| !v.is_empty()).unwrap_or_default();
    let group = get(&["Group"]);
    if kind == "Group" {
        out.folder(group.split('\\'));
        return;
    }
    let name = get(&["Name"]);
    if kind == "Credential" {
        let login = Login {
            username: first(&[&["Credentials", "UserName"], &["Credentials", "Username"]]),
            domain: get(&["Credentials", "Domain"]),
            password: get(&["Credentials", "Password"]).into(),
            ..Login::default()
        };
        out.credentials.push(Credential {
            id: Some(get(&["ID"])).filter(|i| !i.is_empty()).unwrap_or_else(new_id),
            name,
            source: CredentialSource::Login { login },
            ..Credential::default()
        });
        return;
    }
    let Some(protocol) = guess_protocol(&kind) else {
        out.note(format!("{name}: entries of type {kind} are not supported and were skipped."));
        return;
    };
    let address = first(&[&["Url"], &["Terminal", "Host"], &["RDP", "Host"], &["VNC", "Host"], &["Host"]]);
    let mut node = Node { id: new_id(), name, protocol, notes: get(&["Description"]), ..Node::default() };
    if protocol == Protocol::Web {
        node.web.url = first(&[&["WebBrowserUrl"], &["Url"]]);
    } else {
        (node.host, node.port) = host_port(&address);
        let port = first(&[&["Terminal", "HostPort"], &["VNC", "Port"], &["Port"]]);
        node.port = node.port.or(port.parse().ok());
    }
    let credential = get(&["CredentialConnectionID"]);
    node.auth = if credential.is_empty() || credential.starts_with("0000") {
        login(
            &first(&[&["RDP", "UserName"], &["Terminal", "Username"], &["VNC", "Username"], &["Username"]]),
            &get(&["RDP", "Domain"]),
            &first(&[&["RDP", "Password"], &["Terminal", "Password"], &["VNC", "Password"], &["Password"]]),
        )
    } else {
        Auth::Saved { credential_id: credential }
    };
    node.parent = out.folder(group.split('\\'));
    out.nodes.push(node);
}

// PuTTY

pub fn putty(text: &str) -> Imported {
    let mut out = Imported::new("PuTTY");
    let mut sections: Vec<(String, HashMap<String, String>)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(key) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let name = key.rsplit_once("\\Sessions\\").map_or("", |(_, name)| name);
            sections.push((percent_decode(name), HashMap::new()));
        } else if let (Some((_, values)), Some((key, value))) = (sections.last_mut(), line.split_once('=')) {
            let value = match value.strip_prefix("dword:") {
                Some(hex) => u32::from_str_radix(hex, 16).unwrap_or(0).to_string(),
                None => value.trim_matches('"').replace("\\\\", "\\"),
            };
            values.insert(key.trim_matches('"').to_owned(), value);
        }
    }
    for (name, values) in sections.into_iter().filter(|(name, _)| !name.is_empty()) {
        let get = |key: &str| values.get(key).cloned().unwrap_or_default();
        let protocol = match get("Protocol").as_str() {
            "telnet" => Protocol::Telnet,
            "serial" => Protocol::Serial,
            _ => Protocol::Ssh,
        };
        let raw = get("HostName");
        let (user, host) = raw.split_once('@').map_or((get("UserName"), raw.clone()), |(u, h)| (u.into(), h.into()));
        if host.is_empty() && protocol != Protocol::Serial {
            continue;
        }
        if !get("PublicKeyFile").is_empty() {
            out.note("PuTTY sessions refer to key files. Add those keys as credentials; .ppk files work as they are.");
        }
        out.nodes.push(Node {
            id: new_id(),
            name,
            protocol,
            host,
            port: get("PortNumber").parse().ok(),
            auth: login(&user, "", ""),
            serial: SerialOptions {
                device: get("SerialLine"),
                baud: get("SerialSpeed").parse().unwrap_or(9600),
                ..SerialOptions::default()
            },
            ..Node::default()
        });
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()).filter(|_| bytes[i] == b'%') {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// .rdp

pub fn rdp(text: &str, name: &str) -> Imported {
    let mut out = Imported::new("RDP file");
    let mut values = HashMap::new();
    for line in text.lines() {
        let mut parts = line.trim().splitn(3, ':');
        if let (Some(key), Some(_), Some(value)) = (parts.next(), parts.next(), parts.next()) {
            values.insert(key.to_lowercase(), value.to_owned());
        }
    }
    let get = |key: &str| values.get(key).cloned().unwrap_or_default();
    let address = Some(get("full address")).filter(|a| !a.is_empty()).unwrap_or_else(|| get("alternate full address"));
    if address.is_empty() {
        return out;
    }
    let (host, port) = host_port(&address);
    let mut node = Node {
        id: new_id(),
        name: name.to_owned(),
        protocol: Protocol::Rdp,
        host,
        port: port.or(get("server port").parse().ok()),
        auth: login(&get("username"), &get("domain"), ""),
        ..Node::default()
    };
    // 0 and 4 mean "do not use a gateway", 2 means "only when a direct connection fails".
    if !matches!(get("gatewayusagemethod").as_str(), "0" | "4") {
        node.rdp.gateway.host = get("gatewayhostname");
        node.rdp.gateway.prefer_direct = get("gatewayusagemethod") == "2";
    }
    node.rdp.admin_session = get("administrative session") == "1";
    node.rdp.clipboard = get("redirectclipboard") != "0";
    node.rdp.nla = get("enablecredsspsupport") != "0";
    out.nodes.push(node);
    out
}

// CSV

pub fn csv(text: &str) -> Result<Imported> {
    let mut out = Imported::new("CSV");
    let first = text.lines().next().unwrap_or_default();
    let delimiter = if first.matches(';').count() > first.matches(',').count() { b';' } else { b',' };
    let mut reader =
        csv::ReaderBuilder::new().delimiter(delimiter).flexible(true).trim(csv::Trim::All).from_reader(text.as_bytes());
    let bad = |e: csv::Error| Error::Import(format!("The CSV file could not be read: {e}"));
    let headers: Vec<String> = reader.headers().map_err(bad)?.iter().map(str::to_lowercase).collect();
    let column = |names: &[&str]| headers.iter().position(|h| names.contains(&h.as_str()));
    let host = column(&["host", "hostname", "address", "computername", "url", "ip"])
        .ok_or_else(|| Error::Import("The CSV file needs a header row with at least a \"host\" column.".into()))?;
    let (name, protocol) = (column(&["name", "title", "label"]), column(&["protocol", "type", "connectiontype"]));
    let (port, folder) = (column(&["port"]), column(&["folder", "group", "path"]));
    let (user, password) = (column(&["username", "user", "login"]), column(&["password"]));
    let (domain, notes, tags) = (column(&["domain"]), column(&["notes", "description"]), column(&["tags"]));
    for record in reader.records() {
        let record = record.map_err(bad)?;
        let get = |index: Option<usize>| index.and_then(|i| record.get(i)).unwrap_or_default().to_owned();
        let address = get(Some(host));
        if address.is_empty() {
            continue;
        }
        let kind = get(protocol);
        let kind = guess_protocol(&kind).unwrap_or(if address.contains("://") { Protocol::Web } else { Protocol::Ssh });
        let mut node = Node {
            id: new_id(),
            name: Some(get(name)).filter(|n| !n.is_empty()).unwrap_or_else(|| address.clone()),
            protocol: kind,
            auth: login(&get(user), &get(domain), &get(password)),
            notes: get(notes),
            tags: get(tags).split([',', ' ', '|']).filter(|t| !t.is_empty()).map(str::to_owned).collect(),
            parent: out.folder(get(folder).split(['/', '\\'])),
            ..Node::default()
        };
        if kind == Protocol::Web {
            node.web.url = if address.contains("://") { address } else { format!("https://{address}") };
        } else {
            (node.host, node.port) = host_port(&address);
            node.port = node.port.or(get(port).parse().ok());
        }
        out.nodes.push(node);
    }
    Ok(out)
}

// OpenSSH

pub fn ssh_config(text: &str, home: Option<&Path>) -> Imported {
    let mut out = Imported::new("OpenSSH config");
    type Block = (Vec<String>, Vec<(String, String)>);
    let mut blocks: Vec<Block> = vec![(vec!["*".into()], Vec::new())];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (key, value) = line.split_once(|c: char| c.is_whitespace() || c == '=').unwrap_or((line, ""));
        let value =
            value.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim().trim_matches('"').to_owned();
        match key.to_lowercase().as_str() {
            "host" => blocks.push((value.split_whitespace().map(str::to_owned).collect(), Vec::new())),
            // Conditions cannot be evaluated here, so the block applies to nothing.
            "match" => blocks.push((Vec::new(), Vec::new())),
            key => blocks.last_mut().unwrap().1.push((key.to_owned(), value)),
        }
    }
    let defaults: Vec<(String, String)> =
        blocks.iter().filter(|(names, _)| names.iter().any(|n| n == "*")).flat_map(|(_, v)| v.clone()).collect();
    let mut jumps = Vec::new();
    for (names, values) in &blocks {
        for alias in names.iter().filter(|n| !n.contains(['*', '?', '!'])) {
            // OpenSSH uses the first value it finds, and a host's own block comes before the defaults.
            let all = |key: &str| {
                values.iter().chain(&defaults).filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect::<Vec<_>>()
            };
            let get = |key: &str| all(key).into_iter().next().unwrap_or_default();
            let host = Some(get("hostname")).filter(|h| !h.is_empty()).unwrap_or_else(|| alias.clone());
            let mut account = Login { username: get("user"), use_agent: true, ..Login::default() };
            if let Some(path) = all("identityfile").first() {
                let path = path.strip_prefix("~/").and_then(|p| home.map(|h| h.join(p))).unwrap_or_else(|| path.into());
                match super::read_key(&path) {
                    Ok(key) => {
                        account.private_key = key.into();
                        account.certificate = super::read_certificate(&path).unwrap_or_default();
                        out.note("Private keys named in the config are copied into the encrypted vault.");
                    }
                    _ => out.note(format!("{}: could not be read, the SSH agent is used instead.", path.display())),
                }
            }
            let forwards = ["localforward", "remoteforward", "dynamicforward"]
                .iter()
                .flat_map(|key| all(key).into_iter().filter_map(|v| forward(key, &v)))
                .collect();
            let node = Node {
                id: new_id(),
                name: alias.clone(),
                host: host.replace("%h", alias),
                port: get("port").parse().ok(),
                auth: Auth::Inline { login: account },
                ssh: SshOptions {
                    agent_forwarding: get("forwardagent").eq_ignore_ascii_case("yes"),
                    compression: get("compression").eq_ignore_ascii_case("yes"),
                    keepalive_seconds: get("serveraliveinterval").parse().unwrap_or(30),
                    forwards,
                    ..SshOptions::default()
                },
                ..Node::default()
            };
            let jump = get("proxyjump");
            if !jump.is_empty() && !jump.eq_ignore_ascii_case("none") {
                jumps.push((node.id.clone(), jump));
            } else if !get("proxycommand").is_empty() {
                out.note(format!("{alias}: ProxyCommand is not supported. Set a jump host instead."));
            }
            out.nodes.push(node);
        }
    }
    for (id, jump) in jumps {
        let mut parent: Option<String> = None;
        for hop in jump.split(',').map(str::trim) {
            let known = out.nodes.iter().find(|n| n.name == hop).map(|n| n.id.clone());
            parent = Some(known.unwrap_or_else(|| {
                let (user, address) = hop.rsplit_once('@').unwrap_or(("", hop));
                let (host, port) = host_port(address);
                let account = Login { username: user.into(), use_agent: true, ..Login::default() };
                let via = parent.clone().map_or(Via::Inherit, |connection_id| Via::Ssh { connection_id });
                let node = Node {
                    id: new_id(),
                    name: hop.into(),
                    host,
                    port,
                    auth: Auth::Inline { login: account },
                    via,
                    ..Node::default()
                };
                let id = node.id.clone();
                out.nodes.push(node);
                id
            }));
        }
        if let (Some(node), Some(connection_id)) = (out.nodes.iter_mut().find(|n| n.id == id), parent) {
            node.via = Via::Ssh { connection_id };
        }
    }
    out
}

fn forward(key: &str, value: &str) -> Option<Forward> {
    let mut parts = value.split_whitespace();
    let listen = parts.next()?;
    let (bind_host, bind_port) = match listen.rsplit_once(':') {
        Some((host, port)) => (crate::net::bare(host).to_owned(), port.parse().ok()?),
        None => (String::new(), listen.parse().ok()?),
    };
    let (target_host, target_port) = match parts.next() {
        Some(target) => {
            let (host, port) = host_port(target);
            (host, port?)
        }
        None => (String::new(), 0),
    };
    let kind = match key {
        "localforward" => ForwardKind::Local,
        "remoteforward" => ForwardKind::Remote,
        _ => ForwardKind::Dynamic,
    };
    Some(Forward {
        id: new_id(),
        name: String::new(),
        kind,
        bind_host,
        bind_port,
        target_host,
        target_port,
        auto_start: true,
    })
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::*;

    fn find<'a>(out: &'a Imported, name: &str) -> &'a Node {
        out.nodes.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("{name} missing"))
    }

    #[test]
    fn openssh_config() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("id_test"), "-----BEGIN OPENSSH PRIVATE KEY-----\nx\n").unwrap();
        let text = "User fallback\nHost bastion\n  HostName 10.0.0.1\n  User ops\n  Port 2200\n\nHost web db\n  ProxyJump bastion\n  IdentityFile ~/id_test\n  LocalForward 8080 localhost:80\n  DynamicForward 1080\nHost far\n  ProxyJump me@hop1:2222,bastion\nHost *.lab\n  User x\n";
        let out = ssh_config(text, Some(dir.path()));
        assert_eq!(out.nodes.len(), 5, "bastion, web, db, far and hop1");
        let web = find(&out, "web");
        assert!(matches!(&web.via, Via::Ssh { connection_id } if *connection_id == find(&out, "bastion").id));
        assert!(
            matches!(&web.auth, Auth::Inline { login } if login.username == "fallback" && !login.private_key.is_empty())
        );
        assert_eq!((web.ssh.forwards.len(), web.ssh.forwards[0].target_port), (2, 80));
        assert_eq!(find(&out, "me@hop1:2222").port, Some(2222));
    }

    #[test]
    fn royal_document_and_json() {
        let xml = r#"<?xml version="1.0"?><RTSZDocument>
          <RoyalDocument><ID>doc</ID><Name>Lab</Name></RoyalDocument>
          <RoyalFolder><ID>f</ID><ParentID>doc</ParentID><Name>Prod</Name></RoyalFolder>
          <RoyalRDSConnection><ID>a</ID><ParentID>f</ParentID><Name>dc</Name><URI>dc.lan</URI><RDPPort>3390</RDPPort><CredentialID>c</CredentialID></RoyalRDSConnection>
          <RoyalSSHConnection><ID>b</ID><ParentID>f</ParentID><Name>nix</Name><URI>nix.lan:2222</URI></RoyalSSHConnection>
          <RoyalCredential><ID>c</ID><Name>Admin</Name><UserName>CORP\adm</UserName></RoyalCredential>
        </RTSZDocument>"#;
        let out = parse(xml, "lab.rtsz", "lab", None).unwrap();
        assert_eq!((find(&out, "dc").protocol, find(&out, "dc").port), (Protocol::Rdp, Some(3390)));
        assert_eq!(find(&out, "nix").port, Some(2222));
        assert_eq!(out.credentials.len(), 1);
        let json = r#"{"Objects":[{"Type":"Folder","Name":"F","Objects":[{"Type":"TerminalConnection","TerminalConnectionType":"SSH","Name":"s","ComputerName":"h","Port":22,"Username":"u","Password":"p"}]}]}"#;
        let out = parse(json, "x.json", "x", None).unwrap();
        assert_eq!(find(&out, "s").parent.as_ref(), Some(&find(&out, "F").id));
    }

    #[test]
    fn remote_desktop_manager_groups() {
        let xml = r#"<ArrayOfConnection><Connection><ConnectionType>RDPConfigured</ConnectionType><Name>srv</Name><Group>A\B</Group><Url>srv.lan:3391</Url><RDP><UserName>u</UserName><Domain>D</Domain></RDP></Connection>
        <Connection><ConnectionType>SSHShell</ConnectionType><Name>nix</Name><Group>A</Group><Terminal><Host>n.lan</Host><HostPort>2022</HostPort></Terminal></Connection></ArrayOfConnection>"#;
        let out = parse(xml, "x.rdm", "x", None).unwrap();
        assert_eq!(out.nodes.iter().filter(|n| n.kind == NodeKind::Folder).count(), 2);
        assert_eq!(find(&out, "srv").port, Some(3391));
        assert_eq!((find(&out, "nix").host.as_str(), find(&out, "nix").port), ("n.lan", Some(2022)));
    }

    #[test]
    fn putty_rdp_and_csv() {
        let reg = "Windows Registry Editor Version 5.00\n\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\my%20box]\n\"HostName\"=\"root@box.lan\"\n\"PortNumber\"=dword:00000016\n\"Protocol\"=\"ssh\"\n";
        let out = parse(reg, "p.reg", "p", None).unwrap();
        assert!(matches!(&find(&out, "my box").auth, Auth::Inline { login } if login.username == "root"));
        let rdp = "full address:s:ts.lan:3390\r\nusername:s:CORP\\bob\r\ngatewayhostname:s:gw.lan\r\ngatewayusagemethod:i:2\r\n";
        let node = &parse(rdp, "ts.rdp", "ts", None).unwrap().nodes[0];
        assert!(node.rdp.gateway.prefer_direct && node.port == Some(3390));
        assert!(matches!(&node.auth, Auth::Inline { login } if login.domain == "CORP"));
        let csv = "Name;Host;Protocol;Folder;User\nr1;10.0.0.1;telnet;Net/Core;admin\nsite;https://x.lan;;;\n";
        let out = parse(csv, "a.csv", "a", None).unwrap();
        assert_eq!(find(&out, "r1").protocol, Protocol::Telnet);
        assert_eq!(find(&out, "site").web.url, "https://x.lan");
        assert_eq!(out.nodes.iter().filter(|n| n.kind == NodeKind::Folder).count(), 2);
    }
}
