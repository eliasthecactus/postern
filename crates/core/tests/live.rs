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

async fn finished(rig: &Rig, id: &Value) -> Value {
    for _ in 0..500 {
        let found = rig.events.lock().unwrap().iter().rev().find(|(n, e)| n == "transfer" && &e["id"] == id).cloned();
        if let Some((_, event)) = found.filter(|(_, e)| e["state"] != "running") {
            return event;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the transfer did not finish");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_can_be_browsed_changed_and_copied() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", ssh(2201)).await;
    let view = rig.open(json!({ "nodeId": id, "view": "sftp" }));
    view.connected().await;
    let s = view.id().to_owned();
    let list = rig.call("sftp.list", json!({ "id": s, "path": "files" })).await;
    let names: Vec<_> = list["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"hello.txt") && !names.contains(&".."), "{names:?}");

    let dir = format!("/home/demo/work-{}", std::process::id());
    rig.call("sftp.mkdir", json!({ "id": s, "path": dir })).await;
    let file = format!("{dir}/ä b.txt");
    rig.call("sftp.write", json!({ "id": s, "path": file, "text": "one\n", "modified": null })).await;
    rig.call("sftp.chmod", json!({ "id": s, "path": file, "mode": 0o640 })).await;
    let entry = rig.call("sftp.list", json!({ "id": s, "path": dir })).await["entries"][0].clone();
    assert_eq!((entry["mode"].as_u64(), entry["size"].as_u64()), (Some(0o640), Some(4)));
    let stale = json!({ "id": s, "path": file, "text": "two\n", "modified": 1 });
    assert!(rig.core.call("sftp.write", stale).await.is_err(), "a changed file must not be overwritten");

    let local = tempfile::tempdir().unwrap();
    let target = local.path().join("down");
    std::fs::create_dir(&target).unwrap();
    let sources = json!(["/home/demo/files", file]);
    let t = rig.call("sftp.download", json!({ "id": s, "sources": sources, "target": target })).await;
    let done = finished(&rig, &t).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(std::fs::read(target.join("files/large.bin")).unwrap().len(), 3_000_000);
    assert_eq!(std::fs::read_to_string(target.join("ä b.txt")).unwrap(), "one\n");

    let sources = json!([target.join("files")]);
    let t = rig.call("sftp.upload", json!({ "id": s, "sources": sources, "target": dir })).await;
    assert_eq!(finished(&rig, &t).await["state"], "done");
    let read = rig.call("sftp.read", json!({ "id": s, "path": format!("{dir}/files/hello.txt") })).await;
    assert_eq!(read["text"], "hello from the test bed\n");

    let to = format!("{dir}/files");
    assert!(rig.core.call("sftp.rename", json!({ "id": s, "from": file, "to": to })).await.is_err());
    rig.call("sftp.remove", json!({ "id": s, "paths": [dir] })).await;
    assert!(rig.core.call("sftp.list", json!({ "id": s, "path": dir })).await.is_err());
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
