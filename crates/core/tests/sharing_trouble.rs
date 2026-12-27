//! What must not happen to shared vaults when something goes wrong: lost answers, restored servers, people
//! whose rights end, and two people who do the same thing at once.

mod common;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{Rig, team::*};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};

const PASSWORD: &str = "a long test password";

/// Long enough for everything that should not happen to happen.
async fn settled() {
    tokio::time::sleep(Duration::from_secs(2)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_entry_that_the_server_refuses_does_not_hold_up_the_rest() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    let (ben_id, _) = member(&olga, &id, "Ben").await;
    let large = json!({ "name": "large", "parent": id, "notes": "x".repeat(600_000) });
    assert!(refused(&olga, "item.save", json!({ "collection": "nodes", "item": large })).await.contains("too large"));
    // Ids come from the app. This one could only come from a file that someone changed by hand.
    olga.save("nodes", json!({ "id": "strange id", "name": "strange", "parent": id })).await;
    add(&olga, &id, "small").await;
    sees(&ben, &id, &["small"]).await;
    until("a hint", async || state(&olga, &id).await["stuck"].as_str().is_some_and(|s| !s.is_empty())).await;
    let state = state(&olga, &id).await;
    assert_eq!(
        (&state["state"], &state["stuck"]),
        (&json!("online"), &json!("strange could not be sent. This is not a usable id."))
    );
    olga.call("share.remove", json!({ "id": id, "person": ben_id })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_that_was_taken_out_can_come_back() {
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let a = add(&olga, &id, "a").await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    let (ben_id, _) = member(&olga, &id, "Ben").await;
    sees(&ben, &id, &["a"]).await;
    // Ben works on it while Olga takes it out of the shared vault.
    ben.call("vault.lock", json!({})).await;
    site.unplug().await;
    ben.call("vault.unlock", json!({ "password": PASSWORD })).await;
    edit(&ben, "a", "host", "ben".into()).await;
    ben.call("vault.lock", json!({})).await;
    site.plug().await;
    olga.call("share.connect", json!({ "id": id })).await;
    is(&olga, &id, "online").await;
    olga.call("node.move", json!({ "ids": [a], "parent": null, "order": 1.0 })).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    ben.call("vault.unlock", json!({ "password": PASSWORD })).await;
    is(&ben, &id, "online").await;
    settled().await;
    // Ben still works on it, so it is there for everybody. Olga has her own one with the same id.
    assert_eq!((names(&ben, &id).await, names(&olga, &id).await), (vec!["a".to_owned()], vec![]));
    // And now she puts it back.
    olga.call("node.move", json!({ "ids": [a], "parent": id, "order": 1.0 })).await;
    sees(&olga, &id, &["a", "a (my version)"]).await;
    sees(&ben, &id, &["a", "a (my version)"]).await;
    is(&olga, &id, "online").await;
    olga.call("share.remove", json!({ "id": id, "person": ben_id })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_rights_after_taking_something_out() {
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let a = add(&olga, &id, "a").await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    let (ben_id, _) = member(&olga, &id, "Ben").await;
    sees(&ben, &id, &["a"]).await;
    site.unplug().await;
    is(&ben, &id, "offline").await;
    ben.call("node.move", json!({ "ids": [a], "parent": null, "order": 1.0 })).await;
    add(&ben, &id, "new").await;
    ben.call("vault.lock", json!({})).await;
    site.plug().await;
    olga.call("share.connect", json!({ "id": id })).await;
    is(&olga, &id, "online").await;
    olga.call("share.role", json!({ "id": id, "person": ben_id, "role": "viewer" })).await;
    add(&olga, &id, "later").await;
    ben.events.lock().unwrap().clear();
    ben.call("vault.unlock", json!({ "password": PASSWORD })).await;
    sees(&ben, &id, &["a", "later"]).await;
    is(&ben, &id, "online").await;
    // What Ben did is not lost, but it is only Ben's now.
    let told = ben.events.lock().unwrap().iter().find(|(name, _)| name == "share-undone").unwrap().1.clone();
    assert_eq!((&told["name"], &told["folder"]), (&json!("Team"), &json!("Team (my version)")));
    assert_eq!(node(&ben, "new").await["parent"], node(&ben, "Team (my version)").await["id"]);
    let all = doc(&ben).await["nodes"].as_array().unwrap().iter().filter(|n| n["name"] == "a").count();
    assert_eq!(all, 2, "the one that Ben took out is still there");
}

#[tokio::test(flavor = "multi_thread")]
async fn people_who_ask_hear_when_the_invite_ended() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let code = invite(&olga, &id, "viewer", true, 0).await;
    let ben = person().await;
    ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    until("the request", async || state(&olga, &id).await["requests"].as_array().is_some_and(|r| r.len() == 1)).await;
    let doc = doc(&olga).await;
    let (invite, _) = doc["shares"][0]["roster"]["invites"].as_object().unwrap().iter().next().unwrap();
    olga.call("share.revoke", json!({ "id": id, "invite": invite })).await;
    until("no request", async || state(&olga, &id).await["requests"] == json!([])).await;
    is(&ben, &id, "refused").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_of_a_removed_person_counts_after_a_restore() {
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    add(&olga, &id, "first").await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    sees(&ben, &id, &["first"]).await;
    let backup = site.backup();
    ben.call("vault.lock", json!({})).await;
    let (ben_id, _) = member(&olga, &id, "Ben").await;
    olga.call("share.remove", json!({ "id": id, "person": ben_id })).await;
    is(&olga, &id, "online").await;
    olga.call("vault.lock", json!({})).await;
    site.restore(&backup).await;
    // The server knows nothing of the removal until an owner is there.
    ben.call("vault.unlock", json!({ "password": PASSWORD })).await;
    is(&ben, &id, "online").await;
    edit(&ben, "first", "host", "ben.lan".into()).await;
    add(&ben, &id, "of ben").await;
    until("Ben's entry", async || site.server.overview().unwrap()[0].contains("3 entries")).await;
    olga.call("vault.unlock", json!({ "password": PASSWORD })).await;
    is(&olga, &id, "online").await;
    assert_eq!(
        (names(&olga, &id).await, &node(&olga, "first").await["host"]),
        (vec!["first".to_owned()], &json!("first.lan"))
    );
    // Whoever joins now gets to see the same.
    let cleo = join(&olga, &id, "viewer", "Cleo").await;
    sees(&cleo, &id, &["first"]).await;
    assert_eq!(node(&cleo, "first").await["host"], "first.lan");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_older_state_after_a_newer_one() {
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    add(&olga, &id, "first").await;
    let ben = join(&olga, &id, "viewer", "Ben").await;
    sees(&ben, &id, &["first"]).await;
    let one = site.backup();
    edit(&olga, "first", "host", "second.lan".into()).await;
    until("the second", async || node(&ben, "first").await["host"] == "second.lan").await;
    let two = site.backup();
    edit(&olga, "first", "host", "third.lan".into()).await;
    until("the third", async || node(&ben, "first").await["host"] == "third.lan").await;
    olga.call("vault.lock", json!({})).await;
    for backup in [&one, &two] {
        site.restore(backup).await;
        ben.call("share.connect", json!({ "id": id })).await;
        is(&ben, &id, "online").await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(node(&ben, "first").await["host"], "third.lan");
}

#[tokio::test(flavor = "multi_thread")]
async fn leave_and_come_back() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    add(&olga, &id, "first").await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    sees(&ben, &id, &["first"]).await;
    ben.call("share.leave", json!({ "id": id, "keep": true })).await;
    let code = invite(&olga, &id, "editor", false, 1).await;
    ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    is(&ben, &id, "online").await;
    sees(&ben, &id, &["first"]).await;
    let nodes = doc(&ben).await["nodes"].clone();
    let count = |name: &str| nodes.as_array().unwrap().iter().filter(|n| n["name"] == name).count();
    assert_eq!((count("Team"), count("first")), (2, 2), "the kept ones stay next to them");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_moves_from_one_shared_vault_to_another() {
    let (mut here, there) = (Site::new().await, Site::new().await);
    let olga = person().await;
    let (from, to) = (create(&here, &olga).await, create(&there, &olga).await);
    let a = add(&olga, &from, "a").await;
    let ben = join(&olga, &from, "viewer", "Ben").await;
    let code = invite(&olga, &to, "viewer", false, 1).await;
    ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    is(&ben, &to, "online").await;
    sees(&ben, &from, &["a"]).await;
    // The first server is away for a moment, so the news from the second one is there first.
    here.unplug().await;
    olga.call("node.move", json!({ "ids": [a], "parent": to, "order": 1.0 })).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    here.plug().await;
    for rig in [&olga, &ben] {
        rig.call("share.connect", json!({ "id": from })).await;
        is(rig, &from, "online").await;
    }
    sees(&ben, &from, &[]).await;
    ben.call("share.connect", json!({ "id": to })).await;
    sees(&ben, &to, &["a"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_should_be_kept_is_kept_when_an_answer_gets_lost() {
    delete_with_a_broken_cable(Duration::ZERO).await;
}

/// The app is back before the server reads what it was told, and finds the shared vault alive.
#[tokio::test(flavor = "multi_thread")]
async fn what_should_be_kept_is_kept_when_the_goodbye_is_late() {
    delete_with_a_broken_cable(Duration::from_millis(1500)).await;
}

async fn delete_with_a_broken_cable(late: Duration) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let site = Site::new().await;
    let (olga, backend) = (person().await, *site.backend.lock().unwrap());
    // A cable that breaks after so many messages from the app, before the answer to the last one.
    let cut: Arc<Mutex<Option<usize>>> = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    let wanted = cut.clone();
    tokio::spawn(async move {
        loop {
            let (near, _) = listener.accept().await.unwrap();
            let mut left = wanted.lock().unwrap().take();
            tokio::spawn(async move {
                let (mut near_in, mut near_out) = near.into_split();
                let (mut far_in, mut far_out) = TcpStream::connect(backend).await.unwrap().into_split();
                let mut back = tokio::spawn(async move { tokio::io::copy(&mut far_in, &mut near_out).await });
                let mut chunk = vec![0; 65536];
                while let Ok(n @ 1..) = near_in.read(&mut chunk).await {
                    left = left.map(|l| l - 1);
                    if left == Some(0) {
                        back.abort();
                        let _ = (&mut back).await;
                        tokio::time::sleep(late).await;
                    }
                    far_out.write_all(&chunk[..n]).await.unwrap();
                    if left == Some(0) {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        return;
                    }
                }
                back.abort();
            });
        }
    });
    let mut tried = Vec::new();
    for messages in 3..14 {
        let params = json!({ "server": url, "key": site.server.key(), "name": "Team", "me": "Olga" });
        let id = olga.call("share.create", params).await.as_str().unwrap().to_owned();
        is(&olga, &id, "online").await;
        let name = format!("only here {messages}");
        add(&olga, &id, &name).await;
        until("the entry", async || {
            site.server.overview().unwrap().iter().any(|l| l.starts_with(&id) && l.contains("2 entries"))
        })
        .await;
        *cut.lock().unwrap() = Some(messages);
        let result = olga.core.call("share.delete", json!({ "id": id, "keep": true })).await;
        tokio::time::sleep(Duration::from_secs(2) + late).await;
        let deleted = site.server.overview().unwrap().iter().any(|l| l.starts_with(&id) && l.contains("deleted"));
        let doc = doc(&olga).await;
        let there = doc["nodes"].as_array().unwrap().iter().filter(|n| n["name"] == name).count();
        tried.push((messages, result.map_err(|e| e.to_string()), deleted, there));
    }
    let lost: Vec<_> = tried.iter().filter(|(_, _, _, there)| *there == 0).collect();
    assert!(lost.is_empty(), "messages, result, deleted on the server, entries left here: {lost:?}\nall: {tried:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_owners_at_the_same_time() {
    let site = Site::new().await;
    let (olga, ben) = (person().await, person().await);
    let id = create(&site, &olga).await;
    let code = invite(&olga, &id, "owner", true, 1).await;
    ben.call("share.join", json!({ "code": code, "me": "Ben" })).await;
    until("the request", async || state(&olga, &id).await["requests"].as_array().is_some_and(|r| r.len() == 1)).await;
    let ben_id = state(&olga, &id).await["requests"][0]["id"].clone();
    olga.call("share.approve", json!({ "id": id, "person": ben_id, "role": "owner" })).await;
    is(&ben, &id, "online").await;
    let (cleo, dan) = (join(&olga, &id, "editor", "Cleo").await, join(&olga, &id, "editor", "Dan").await);
    let ((cleo_id, _), (dan_id, _)) = (member(&ben, &id, "Cleo").await, member(&olga, &id, "Dan").await);
    let first = olga.core.call("share.remove", json!({ "id": id, "person": dan_id }));
    let second = ben.core.call("share.remove", json!({ "id": id, "person": cleo_id }));
    let (first, second) = tokio::join!(first, second);
    assert!(first.is_ok() && second.is_ok(), "{first:?} {second:?}");
    until("the end", async || state(&cleo, &id).await.is_null() && state(&dan, &id).await.is_null()).await;
    add(&ben, &id, "after").await;
    sees(&olga, &id, &["after"]).await;
    assert_eq!(doc(&olga).await["shares"][0]["roster"]["epoch"], 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_restore_the_latest_change_wins() {
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    let lock = async |rig: &Rig| drop(rig.call("vault.lock", json!({})).await);
    let unlock = async |rig: &Rig| {
        rig.call("vault.unlock", json!({ "password": PASSWORD })).await;
        is(rig, &id, "online").await;
    };
    let empty = site.backup();
    add(&olga, &id, "web").await;
    let backup = site.backup();
    for host in ["a", "b", "c", "d"] {
        edit(&olga, "web", "host", host.into()).await;
        until(host, async || node(&ben, "web").await["host"] == host).await;
    }

    // Ben is away while the server is set back and someone goes on working. His version has the higher
    // number, but it is not the later one.
    lock(&ben).await;
    site.restore(&backup).await;
    is(&olga, &id, "online").await;
    edit(&olga, "web", "host", "after".into()).await;
    settled().await;
    unlock(&ben).await;
    settled().await;
    assert_eq!([node(&olga, "web").await["host"].clone(), node(&ben, "web").await["host"].clone()], ["after"; 2]);

    // Now he misses a change, and is the first one who gives the server back what it lost.
    lock(&ben).await;
    edit(&olga, "web", "host", "missed".into()).await;
    settled().await;
    lock(&olga).await;
    site.restore(&empty).await;
    unlock(&ben).await;
    settled().await;
    assert_eq!(node(&ben, "web").await["host"], "after");
    unlock(&olga).await;
    until("the later change", async || node(&ben, "web").await["host"] == "missed").await;
    assert_eq!(node(&olga, "web").await["host"], "missed");
    assert_eq!((names(&olga, &id).await, names(&ben, &id).await), (vec!["web".to_owned()], vec!["web".to_owned()]));
}
