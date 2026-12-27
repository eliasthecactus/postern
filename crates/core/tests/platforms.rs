//! Guacamole and the VMware simulator are the real thing. Proxmox is `tests/testbed/proxmox.py`, which
//! follows the public API documentation. All of them start with `scripts/testbed.sh`.

mod common;

use common::{Rig, answers};
use serde_json::{Value, json};

macro_rules! needs_testbed {
    () => {
        if std::env::var_os("POSTERN_TESTBED").is_none() {
            eprintln!("skipped: POSTERN_TESTBED is not set");
            return;
        }
    };
}

fn folder(kind: &str, url: &str, user: &str, extra: Value) -> Value {
    let auth = json!({ "mode": "inline", "username": user, "password": { "$secret": "demo-pass" } });
    let mut platform = json!({ "kind": kind, "url": url, "auth": auth });
    for (key, value) in extra.as_object().into_iter().flatten() {
        platform[key] = value.clone();
    }
    json!({ "name": kind, "kind": "folder", "platform": platform })
}

const GUACAMOLE: &str = "http://127.0.0.1:8088/guacamole";

async fn nodes(rig: &Rig) -> Vec<Value> {
    rig.call("vault.snapshot", json!({})).await["nodes"].as_array().unwrap().clone()
}

async fn find(rig: &Rig, name: &str) -> Value {
    let found = nodes(rig).await.into_iter().find(|n| n["name"] == name);
    found.unwrap_or_else(|| panic!("{name} is missing"))
}

fn power(rig: &Rig, node: &Value) -> Value {
    let events = rig.events.lock().unwrap();
    let last = events.iter().rev().find(|(name, _)| name == "platform").unwrap();
    last.1["power"][node["id"].as_str().unwrap()].clone()
}

