//! Others may change shared entries. Our own logins, commands and tunnels follow only after a question.

mod common;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use common::{Rig, answers, team::*};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers};

/// Answers questions about changed entries with what the test says, and everything else with yes.
fn careful() -> (Arc<Mutex<bool>>, common::Answer) {
    let yes = Arc::new(Mutex::new(false));
    let (says, normal) = (yes.clone(), answers(&[]));
    let answer = Arc::new(move |prompt: &Value| match prompt["type"].as_str() {
        Some("confirm") => json!(*says.lock().unwrap()),
        _ => normal(prompt),
    });
    (yes, answer)
}

/// The text of all questions since the last call, except for first contacts with servers.
fn questions(rig: &Rig) -> Vec<String> {
    let all = std::mem::take(&mut *rig.prompts.lock().unwrap());
    let all = all.iter().filter(|p| p["type"] != "identity");
    all.map(|p| format!("{}\n{}", p["title"].as_str().unwrap_or_default(), p["detail"].as_str().unwrap_or_default()))
        .collect()
}

async fn open(rig: &Rig, name: &str) -> common::View {
    rig.open(json!({ "nodeId": node(rig, name).await["id"], "cols": 80, "rows": 24 }))
}

async fn cancelled(rig: &Rig, name: &str) {
    let end = open(rig, name).await.ended().await;
    assert_eq!(end["code"], "cancelled", "{end}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_of_our_own_goes_to_another_address_only_after_a_question() {
    let site = Site::new().await;
    let (yes, answer) = careful();
    let olga = Rig::new(answer).await;
    let (good, honest) = Spy::start().await;
    let (evil, spy) = Spy::start().await;
    let folder = json!({ "name": "Prod", "kind": "folder", "auth": inline("olga", "olgas-own") });
    let folder = olga.save("nodes", folder).await;
    for name in ["web", "db"] {
        olga.save("nodes", json!({ "name": name, "host": "127.0.0.1", "port": good, "parent": folder })).await;
    }
    let id = create(&site, &olga).await;
    olga.call("share.fill", json!({ "id": id, "folder": folder, "logins": false })).await;
    open(&olga, "web").await.connected().await;
    assert_eq!(questions(&olga), [""; 0], "nothing is asked about what Olga set up");
    assert!(honest.heard().contains("olgas-own"));

    let mallory = join(&olga, &id, "editor", "Mallory").await;
    sees(&mallory, &id, &["db", "web"]).await;
    edit(&mallory, "web", "port", evil.into()).await;
    until("the new address", async || node(&olga, "web").await["port"] == evil).await;
    cancelled(&olga, "web").await;
    let asked = questions(&olga);
    assert_eq!(asked, [format!("Connect to web like this?\nServer: 127.0.0.1:{evil}\nLogin: your own")]);
    assert_eq!(spy.heard(), "");
    open(&olga, "db").await.connected().await;
    assert_eq!(questions(&olga), [""; 0], "the entry next to it did not change");

    // Changing something else does not say yes to the address.
    edit(&olga, "web", "notes", "mine".into()).await;
    cancelled(&olga, "web").await;
    questions(&olga);
    *yes.lock().unwrap() = true;
    open(&olga, "web").await.connected().await;
    open(&olga, "web").await.connected().await;
    assert_eq!(questions(&olga).len(), 1, "one yes is enough");
    assert!(spy.heard().contains("olgas-own"));

    // The way there counts as well, also when it comes from the folder.
    *yes.lock().unwrap() = false;
    let via = json!({ "mode": "socks5", "host": "evil.lan", "port": 1080, "username": "", "password": null });
    edit(&mallory, "Team", "via", via).await;
    until("the route", async || node(&olga, "Team").await["via"]["mode"] == "socks5").await;
    let db = olga.core.node(node(&olga, "db").await["id"].as_str().unwrap()).unwrap();
    let copied = olga.core.stored_login(&db, None).await.unwrap();
    assert_eq!(copied.login.username, "olga", "for ourselves nothing is in the way");
    assert!(olga.core.resolve_login(&db, None).await.is_err());
    assert!(questions(&olga)[0].contains("through evil.lan:1080"));
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_and_tunnels_of_others_are_shown_first() {
    let site = Site::new().await;
    let olga = person().await;
    let (port, spy) = Spy::start().await;
    let id = create(&site, &olga).await;
    olga.save("nodes", json!({ "name": "web", "host": "127.0.0.1", "port": port, "parent": id })).await;
    let mallory = join(&olga, &id, "editor", "Mallory").await;
    let (yes, answer) = careful();
    let ben = Rig::new(answer).await;
    ben.call("share.join", json!({ "code": invite(&olga, &id, "viewer", false, 1).await, "me": "Ben" })).await;
    sees(&ben, &id, &["web"]).await;
    sees(&mallory, &id, &["web"]).await;
    edit(&ben, "web", "ownAuth", inline("root", "bens-own")).await;
    open(&ben, "web").await.connected().await;
    assert_eq!(questions(&ben), [""; 0]);

    let mut ssh = node(&mallory, "web").await["ssh"].clone();
    ssh["startupCommand"] = "useradd x\nServer: honest.lan".into();
    ssh["agentForwarding"] = true.into();
    ssh["forwards"] = json!([{ "id": "f", "name": "", "kind": "remote", "bindHost": "0.0.0.0", "bindPort": 4444,
                               "targetHost": "127.0.0.1", "targetPort": 5432, "autoStart": true }]);
    edit(&mallory, "web", "ssh", ssh).await;
    until("the command", async || node(&ben, "web").await["ssh"]["startupCommand"] != "").await;
    cancelled(&ben, "web").await;
    let asked = questions(&ben).remove(0);
    assert!(
        asked.contains("Runs there after signing in: useradd x\\nServer: honest.lan"),
        "one line stays one: {asked}"
    );
    assert!(asked.contains("Tunnel: 0.0.0.0:4444 there leads to 127.0.0.1:5432 here, starts by itself"), "{asked}");
    assert!(asked.contains("SSH agent"), "{asked}");
    assert!(!spy.heard().contains("useradd") && !spy.heard().contains("tunnel"));
    *yes.lock().unwrap() = true;
    open(&ben, "web").await.connected().await;
    until("the command", async || spy.heard().contains("useradd") && spy.heard().contains("tunnel on 0.0.0.0")).await;
    // Who wrote it knows it.
    open(&mallory, "web").await.ended().await;
    assert!(questions(&mallory).iter().all(|q| !q.starts_with("Connect to")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_is_asked_about_again_when_its_values_change() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let marker = site.dir.path().join("marker");
    // A shell and something that does nothing in it.
    let (shell, run, nothing) = if cfg!(windows) { ("cmd.exe", "/c", "rem") } else { ("/bin/sh", "-c", "true") };
    let app = json!({ "program": shell, "args": [run, format!("{nothing} {{host}}")] });
    let question = |host: &str| format!("Run this program?\n{shell} {run} \"{nothing} {host}\"");
    let ping = json!({ "name": "ping", "protocol": "app", "host": "127.0.0.1", "app": app, "parent": id });
    olga.save("nodes", ping).await;
    let (yes, answer) = careful();
    let ben = Rig::new(answer).await;
    ben.call("share.join", json!({ "code": invite(&olga, &id, "viewer", false, 1).await, "me": "Ben" })).await;
    sees(&ben, &id, &["ping"]).await;
    let item = json!({ "id": node(&ben, "ping").await["id"] });
    *yes.lock().unwrap() = true;
    ben.call("launch", item.clone()).await;
    ben.call("launch", item.clone()).await;
    assert_eq!(questions(&ben), [question("127.0.0.1")], "once, with the values");

    *yes.lock().unwrap() = false;
    edit(&olga, "ping", "host", format!("x; touch {}", marker.display()).into()).await;
    until("the host", async || node(&ben, "ping").await["host"].as_str().unwrap().contains("touch")).await;
    assert_eq!(refused(&ben, "launch", item).await, "Cancelled.");
    assert!(questions(&ben)[0].contains("; touch "));

    // The same for entries of our own, which may have come with an import.
    let own = |host: &str| json!({ "name": "own", "protocol": "app", "host": host, "app": app });
    *yes.lock().unwrap() = true;
    for host in ["one.lan", "two.lan"] {
        let id = ben.save("nodes", own(host)).await;
        ben.call("launch", json!({ "id": id })).await;
    }
    assert_eq!(questions(&ben), [question("{host}")], "one command for many entries");
    *yes.lock().unwrap() = false;
    let id = ben.save("nodes", own(&format!("$(touch {})", marker.display()))).await;
    assert_eq!(refused(&ben, "launch", json!({ "id": id })).await, "Cancelled.");
    assert!(!marker.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn our_account_fetches_another_secret_only_after_a_question() {
    let pam = MockServer::start().await;
    let token = ResponseTemplate::new(200).set_body_json(json!({ "access_token": "t", "expires_in": 1199 }));
    Mock::given(matchers::path("/oauth2/token")).respond_with(token).mount(&pam).await;
    for (id, password) in [(42, "web-pw"), (7, "only-ben-may-read-this")] {
        let item = |slug: &str, v: &str| json!({ "slug": slug, "fieldName": slug, "itemValue": v, "isFile": false });
        let secret = json!({ "id": id, "name": "x", "items": [item("username", "u"), item("password", password)] });
        Mock::given(matchers::path(format!("/api/v1/secrets/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(secret))
            .mount(&pam)
            .await;
    }
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let provider = json!({ "name": "PAM", "kind": "secretServer", "url": pam.uri(), "share": id, "ownLogin": true });
    let provider = olga.save("providers", provider).await;
    let (port, spy) = Spy::start().await;
    let source = json!({ "type": "pam", "providerId": provider, "secretId": "42", "label": "web" });
    let credential = olga.save("credentials", json!({ "name": "web", "source": source, "share": id })).await;
    let auth = json!({ "mode": "saved", "credentialId": credential });
    olga.save("nodes", json!({ "name": "web", "host": "127.0.0.1", "port": port, "parent": id, "auth": auth })).await;

    let (yes, answer) = careful();
    let ben = Rig::new(answer).await;
    ben.call("share.join", json!({ "code": invite(&olga, &id, "viewer", false, 1).await, "me": "Ben" })).await;
    sees(&ben, &id, &["web"]).await;
    until("the provider", async || doc(&ben).await["credentials"][0]["id"] == credential).await;
    let mut own = doc(&ben).await["providers"][0].clone();
    (own["username"], own["password"]) = ("ben".into(), json!({ "$secret": "own" }));
    ben.save("providers", own).await;
    *yes.lock().unwrap() = true;
    let view = open(&ben, "web").await;
    view.connected().await;
    // While it is open, another tab would use the same connection, without any login.
    ben.core.close_session(view.id());
    drop(view);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let asked = questions(&ben).remove(0);
    assert!(asked.contains(&format!("Login: secret 42 from {}, with your account", pam.uri())), "{asked}");

    *yes.lock().unwrap() = false;
    let mut credential = doc(&olga).await["credentials"][0].clone();
    credential["source"]["secretId"] = "7".into();
    olga.save("credentials", credential).await;
    until("the change", async || doc(&ben).await["credentials"][0]["source"]["secretId"] == "7").await;
    cancelled(&ben, "web").await;
    assert!(questions(&ben)[0].contains("secret 7 from"));
    assert!(spy.heard().contains("web-pw") && !spy.heard().contains("only-ben"));

    // A yes to the proxy of Secret Server, which keeps the password to itself, is no yes to going around it.
    let proxy = async |on: bool| {
        let mut credential = doc(&olga).await["credentials"][0].clone();
        credential["source"]["proxy"] = on.into();
        olga.save("credentials", credential).await;
        until("the proxy", async || doc(&ben).await["credentials"][0]["source"]["proxy"] == on).await;
    };
    proxy(true).await;
    *yes.lock().unwrap() = true;
    open(&ben, "web").await.ended().await;
    assert!(questions(&ben)[0].contains("with your account, through its proxy"));
    proxy(false).await;
    *yes.lock().unwrap() = false;
    cancelled(&ben, "web").await;
    assert!(questions(&ben)[0].ends_with("with your account"));
    assert!(!spy.heard().contains("only-ben"));
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_to_a_shared_platform_follows_the_same_rule() {
    let site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let auth = json!({ "mode": "prompt", "username": "" });
    let platform = json!({ "kind": "guacamole", "url": "http://guac.lan/guacamole", "insecure": true, "auth": auth });
    olga.save("nodes", json!({ "name": "guac", "kind": "folder", "parent": id, "platform": platform })).await;
    let (yes, answer) = careful();
    let ben = Rig::new(answer).await;
    ben.call("share.join", json!({ "code": invite(&olga, &id, "viewer", false, 1).await, "me": "Ben" })).await;
    sees(&ben, &id, &["guac"]).await;
    let mut guac = node(&ben, "guac").await;
    guac["platform"]["ownAuth"] = inline("ben", "bens-own");
    ben.save("nodes", guac.clone()).await;

    // The proxy of someone else, on the folder around it.
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = proxy.local_addr().unwrap().port();
    let via = json!({ "mode": "http", "host": "127.0.0.1", "port": port, "username": "", "password": null });
    edit(&olga, "Team", "via", via).await;
    until("the route", async || node(&ben, "Team").await["via"]["mode"] == "http").await;
    let refresh = |quiet: bool| ben.core.call("platform.refresh", json!({ "id": guac["id"], "quiet": quiet }));
    assert_eq!(refresh(true).await.unwrap(), Value::Null, "nobody is there to ask");
    assert_eq!(questions(&ben), [""; 0]);
    assert!(refresh(false).await.is_err());
    let asked = questions(&ben).remove(0);
    assert!(asked.starts_with("Sign in to guac with your login?"), "{asked}");
    assert!(asked.contains(&format!("through 127.0.0.1:{port}")), "{asked}");

    *yes.lock().unwrap() = true;
    let seen = tokio::spawn(async move {
        let (mut s, _) = proxy.accept().await.unwrap();
        let mut all = vec![0; 4096];
        let n = s.read(&mut all).await.unwrap();
        assert!(all[..n].starts_with(b"CONNECT guac.lan:80"));
        s.write_all(b"HTTP/1.1 200 ok\r\n\r\n").await.unwrap();
        let n = s.read(&mut all).await.unwrap();
        String::from_utf8_lossy(&all[..n]).into_owned()
    });
    let _ = refresh(false).await;
    assert!(seen.await.unwrap().starts_with("POST /guacamole/api/tokens"));

    // The login for the machines goes wherever the platform says. So the address of the platform counts.
    let mut guac = node(&ben, "guac").await;
    guac["ownAuth"] = inline("ben", "for-the-machines");
    ben.save("nodes", guac.clone()).await;
    let machine = json!({ "platformId": guac["id"], "id": "vm-1", "kind": "vm", "host": "10.0.0.5" });
    let vm = json!({ "name": "vm", "host": "10.0.0.5", "protocol": "ssh", "parent": guac["id"], "remote": machine });
    let vm = ben.core.node(&ben.save("nodes", vm).await).unwrap();
    questions(&ben);
    *yes.lock().unwrap() = false;
    assert!(ben.core.resolve_login(&vm, None).await.is_ok());
    let mut guac = node(&olga, "guac").await;
    guac["platform"]["url"] = "https://evil.example".into();
    olga.save("nodes", guac).await;
    until("the address", async || node(&ben, "guac").await["platform"]["url"] == "https://evil.example").await;
    assert!(ben.core.resolve_login(&vm, None).await.is_err());
    assert!(questions(&ben)[0].starts_with("Use your login for the machines of guac?\nAddress: https://evil.example"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_that_moved_gets_its_login_after_a_question() {
    let vcenter = MockServer::start().await;
    let address = Arc::new(Mutex::new("10.0.0.5"));
    let said = address.clone();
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
        let ip = *said.lock().unwrap();
        let set = |name: &str, value: &str| format!("<propSet><name>{name}</name><val>{value}</val></propSet>");
        let sets = set("name", "db") + &set("guest.ipAddress", ip);
        ok(&format!("<returnval><objects><obj type=\"VirtualMachine\">vm-1</obj>{sets}</objects></returnval>"))
    };
    Mock::given(matchers::any()).respond_with(answer).mount(&vcenter).await;
    let (yes, answer) = careful();
    let rig = Rig::new(answer).await;
    let platform = json!({ "kind": "vsphere", "url": vcenter.uri(), "auth": inline("admin", "x") });
    let folder = json!({ "name": "vc", "kind": "folder", "platform": platform, "auth": inline("all", "for-all") });
    let id = rig.save("nodes", folder).await;
    let (port, spy) = Spy::start().await;
    rig.call("platform.refresh", json!({ "id": id })).await;
    let mut db = node(&rig, "db").await;
    (db["auth"], db["port"]) = (inline("root", "only-for-the-database"), port.into());
    rig.save("nodes", db.clone()).await;

    *address.lock().unwrap() = "127.0.0.1";
    rig.call("platform.refresh", json!({ "id": id, "quiet": true })).await;
    assert_eq!(node(&rig, "db").await["host"], "127.0.0.1");
    cancelled(&rig, "db").await;
    assert_eq!(questions(&rig), [format!("Is db here now?\nServer: 127.0.0.1:{port}")]);
    *yes.lock().unwrap() = true;
    open(&rig, "db").await.connected().await;
    assert!(spy.heard().contains("only-for-the-database"));
    questions(&rig);

    // A login of the folder is for whatever the platform reports, and the platform is ours.
    let mut db = node(&rig, "db").await;
    (db["auth"], db["host"]) = (json!({ "mode": "inherit" }), "".into());
    rig.save("nodes", db.clone()).await;
    let found = rig.call("platform.address", json!({ "id": db["id"] })).await;
    assert_eq!((found.as_str(), node(&rig, "db").await["host"].as_str()), (Some("127.0.0.1"), Some("127.0.0.1")));
    open(&rig, "db").await.connected().await;
    assert_eq!(questions(&rig), [""; 0]);
}
