//! Platforms that are broken, slow or hostile.

mod common;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use common::{Rig, answers, team::*};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::any};

fn folder(kind: &str, url: &str) -> Value {
    json!({ "name": kind, "kind": "folder", "platform": { "kind": kind, "url": url, "auth": inline("a", "b") } })
}

async fn refresh(rig: &Rig, id: &str, quiet: bool) -> Result<Value, String> {
    let result = rig.core.call("platform.refresh", json!({ "id": id, "quiet": quiet })).await;
    result.map_err(|e| e.code().to_owned())
}

type Trees = Arc<Mutex<Vec<(u16, Value)>>>;

/// A Guacamole whose data sources answer what the test wants, after a while.
async fn guacamole(sources: &[&str], wait: Duration) -> (MockServer, Trees) {
    let server = MockServer::start().await;
    let trees: Trees = Arc::new(Mutex::new(sources.iter().map(|_| (200, json!({}))).collect()));
    let names: Vec<String> = sources.iter().map(|s| (*s).to_owned()).collect();
    let inner = trees.clone();
    let answer = move |request: &Request| {
        let path = request.url.path();
        if path.ends_with("/api/tokens") {
            let token = json!({ "authToken": "T", "dataSource": names[0], "availableDataSources": names });
            return ResponseTemplate::new(200).set_body_json(token);
        }
        let at = names.iter().position(|n| path.contains(&format!("/data/{n}/"))).unwrap();
        let (status, body) = inner.lock().unwrap()[at].clone();
        ResponseTemplate::new(status).set_body_json(body).set_delay(wait)
    };
    Mock::given(any()).respond_with(answer).mount(&server).await;
    (server, trees)
}

fn conn(id: &str, name: &str) -> Value {
    json!({ "name": name, "identifier": id, "protocol": "ssh" })
}

fn group(id: &str, name: &str, connections: Value, groups: Value) -> Value {
    json!({ "name": name, "identifier": id, "childConnections": connections, "childConnectionGroups": groups })
}