async fn failure(rig: &Rig, method: &str, params: Value) -> (String, String) {
    let e = rig.core.call(method, params).await.expect_err("this must fail");
    (e.code().to_owned(), e.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn guacamole_lists_and_opens_connections() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", folder("guacamole", GUACAMOLE, "demo", json!({}))).await;
    assert_eq!(
        rig.call("platform.refresh", json!({ "id": id })).await,
        json!({ "total": 3, "changed": 3, "removed": 0 })
    );
    assert_eq!(rig.call("platform.refresh", json!({ "id": id })).await["changed"], 0);
    let shell = find(&rig, "shell").await;
    assert_eq!(
        (&shell["protocol"], &shell["parent"], &shell["tags"]),
        (&json!("guacamole"), &json!(id), &json!(["ssh"]))
    );

    let view = rig.open(json!({ "nodeId": shell["id"], "width": 900, "height": 600, "scale": 100 }));
    view.connected().await;
    // The view gets drawing instructions, answers the heartbeat, and never sees the token.
    view.until("a drawing", |s| String::from_utf8_lossy(&s.bytes).contains("4.sync,")).await;
    let seen = view.text();
    assert!(seen.contains("4.size,") && !seen.contains("0.,"), "tunnel messages stay in the engine");
    rig.call("session.close", json!({ "id": view.id() })).await;

    let nowhere = find(&rig, "nowhere").await;
    let end = rig.open(json!({ "nodeId": nowhere["id"], "width": 900, "height": 600, "scale": 100 })).ended().await;
    assert_eq!(end["state"], "failed");
    assert!(end["message"].as_str().unwrap().contains("Guacamole could not reach the server"), "{end}");
}

#[tokio::test(flavor = "multi_thread")]
async fn guacamole_refuses_wrong_logins_and_plain_http() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", folder("guacamole", GUACAMOLE, "nobody", json!({}))).await;
    assert_eq!(failure(&rig, "platform.refresh", json!({ "id": id })).await.0, "auth");
    let id = rig.save("nodes", folder("guacamole", "http://127.0.0.1:8088/wrong", "demo", json!({}))).await;
    assert!(failure(&rig, "platform.refresh", json!({ "id": id })).await.1.contains("no Guacamole at this address"));
    let id = rig.save("nodes", folder("guacamole", "http://192.0.2.1/guacamole", "demo", json!({}))).await;
    assert!(failure(&rig, "platform.refresh", json!({ "id": id })).await.1.contains("not encrypted"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_refresh_asks_nothing() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let prompt = json!({ "auth": { "mode": "prompt", "username": "demo" } });
    let id = rig.save("nodes", folder("guacamole", GUACAMOLE, "demo", prompt)).await;
    assert_eq!(rig.call("platform.refresh", json!({ "id": id, "quiet": true })).await, Value::Null);
    // The certificate is not known yet, so nobody can say whether to trust it.
    let id = rig.save("nodes", folder("proxmox", "https://127.0.0.1:8006", "root", json!({}))).await;
    assert_eq!(rig.call("platform.refresh", json!({ "id": id, "quiet": true })).await, Value::Null);
    assert!(rig.prompts.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn proxmox_lists_switches_and_opens_consoles() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", folder("proxmox", "https://127.0.0.1:8006", "root", json!({}))).await;
    assert_eq!(
        rig.call("platform.refresh", json!({ "id": id })).await["total"],
        4,
        "templates and storage are left out"
    );
    assert_eq!(rig.prompts.lock().unwrap().len(), 1, "the certificate");
    let (web, db, spare) = (find(&rig, "web").await, find(&rig, "db").await, find(&rig, "spare").await);
    assert_eq!((power(&rig, &web), power(&rig, &spare)), (json!("on"), json!("off")));
    assert_eq!(web["tags"], json!(["prod", "web"]));

    let address = rig.call("platform.address", json!({ "id": web["id"] })).await;
    assert_eq!(address, "192.0.2.10");
    assert_eq!(rig.call("platform.address", json!({ "id": db["id"] })).await, "192.0.2.11");
    assert_eq!(find(&rig, "web").await["host"], "192.0.2.10", "kept for the next time");

    rig.call("platform.power", json!({ "id": spare["id"], "action": "start" })).await;
    rig.call("platform.refresh", json!({ "id": id })).await;
    assert_eq!(power(&rig, &spare), "on");
    let (_, why) = failure(&rig, "platform.power", json!({ "id": web["id"], "action": "start" })).await;
    assert!(why.contains("already running"), "{why}");
    rig.call("platform.power", json!({ "id": spare["id"], "action": "stop" })).await;
    let end = rig.open(json!({ "nodeId": spare["id"] })).ended().await;
    assert!(end["message"].as_str().unwrap().contains("not running"), "{end}");

    // The text console of a container.
    let view = rig.open(json!({ "nodeId": db["id"], "cols": 100, "rows": 30 }));
    view.connected().await;
    // `login` throws away what is typed before the shell is there.
    view.until_text("$ ").await;
    view.type_text("stty size; echo gr\u{fc}n\n").await;
    view.until_text("30 100").await;
    view.until_text("gr\u{fc}n").await;
    rig.call("session.resize", json!({ "id": view.id(), "cols": 72, "rows": 20 })).await;
    view.type_text("stty size\n").await;
    view.until_text("20 72").await;

    // The screen of a machine: what follows the sign-in is what a VNC server without a password would say.
    let view = rig.open(json!({ "nodeId": web["id"] }));
    view.connected().await;
    view.until("the greeting", |s| s.bytes.starts_with(b"RFB 003.008\n")).await;
    rig.core.send_bytes(view.id(), b"RFB 003.008\n".to_vec()).await.unwrap();
    view.until("the security types", |s| s.bytes.len() >= 14).await;
    rig.core.send_bytes(view.id(), vec![1]).await.unwrap();
    view.until("the result", |s| s.bytes.len() >= 18).await;
    rig.core.send_bytes(view.id(), vec![1]).await.unwrap();
    view.until("the size", |s| s.bytes.len() >= 42).await;
    let bytes = view.state.lock().unwrap().bytes.clone();
    assert_eq!(u16::from_be_bytes([bytes[18], bytes[19]]), 1024, "the width of the screen");
}

#[tokio::test(flavor = "multi_thread")]
async fn proxmox_knows_second_factors_and_api_tokens() {
    needs_testbed!();
    let rig = Rig::new(answers(&[("One-time code", "123456")])).await;
    let id = rig.save("nodes", folder("proxmox", "127.0.0.1", "otp@pve", json!({}))).await;
    assert_eq!(rig.call("platform.refresh", json!({ "id": id })).await["total"], 4);
    let auth = json!({ "mode": "inline", "username": "root@pam!postern",
        "password": { "$secret": "11111111-2222-3333-4444-555555555555" } });
    let id = rig.save("nodes", folder("proxmox", "127.0.0.1", "", json!({ "auth": auth, "apiToken": true }))).await;
    assert_eq!(rig.call("platform.refresh", json!({ "id": id })).await["total"], 4);
    let id = rig.save("nodes", folder("proxmox", "127.0.0.1", "someone", json!({}))).await;
    let (code, why) = failure(&rig, "platform.refresh", json!({ "id": id })).await;
    assert_eq!(code, "auth");
    assert!(why.contains("authentication failure"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn vcenter_lists_and_switches_machines() {
    needs_testbed!();
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("nodes", folder("vsphere", "https://127.0.0.1:8989", "demo", json!({}))).await;
    let result = rig.call("platform.refresh", json!({ "id": id })).await;
    assert_eq!(result["total"], 6, "{result}");
    let all = nodes(&rig).await;
    let vm = all.iter().find(|n| n["remote"]["kind"] == "vm").unwrap().clone();
    assert_eq!(vm["protocol"], "ssh");
    assert!(all.iter().any(|n| n["kind"] == "folder" && n["remote"]["kind"] == "group"), "{all:?}");
    assert_eq!(power(&rig, &vm), "on");
    rig.call("platform.power", json!({ "id": vm["id"], "action": "stop" })).await;
    rig.call("platform.refresh", json!({ "id": id })).await;
    assert_eq!(power(&rig, &vm), "off");
    let (_, why) = failure(&rig, "platform.power", json!({ "id": vm["id"], "action": "stop" })).await;
    assert!(why.contains("failed"), "{why}");
    rig.call("platform.power", json!({ "id": vm["id"], "action": "start" })).await;

    let console = rig.call("platform.console", json!({ "id": vm["id"] })).await;
    let console = console.as_str().unwrap();
    assert!(console.starts_with("vmrc://clone:") && console.contains("@127.0.0.1:8989/?moid=vm-"), "{console}");
    let page = rig.call("platform.console", json!({ "id": vm["id"], "browser": true })).await;
    assert!(page.as_str().unwrap().starts_with("https://127.0.0.1:8989/ui/app/vm;nav=v/urn:vmomi:VirtualMachine:vm-"));

    let id = rig.save("nodes", folder("vsphere", "https://127.0.0.1:8989", "nobody", json!({}))).await;
    assert_eq!(failure(&rig, "platform.refresh", json!({ "id": id })).await.0, "auth");
}
