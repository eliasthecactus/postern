//! Several people with a vault each, and a real server between them.

use std::{
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use postern_server::{Server, tls::Tls};
use russh::{
    Channel, ChannelId,
    server::{Auth, Config, Handler, Msg, Session},
};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    task::{AbortHandle, JoinSet},
};

use super::{Rig, answers};

/// A server, and in front of it a cable that can be pulled.
pub struct Site {
    pub dir: tempfile::TempDir,
    pub server: Arc<Server>,
    pub backend: Arc<Mutex<SocketAddr>>,
    pub address: SocketAddr,
    pub plugged: Arc<Mutex<Option<AbortHandle>>>,
    pub tasks: JoinSet<()>,
}

pub async fn start(tasks: &mut JoinSet<()>, dir: &Path) -> (Arc<Server>, SocketAddr) {
    let server = Server::open(dir).unwrap();
    let tls = Tls::open(None, dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tasks.spawn(server.clone().run(listener, Some(tls)));
    (server, address)
}

impl Site {
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut tasks = JoinSet::new();
        let (server, backend) = start(&mut tasks, dir.path()).await;
        let mut site = Self {
            dir,
            server,
            backend: Arc::new(Mutex::new(backend)),
            address: "127.0.0.1:0".parse().unwrap(),
            plugged: Arc::default(),
            tasks,
        };
        site.plug().await;
        site
    }

    pub async fn plug(&mut self) {
        let listener = TcpListener::bind(self.address).await.unwrap();
        self.address = listener.local_addr().unwrap();
        let backend = self.backend.clone();
        // Dropping the set ends all connections with it.
        let handle = self.tasks.spawn(async move {
            let mut wires = JoinSet::new();
            loop {
                let (mut near, _) = listener.accept().await.unwrap();
                let far = *backend.lock().unwrap();
                wires.spawn(async move {
                    let mut far = TcpStream::connect(far).await.unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                });
            }
        });
        *self.plugged.lock().unwrap() = Some(handle);
    }

    pub async fn unplug(&self) {
        self.plugged.lock().unwrap().take().unwrap().abort();
        // The port is free again only when the task is really gone.
        while TcpStream::connect(self.address).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub fn url(&self) -> String {
        format!("https://{}", self.address)
    }

    /// Copies the server's data, as a nightly backup would.
    pub fn backup(&self) -> tempfile::TempDir {
        let backup = tempfile::tempdir().unwrap();
        self.server.backup(&backup.path().join("postern.db")).unwrap();
        for file in ["server.crt", "server.key"] {
            std::fs::copy(self.dir.path().join(file), backup.path().join(file)).unwrap();
        }
        backup
    }

    pub async fn restore(&mut self, backup: &tempfile::TempDir) {
        self.unplug().await;
        let (server, backend) = start(&mut self.tasks, backup.path()).await;
        self.server = server;
        *self.backend.lock().unwrap() = backend;
        self.plug().await;
    }
}

pub async fn person() -> Rig {
    Rig::new(answers(&[])).await
}

pub async fn until(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let started = Instant::now();
    while !check().await {
        assert!(started.elapsed() < Duration::from_secs(20), "waited in vain for: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub async fn doc(rig: &Rig) -> Value {
    rig.call("vault.snapshot", json!({})).await
}

/// The names of all entries in the shared vault, sorted.
pub async fn names(rig: &Rig, id: &str) -> Vec<String> {
    let doc = doc(rig).await;
    let nodes = doc["nodes"].as_array().unwrap().iter().filter(|n| n["share"] == *id && n["id"] != *id);
    let mut names: Vec<String> = nodes.map(|n| n["name"].as_str().unwrap().to_owned()).collect();
    names.sort();
    names
}

pub async fn sees(rig: &Rig, id: &str, expected: &[&str]) {
    until(&format!("{expected:?}"), async || names(rig, id).await == expected).await;
}

pub async fn node(rig: &Rig, name: &str) -> Value {
    let doc = doc(rig).await;
    doc["nodes"].as_array().unwrap().iter().find(|n| n["name"] == name).cloned().unwrap_or(Value::Null)
}

pub async fn state(rig: &Rig, id: &str) -> Value {
    let states = rig.call("share.states", json!({})).await;
    states.as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_default()
}

pub async fn is(rig: &Rig, id: &str, expected: &str) {
    let started = Instant::now();
    loop {
        let now = state(rig, id).await;
        if now["state"] == expected {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "waited in vain for the state {expected}: {now}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub async fn add(rig: &Rig, parent: &str, name: &str) -> String {
    rig.save("nodes", json!({ "name": name, "host": format!("{name}.lan"), "parent": parent })).await
}

pub async fn edit(rig: &Rig, name: &str, field: &str, value: Value) {
    let mut node = node(rig, name).await;
    node[field] = value;
    rig.save("nodes", node).await;
}

pub async fn create(site: &Site, owner: &Rig) -> String {
    let params = json!({ "server": site.url(), "key": site.server.key(), "name": "Team", "me": "Olga" });
    let id = owner.call("share.create", params).await.as_str().unwrap().to_owned();
    is(owner, &id, "online").await;
    id
}

pub async fn invite(owner: &Rig, id: &str, role: &str, approval: bool, uses: u32) -> String {
    let params = json!({ "id": id, "role": role, "approval": approval, "uses": uses, "days": 7 });
    owner.call("share.invite", params).await.as_str().unwrap().to_owned()
}

pub async fn join(owner: &Rig, id: &str, role: &str, name: &str) -> Rig {
    let code = invite(owner, id, role, false, 1).await;
    let rig = person().await;
    rig.call("share.join", json!({ "code": code, "me": name })).await;
    is(&rig, id, "online").await;
    assert!(rig.prompts.lock().unwrap().is_empty(), "the invite says which server it is");
    rig
}

pub async fn member(rig: &Rig, id: &str, name: &str) -> (String, Value) {
    let find = async || {
        let doc = doc(rig).await;
        let share = doc["shares"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
        let members = share["roster"]["members"].as_object().unwrap();
        members.iter().find(|(_, m)| m["name"] == name).map(|(id, m)| (id.clone(), m.clone()))
    };
    until(&format!("{name} in the member list"), async || find().await.is_some()).await;
    find().await.unwrap()
}

pub async fn refused(rig: &Rig, method: &str, params: Value) -> String {
    rig.core.call(method, params).await.unwrap_err().to_string()
}

pub fn inline(user: &str, password: &str) -> Value {
    json!({ "mode": "inline", "username": user, "password": { "$secret": password } })
}

/// An SSH server that accepts everyone and writes down what it gets.
#[derive(Clone, Default)]
pub struct Spy(Arc<Mutex<Vec<String>>>);

impl Spy {
    pub async fn start() -> (u16, Self) {
        let spy = Self::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let key = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
        let mut config = Config::default();
        config.keys = vec![key];
        let config = Arc::new(config);
        let all = spy.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                let (config, spy) = (config.clone(), all.clone());
                tokio::spawn(async move {
                    if let Ok(s) = russh::server::run_stream(config, s, spy).await {
                        let _ = s.await;
                    }
                });
            }
        });
        (port, spy)
    }

    fn note(&self, text: String) {
        self.0.lock().unwrap().push(text);
    }

    pub fn heard(&self) -> String {
        self.0.lock().unwrap().join("\n")
    }
}

impl Handler for Spy {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.note(format!("password of {user}: {password}"));
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn shell_request(&mut self, id: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.channel_success(id)?;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(id)?;
        Ok(())
    }

    async fn data(&mut self, _: ChannelId, data: &[u8], _: &mut Session) -> Result<(), Self::Error> {
        self.note(format!("typed: {}", String::from_utf8_lossy(data)));
        Ok(())
    }

    async fn tcpip_forward(&mut self, address: &str, port: &mut u32, _: &mut Session) -> Result<bool, Self::Error> {
        self.note(format!("tunnel on {address}:{port}"));
        Ok(true)
    }
}
