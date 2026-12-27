//! Several people with a vault each, a real server between them, and everything that can happen to them.

mod common;

use std::{
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::{Rig, answers};
use postern_core::model::CredentialSource;
use postern_server::{Server, tls::Tls};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    task::{AbortHandle, JoinSet},
};

/// A server, and in front of it a cable that can be pulled.
struct Site {
    dir: tempfile::TempDir,
    server: Arc<Server>,
    backend: Arc<Mutex<SocketAddr>>,
    address: SocketAddr,
    plugged: Arc<Mutex<Option<AbortHandle>>>,
    tasks: JoinSet<()>,
}

async fn start(tasks: &mut JoinSet<()>, dir: &Path) -> (Arc<Server>, SocketAddr) {
    let server = Server::open(dir).unwrap();
    let tls = Tls::open(None, dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tasks.spawn(server.clone().run(listener, Some(tls)));
    (server, address)
}

impl Site {
    async fn new() -> Self {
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

    async fn plug(&mut self) {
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

    async fn unplug(&self) {
        self.plugged.lock().unwrap().take().unwrap().abort();
        // The port is free again only when the task is really gone.
        while TcpStream::connect(self.address).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn url(&self) -> String {
        format!("https://{}", self.address)
    }
}

async fn person() -> Rig {
    Rig::new(answers(&[])).await
}

async fn until(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let started = Instant::now();
    while !check().await {
        assert!(started.elapsed() < Duration::from_secs(20), "waited in vain for: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn doc(rig: &Rig) -> Value {
    rig.call("vault.snapshot", json!({})).await
}

/// The names of all entries in the shared vault, sorted.
async fn names(rig: &Rig, id: &str) -> Vec<String> {
    let doc = doc(rig).await;
    let nodes = doc["nodes"].as_array().unwrap().iter().filter(|n| n["share"] == *id && n["id"] != *id);
    let mut names: Vec<String> = nodes.map(|n| n["name"].as_str().unwrap().to_owned()).collect();
    names.sort();
    names
}

async fn sees(rig: &Rig, id: &str, expected: &[&str]) {
    until(&format!("{expected:?}"), async || names(rig, id).await == expected).await;
}

async fn node(rig: &Rig, name: &str) -> Value {
    let doc = doc(rig).await;
    doc["nodes"].as_array().unwrap().iter().find(|n| n["name"] == name).cloned().unwrap_or(Value::Null)
}

async fn state(rig: &Rig, id: &str) -> Value {
    let states = rig.call("share.states", json!({})).await;
    states.as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_default()
}

async fn is(rig: &Rig, id: &str, expected: &str) {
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

async fn add(rig: &Rig, parent: &str, name: &str) -> String {
    rig.save("nodes", json!({ "name": name, "host": format!("{name}.lan"), "parent": parent })).await
}

async fn edit(rig: &Rig, name: &str, field: &str, value: Value) {
    let mut node = node(rig, name).await;
    node[field] = value;
    rig.save("nodes", node).await;
}

async fn create(site: &Site, owner: &Rig) -> String {
    let params = json!({ "server": site.url(), "key": site.server.key(), "name": "Team", "me": "Olga" });
    let id = owner.call("share.create", params).await.as_str().unwrap().to_owned();
    is(owner, &id, "online").await;
    id
}

async fn invite(owner: &Rig, id: &str, role: &str, approval: bool, uses: u32) -> String {
    let params = json!({ "id": id, "role": role, "approval": approval, "uses": uses, "days": 7 });
    owner.call("share.invite", params).await.as_str().unwrap().to_owned()
}

async fn join(owner: &Rig, id: &str, role: &str, name: &str) -> Rig {
    let code = invite(owner, id, role, false, 1).await;
    let rig = person().await;
    rig.call("share.join", json!({ "code": code, "me": name })).await;
    is(&rig, id, "online").await;
    assert!(rig.prompts.lock().unwrap().is_empty(), "the invite says which server it is");
    rig
}

async fn member(rig: &Rig, id: &str, name: &str) -> (String, Value) {
    let find = async || {
        let doc = doc(rig).await;
        let share = doc["shares"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
        let members = share["roster"]["members"].as_object().unwrap();
        members.iter().find(|(_, m)| m["name"] == name).map(|(id, m)| (id.clone(), m.clone()))
    };
    until(&format!("{name} in the member list"), async || find().await.is_some()).await;
    find().await.unwrap()
}

async fn refused(rig: &Rig, method: &str, params: Value) -> String {
    rig.core.call(method, params).await.unwrap_err().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_reach_everyone() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    assert_eq!(olga.prompts.lock().unwrap().len(), 1, "the certificate is new to the first one");
    let first = add(&olga, &id, "first").await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    sees(&ben, &id, &["first"]).await;

    // Both directions, with folders and a credential.
    let folder = ben.save("nodes", json!({ "name": "folder", "kind": "folder", "parent": id })).await;
    let source = json!({ "type": "login", "username": "root", "password": { "$secret": "s3cret" } });
    let credential = ben.save("credentials", json!({ "name": "root", "share": id, "source": source })).await;
    let auth = json!({ "mode": "saved", "credentialId": credential });
    ben.save("nodes", json!({ "name": "second", "host": "h", "parent": folder, "auth": auth })).await;
    sees(&olga, &id, &["first", "folder", "second"]).await;
    let second = node(&olga, "second").await;
    assert_eq!((&second["parent"], &second["auth"]), (&json!(folder), &auth));
    until("the credential", async || doc(&olga).await["credentials"].as_array().unwrap().len() == 1).await;
    let stored = olga.core.credential_login(&credential).unwrap();
    assert!(matches!(stored, CredentialSource::Login { login } if login.password.expose() == "s3cret"));

    // Changes, moves and removals.
    edit(&olga, "first", "host", "other.lan".into()).await;
    until("the new host", async || node(&ben, "first").await["host"] == "other.lan").await;
    let (ben_id, _) = member(&olga, &id, "Ben").await;
    assert!(!ben_id.is_empty());
    let about = ben.call("share.about", json!({ "id": id, "item": first })).await;
    assert_eq!(about["by"], "Olga");
    edit(&ben, "first", "parent", folder.as_str().into()).await;
    until("the move", async || node(&olga, "first").await["parent"] == folder.as_str()).await;
    ben.call("item.delete", json!({ "collection": "nodes", "ids": [first] })).await;
    sees(&olga, &id, &["folder", "second"]).await;

    // Personal things stay personal.
    edit(&ben, "second", "favorite", true.into()).await;
    edit(&ben, "second", "ownAuth", json!({ "mode": "prompt", "username": "ben" })).await;
    edit(&ben, "second", "name", "renamed".into()).await;
    sees(&olga, &id, &["folder", "renamed"]).await;
    let seen = node(&olga, "renamed").await;
    assert_eq!((&seen["favorite"], &seen["ownAuth"]), (&json!(false), &Value::Null));
    assert_eq!(node(&ben, "renamed").await["ownAuth"]["username"], "ben");

    // A third person gets all of it, and what they may do shows in the list.
    let cleo = join(&olga, &id, "viewer", "Cleo").await;
    sees(&cleo, &id, &["folder", "renamed"]).await;
    member(&ben, &id, "Cleo").await;
    let story = ben.call("share.activity", json!({ "id": id })).await;
    let story: Vec<&str> = story.as_array().unwrap().iter().map(|e| e["what"].as_str().unwrap()).collect();
    assert_eq!(story, ["create", "invite", "add", "invite", "add"]);
    assert_eq!(site.server.overview().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn owners_decide_who_comes_in() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    add(&olga, &id, "first").await;
    let code = invite(&olga, &id, "editor", true, 0).await;
    let (ben, eve) = (person().await, person().await);
    let joined = ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    assert_eq!(joined["waiting"], true);
    is(&ben, &id, "waiting").await;
    eve.call("share.join", json!({ "code": code, "me": "Eve" })).await;
    until("both requests", async || state(&olga, &id).await["requests"].as_array().is_some_and(|r| r.len() == 2)).await;
    assert!(names(&ben, &id).await.is_empty());

    let requests = state(&olga, &id).await["requests"].clone();
    let request = |name: &str| requests.as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
    assert_eq!(request("Ben")["code"], joined["code"], "both sides can compare the code");
    assert_eq!(request("Ben")["role"], "editor");
    // The owner may give less than the invite offers.
    olga.call("share.approve", json!({ "id": id, "person": request("Ben")["id"], "role": "viewer" })).await;
    sees(&ben, &id, &["first"]).await;
    olga.call("share.refuse", json!({ "id": id, "person": request("Eve")["id"] })).await;
    is(&eve, &id, "refused").await;
    eve.call("share.leave", json!({ "id": id })).await;
    assert_eq!(doc(&eve).await["shares"], json!([]));

    let (ben_id, ben_entry) = member(&olga, &id, "Ben").await;
    assert_eq!((&ben_entry["role"], ben_entry["code"].is_string()), (&json!("viewer"), true));
    let problem =
        refused(&ben, "item.save", json!({ "collection": "nodes", "item": { "name": "x", "parent": id } })).await;
    assert!(problem.contains("You may use what is in Team"), "{problem}");
    for (method, params) in [
        ("share.invite", json!({ "id": id, "role": "owner", "approval": true })),
        ("share.role", json!({ "id": id, "person": ben_id, "role": "owner" })),
        ("share.delete", json!({ "id": id })),
    ] {
        assert_eq!(refused(&ben, method, params).await, "Only an owner may change the member list.");
    }

    // More rights, and then fewer again. What was not sent by then is undone.
    olga.call("share.role", json!({ "id": id, "person": ben_id, "role": "editor" })).await;
    until("the right to edit", async || member(&ben, &id, "Ben").await.1["role"] == "editor").await;
    add(&ben, &id, "second").await;
    sees(&olga, &id, &["first", "second"]).await;
    olga.call("share.role", json!({ "id": id, "person": ben_id, "role": "viewer" })).await;
    until("the end of it", async || member(&ben, &id, "Ben").await.1["role"] == "viewer").await;
    add(&olga, &id, "third").await;
    sees(&ben, &id, &["first", "second", "third"]).await;
    assert!(refused(&olga, "share.leave", json!({ "id": id })).await.contains("needs an owner"));
    is(&olga, &id, "online").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_people_lose_everything_and_the_others_nothing() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    add(&olga, &id, "first").await;
    let code = invite(&olga, &id, "editor", false, 0).await;
    let (ben, cleo) = (person().await, person().await);
    ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    cleo.call("share.join", json!({ "code": code, "me": "Cleo" })).await;
    sees(&ben, &id, &["first"]).await;
    sees(&cleo, &id, &["first"]).await;
    let personal = ben.save("nodes", json!({ "name": "personal" })).await;

    let (ben_id, _) = member(&olga, &id, "Ben").await;
    olga.call("share.remove", json!({ "id": id, "person": ben_id })).await;
    until("the end for Ben", async || doc(&ben).await["shares"] == json!([])).await;
    let left = doc(&ben).await["nodes"].as_array().unwrap().iter().map(|n| n["id"].clone()).collect::<Vec<_>>();
    assert_eq!(left, [json!(personal)]);
    assert!(ben.events.lock().unwrap().iter().any(|(name, v)| name == "share-lost" && v["name"] == "Team"));
    let back = refused(&ben, "share.join", json!({ "code": code, "me": "Ben" })).await;
    assert!(back.contains("not valid any more"), "{back}");

    // The others go on with a new key, and people who come later can still read what is older.
    add(&cleo, &id, "second").await;
    sees(&olga, &id, &["first", "second"]).await;
    let dan = join(&olga, &id, "viewer", "Dan").await;
    sees(&dan, &id, &["first", "second"]).await;

    // Leaving makes a new key necessary as well. Whoever leaves can keep the entries.
    cleo.call("share.leave", json!({ "id": id, "keep": true })).await;
    let kept = doc(&cleo).await;
    assert!(kept["shares"] == json!([]) && kept["nodes"].as_array().unwrap().len() == 3);
    assert!(!cleo.events.lock().unwrap().iter().any(|(name, _)| name == "share-lost"));
    until("a new key", async || doc(&dan).await["shares"][0]["roster"]["epoch"] == 3).await;
    add(&olga, &id, "third").await;
    sees(&dan, &id, &["first", "second", "third"]).await;

    olga.call("share.delete", json!({ "id": id, "keep": true })).await;
    until("the end for all", async || doc(&dan).await["nodes"] == json!([])).await;
    assert_eq!(doc(&olga).await["nodes"].as_array().unwrap().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn work_goes_on_without_the_server() {
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    for name in ["a", "b", "c", "d"] {
        add(&olga, &id, name).await;
    }
    let ben = join(&olga, &id, "editor", "Ben").await;
    sees(&ben, &id, &["a", "b", "c", "d"]).await;

    site.unplug().await;
    is(&olga, &id, "offline").await;
    is(&ben, &id, "offline").await;
    edit(&olga, "a", "host", "olga".into()).await;
    edit(&ben, "a", "notes", "ben".into()).await;
    edit(&olga, "b", "host", "olga".into()).await;
    edit(&ben, "b", "host", "ben".into()).await;
    let (c, d) = (node(&olga, "c").await["id"].clone(), node(&olga, "d").await["id"].clone());
    olga.call("item.delete", json!({ "collection": "nodes", "ids": [c] })).await;
    edit(&ben, "c", "host", "ben".into()).await;
    ben.call("item.delete", json!({ "collection": "nodes", "ids": [d] })).await;
    add(&ben, &id, "e").await;
    // One of them locks the vault in the meantime.
    ben.call("vault.lock", json!({})).await;
    site.plug().await;
    is(&olga, &id, "online").await;
    ben.call("vault.unlock", json!({ "password": "a long test password" })).await;

    let expected = ["a", "b", "b (my version)", "c", "e"];
    sees(&olga, &id, &expected).await;
    sees(&ben, &id, &expected).await;
    for rig in [&olga, &ben] {
        let a = node(rig, "a").await;
        assert_eq!((&a["host"], &a["notes"]), (&json!("olga"), &json!("ben")), "both changes are there");
        assert_eq!(node(rig, "b").await["host"], "olga", "the first one wins");
        assert_eq!(node(rig, "b (my version)").await["host"], "ben", "and nothing is lost");
        assert_eq!(node(rig, "c").await["host"], "ben", "someone still works with it");
    }
}

impl Site {
    /// Copies the server's data, as a nightly backup would.
    fn backup(&self) -> tempfile::TempDir {
        let backup = tempfile::tempdir().unwrap();
        self.server.backup(&backup.path().join("postern.db")).unwrap();
        for file in ["server.crt", "server.key"] {
            std::fs::copy(self.dir.path().join(file), backup.path().join(file)).unwrap();
        }
        backup
    }

    async fn restore(&mut self, backup: &tempfile::TempDir) {
        self.unplug().await;
        let (server, backend) = start(&mut self.tasks, backup.path()).await;
        self.server = server;
        *self.backend.lock().unwrap() = backend;
        self.plug().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_server_learns_from_the_apps() {
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    for name in ["changed", "deleted", "same"] {
        add(&olga, &id, name).await;
    }
    let ben = join(&olga, &id, "editor", "Ben").await;
    let cleo = join(&olga, &id, "viewer", "Cleo").await;
    sees(&cleo, &id, &["changed", "deleted", "same"]).await;
    let backup = site.backup();

    // All of this is not in the backup: changes, a removal, a new key and a new member.
    edit(&ben, "changed", "host", "new".into()).await;
    let gone = node(&ben, "deleted").await["id"].clone();
    ben.call("item.delete", json!({ "collection": "nodes", "ids": [gone] })).await;
    add(&ben, &id, "added").await;
    sees(&olga, &id, &["added", "changed", "same"]).await;
    let (cleo_id, _) = member(&olga, &id, "Cleo").await;
    olga.call("share.remove", json!({ "id": id, "person": cleo_id })).await;
    let dan = join(&olga, &id, "viewer", "Dan").await;
    sees(&dan, &id, &["added", "changed", "same"]).await;
    edit(&dan, "added", "favorite", true.into()).await;

    // An owner's app can only give back what it has heard of.
    member(&olga, &id, "Dan").await;
    olga.call("vault.lock", json!({})).await;
    site.restore(&backup).await;
    until("Ben waits for an owner", async || {
        state(&ben, &id).await["message"].as_str().is_some_and(|m| m.contains("as soon as an owner"))
    })
    .await;
    olga.call("vault.unlock", json!({ "password": "a long test password" })).await;
    is(&olga, &id, "online").await;
    for rig in [&ben, &dan] {
        rig.call("share.connect", json!({ "id": id })).await;
        is(rig, &id, "online").await;
    }
    edit(&ben, "same", "host", "after".into()).await;
    for rig in [&olga, &ben, &dan] {
        sees(rig, &id, &["added", "changed", "same"]).await;
        until("the change after it", async || node(rig, "same").await["host"] == "after").await;
        assert_eq!(node(rig, "changed").await["host"], "new");
    }
    assert_eq!(node(&dan, "added").await["favorite"], true, "nothing was taken away in between");
    // Someone new gets everything from the server alone.
    let eve = join(&olga, &id, "viewer", "Eve").await;
    sees(&eve, &id, &["added", "changed", "same"]).await;
    assert_eq!(node(&eve, "changed").await["host"], "new");
    assert_eq!(doc(&cleo).await["shares"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_another_history_is_noticed() {
    let mut site = Site::new().await;
    let (olga, ben) = (person().await, person().await);
    let id = create(&site, &olga).await;
    add(&olga, &id, "first").await;
    let code = invite(&olga, &id, "owner", true, 1).await;
    ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    until("the request", async || state(&olga, &id).await["requests"].as_array().is_some_and(|r| r.len() == 1)).await;
    let ben_id = state(&olga, &id).await["requests"][0]["id"].clone();
    olga.call("share.approve", json!({ "id": id, "person": ben_id, "role": "owner" })).await;
    sees(&ben, &id, &["first"]).await;
    let backup = site.backup();
    ben.call("vault.lock", json!({})).await;
    invite(&olga, &id, "viewer", true, 1).await;
    olga.call("vault.lock", json!({})).await;
    site.restore(&backup).await;
    // Ben has not seen the last change, and makes another one in its place.
    ben.call("vault.unlock", json!({ "password": "a long test password" })).await;
    is(&ben, &id, "online").await;
    invite(&ben, &id, "viewer", true, 1).await;
    olga.call("vault.unlock", json!({ "password": "a long test password" })).await;
    is(&olga, &id, "problem").await;
    assert!(state(&olga, &id).await["message"].as_str().unwrap().contains("older backup"));
    // The way out: go without the server, and come back with an invite if wanted.
    assert!(olga.core.call("share.leave", json!({ "id": id, "keep": true })).await.is_err());
    olga.call("share.leave", json!({ "id": id, "keep": true, "force": true })).await;
    assert_eq!(doc(&olga).await["nodes"].as_array().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_keys_codes_and_servers() {
    let site = Site::new().await;
    let olga = person().await;
    let mut params = json!({ "server": site.url(), "key": "WRONG", "name": "Team", "me": "Olga" });
    assert!(refused(&olga, "share.create", params.clone()).await.contains("not the key of the server"));
    params["server"] = "http://example.com".into();
    assert!(refused(&olga, "share.create", params).await.contains("https"));
    assert_eq!(doc(&olga).await["nodes"], json!([]), "nothing half done is left");

    let id = create(&site, &olga).await;
    let code = invite(&olga, &id, "viewer", false, 1).await;
    let ben = person().await;
    let read = ben.call("share.read", json!({ "code": format!("  {}\n{} ", &code[..40], &code[40..]) })).await;
    assert_eq!(read, json!({ "name": "Team", "server": format!("{}/", site.url()) }));
    assert!(
        refused(&ben, "share.join", json!({ "code": &code[..60], "me": "Ben" })).await.contains("not an invite code")
    );

    // Another server at the same address has another certificate.
    let other = Site::new().await;
    let mut ticket = postern_share::Ticket::read(&code).unwrap();
    ticket.server = other.url();
    let problem = refused(&ben, "share.join", json!({ "code": ticket.write(), "me": "Ben" })).await;
    assert!(problem.contains("not the server that the invite was made for"), "{problem}");
    // An invite whose root is somebody else does not fool anyone into a foreign member list.
    let mut ticket = postern_share::Ticket::read(&code).unwrap();
    ticket.root = postern_share::Identity::generate().id();
    assert!(ben.core.call("share.join", json!({ "code": ticket.write(), "me": "Ben" })).await.is_err());

    ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    assert!(refused(&ben, "share.join", json!({ "code": code, "me": "Ben" })).await.contains("already"));
    let cleo = person().await;
    assert!(refused(&cleo, "share.join", json!({ "code": code, "me": "Cleo" })).await.contains("not valid any more"));

    let open = invite(&olga, &id, "viewer", false, 0).await;
    let doc = doc(&olga).await;
    let invites = doc["shares"][0]["roster"]["invites"].as_object().unwrap();
    let (open_id, _) = invites.iter().find(|(_, i)| i["uses"].is_null()).unwrap();
    assert_eq!(olga.call("share.code", json!({ "id": id, "invite": open_id })).await, open.as_str());
    olga.call("share.revoke", json!({ "id": id, "invite": open_id })).await;
    assert!(refused(&cleo, "share.join", json!({ "code": open, "me": "Cleo" })).await.contains("not valid any more"));
    // The picture for the interface has none of the keys.
    let text = serde_json::to_string(&doc["shares"]).unwrap();
    assert!(!text.contains("\"seed\"") && !text.contains("\"keys\"") && !text.contains("\"synced\""));
}
