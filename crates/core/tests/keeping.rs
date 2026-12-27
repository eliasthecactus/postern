//! What is kept, and what comes back: history, trash, backups, tabs, and files on this computer.

mod common;

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{Rig, answers};
use postern_core::{Clipboard, Core};
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn vault_file(rig: &Rig) -> PathBuf {
    rig.call("vault.info", json!({})).await["path"].as_str().unwrap().into()
}

fn host(name: &str) -> Value {
    json!({ "name": name, "kind": "connection", "protocol": "ssh", "host": format!("{name}.lan"),
            "auth": { "mode": "inline", "username": "anna", "password": { "$secret": "hunter2-hunter2" } } })
}

fn names(snapshot: &Value) -> Vec<String> {
    snapshot["nodes"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_leave_the_vault_alone_and_end_in_the_history() {
    let rig = Rig::new(answers(&[])).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let node = json!({ "name": "t", "kind": "connection", "protocol": "telnet", "host": "127.0.0.1", "port": port });
    let id = rig.save("nodes", node).await;
    let history = async || rig.call("vault.snapshot", json!({})).await["history"].clone();
    let open = async || {
        let view = rig.open(json!({ "nodeId": id, "cols": 80, "rows": 24 }));
        let (server, _) = listener.accept().await.unwrap();
        view.connected().await;
        (view, server)
    };
    // The first session makes the key for the file next to the vault. From then on the vault stays as it is.
    let (first, _server) = open().await;
    let before = fs::read(vault_file(&rig).await).unwrap();
    rig.call("session.close", json!({ "id": first.id() })).await;
    first.ended().await;
    let (second, _server) = open().await;
    assert_eq!(history().await[0]["outcome"], "connected");
    assert_eq!(history().await[1]["outcome"], "closed");

    // This one ends while the vault is locked.
    rig.call("vault.lock", json!({})).await;
    rig.call("session.close", json!({ "id": second.id() })).await;
    second.ended().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    rig.call("vault.unlock", json!({ "password": "a long test password" })).await;
    let seen = history().await;
    assert_eq!((seen[0]["outcome"].as_str(), seen.as_array().unwrap().len()), (Some("closed"), 2), "{seen}");
    assert!(seen[0]["endedAt"].is_number());
    assert_eq!(fs::read(vault_file(&rig).await).unwrap(), before, "the vault must not change");

    rig.call("history.clear", json!({})).await;
    assert_eq!(history().await, json!([]));
}

/// The interface reads the history again as soon as it hears of a change.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_starts_is_never_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let looks: Arc<Mutex<Option<Arc<Core>>>> = Arc::default();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let (who, all) = (looks.clone(), seen.clone());
    let emit = Arc::new(move |name: &str, _: Value| {
        let core = who.lock().unwrap().clone();
        if let Some(core) = core.filter(|_| name == "vault-changed") {
            let look = core.call("vault.snapshot", json!({}));
            let view = tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(look)).unwrap();
            all.lock().unwrap().push(view["history"][0]["outcome"].clone());
        }
    });
    let core = Core::new(dir.path().to_owned(), emit, Clipboard::in_memory());
    let vault = json!({ "path": null, "name": "Test", "password": "a long test password" });
    core.call("vault.create", vault).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let node = json!({ "name": "t", "kind": "connection", "protocol": "telnet", "host": "127.0.0.1", "port": port });
    // Makes the key for the file next to the vault, so that only the history changes below.
    core.call("tabs.save", json!({ "tabs": [] })).await.unwrap();
    *looks.lock().unwrap() = Some(core.clone());
    let request = serde_json::from_value(json!({ "node": node, "cols": 80, "rows": 24 })).unwrap();
    let (said, mut hears) = tokio::sync::mpsc::unbounded_channel();
    let sink = Arc::new(move |out| {
        if let postern_core::Out::Event(event) = out {
            let _ = said.send(event);
        }
    });
    let _session = core.open_session(request, sink).unwrap();
    let _server = listener.accept().await.unwrap();
    while hears.recv().await.unwrap()["state"] != "connected" {}
    *looks.lock().unwrap() = None;
    assert_eq!(*seen.lock().unwrap(), ["connected"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn tabs_are_remembered_out_of_sight() {
    let rig = Rig::new(answers(&[])).await;
    let tabs = json!([{ "nodeId": "secret-node-name" }]);
    rig.call("tabs.save", json!({ "tabs": tabs })).await;
    rig.call("vault.lock", json!({})).await;
    assert_eq!(rig.core.call("tabs.load", json!({})).await.unwrap_err().code(), "locked");
    rig.call("vault.unlock", json!({ "password": "a long test password" })).await;
    assert_eq!(rig.call("tabs.load", json!({})).await, tabs);
    let mut found = 0;
    for entry in fs::read_dir(rig.dir().join("beside")).unwrap() {
        let raw = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!raw.contains("secret-node-name"));
        found += 1;
    }
    assert_eq!(found, 1);
    // A new master password does not cost the history.
    let change = json!({ "current": "a long test password", "new": "another long password" });
    rig.call("vault.changePassword", change).await;
    assert_eq!(rig.call("tabs.load", json!({})).await, tabs);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_deleted_comes_back_complete() {
    let rig = Rig::new(answers(&[])).await;
    let folder = rig.save("nodes", json!({ "name": "Servers", "kind": "folder" })).await;
    let mut web = host("web");
    web["parent"] = folder.clone().into();
    let web = rig.save("nodes", web).await;
    let trashed = rig.call("item.delete", json!({ "collection": "nodes", "ids": [folder] })).await;
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    assert_eq!(names(&snapshot), Vec::<String>::new());
    assert_eq!(snapshot["trash"][0]["names"], json!(["Servers"]));
    assert_eq!(snapshot["trash"][0]["count"], 2);
    assert!(!snapshot.to_string().contains("hunter2"));
    let back = rig.call("trash.restore", json!({ "id": trashed })).await;
    assert_eq!(back.as_array().unwrap().len(), 2);
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    assert_eq!(names(&snapshot), ["Servers", "web"]);
    assert_eq!(snapshot["trash"], json!([]));
    let secret = rig.call("secret.reveal", json!({ "collection": "nodes", "id": web, "path": "auth.password" })).await;
    assert_eq!(secret, "hunter2-hunter2");

    // Its folder is gone for good, so it goes to the top.
    let trashed = rig.call("item.delete", json!({ "collection": "nodes", "ids": [web] })).await;
    let other = rig.call("item.delete", json!({ "collection": "nodes", "ids": [folder] })).await;
    rig.call("trash.delete", json!({ "id": other })).await;
    rig.call("trash.restore", json!({ "id": trashed })).await;
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    assert_eq!((names(&snapshot), snapshot["nodes"][0]["parent"].clone()), (vec!["web".to_owned()], Value::Null));
    rig.call("item.delete", json!({ "collection": "nodes", "ids": [web] })).await;
    rig.call("trash.empty", json!({})).await;
    assert_eq!(rig.call("vault.snapshot", json!({})).await["trash"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_brings_back_what_is_missing_or_everything() {
    let rig = Rig::new(answers(&[])).await;
    let (a, b) = (rig.save("nodes", host("a")).await, rig.save("nodes", host("b")).await);
    // Backups are made at most once an hour, and the first one was made before "b" came.
    let list = rig.call("backup.list", json!({})).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let first = list[0]["stamp"].clone();
    let look = rig.call("backup.look", json!({ "stamp": first })).await;
    assert_eq!((look["connections"].as_u64(), look["missing"].as_u64()), (Some(0), Some(0)));
    rig.call("backup.restore", json!({ "stamp": first, "all": true })).await;
    assert_eq!(names(&rig.call("vault.snapshot", json!({})).await), Vec::<String>::new());

    // Going back made a backup of its own, so that can be undone, too. It needs the password of that time.
    let change = json!({ "current": "a long test password", "new": "another long password" });
    rig.call("vault.changePassword", change).await;
    let second = rig.call("backup.list", json!({})).await[0]["stamp"].clone();
    assert_ne!(first, second);
    let locked = rig.core.call("backup.look", json!({ "stamp": second })).await.unwrap_err();
    assert_eq!(locked.code(), "wrong-password");
    let old = json!({ "stamp": second, "password": "a long test password" });
    let look = rig.call("backup.look", old.clone()).await;
    assert_eq!((look["missing"].as_u64(), look["names"].clone()), (Some(2), json!(["a", "b"])));
    let c = rig.save("nodes", host("c")).await;
    assert_eq!(rig.call("backup.restore", old).await, 2);
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    assert_eq!(names(&snapshot), ["c", "a", "b"]);
    for id in [a, b, c] {
        let call = json!({ "collection": "nodes", "id": id, "path": "auth.password" });
        assert_eq!(rig.call("secret.reveal", call).await, "hunter2-hunter2");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn many_entries_change_together_or_not_at_all() {
    let rig = Rig::new(answers(&[])).await;
    let (a, b) = (rig.save("nodes", host("a")).await, rig.save("nodes", host("b")).await);
    let mut nodes = rig.call("vault.snapshot", json!({})).await["nodes"].as_array().unwrap().clone();
    for node in &mut nodes {
        node["port"] = 2222.into();
        node["auth"]["username"] = "root".into();
    }
    rig.call("item.saveAll", json!({ "items": nodes })).await;
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    assert!(snapshot["nodes"].as_array().unwrap().iter().all(|n| n["port"] == 2222 && n["auth"]["username"] == "root"));
    // The passwords never went to the interface, and they are still there.
    for id in [&a, &b] {
        let call = json!({ "collection": "nodes", "id": id, "path": "auth.password" });
        assert_eq!(rig.call("secret.reveal", call).await, "hunter2-hunter2");
    }
    nodes[0]["port"] = 1.into();
    nodes[1]["id"] = "gone".into();
    assert!(rig.core.call("item.saveAll", json!({ "items": nodes })).await.is_err());
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    assert!(snapshot["nodes"].as_array().unwrap().iter().all(|n| n["port"] == 2222));
}

#[tokio::test(flavor = "multi_thread")]
async fn files_here_are_copied_with_a_question() {
    let (rig, dir) = (Rig::new(answers(&[])).await, tempfile::tempdir().unwrap());
    let path = |p: &str| dir.path().join(p);
    fs::create_dir_all(path("a/sub")).unwrap();
    fs::create_dir_all(path("b/a/sub")).unwrap();
    for (file, text) in [("a/one", "new"), ("a/sub/two", "new"), ("b/a/sub/two", "old"), ("b/a/sub/three", "old")] {
        fs::write(path(file), text).unwrap();
    }
    let copy = async |more: Value| {
        let mut call = json!({ "from": null, "sources": [path("a")], "to": null, "target": path("b") });
        call.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let id = rig.call("files.copy", call).await;
        rig.finished(&id).await
    };
    let read = |p: &str| fs::read_to_string(path(p)).unwrap_or_default();
    copy(json!({ "conflict": "skip" })).await;
    assert_eq!((read("b/a/one").as_str(), read("b/a/sub/two").as_str()), ("new", "old"));
    assert_eq!(rig.prompts.lock().unwrap().len(), 0);
    fs::remove_file(path("b/a/one")).unwrap();
    let done = copy(json!({})).await;
    assert_eq!(done["state"], "done", "{done}");
    let prompt = rig.prompts.lock().unwrap()[0].clone();
    assert_eq!(prompt["type"], "choice");
    assert!(prompt["detail"].as_str().unwrap().contains("two"), "{prompt}");
    assert_eq!((read("b/a/sub/two").as_str(), read("b/a/sub/three").as_str()), ("new", "old"));
    // Nothing is moved away as long as a part of it was not copied.
    let done = copy(json!({ "cut": true, "conflict": "skip" })).await;
    assert!(path("a/one").exists() && done["message"].as_str().unwrap().contains("still there"), "{done}");
    let into = json!({ "from": null, "sources": [path("a")], "to": null, "target": path("a/sub") });
    let id = rig.call("files.copy", into).await;
    assert_eq!(rig.finished(&id).await["state"], "failed");
    fs::remove_dir_all(path("b/a")).unwrap();
    copy(json!({ "cut": true })).await;
    assert!(!path("a").exists() && path("b/a/sub/two").exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn recordings_are_for_this_vault_only_and_can_be_searched() {
    let rig = Rig::new(answers(&[])).await;
    let local = json!({ "shell": "/bin/sh", "args": ["-c", "printf 'a secret w\\303\\266rd\\n'; read x; echo second; read x"] });
    let node = json!({ "name": "Shell", "protocol": "local", "local": local, "terminal": { "logSession": true } });
    let id = rig.save("nodes", node).await;
    let view = rig.open(json!({ "nodeId": id, "cols": 80, "rows": 24 }));
    view.until_text("secret").await;
    rig.call("session.resize", json!({ "id": view.id(), "cols": 100, "rows": 30 })).await;
    // It goes on while the vault is locked.
    rig.call("vault.lock", json!({})).await;
    assert_eq!(rig.core.call("recording.list", json!({})).await.unwrap_err().code(), "locked");
    view.type_text("\n").await;
    view.until_text("second").await;
    rig.call("vault.unlock", json!({ "password": "a long test password" })).await;

    let list = rig.call("recording.list", json!({})).await;
    let entry = &list[0];
    assert_eq!((&entry["name"], &entry["nodeId"], &entry["cols"]), (&json!("Shell"), &json!(id), &json!(80)));
    let read = rig.call("recording.read", json!({ "id": entry["id"] })).await;
    assert_eq!(read["next"], Value::Null);
    let events = read["events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["cols"] == 100) && events.iter().any(|e| e["data"].is_string()), "{read}");
    let found = rig.call("recording.search", json!({ "text": "SECRET WÖRD" })).await;
    assert_eq!((&found["hits"][0]["line"], &found["hits"][0]["id"]), (&json!("a secret wörd"), &entry["id"]));

    let files: Vec<_> = std::fs::read_dir(rig.dir().join("logs")).unwrap().map(|f| f.unwrap().path()).collect();
    let raw = String::from_utf8_lossy(&std::fs::read(&files[0]).unwrap()).into_owned();
    assert!(!raw.contains("secret") && !raw.contains("Shell"), "the file says nothing");

    for (name, wanted) in [("out.txt", "a secret wörd\n"), ("out.cast", "\"version\":2")] {
        let path = rig.dir().join(name);
        rig.call("recording.export", json!({ "id": entry["id"], "path": path })).await;
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains(wanted) && text.contains("second"), "{text}");
    }

    // A changed file is not shown as if it were what happened.
    rig.call("session.close", json!({ "id": view.id() })).await;
    view.ended().await;
    let mut bytes = std::fs::read(&files[0]).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&files[0], bytes).unwrap();
    let e = rig.core.call("recording.read", json!({ "id": entry["id"] })).await.unwrap_err();
    assert!(e.to_string().contains("damaged"), "{e}");
    rig.call("recording.delete", json!({ "ids": [entry["id"]] })).await;
    assert_eq!(rig.call("recording.list", json!({})).await, json!([]));
    let e = rig.core.call("recording.delete", json!({ "ids": ["../settings"] })).await.unwrap_err();
    assert_eq!(e.code(), "not-found");
}

#[tokio::test]
async fn the_vault_locks_with_the_computer_unless_told_otherwise() {
    let rig = Rig::new(answers(&[])).await;
    rig.call("settings.set", json!({ "patch": { "lockWithComputer": false } })).await;
    rig.core.left_alone();
    assert!(rig.core.is_unlocked());
    rig.call("settings.set", json!({ "patch": { "lockWithComputer": true } })).await;
    rig.core.left_alone();
    assert!(!rig.core.is_unlocked());
}

#[tokio::test]
async fn copies_of_a_folder_belong_together() {
    let rig = Rig::new(answers(&[])).await;
    let folder = rig.save("nodes", json!({ "name": "Zurich", "kind": "folder" })).await;
    let other = rig.save("nodes", json!({ "name": "Berne", "kind": "folder" })).await;
    let mut jump = host("jump");
    jump["parent"] = json!(folder);
    let jump = rig.save("nodes", jump).await;
    let mut web = host("web");
    web["parent"] = json!(folder);
    web["via"] = json!({ "mode": "ssh", "connectionId": jump });
    let web = rig.save("nodes", web).await;

    let new = rig.call("node.paste", json!({ "ids": [folder, web], "parent": other })).await;
    assert_eq!(new.as_array().unwrap().len(), 1, "the folder brings its contents");
    let snapshot = rig.call("vault.snapshot", json!({})).await;
    let nodes = snapshot["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 7);
    let copy = |name: &str| nodes.iter().rfind(|n| n["name"] == name).unwrap();
    assert_eq!((&copy("Zurich")["id"], &copy("Zurich")["parent"]), (&new[0], &json!(other)));
    assert_eq!((&copy("web")["parent"], &copy("web")["via"]["connectionId"]), (&new[0], &copy("jump")["id"]));
    assert_ne!(copy("jump")["id"], json!(jump));
    let secret = json!({ "collection": "nodes", "id": copy("web")["id"], "path": "auth.password" });
    assert_eq!(rig.call("secret.reveal", secret).await, "hunter2-hunter2");

    // In the same folder it needs another name, and into itself is no endless loop.
    rig.call("node.paste", json!({ "ids": [web], "parent": folder })).await;
    rig.call("node.paste", json!({ "ids": [other], "parent": other })).await;
    let names = names(&rig.call("vault.snapshot", json!({})).await);
    assert!(names.contains(&"web copy".to_owned()), "{names:?}");
    assert_eq!(names.iter().filter(|n| *n == "Berne").count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_here_can_be_copied_for_other_programs() {
    let rig = Rig::new(answers(&[])).await;
    let file = rig.dir().join("a b.txt");
    fs::write(&file, "x").unwrap();
    let none = rig.core.call("files.take", json!({ "id": null, "paths": [] })).await;
    assert_eq!(none.unwrap_err().code(), "invalid");
    rig.call("files.take", json!({ "id": null, "paths": [file] })).await;
    assert_eq!(rig.call("clipboard.files", json!({})).await, json!([file]));
    // Text takes their place, so an old copy does not turn up later.
    rig.call("clipboard.write", json!({ "text": "something else" })).await;
    assert_eq!(rig.call("clipboard.files", json!({})).await, json!([]));
}
