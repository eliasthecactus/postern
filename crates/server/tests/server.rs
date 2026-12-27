//! Talks to the server the way someone would who does not play by the rules of the app.

use std::{net::SocketAddr, sync::Arc};

use futures_util::{SinkExt, StreamExt};
use postern_server::Server;
use postern_share::{
    Ask, Call, Code, Identity, Item, Key, Op, Person, Request, Role, Roster, Say, Signed, Without, crypto,
    roster::key_context,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

const SPACE: &str = "space-0001";

struct Site {
    _dir: tempfile::TempDir,
    server: Arc<Server>,
    address: SocketAddr,
}

async fn site() -> Site {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::open(dir.path()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(server.clone().run(listener, None));
    Site { _dir: dir, server, address }
}

struct Talk {
    socket: WebSocketStream<TcpStream>,
    nonce: String,
}

impl Talk {
    async fn new(site: &Site) -> Self {
        let stream = TcpStream::connect(site.address).await.unwrap();
        let (mut socket, _) = client_async(format!("ws://{}/v1", site.address), stream).await.unwrap();
        let Message::Text(hello) = socket.next().await.unwrap().unwrap() else { panic!() };
        let hello: Value = serde_json::from_str(&hello).unwrap();
        Self { socket, nonce: hello["nonce"].as_str().unwrap().to_owned() }
    }

    async fn ask(&mut self, ask: Ask) -> Result<Value, (Code, String)> {
        self.socket.send(Message::text(serde_json::to_string(&Call { n: 7, ask }).unwrap())).await.unwrap();
        loop {
            match self.socket.next().await.unwrap().unwrap() {
                Message::Text(text) => match serde_json::from_str(&text).unwrap() {
                    Say::Answer { n: 7, ok } => return Ok(ok),
                    Say::Refusal { n: 7, error } => return Err((error.code, error.message)),
                    _ => {}
                },
                Message::Ping(_) => {}
                other => panic!("{other:?}"),
            }
        }
    }

    async fn enter(&mut self, who: &Identity) -> Result<Value, (Code, String)> {
        let sig = who.sign("enter", &[&self.nonce, SPACE, &who.id()]);
        self.ask(Ask::Enter { space: SPACE.into(), id: who.id(), sig }).await
    }

    async fn over(&mut self) {
        while let Some(Ok(message)) = self.socket.next().await {
            if matches!(message, Message::Close(_)) {
                return;
            }
        }
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

struct Team {
    site: Site,
    roster: Roster,
    key: Key,
    owner: Identity,
    talk: Talk,
}

async fn team() -> Team {
    let (site, owner, key) = (site().await, Identity::generate(), crypto::random_key());
    let mut roster = Roster::new(SPACE, &owner.id());
    let wrapped = crypto::wrap(&key, &owner.lock(), &key_context(SPACE, 1, &owner.id())).unwrap();
    let person = Person::new(SPACE, &owner, "Olga");
    let first = roster.sign(&owner, now(), Op::Create { space: SPACE.into(), person, key: wrapped });
    roster.apply(&first).unwrap();
    let mut talk = Talk::new(&site).await;
    let create = |key: &str| Ask::Create { space: SPACE.into(), server_key: key.into(), first: first.clone() };
    assert_eq!(talk.ask(create("nope")).await.unwrap_err().0, Code::Refused);
    talk.ask(create(site.server.key())).await.unwrap();
    assert!(talk.ask(create(site.server.key())).await.unwrap_err().1.contains("exists already"));
    assert_eq!(talk.enter(&owner).await.unwrap()["standing"], "member");
    Team { site, roster, key, owner, talk }
}

impl Team {
    async fn append(&mut self, op: Op) {
        let entry = self.roster.sign(&self.owner, now(), op);
        self.roster.apply(&entry).unwrap();
        self.talk.ask(Ask::Append { entry }).await.unwrap();
    }

    async fn member(&mut self, role: Role) -> Identity {
        let who = Identity::generate();
        let person = Person::new(SPACE, &who, "Someone");
        self.append(Op::Add { person, role, invite: String::new(), key: "k".into() }).await;
        who
    }

    fn item(&self, by: &Identity, id: &str, version: u64) -> Item {
        Item::seal(by, &self.key, SPACE, self.roster.epoch, id, version, now(), b"hello")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_get_nothing() {
    let mut team = team().await;
    let item = team.item(&team.owner, "item-0001", 1);
    team.talk.ask(Ask::Put { item: item.clone() }).await.unwrap();
    let eve = Identity::generate();
    let mut talk = Talk::new(&team.site).await;
    assert_eq!(talk.ask(Ask::Items { after: 0 }).await.unwrap_err().0, Code::Refused);
    // Not a member, and an unknown vault: the answer is the same.
    let first = talk.enter(&eve).await.unwrap_err();
    let sig = eve.sign("enter", &[&talk.nonce, "space-0002", &eve.id()]);
    let second = talk.ask(Ask::Enter { space: "space-0002".into(), id: eve.id(), sig }).await.unwrap_err();
    assert!(first == second && first.0 == Code::Unknown);
    // A signature that was made for another connection.
    let id = team.owner.id();
    let sig = team.owner.sign("enter", &[&team.talk.nonce, SPACE, &id]);
    assert_eq!(talk.ask(Ask::Enter { space: SPACE.into(), id, sig }).await.unwrap_err().0, Code::Refused);
    assert_eq!(talk.ask(Ask::Log { from: 0 }).await.unwrap_err().0, Code::Refused);
    talk.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_editors_change_entries_and_only_forward() {
    let mut team = team().await;
    let (editor, viewer) = (team.member(Role::Editor).await, team.member(Role::Viewer).await);
    let mut talk = Talk::new(&team.site).await;
    talk.enter(&viewer).await.unwrap();
    let put = |item: &Item| Ask::Put { item: item.clone() };
    assert_eq!(talk.ask(put(&team.item(&viewer, "item-0001", 1))).await.unwrap_err().0, Code::Refused);
    let foreign = team.item(&editor, "item-0001", 1);
    assert_eq!(talk.ask(put(&foreign)).await.unwrap_err().0, Code::Refused, "in the name of someone else");
    assert_eq!(talk.ask(Ask::Requests {}).await.unwrap_err().0, Code::Refused);

    let mut talk = Talk::new(&team.site).await;
    talk.enter(&editor).await.unwrap();
    let first = team.item(&editor, "item-0001", 1);
    let mut forged = first.clone();
    forged.blob = team.item(&editor, "item-0001", 1).blob;
    assert!(talk.ask(put(&forged)).await.unwrap_err().1.contains("signature"));
    assert_eq!(talk.ask(put(&first)).await.unwrap(), json!({ "seq": 1 }));
    assert_eq!(talk.ask(put(&first)).await.unwrap_err().0, Code::Outdated, "again");
    assert_eq!(talk.ask(put(&team.item(&editor, "item-0001", 3))).await.unwrap_err().0, Code::Outdated);
    assert_eq!(talk.ask(put(&team.item(&editor, "../../etc", 1))).await.unwrap_err().0, Code::Refused);
    let big = Item::seal(&editor, &team.key, SPACE, 1, "item-0002", 1, now(), &vec![0; 500_000]);
    assert!(talk.ask(put(&big)).await.unwrap_err().1.contains("too large"));
    talk.ask(put(&team.item(&editor, "item-0001", 2))).await.unwrap();
    let all = talk.ask(Ask::Items { after: 0 }).await.unwrap();
    assert_eq!((all["items"].as_array().unwrap().len(), &all["seq"], &all["more"]), (1, &json!(2), &json!(false)));

    // After a new key, nothing arrives with the old one, and rights end while someone is connected.
    let old = team.item(&editor, "item-0001", 3);
    let id = editor.id();
    let rotation = team.roster.rotation(now(), Without::Member(&id), &team.key).unwrap().0;
    let before = team.roster.next;
    team.append(Op::Remove { id, rotation }).await;
    assert_eq!(talk.ask(put(&old)).await.unwrap_err().0, Code::Refused);
    assert_eq!(talk.ask(Ask::Items { after: 0 }).await.unwrap_err().0, Code::Refused);
    let old = Item::seal(&team.owner, &team.key, SPACE, 1, "item-0001", 3, now(), b"x");
    assert_eq!(team.talk.ask(put(&old)).await.unwrap_err().0, Code::Outdated);
    // The member list is readable up to the entry that says so, and not beyond.
    team.member(Role::Viewer).await;
    let log: Vec<Signed> = serde_json::from_value(talk.ask(Ask::Log { from: 0 }).await.unwrap()).unwrap();
    assert_eq!(log.len() as u64, before + 1);
    assert_eq!(talk.enter(&editor).await.unwrap()["standing"], "former");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_member_list_is_judged_here_too() {
    let mut team = team().await;
    let viewer = team.member(Role::Viewer).await;
    let mut talk = Talk::new(&team.site).await;
    talk.enter(&viewer).await.unwrap();
    let up = Op::Role { id: viewer.id(), role: Role::Owner, rotation: None };
    let entry = team.roster.sign(&viewer, now(), up);
    assert_eq!(talk.ask(Ask::Append { entry }).await.unwrap_err().0, Code::Refused);
    let entry = team.roster.sign(&team.owner, now(), Op::Close {});
    assert_eq!(talk.ask(Ask::Append { entry }).await.unwrap_err().0, Code::Refused, "someone else's entry");
    let entry = team.roster.sign(&viewer, now() - 4000, Op::Leave {});
    assert!(talk.ask(Ask::Append { entry }).await.unwrap_err().1.contains("clock"));

    let invite = Identity::generate();
    let (id, lock) = (invite.id(), invite.lock());
    team.append(Op::Invite { id, lock, role: Role::Viewer, approval: true, uses: 1, expires: 0, key: None }).await;
    let mut guest = Talk::new(&team.site).await;
    assert_eq!(guest.enter(&invite).await.unwrap()["standing"], "invited");
    assert_eq!(guest.ask(Ask::Items { after: 0 }).await.unwrap_err().0, Code::Refused);
    let ben = Identity::generate();
    let person = Person::new(SPACE, &ben, "Ben");
    let mut request = Request::new(SPACE, &invite, person.clone(), now());
    request.at += 1;
    assert!(guest.ask(Ask::Request { request }).await.unwrap_err().1.contains("signature"));
    let request = Request::new(SPACE, &invite, person, now());
    guest.ask(Ask::Request { request }).await.unwrap();
    assert_eq!(guest.enter(&ben).await.unwrap()["standing"], "waiting");
    assert_eq!(guest.ask(Ask::Log { from: 0 }).await.unwrap_err().0, Code::Refused);
    assert_eq!(team.talk.ask(Ask::Requests {}).await.unwrap()[0]["person"]["name"], "Ben");
    team.talk.ask(Ask::Refuse { id: ben.id() }).await.unwrap();
    assert_eq!(guest.enter(&ben).await.unwrap_err().0, Code::Unknown);
}

#[tokio::test(flavor = "multi_thread")]
async fn everything_is_there_after_a_restart() {
    let mut team = team().await;
    let editor = team.member(Role::Editor).await;
    team.talk.ask(Ask::Put { item: team.item(&team.owner, "item-0001", 1) }).await.unwrap();
    let again = Server::open(team.site._dir.path()).unwrap();
    assert_eq!(again.key(), team.site.server.key());
    assert!(again.overview().unwrap()[0].contains("1 entries, members: "));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    team.site.address = listener.local_addr().unwrap();
    tokio::spawn(again.run(listener, None));
    let mut talk = Talk::new(&team.site).await;
    assert_eq!(talk.enter(&editor).await.unwrap()["standing"], "member");
    assert_eq!(talk.ask(Ask::Put { item: team.item(&editor, "item-0001", 2) }).await.unwrap(), json!({ "seq": 2 }));
}

async fn http(site: &Site, request: &str) -> String {
    let mut stream = TcpStream::connect(site.address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = vec![0; 4096];
    let n = stream.read(&mut answer).await.unwrap();
    String::from_utf8_lossy(&answer[..n]).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_requests_and_web_pages() {
    let site = site().await;
    assert!(http(&site, "GET /health HTTP/1.1\r\nHost: x\r\n\r\n").await.starts_with("HTTP/1.1 200"));
    assert!(http(&site, "GET / HTTP/1.1\r\nHost: x\r\n\r\n").await.contains("This is a Postern server"));
    assert!(http(&site, "GET /v1 HTTP/1.1\r\nHost: x\r\n\r\n").await.starts_with("HTTP/1.1 426"));
    let upgrade = "GET /v1 HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
        Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    assert!(http(&site, &format!("{upgrade}Origin: https://evil.example\r\n\r\n")).await.starts_with("HTTP/1.1 403"));
    assert!(http(&site, &format!("{upgrade}\r\n")).await.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn nobody_else_on_the_machine_can_read_the_files() {
    use std::os::unix::fs::PermissionsExt;
    let team = team().await;
    let dir = team.site._dir.path().join("deep").join("data");
    let server = Server::open(&dir).unwrap();
    let copy = dir.join("copy.db");
    std::fs::write(&copy, "an older copy, for everyone").unwrap();
    // Every night again, and the one before is replaced.
    server.backup(&copy).unwrap();
    server.backup(&copy).unwrap();
    postern_server::tls::Tls::open(None, &dir).unwrap();
    let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for file in ["postern.db", "postern.db-wal", "postern.db-shm", "server.key", "copy.db"] {
        assert_eq!(mode(&dir.join(file)), 0o600, "{file}");
    }
    assert_eq!(mode(&dir), 0o700);
    std::fs::rename(&copy, dir.join("postern.db")).unwrap();
    for file in ["postern.db-wal", "postern.db-shm"] {
        std::fs::remove_file(dir.join(file)).unwrap();
    }
    assert_eq!(Server::open(&dir).unwrap().key(), server.key(), "and it can be restored");
}

#[tokio::test(flavor = "multi_thread")]
async fn unusual_content_stops_nobody() {
    let mut team = team().await;
    let editor = team.member(Role::Editor).await;
    let mut item = team.item(&editor, "item-0001", 1);
    // Signed as it is. The server cannot know that no app would write this. It has more bytes than characters.
    item.blob = "\u{1F600}".repeat(100_000);
    let parts = [item.version.to_string(), item.epoch.to_string(), item.at.to_string()];
    let hash = crypto::hash(item.blob.as_bytes());
    item.sig = editor.sign("item", &[SPACE, &item.id, &parts[0], &parts[1], &parts[2], &hash]);
    let mut talk = Talk::new(&team.site).await;
    talk.enter(&editor).await.unwrap();
    talk.ask(Ask::Put { item }).await.unwrap();

    let again = Server::open(team.site._dir.path()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    team.site.address = listener.local_addr().unwrap();
    tokio::spawn(again.run(listener, None));
    let mut talk = Talk::new(&team.site).await;
    talk.enter(&team.owner).await.unwrap();
    talk.ask(Ask::Put { item: team.item(&team.owner, "item-0001", 2) }).await.unwrap();
    let mut other = Talk::new(&team.site).await;
    other.enter(&editor).await.unwrap();
    let found = other.ask(Ask::Get { ids: vec!["item-0001".into(), "item-0002".into()] }).await.unwrap();
    assert_eq!((found["items"].as_array().unwrap().len(), &found["items"][0]["version"]), (1, &json!(2)));
    let many = (0..9).map(|n| format!("item-{n:04}")).collect();
    assert!(other.ask(Ask::Get { ids: many }).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_cannot_fill_the_memory() {
    let team = team().await;
    let mut talk = Talk::new(&team.site).await;
    let space = "x".repeat(200_000);
    let ask = Ask::Enter { space, id: team.owner.id(), sig: String::new() };
    let _ = talk.socket.send(Message::text(serde_json::to_string(&Call { n: 1, ask }).unwrap())).await;
    talk.over().await;
    let mut talk = Talk::new(&team.site).await;
    talk.enter(&team.owner).await.unwrap();
    let mut item = team.item(&team.owner, "item-0001", 1);
    item.blob = "x".repeat(1_000_000);
    assert!(talk.ask(Ask::Put { item }).await.is_err(), "refused, but heard");
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_ends_with_the_invite() {
    let mut team = team().await;
    let (invite, ben) = (Identity::generate(), Identity::generate());
    let op = Op::Invite {
        id: invite.id(),
        lock: invite.lock(),
        role: Role::Viewer,
        approval: true,
        uses: 0,
        expires: 0,
        key: None,
    };
    team.append(op).await;
    let mut talk = Talk::new(&team.site).await;
    talk.enter(&invite).await.unwrap();
    let request = postern_share::Request::new(SPACE, &invite, postern_share::Person::new(SPACE, &ben, "Ben"), now());
    talk.ask(Ask::Request { request }).await.unwrap();
    let mut waiting = Talk::new(&team.site).await;
    assert_eq!(waiting.enter(&ben).await.unwrap()["standing"], "waiting");
    team.append(Op::Revoke { id: invite.id(), rotation: None }).await;
    assert_eq!(waiting.enter(&ben).await.unwrap_err().0, Code::Unknown);
    let mut owner = Talk::new(&team.site).await;
    owner.enter(&team.owner).await.unwrap();
    assert_eq!(owner.ask(Ask::Requests {}).await.unwrap(), json!([]));
}
