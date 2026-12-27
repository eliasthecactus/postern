//! Runs the engine against real servers. Start them with `scripts/testbed.sh`, then
//! `POSTERN_TESTBED=1 cargo test -p postern-core --test live`.
//! Without that variable every test here returns at once.

mod common;

use std::time::Duration;

use common::{Rig, answers};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

macro_rules! needs_testbed {
    () => {
        if std::env::var_os("POSTERN_TESTBED").is_none() {
            eprintln!("skipped: POSTERN_TESTBED is not set");
            return;
        }
    };
}

fn login(user: &str) -> Value {
    json!({ "mode": "inline", "username": user, "password": { "$secret": format!("{user}-pass") } })
}

fn ssh(port: u16) -> Value {
    json!({ "name": format!("ssh {port}"), "kind": "connection", "protocol": "ssh", "host": "127.0.0.1",
            "port": port, "auth": login("demo") })
}

fn with(mut base: Value, changes: Value) -> Value {
    for (key, value) in changes.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

fn term(id: &str) -> Value {
    json!({ "nodeId": id, "cols": 100, "rows": 30 })
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_resizes_and_reports_the_exit_code() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", ssh(2201)).await;
    let view = rig.open(term(&id));
    view.connected().await;
    view.type_text("stty size; echo $TERM\n").await;
    view.until_text("30 100").await;
    view.until_text("xterm-256color").await;
    rig.call("session.resize", json!({ "id": view.id(), "cols": 72, "rows": 20 })).await;
    view.type_text("stty size\n").await;
    view.until_text("20 72").await;
    view.type_text("exit 3\n").await;
    assert_eq!(view.ended().await["state"], "closed");
    assert!(view.state.lock().unwrap().events.iter().any(|e| e["type"] == "exit" && e["status"] == 3));

    // The host key was asked for once and pinned, and the session is in the history.
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    assert_eq!(snapshot["knownHosts"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["history"][0]["username"], "demo");
    let again = rig.open(term(&id));
    again.connected().await;
    let identity = rig.prompts.lock().unwrap().iter().filter(|p| p["type"] == "identity").count();
    assert_eq!(identity, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_host_key_is_reported_and_refusable() {
    needs_testbed!();
    let rig = Rig::new(std::sync::Arc::new(|p: &Value| {
        if p["known"].as_array().is_some_and(|k| !k.is_empty()) { Value::Null } else { json!({ "decision": "always" }) }
    }))
    .await;
    let id = rig.save("nodes", ssh(2201)).await;
    rig.open(term(&id)).connected().await;
    rig.core
        .mutate(|doc| {
            doc.known_hosts[0].fingerprint = "SHA256:something-else".into();
            Ok(())
        })
        .unwrap();
    // A fresh node, so the live connection is not reused.
    let other = rig.save("nodes", ssh(2201)).await;
    let end = rig.open(term(&other)).ended().await;
    assert_eq!(end["code"], "cancelled");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_output_arrives_complete() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", ssh(2201)).await;
    let view = rig.open(term(&id));
    view.connected().await;
    view.type_text("PS1=; stty -echo; echo; seq 1 400000; echo FIN\n").await;
    // Bash adds an escape sequence after the last line.
    let tail = |b: &[u8]| String::from_utf8_lossy(&b[b.len().saturating_sub(40)..]).into_owned();
    view.until("the last line", |s| tail(&s.bytes).contains("\nFIN\r\n")).await;
    let text = view.text();
    let numbers = text.lines().filter_map(|l| l.trim().parse::<u32>().ok());
    assert!(numbers.eq(1..=400_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_asks_again_and_then_works() {
    needs_testbed!();
    let rig = Rig::new(answers(&[("Password", "demo-pass")])).await;
    let auth = json!({ "mode": "inline", "username": "demo", "password": { "$secret": "wrong" } });
    let id = rig.save("nodes", with(ssh(2201), json!({ "auth": auth }))).await;
    rig.open(term(&id)).connected().await;
    let asked = rig.prompts.lock().unwrap().iter().any(|p| p["fields"][0]["label"] == "Password");
    assert!(asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn password_and_one_time_code_are_answered_without_asking() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let auth = with(login("otp"), json!({ "totp": { "$secret": "JBSWY3DPEHPK3PXP" } }));
    let id = rig.save("nodes", with(ssh(2202), json!({ "auth": auth }))).await;
    let view = rig.open(term(&id));
    view.connected().await;
    view.type_text("whoami\n").await;
    view.until_text("otp\r\n").await;
    assert_eq!(rig.prompts.lock().unwrap().len(), 1, "only the host key was asked for");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_key_can_be_installed_and_used() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", ssh(2201)).await;
    let view = rig.open(term(&id));
    view.connected().await;
    let key =
        rig.call("key.generate", json!({ "name": "it's a \"key\"", "username": "demo", "algorithm": "ed25519" })).await;
    rig.call("key.install", json!({ "sessionId": view.id(), "credentialId": key["id"] })).await;
    let auth = json!({ "mode": "saved", "credentialId": key["id"] });
    let with_key = rig.save("nodes", with(ssh(2201), json!({ "auth": auth }))).await;
    rig.open(term(&with_key)).connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn old_algorithms_only_work_when_allowed() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let strict = rig.save("nodes", ssh(2203)).await;
    let end = rig.open(term(&strict)).ended().await;
    assert_eq!(end["state"], "failed");
    assert!(end["message"].as_str().unwrap().contains("outdated algorithms"), "{end}");
    let legacy = with(ssh(2203), json!({ "ssh": { "legacyAlgorithms": true } }));
    let legacy = rig.save("nodes", legacy).await;
    rig.open(term(&legacy)).connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn jump_host_and_both_proxies_reach_an_inner_server() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let jump = rig.save("nodes", ssh(2201)).await;
    let proxy = |mode: &str, port: u16| {
        json!({ "mode": mode, "host": "127.0.0.1", "port": port, "username": "proxy",
                "password": { "$secret": "proxy-pass" } })
    };
    let routes = [json!({ "mode": "ssh", "connectionId": jump }), proxy("socks5", 1080), proxy("http", 8888)];
    for via in routes {
        // Port 2222 listens on the server's own loopback interface, so nothing else leads there.
        let id = rig.save("nodes", with(ssh(2222), json!({ "via": via }))).await;
        let view = rig.open(term(&id));
        view.connected().await;
        view.type_text("echo via-$((40+2))\n").await;
        view.until_text("via-42").await;
    }
    let direct = rig.save("nodes", ssh(2222)).await;
    assert_eq!(rig.open(term(&direct)).ended().await["code"], "network");
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_pass_credentials_and_jump_host_down() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let folder = json!({ "name": "Site", "kind": "folder", "auth": login("demo") });
    let folder = rig.save("nodes", folder).await;
    let inherit = |port| with(ssh(port), json!({ "parent": folder, "auth": { "mode": "inherit" } }));
    let jump = rig.save("nodes", inherit(2201)).await;
    let mut site = rig.call("vault.snapshot", json!({})).await["nodes"][0].clone();
    site["via"] = json!({ "mode": "ssh", "connectionId": jump });
    // Saving the redacted copy must keep the stored password.
    rig.save("nodes", site).await;
    let inner = rig.save("nodes", inherit(2222)).await;
    rig.open(term(&inner)).connected().await;
}

async fn get_through(port: u16) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut banner = vec![0u8; 7];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut banner)).await.unwrap().unwrap();
    String::from_utf8(banner).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn local_dynamic_and_remote_forwards_carry_data() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let home = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let home_port = home.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = home.accept().await {
            stream.write_all(b"from-home").await.unwrap();
        }
    });
    let forwards = json!([
        { "id": "l", "kind": "local", "targetHost": "127.0.0.1", "targetPort": 2222 },
        { "id": "d", "kind": "dynamic" },
        { "id": "r", "kind": "remote", "bindPort": 0, "targetHost": "127.0.0.1", "targetPort": home_port },
    ]);
    let id = rig.save("nodes", with(ssh(2201), json!({ "ssh": { "forwards": forwards } }))).await;
    let view = rig.open(with(term(&id), json!({ "view": "tunnel" })));
    view.connected().await;
    let port = |name: &str| {
        let state = view.state.lock().unwrap();
        let event = state.events.iter().find(|e| e["type"] == "forward" && e["id"] == name).unwrap();
        assert_eq!(event["state"], "listening", "{event}");
        event["port"].as_u64().unwrap() as u16
    };
    assert_eq!(get_through(port("l")).await, "SSH-2.0");

    let mut socks = TcpStream::connect(("127.0.0.1", port("d"))).await.unwrap();
    socks.write_all(&[5, 1, 0]).await.unwrap();
    let mut reply = [0u8; 2];
    socks.read_exact(&mut reply).await.unwrap();
    socks.write_all(&[5, 1, 0, 3, 9]).await.unwrap();
    socks.write_all(b"localhost").await.unwrap();
    socks.write_all(&2222u16.to_be_bytes()).await.unwrap();
    let mut reply = [0u8; 17];
    socks.read_exact(&mut reply).await.unwrap();
    assert_eq!((reply[1], &reply[10..]), (0, &b"SSH-2.0"[..]));

    let shell = rig.open(term(&id));
    shell.connected().await;
    shell.type_text(&format!("exec 9<>/dev/tcp/127.0.0.1/{}; head -c 9 <&9; echo\n", port("r"))).await;
    shell.until_text("from-home").await;

    // Closing the tab closes its ports.
    let local = port("l");
    rig.call("session.close", json!({ "id": view.id() })).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(TcpStream::connect(("127.0.0.1", local)).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn files_can_be_browsed_changed_and_copied() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", ssh(2201)).await;
    let view = rig.open(json!({ "nodeId": id, "view": "sftp" }));
    view.connected().await;
    let s = view.id().to_owned();
    let list = rig.call("files.list", json!({ "id": s, "path": "files" })).await;
    let names: Vec<_> = list["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"hello.txt") && !names.contains(&".."), "{names:?}");
    assert_eq!(list["parent"], "/home/demo");

    let work = format!("work-{}", std::process::id());
    let dir = format!("/home/demo/{work}");
    rig.call("files.mkdir", json!({ "id": s, "dir": "/home/demo", "name": work })).await;
    let file = format!("{dir}/ä b.txt");
    rig.call("files.write", json!({ "id": s, "path": file, "text": "one\n", "modified": null })).await;
    rig.call("files.chmod", json!({ "id": s, "path": file, "mode": 0o640 })).await;
    let look = async || rig.call("files.list", json!({ "id": s, "path": dir })).await["entries"].clone();
    let entry = look().await[0].clone();
    assert_eq!((entry["mode"].as_u64(), entry["size"].as_u64()), (Some(0o640), Some(4)));
    let stale = json!({ "id": s, "path": file, "text": "two\n", "modified": 1 });
    assert!(rig.core.call("files.write", stale).await.is_err(), "a changed file must not be overwritten");
    // Saving keeps the permissions and leaves nothing else behind.
    rig.call("files.write", json!({ "id": s, "path": file, "text": "three\n", "modified": null })).await;
    let entries = look().await;
    assert_eq!((entries.as_array().unwrap().len(), entries[0]["mode"].as_u64()), (1, Some(0o640)));

    let local = tempfile::tempdir().unwrap();
    let target = local.path().join("down");
    std::fs::create_dir(&target).unwrap();
    let copy = async |from: Value, sources: Value, to: Value, target: Value, more: Value| {
        let mut call = json!({ "from": from, "sources": sources, "to": to, "target": target });
        call.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let id = rig.call("files.copy", call).await;
        rig.finished(&id).await
    };
    let done = copy(Value::Null, json!([]), json!(s), json!(dir), json!({})).await;
    assert_eq!(done["state"], "done", "{done}");
    let done = copy(json!(s), json!(["/home/demo/files", file]), Value::Null, json!(target), json!({})).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(std::fs::read(target.join("files/large.bin")).unwrap().len(), 3_000_000);
    assert_eq!(std::fs::read_to_string(target.join("ä b.txt")).unwrap(), "three\n");

    let up = json!([target.join("files")]);
    assert_eq!(copy(Value::Null, up.clone(), json!(s), json!(dir), json!({})).await["state"], "done");
    let hello = format!("{dir}/files/hello.txt");
    let read = async |path: &str| rig.call("files.read", json!({ "id": s, "path": path })).await["text"].clone();
    assert_eq!(read(&hello).await, "hello from the test bed\n");
    assert_eq!(rig.prompts.lock().unwrap().iter().filter(|p| p["type"] == "choice").count(), 0);

    // The same again: now somebody is asked, and the answer of the test is to replace.
    std::fs::write(target.join("files/hello.txt"), "changed here\n").unwrap();
    assert_eq!(copy(Value::Null, up.clone(), json!(s), json!(dir), json!({})).await["state"], "done");
    assert_eq!(rig.prompts.lock().unwrap().iter().filter(|p| p["type"] == "choice").count(), 1);
    assert_eq!(read(&hello).await, "changed here\n");
    copy(Value::Null, up.clone(), json!(s), json!(dir), json!({ "conflict": "keep" })).await;
    assert_eq!(read(&format!("{dir}/files/hello (2).txt")).await, "changed here\n");

    // On the server itself: a copy next to the original, and a move into a folder.
    let done = copy(json!(s), json!([file]), json!(s), json!(dir), json!({})).await;
    assert_eq!(done["state"], "done", "{done}");
    let second = format!("{dir}/ä b (2).txt");
    let done = copy(json!(s), json!([second]), json!(s), json!(format!("{dir}/files")), json!({ "cut": true })).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(read(&format!("{dir}/files/ä b (2).txt")).await, "three\n");
    assert_eq!(look().await.as_array().unwrap().len(), 2);
    let inside = copy(json!(s), json!([dir]), json!(s), json!(format!("{dir}/files")), json!({})).await;
    assert_eq!(inside["state"], "failed", "a folder must not be copied into itself");

    // A comparison names the differences, and carrying it out removes them.
    let (from, to) = (target.join("files"), format!("{dir}/files"));
    let compare =
        async || rig.call("files.compare", json!({ "from": null, "source": from, "to": s, "target": to })).await;
    std::fs::write(from.join("only-here.txt"), "x").unwrap();
    let plan = compare().await;
    assert_eq!((plan["new"].as_u64(), plan["extra"].as_u64()), (Some(1), Some(3)), "{plan}");
    let id = rig.call("files.sync", json!({ "plan": plan["id"], "delete": true })).await;
    assert_eq!(rig.finished(&id).await["state"], "done");
    let plan = compare().await;
    let left: u64 = ["new", "changed", "older", "extra"].iter().map(|k| plan[k].as_u64().unwrap()).sum();
    assert_eq!(left, 0, "{plan}");

    // Stopping leaves no half file.
    std::fs::write(local.path().join("huge.bin"), vec![7u8; 400_000_000]).unwrap();
    let call = json!({ "from": null, "sources": [local.path().join("huge.bin")], "to": s, "target": dir });
    let id = rig.call("files.copy", call).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    rig.call("files.stop", json!({ "id": id })).await;
    assert_eq!(rig.finished(&id).await["state"], "cancelled");
    let names: Vec<_> = look().await.as_array().unwrap().iter().map(|e| e["name"].clone()).collect();
    assert_eq!(names.len(), 2, "{names:?}");

    assert!(rig.core.call("files.rename", json!({ "id": s, "path": file, "name": "files" })).await.is_err());
    assert!(rig.core.call("files.rename", json!({ "id": s, "path": file, "name": "../x" })).await.is_err());
    rig.call("files.remove", json!({ "id": s, "paths": [dir] })).await;
    assert!(rig.core.call("files.list", json!({ "id": s, "path": dir })).await.is_err());
}

/// A file that belongs to someone else keeps its owner, and one that is protected stays as it is.
#[tokio::test(flavor = "multi_thread")]
async fn replaced_files_keep_their_owner() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", ssh(2201)).await;
    let view = rig.open(json!({ "nodeId": id, "view": "sftp" }));
    view.connected().await;
    let s = view.id().to_owned();
    let list = async |path: &str| rig.call("files.list", json!({ "id": s, "path": path })).await["entries"].clone();
    let find = |entries: &Value, name: &str| {
        entries.as_array().unwrap().iter().find(|e| e["name"] == name).cloned().unwrap_or_else(|| panic!("{entries}"))
    };
    let before = list("/srv/shared").await;
    let write = async |path: &str, text: &str| {
        rig.core.call("files.write", json!({ "id": s, "path": path, "text": text, "modified": null })).await
    };
    let text = format!("written by {}\n", std::process::id());
    write("/srv/shared/open.txt", &text).await.unwrap();
    assert!(write("/srv/shared/closed.txt", "no").await.is_err());
    write("/srv/shared/link.txt", &text).await.unwrap();
    let after = list("/srv/shared").await;
    assert_eq!(before.as_array().unwrap().len(), after.as_array().unwrap().len(), "{after}");
    for name in ["open.txt", "closed.txt", "link.txt"] {
        for what in ["owner", "mode", "kind"] {
            assert_eq!(find(&before, name)[what], find(&after, name)[what], "{name} {what}");
        }
    }
    let read = rig.call("files.read", json!({ "id": s, "path": "/srv/shared/open.txt" })).await;
    assert_eq!(read["text"], text);
}

#[tokio::test(flavor = "multi_thread")]
async fn telnet_signs_in() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let node = json!({ "name": "t", "kind": "connection", "protocol": "telnet", "host": "127.0.0.1", "port": 2301 });
    let id = rig.save("nodes", node).await;
    let view = rig.open(term(&id));
    view.connected().await;
    view.until_text("login:").await;
    view.type_text("demo\r").await;
    view.until_text("assword:").await;
    view.type_text("demo-pass\r").await;
    view.until_text("$ ").await;
    view.type_text("stty size\r").await;
    view.until_text("30 100").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn local_shell_runs() {
    let rig = Rig::new(answers(&[])).await;
    let program = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
    let node = json!({ "name": "l", "kind": "connection", "protocol": "local", "local": { "shell": program } });
    let id = rig.save("nodes", node).await;
    let view = rig.open(term(&id));
    view.connected().await;
    if cfg!(windows) {
        // The Windows console asks where the cursor is and waits for the terminal to answer.
        view.until_text("\u{1b}[6n").await;
        view.type_text("\u{1b}[1;1R").await;
    }
    view.type_text(if cfg!(windows) { "set /a 40+2\r\n" } else { "echo $((40+2))\n" }).await;
    view.until_text("42").await;
}

/// Speaks just enough RFB to get past the engine's own handshake and read the desktop size.
async fn vnc_size(rig: &Rig, node: Value) -> (u16, u16) {
    let id = rig.save("nodes", node).await;
    let view = rig.open(json!({ "nodeId": id }));
    view.connected().await;
    view.type_text("RFB 003.008\n").await;
    view.type_text("\u{1}").await;
    view.until("the security result", |s| s.bytes.len() >= 18).await;
    view.type_text("\u{1}").await;
    view.until("the server's screen", |s| s.bytes.len() >= 18 + 24).await;
    let bytes = view.state.lock().unwrap().bytes.clone();
    (u16::from_be_bytes([bytes[18], bytes[19]]), u16::from_be_bytes([bytes[20], bytes[21]]))
}

#[tokio::test(flavor = "multi_thread")]
async fn vnc_with_password_and_with_tls_and_user() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let vnc = |port: u16, auth: Value| json!({ "name": "v", "kind": "connection", "protocol": "vnc", "host": "127.0.0.1", "port": port, "auth": auth });
    let password = json!({ "mode": "inline", "password": { "$secret": "demo-vnc" } });
    // The first server lets its clients change the size, the second keeps it.
    let (width, height) = vnc_size(&rig, vnc(5901, password)).await;
    assert!(width >= 200 && height >= 200, "{width} x {height}");
    assert_eq!(rig.prompts.lock().unwrap().len(), 0);
    assert_eq!(vnc_size(&rig, vnc(5902, login("demo"))).await, (900, 600));
    assert_eq!(rig.prompts.lock().unwrap()[0]["type"], "identity", "the certificate was shown");

    let wrong = json!({ "mode": "inline", "password": { "$secret": "nope" } });
    let id = rig.save("nodes", vnc(5901, wrong)).await;
    let end = rig.open(json!({ "nodeId": id })).ended().await;
    assert_eq!(end["code"], "auth", "{end}");
}

fn rdp(port: u16, options: Value) -> Value {
    json!({ "name": "r", "kind": "connection", "protocol": "rdp", "host": "127.0.0.1", "port": port,
            "auth": login("demo"), "rdp": with(json!({ "clipboard": false, "sound": false }), options) })
}

/// xrdp has one desktop per user, and a new client takes it over. The tests that use it take turns.
static DESKTOP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn drawn(seen: &common::Seen) -> usize {
    seen.frames.iter().filter(|f| f[0] == 1).map(|f| f.len() - 12).sum()
}

/// The pixels that are not black. A session that never got a desktop is all black.
fn lit(seen: &common::Seen) -> usize {
    let frames = seen.frames.iter().filter(|f| f[0] == 1);
    frames.flat_map(|f| f[12..].as_chunks::<4>().0).filter(|p| p[..3] != [0, 0, 0]).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn rdp_over_tls_draws_and_takes_input() {
    needs_testbed!();
    let _turn = DESKTOP.lock().await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", rdp(3389, json!({ "nla": false }))).await;
    let view = rig.open(json!({ "nodeId": id, "width": 1024, "height": 768, "scale": 100 }));
    view.connected().await;
    view.until("a full screen", |s| drawn(s) >= 1024 * 768 * 4).await;
    view.until("a desktop", |s| lit(s) > 100_000).await;
    let input = json!([{ "k": "move", "x": 200, "y": 200 }, { "k": "button", "b": 0, "d": true },
                       { "k": "button", "b": 0, "d": false }, { "k": "key", "c": 30, "d": true },
                       { "k": "key", "c": 30, "d": false }]);
    rig.call("session.input", json!({ "id": view.id(), "events": input })).await;
    rig.call("session.close", json!({ "id": view.id() })).await;
    assert_eq!(view.ended().await["state"], "closed");
}

#[tokio::test(flavor = "multi_thread")]
async fn rdp_with_nla_checks_the_certificate_and_the_password() {
    needs_testbed!();
    let _turn = DESKTOP.lock().await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", rdp(3390, json!({}))).await;
    let view = rig.open(json!({ "nodeId": id, "width": 1024, "height": 700, "scale": 100 }));
    view.connected().await;
    assert_eq!(rig.prompts.lock().unwrap()[0]["type"], "identity");
    view.until("pixels", |s| lit(s) > 100_000).await;
    rig.call("session.close", json!({ "id": view.id() })).await;

    let wrong = json!({ "mode": "inline", "username": "demo", "password": { "$secret": "nope" } });
    let id = rig.save("nodes", with(rdp(3390, json!({})), json!({ "auth": wrong }))).await;
    let end = rig.open(json!({ "nodeId": id, "width": 1024, "height": 700, "scale": 100 })).ended().await;
    assert_eq!(end["state"], "failed", "{end}");
    assert_eq!(end["code"], "auth", "{end}");
}

/// Someone drags the edge of the window while the desktop is drawing. The session must live through it.
#[tokio::test(flavor = "multi_thread")]
async fn rdp_survives_being_resized() {
    needs_testbed!();
    let _turn = DESKTOP.lock().await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", rdp(3389, json!({ "nla": false }))).await;
    let view = rig.open(json!({ "nodeId": id, "width": 1024, "height": 768, "scale": 100 }));
    view.connected().await;
    view.until("a desktop", |s| lit(s) > 100_000).await;
    for step in 1..=12 {
        let (w, h) = (1024 + step * 32, 768 + (step % 3) * 40);
        let events = json!([{ "k": "resize", "w": w, "h": h, "scale": 100 },
                            { "k": "move", "x": 100 + step * 20, "y": 200 + step * 10 }]);
        rig.call("session.input", json!({ "id": view.id(), "events": events })).await;
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    }
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let events = view.state.lock().unwrap().events.clone();
    let states: Vec<_> = events.iter().filter(|e| e["type"] == "status").map(|e| &e["state"]).collect();
    assert_eq!(states.last().unwrap().as_str(), Some("connected"), "{events:?}");
    let size = events.iter().rev().find(|e| e["type"] == "size").expect("a size");
    assert_eq!(size["width"], 1024 + 12 * 32, "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rdp_through_a_jump_host() {
    needs_testbed!();
    let _turn = DESKTOP.lock().await;
    let rig = Rig::new(answers(&[])).await;
    let jump = rig.save("nodes", ssh(2201)).await;
    let via = json!({ "mode": "ssh", "connectionId": jump });
    let id = rig.save("nodes", with(rdp(3389, json!({ "nla": false })), json!({ "via": via }))).await;
    let view = rig.open(json!({ "nodeId": id, "width": 800, "height": 600, "scale": 100 }));
    view.connected().await;
    view.until("pixels", |s| lit(s) > 100_000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn openbao_supplies_the_login() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let provider = |changes: Value| {
        with(json!({ "name": "Bao", "kind": "hashicorpVault", "url": "http://127.0.0.1:8200" }), changes)
    };
    let methods = [
        json!({ "method": "token", "token": { "$secret": "root-token" } }),
        json!({ "method": "userpass", "username": "alice", "password": { "$secret": "alice-pass" } }),
    ];
    for method in methods {
        let id = rig.save("providers", provider(method)).await;
        let found = rig.call("provider.search", json!({ "id": id, "query": "servers/" })).await;
        assert_eq!(found[0]["id"], "servers/web");
        let auth = json!({ "mode": "pam", "providerId": id, "secretId": "servers/web" });
        let node = rig.save("nodes", with(ssh(2201), json!({ "auth": auth }))).await;
        rig.open(term(&node)).connected().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn probe_sees_which_hosts_answer() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let up = rig.save("nodes", ssh(2201)).await;
    let down = rig.save("nodes", ssh(1)).await;
    let result = rig.call("net.probe", json!({ "ids": [up, down] })).await;
    let ms = |id: &str| result.as_array().unwrap().iter().find(|r| r["id"] == id).unwrap()["ms"].clone();
    assert!(ms(&up).is_number() && ms(&down).is_null(), "{result}");
}

/// Someone who copies and pastes on the desktop, over a second connection. xrdp gives demo one desktop.
async fn on_the_desktop(rig: &Rig, command: &str) -> String {
    let id = rig.save("nodes", ssh(2201)).await;
    let find = "export DISPLAY=$(ls -t /tmp/.X11-unix | sed -n 's/^X\\([0-9][0-9]\\)$/:\\1/p' | head -1)";
    let answers = run_on(rig, &[&id], &format!("{find}; {command}")).await;
    answers[0]["output"].as_str().unwrap().to_owned()
}

/// Runs a command and returns the last word of every server, in the order of the ids.
async fn run_on(rig: &Rig, ids: &[&str], body: &str) -> Vec<Value> {
    let run = rig
        .call("snippet.run", json!({ "ids": ids, "body": body, "answers": { "Word": "two words" }, "seconds": 20 }))
        .await;
    let of_run = |events: &[(String, Value)], check: &dyn Fn(&Value) -> bool| {
        events.iter().rev().find(|(n, e)| n == "run" && e["id"] == run && check(e)).map(|(_, e)| e.clone())
    };
    for _ in 0..1500 {
        let events = rig.events.lock().unwrap().clone();
        if of_run(&events, &|e| e["state"] == "over").is_some() {
            return ids.iter().map(|id| of_run(&events, &|e| e["nodeId"] == *id).unwrap()).collect();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the command did not finish");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_command_runs_on_many_servers() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let good = rig.save("nodes", with(ssh(2201), json!({ "name": "Web server 1" }))).await;
    let old = rig.save("nodes", with(ssh(2203), json!({ "ssh": { "legacyAlgorithms": true } }))).await;
    let gone = rig.save("nodes", ssh(1)).await;
    let evil = rig.save("nodes", with(ssh(2201), json!({ "name": "one $(id)" }))).await;
    let body = "echo {username}@{port}: {name} {ask:Word}; read -r x || echo nobody; exit $(({port} - 2201))";
    let found = run_on(&rig, &[&good, &old, &gone, &evil], body).await;
    assert_eq!(found[0]["output"], "demo@2201: Web server 1 two words\nnobody\n", "{found:?}");
    assert_eq!((&found[0]["state"], &found[0]["status"]), (&json!("done"), &json!(0)));
    assert_eq!((&found[1]["state"], &found[1]["status"]), (&json!("failed"), &json!(2)), "{found:?}");
    assert_eq!((&found[2]["state"], &found[2]["status"]), (&json!("failed"), &Value::Null), "{found:?}");
    // Whoever chooses the name of a connection must not choose what runs on the server.
    assert_eq!((&found[3]["state"], &found[3]["output"]), (&json!("failed"), &json!("")), "{found:?}");
    let late = rig.call("snippet.run", json!({ "ids": [good], "body": "sleep 30", "answers": {}, "seconds": 1 })).await;
    for _ in 0..200 {
        let events = rig.events.lock().unwrap().clone();
        if let Some((_, e)) = events.iter().find(|(n, e)| n == "run" && e["id"] == late && e["state"] == "failed") {
            assert_eq!(e["message"], "Stopped after 1 seconds.");
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("a command that takes too long must end");
}

#[tokio::test(flavor = "multi_thread")]
async fn vault_signs_a_key_and_an_authority_vouches_for_the_server() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    // The server on 2204 takes nothing but certificates.
    let plain = rig.save("nodes", ssh(2204)).await;
    assert_eq!(rig.open(term(&plain)).ended().await["state"], "failed");

    let method = json!({ "method": "userpass", "username": "alice", "password": { "$secret": "alice-pass" } });
    let bao = with(json!({ "name": "Bao", "kind": "hashicorpVault", "url": "http://127.0.0.1:8200" }), method);
    let bao = rig.save("providers", bao).await;
    let signed = |user: &str| {
        let auth = json!({ "mode": "pam", "providerId": bao, "secretId": format!("ssh-sign:ssh/demo/{user}") });
        with(ssh(2204), json!({ "auth": auth }))
    };
    let id = rig.save("nodes", signed("demo")).await;
    let view = rig.open(term(&id));
    assert_eq!(view.connected().await, "demo");
    view.type_text("echo in-$((40+2))\n").await;
    view.until_text("in-42").await;
    let other = rig.save("nodes", signed("root")).await;
    assert_eq!(rig.open(term(&other)).ended().await["state"], "failed", "Vault signs for demo only");

    // Another computer that has never seen the server, but trusts whoever vouches for it.
    let files = rig.save("nodes", ssh(2201)).await;
    let files = rig.open(json!({ "nodeId": files, "view": "sftp" }));
    files.connected().await;
    let read = rig.call("files.read", json!({ "id": files.id(), "path": "/etc/tb/host_ca.pub" })).await;
    let fresh = Rig::new(answers(&[])).await;
    fresh.call("host.trust", json!({ "hosts": "127.0.0.1", "key": read["text"] })).await;
    fresh.open(term(&fresh.save("nodes", ssh(2204)).await)).ended().await;
    let asked = fresh.prompts.lock().unwrap().iter().filter(|p| p["type"] == "identity").count();
    assert_eq!(asked, 0, "the certificate of the server is enough");
    // The authority says nothing about a server without a certificate.
    fresh.open(term(&fresh.save("nodes", ssh(2203)).await)).ended().await;
    fresh.open(term(&fresh.save("nodes", ssh(2201)).await)).connected().await;
    let asked = fresh.prompts.lock().unwrap().iter().filter(|p| p["type"] == "identity").count();
    assert!(asked > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn rdp_shares_text_pictures_files_and_folders() {
    needs_testbed!();
    let _turn = DESKTOP.lock().await;
    let rig = Rig::new(answers(&[])).await;
    let folder = rig.dir().join("for the desktop");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "from this computer\n").unwrap();
    // xrdp remembers the client that could do the least, for as long as the desktop lives.
    on_the_desktop(&rig, "kill $(pidof Xorg) 2>/dev/null; while pidof xrdp-chansrv >/dev/null; do sleep 0.2; done")
        .await;
    let options = json!({ "nla": false, "clipboard": true, "clipboardFiles": true,
                          "drives": [{ "name": "Work", "path": folder, "readOnly": false }] });
    let id = rig.save("nodes", rdp(3389, options)).await;
    let view = rig.open(json!({ "nodeId": id, "width": 1024, "height": 768, "scale": 100 }));
    view.connected().await;
    view.until("a desktop", |s| lit(s) > 100_000).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let focus = async || {
        rig.call("session.input", json!({ "id": view.id(), "events": [{ "k": "clipboard" }] })).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
    };
    let clip = "timeout 5 xclip -selection clipboard";

    // From here to there.
    rig.call("clipboard.write", json!({ "text": "Grüsse von hier" })).await;
    focus().await;
    assert_eq!(on_the_desktop(&rig, &format!("{clip} -o")).await, "Grüsse von hier");

    // From there to here.
    on_the_desktop(&rig, "printf 'back from there' | setsid xclip -selection clipboard >/dev/null 2>&1").await;
    let mut text = Value::Null;
    for _ in 0..100 {
        text = rig.call("clipboard.read", json!({})).await;
        if text == "back from there" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(text, "back from there");

    // A picture in both directions.
    let red = [[200, 10, 20, 255]; 6].concat();
    let picture = |pixels: &[u8]| postern_core::Picture { width: 3, height: 2, pixels: pixels.to_vec() };
    rig.core.clipboard.write_picture(picture(&red)).unwrap();
    focus().await;
    let seen = on_the_desktop(&rig, &format!("{clip} -o -t image/bmp | od -An -tu1 -j54 -N3")).await;
    assert_eq!(seen.split_whitespace().collect::<Vec<_>>(), ["20", "10", "200"], "blue comes first in a .bmp file");
    let make = "import struct,sys; sys.stdout.buffer.write(b'BM' + struct.pack('<IHHIIiiHHIIiiII', 78, 0, 0, 54, 40, 3, 2, 1, 24, 0, 24, 0, 0, 0, 0) \
                + (bytes([30, 200, 10]) * 3 + bytes(3)) * 2)";
    let copy = format!(
        "python3 -c \"{make}\" > /tmp/green.bmp; setsid xclip -selection clipboard -t image/bmp /tmp/green.bmp >/dev/null 2>&1"
    );
    on_the_desktop(&rig, &copy).await;
    let green = [[10, 200, 30, 255]; 6].concat();
    let mut found = None;
    for _ in 0..100 {
        found = rig.core.clipboard.read_picture().map(|p| p.pixels);
        if found.as_ref() == Some(&green) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(found, Some(green));

    // A folder of this computer, in both directions.
    let seen =
        on_the_desktop(&rig, "cat ~/thinclient_drives/Work/note.txt; echo there > ~/thinclient_drives/Work/new.txt")
            .await;
    assert_eq!(seen, "from this computer\n");
    assert_eq!(std::fs::read_to_string(folder.join("new.txt")).unwrap(), "there\n");

    // Files that are copied here can be pasted there. xrdp shows them in a folder of its own.
    let files = [folder.join("note.txt"), folder.join("new.txt")];
    rig.core.clipboard.write_files(&files).unwrap();
    focus().await;
    let list = on_the_desktop(&rig, &format!("{clip} -o -t text/uri-list")).await;
    assert!(list.contains("note.txt") && list.contains("new.txt"), "{list}");
    let seen = on_the_desktop(&rig, "cat ~/thinclient_drives/.clipboard/note.txt").await;
    assert_eq!(seen, "from this computer\n");

    // And files that are copied there are named here, and fetched when somebody wants them.
    let copy = "printf 'file:///home/demo/files/hello.txt\\r\\nfile:///home/demo/files/large.bin\\r\\n' \
                | setsid xclip -selection clipboard -t text/uri-list >/dev/null 2>&1";
    on_the_desktop(&rig, copy).await;
    view.until("the names", |s| s.events.iter().any(|e| e["type"] == "copied" && e["count"] == 2)).await;
    let target = tempfile::tempdir().unwrap();
    let id = rig.call("clipboard.fetch", json!({ "id": view.id(), "folder": target.path() })).await;
    let done = rig.finished(&id).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(std::fs::read_to_string(target.path().join("hello.txt")).unwrap(), "hello from the test bed\n");
    assert_eq!(std::fs::read(target.path().join("large.bin")).unwrap().len(), 3_000_000);

    rig.call("session.close", json!({ "id": view.id() })).await;
    view.ended().await;
}