#[tokio::test(flavor = "multi_thread")]
async fn groups_inside_each_other_do_not_stop_the_app() {
    let (server, trees) = guacamole(&["db"], Duration::ZERO).await;
    let rig = person().await;
    let id = rig.save("nodes", folder("guacamole", &server.uri())).await;
    let again = group("1", "A", json!([]), json!([]));
    let b = group("2", "B", json!([conn("9", "web")]), json!([again]));
    trees.lock().unwrap()[0].1 = json!({ "childConnectionGroups": [group("1", "A", json!([]), json!([b]))] });
    refresh(&rig, &id, true).await.unwrap();
    trees.lock().unwrap()[0].1 = json!({ "childConnections": [conn("9", "web")] });
    let second = tokio::time::timeout(Duration::from_secs(10), refresh(&rig, &id, true)).await;
    second.expect("this must end").unwrap();
    assert_eq!(node(&rig, "web").await["parent"], id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_with_a_hiccup_loses_nothing() {
    let (server, trees) = guacamole(&["mysql", "ldap"], Duration::ZERO).await;
    let rig = person().await;
    let id = rig.save("nodes", folder("guacamole", &server.uri())).await;
    trees.lock().unwrap()[0].1 = json!({ "childConnections": [conn("1", "one")] });
    trees.lock().unwrap()[1].1 = json!({ "childConnections": [conn("2", "two")] });
    refresh(&rig, &id, false).await.unwrap();
    edit(&rig, "two", "notes", "important".into()).await;
    trees.lock().unwrap()[1].0 = 500;
    assert_eq!(refresh(&rig, &id, true).await.unwrap()["removed"], 0);
    assert_eq!(node(&rig, "two").await["notes"], "important");
    // One that knows only users has no connections at all.
    trees.lock().unwrap()[1].0 = 404;
    assert_eq!(refresh(&rig, &id, true).await.unwrap()["removed"], 1);
    trees.lock().unwrap()[0].0 = 500;
    assert_eq!(refresh(&rig, &id, true).await.unwrap_err(), "protocol", "nothing at all is an error");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_comes_too_late_changes_nothing() {
    let (server, trees) = guacamole(&["db"], Duration::from_millis(900)).await;
    trees.lock().unwrap()[0].1 = json!({ "childConnections": [conn("1", "ghost")] });
    let rig = Arc::new(person().await);
    // Starts it, and comes back while the answer is still on its way.
    let slowly = async |id: &str| {
        let (rig, id) = (rig.clone(), id.to_owned());
        let running = tokio::spawn(async move { refresh(&rig, &id, false).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        Some(running)
    };
    let id = rig.save("nodes", folder("guacamole", &server.uri())).await;
    let running = slowly(&id).await.unwrap();
    rig.call("item.delete", json!({ "collection": "nodes", "ids": [id] })).await;
    assert_eq!(running.await.unwrap().unwrap_err(), "cancelled");
    assert_eq!(doc(&rig).await["nodes"], json!([]));

    let id = rig.save("nodes", folder("guacamole", &server.uri())).await;
    let running = slowly(&id).await.unwrap();
    rig.call("vault.lock", json!({})).await;
    let dir = tempfile::tempdir().unwrap();
    let other =
        json!({ "path": dir.path().join("other.postern"), "name": "Other", "password": "another long password" });
    rig.call("vault.create", other).await;
    assert!(running.await.unwrap().is_err());
    assert_eq!(doc(&rig).await["nodes"], json!([]), "not in the other vault either");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_without_an_end_is_given_up() {
    let server = MockServer::start().await;
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let answer = move |request: &Request| {
        let body = String::from_utf8_lossy(&request.body).into_owned();
        let ok = |inner: &str| {
            let text = format!("<e:Envelope xmlns:e=\"x\"><e:Body><r>{inner}</r></e:Body></e:Envelope>");
            ResponseTemplate::new(200).set_body_string(text)
        };
        if body.contains("<RetrieveServiceContent") {
            let part = |n: &str| format!("<{n} type=\"X\">{n}</{n}>");
            let all = ["sessionManager", "propertyCollector", "rootFolder", "viewManager"].map(part).concat();
            return ok(&format!("<returnval>{all}</returnval>"));
        }
        if body.contains("<Login ") {
            return ok("<returnval/>").insert_header("set-cookie", "vmware_soap_session=a; Path=/");
        }
        if body.contains("CreateContainerView") {
            return ok("<returnval type=\"ContainerView\">v</returnval>");
        }
        let page = seen.fetch_add(1, Ordering::Relaxed);
        let machine = |i| format!("<objects><obj type=\"VirtualMachine\">vm-{page}-{i}</obj></objects>");
        let all: String = (0..500).map(machine).collect();
        ok(&format!("<returnval><token>{page}</token>{all}</returnval>")).set_delay(Duration::from_millis(1))
    };
    Mock::given(any()).respond_with(answer).mount(&server).await;
    let rig = Arc::new(person().await);
    let id = rig.save("nodes", folder("vsphere", &server.uri())).await;

    // Locking the vault ends it at once.
    let (other, same) = (rig.clone(), id.clone());
    let running = tokio::spawn(async move { refresh(&other, &same, true).await });
    until("the first pages", async || count.load(Ordering::Relaxed) > 3).await;
    rig.call("vault.lock", json!({})).await;
    assert_eq!(running.await.unwrap().unwrap_err(), "locked");
    let pages = count.load(Ordering::Relaxed);
    assert!(pages < 200, "{pages}");

    rig.call("vault.unlock", json!({ "password": "a long test password" })).await;
    assert_eq!(refresh(&rig, &id, true).await.unwrap_err(), "protocol");
    assert_eq!(doc(&rig).await["nodes"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_login_is_not_repeated_in_the_background() {
    let server = MockServer::start().await;
    Mock::given(any()).respond_with(ResponseTemplate::new(401)).mount(&server).await;
    let rig = person().await;
    let id = rig.save("nodes", folder("proxmox", &server.uri())).await;
    let tries = async || server.received_requests().await.unwrap().len();
    assert_eq!(refresh(&rig, &id, true).await.unwrap_err(), "auth");
    for _ in 0..5 {
        assert_eq!(refresh(&rig, &id, true).await.unwrap(), Value::Null);
    }
    assert_eq!(tries().await, 1);
    assert_eq!(refresh(&rig, &id, false).await.unwrap_err(), "auth", "a person may try again");
    assert_eq!(tries().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_refresh_does_not_sign_in_to_a_jump_host() {
    let rig = Rig::new(answers(&[("User name", "me"), ("Password", "x")])).await;
    let (port, spy) = Spy::start().await;
    let jump =
        json!({ "name": "jump", "host": "127.0.0.1", "port": port, "auth": { "mode": "prompt", "username": "me" } });
    let jump = rig.save("nodes", jump).await;
    let mut platform = folder("guacamole", "http://127.0.0.1:9/guacamole");
    platform["via"] = json!({ "mode": "ssh", "connectionId": jump });
    let id = rig.save("nodes", platform).await;
    assert_eq!(refresh(&rig, &id, true).await.unwrap(), Value::Null);
    assert!(rig.prompts.lock().unwrap().is_empty() && spy.heard().is_empty());
    let loud = refresh(&rig, &id, false).await;
    assert!(spy.heard().contains("password of me"), "{loud:?} {:?}", rig.prompts.lock().unwrap());
}
