//! Platforms that are reached through a command-line program. A small script stands in for it, and with the
//! testbed also the real `docker`.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;

use common::{Answer, Rig, answers};
use serde_json::{Value, json};

/// Answers like `docker`, and writes down what it was asked.
const DOCKER: &str = r#"#!/bin/sh
cd "$(dirname "$0")"
echo "$*" >> asked
case "$*" in
  *"ps --all"*) cat list ;;
  *inspect*) echo paused ;;
  *exec*) stty size; read line; echo "got $line"; exit 3 ;;
  *logs*) echo "a line of the log" ;;
  *restart*) echo "no such container" >&2; exit 1 ;;
esac
"#;

struct Fake {
    rig: Rig,
    program: String,
    folder: String,
}

impl Fake {
    async fn new(answer: Answer) -> Self {
        let rig = Rig::new(answer).await;
        let program = rig.dir().join("fake docker").to_string_lossy().into_owned();
        std::fs::write(&program, DOCKER).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let platform = json!({ "kind": "docker", "scope": "prod", "program": program });
        let folder = rig.save("nodes", json!({ "name": "D", "kind": "folder", "platform": platform })).await;
        let fake = Self { rig, program, folder };
        fake.has(&[("web", "running"), ("db", "exited")]);
        fake
    }

    fn has(&self, containers: &[(&str, &str)]) {
        let line = |(name, state): &(&str, &str)| {
            format!("{}\n", json!({ "Names": name, "State": state, "Image": "nginx", "Labels": "" }))
        };
        std::fs::write(self.rig.dir().join("list"), containers.iter().map(line).collect::<String>()).unwrap();
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.rig.dir().join("asked")).unwrap_or_default()
    }

    async fn refresh(&self) -> Value {
        self.rig.call("platform.refresh", json!({ "id": self.folder })).await
    }

    async fn find(&self, name: &str) -> Option<Value> {
        let all = self.rig.call("vault.snapshot", json!({})).await;
        all["nodes"].as_array().unwrap().iter().find(|n| n["name"] == name).cloned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn containers_are_listed_switched_and_opened() {
    let fake = Fake::new(answers(&[])).await;
    let rig = &fake.rig;
    assert_eq!(fake.refresh().await, json!({ "total": 2, "changed": 2, "removed": 0 }));
    let web = fake.find("web").await.unwrap();
    assert_eq!((&web["protocol"], &web["parent"]), (&json!("container"), &json!(fake.folder)));

    rig.call("platform.power", json!({ "id": web["id"], "action": "start" })).await;
    assert!(fake.asked().ends_with("--context prod unpause web\n"), "{}", fake.asked());
    let e = rig.core.call("platform.power", json!({ "id": web["id"], "action": "reboot" })).await.unwrap_err();
    assert!(e.to_string().contains("no such container"), "{e}");

    let shell = rig.open(json!({ "nodeId": web["id"], "cols": 90, "rows": 25 }));
    shell.connected().await;
    shell.until_text("25 90").await;
    shell.type_text("hello\n").await;
    shell.until_text("got hello").await;
    assert_eq!(shell.ended().await["state"], "closed");
    let exit = shell.state.lock().unwrap().events.iter().find(|e| e["type"] == "exit").cloned();
    assert_eq!(exit.unwrap()["status"], 3);

    let log = rig.open(json!({ "nodeId": web["id"], "view": "logs", "cols": 90, "rows": 25 }));
    log.until_text("a line of the log").await;
    assert!(fake.asked().contains("logs --follow --tail 2000 web"));

    // Here an empty list means what it says.
    fake.has(&[]);
    assert_eq!(fake.refresh().await["removed"], 2);
    assert!(fake.find("web").await.is_none());
    assert_eq!(rig.prompts.lock().unwrap().len(), 1, "the program was agreed to once");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_runs_without_a_yes() {
    let fake = Fake::new(std::sync::Arc::new(|_| json!(false))).await;
    let quiet = fake.rig.call("platform.refresh", json!({ "id": fake.folder, "quiet": true })).await;
    assert_eq!(quiet, Value::Null);
    assert!(fake.rig.prompts.lock().unwrap().is_empty(), "a quiet refresh asks nothing");
    let e = fake.rig.core.call("platform.refresh", json!({ "id": fake.folder })).await.unwrap_err();
    assert_eq!(e.code(), "cancelled");
    let prompt = fake.rig.prompts.lock().unwrap()[0].clone();
    assert!(prompt["detail"].as_str().unwrap().contains("fake docker"), "{prompt}");
    assert_eq!(fake.asked(), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_program_or_server_is_explained() {
    let fake = Fake::new(answers(&[])).await;
    let why = async |platform: Value| {
        let folder = json!({ "name": "X", "kind": "folder", "platform": platform });
        let id = fake.rig.save("nodes", folder).await;
        fake.rig.core.call("platform.refresh", json!({ "id": id })).await.unwrap_err().to_string()
    };
    let text = why(json!({ "kind": "kubernetes", "program": "/nowhere/kubectl" })).await;
    assert!(text.contains("was not found on this computer"), "{text}");
    let text = why(json!({ "kind": "docker", "program": fake.program, "runOn": "gone" })).await;
    assert!(text.contains("is gone"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_real_docker_works() {
    if std::env::var_os("POSTERN_TESTBED").is_none() {
        eprintln!("skipped: POSTERN_TESTBED is not set");
        return;
    }
    let rig = Rig::new(answers(&[])).await;
    let folder = json!({ "name": "Docker", "kind": "folder", "platform": { "kind": "docker" } });
    let id = rig.save("nodes", folder).await;
    rig.call("platform.refresh", json!({ "id": id })).await;
    assert!(rig.prompts.lock().unwrap().is_empty(), "the usual program needs no question");
    let all = rig.call("vault.snapshot", json!({})).await;
    let testbed = all["nodes"].as_array().unwrap().iter().find(|n| n["name"] == "postern-testbed").unwrap().clone();
    let shell = rig.open(json!({ "nodeId": testbed["id"], "cols": 100, "rows": 30 }));
    shell.connected().await;
    shell.type_text("stty size; echo $((40+2))x\n").await;
    shell.until_text("30 100").await;
    shell.until_text("42x").await;
    // In its first moments, `docker exec` itself can miss that the size has changed.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    rig.call("session.resize", json!({ "id": shell.id(), "cols": 70, "rows": 20 })).await;
    shell.type_text("until stty size | grep -q '20 70'; do sleep 0.1; done; echo $((50+1))x\n").await;
    shell.until_text("51x").await;
}
