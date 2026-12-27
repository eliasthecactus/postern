//! PAM connectors against mock servers that follow the vendors' public API documentation.

mod common;

use std::sync::Arc;

use common::{Rig, answers};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, body_string_contains, header, method, path, query_param},
};

async fn login(rig: &Rig, provider: &str, secret: &str) -> postern_core::Result<postern_core::model::Login> {
    let client = rig.core.pam_client(provider)?;
    client.fetch(secret, &rig.core.prompter, None).await.map(|r| r.login)
}

fn provider(kind: &str, server: &MockServer, more: Value) -> Value {
    let mut base = json!({ "name": "Test PAM", "kind": kind, "url": server.uri(), "username": "svc",
                           "password": { "$secret": "svc-pass" } });
    for (key, value) in more.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

fn secret_body(items: Value) -> Value {
    json!({ "id": 42, "name": "web01 root", "items": items })
}

fn item(slug: &str, value: &str) -> Value {
    json!({ "slug": slug, "fieldName": slug, "itemValue": value, "isFile": false, "fileAttachmentId": null })
}

async fn checked_in(server: &MockServer) -> bool {
    server.received_requests().await.unwrap().iter().any(|r| r.url.path().ends_with("/check-in"))
}

async fn token_endpoint(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/oauth2/token"))
        .and(body_string_contains("grant_type=password"))
        .and(body_string_contains("username=svc"))
        .and(body_string_contains("domain=CORP"))
        .and(header("OTP", "123456"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_token": "tok", "expires_in": 1199 })))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn secret_server_signs_in_once_with_otp_and_reads_fields_and_files() {
    let server = MockServer::start().await;
    token_endpoint(&server).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/secrets/42"))
        .and(header("Authorization", "Bearer tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(secret_body(json!([
            item("username", "root"), item("password", "s3cret"),
            { "slug": "private-key", "fieldName": "Private Key", "itemValue": "*** Not Valid For Display ***",
              "isFile": true, "fileAttachmentId": 7 },
        ]))))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(path("/api/v1/secrets/42/fields/private-key"))
        .respond_with(ResponseTemplate::new(200).set_body_string("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n"))
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[("One-time code", "123456")])).await;
    let id =
        rig.save("providers", provider("secretServer", &server, json!({ "domain": "CORP", "askOtp": true }))).await;
    for _ in 0..2 {
        let login = login(&rig, &id, "42").await.unwrap();
        assert_eq!((login.username.as_str(), login.password.expose()), ("root", "s3cret"));
        assert!(login.private_key.expose().starts_with("-----BEGIN"));
    }
    assert!(login(&rig, &id, "42/../../users").await.is_err());
}

#[tokio::test]
async fn secret_server_asks_for_a_reason_when_access_is_restricted() {
    let server = MockServer::start().await;
    Mock::given(path("/api/v1/secrets/42"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "message": "Comment required" })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/secrets/42/restricted"))
        .and(body_partial_json(json!({ "comment": "patching", "ticketNumber": "CHG-1" })))
        .respond_with(ResponseTemplate::new(200).set_body_json({
            let mut body = secret_body(json!([item("username", "root"), item("password", "s3cret")]));
            body["checkOutEnabled"] = true.into();
            body
        }))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/secrets/42/check-in"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[("Reason", "patching"), ("Ticket number", "CHG-1")])).await;
    let options = json!({ "method": "token", "token": { "$secret": "tok" }, "autoCheckIn": true });
    let id = rig.save("providers", provider("secretServer", &server, options)).await;
    let client = rig.core.pam_client(&id).unwrap();
    let resolved = client.fetch("42", &rig.core.prompter, None).await.unwrap();
    assert_eq!(resolved.login.password.expose(), "s3cret");
    assert_eq!(rig.prompts.lock().unwrap()[0]["message"], "Comment required");
    // A second use of the same secret ends first, and the vault is locked before the last one does.
    let again = client.fetch("42", &rig.core.prompter, None).await.unwrap();
    drop(again);
    rig.call("vault.lock", json!({})).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!checked_in(&server).await, "still in use");
    drop(resolved);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(checked_in(&server).await);
    // Dropping the server checks that the check-in arrived exactly once.
}

#[tokio::test]
async fn an_expired_token_is_forgotten() {
    let server = MockServer::start().await;
    Mock::given(path("/oauth2/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_token": "tok", "expires_in": 1200 })))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(path("/api/v1/secrets/1"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "message": "Token expired" })))
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("providers", provider("secretServer", &server, json!({}))).await;
    for _ in 0..2 {
        let error = login(&rig, &id, "1").await.unwrap_err();
        assert_eq!(error.code(), "auth", "{error}");
    }
}

#[tokio::test]
async fn platform_finds_the_secret_server_behind_it() {
    let server = MockServer::start().await;
    Mock::given(path("/identity/api/oauth2/token/xpmplatform"))
        .and(body_string_contains("scope=xpmheadless"))
        .and(body_string_contains("client_id=app"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_token": "ptok", "expires_in": 3600 })))
        .mount(&server)
        .await;
    let inner = format!("{}/ss", server.uri());
    Mock::given(path("/vaultbroker/api/vaults"))
        .and(header("Authorization", "Bearer ptok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "vaults": [
            { "isDefault": false, "isActive": false, "connection": { "url": "https://old.example" } },
            { "isDefault": true, "isActive": true, "connection": { "url": inner } },
        ]})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/ss/api/v1/secrets"))
        .and(query_param("filter.searchText", "web"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "records": [
            { "id": 42, "name": "web01 root", "folderPath": "\\Servers", "secretTemplateName": "Unix Account (SSH)" },
        ]})))
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let options = json!({ "clientId": "app", "clientSecret": { "$secret": "x" } });
    let id = rig.save("providers", provider("delineaPlatform", &server, options)).await;
    for _ in 0..2 {
        let found = rig.call("provider.search", json!({ "id": id, "query": "web" })).await;
        assert_eq!((&found[0]["id"], &found[0]["name"]), (&json!("42"), &json!("web01 root")));
    }
}

#[tokio::test]
async fn cyberark_retrieves_with_a_reason_and_checks_in() {
    let server = MockServer::start().await;
    Mock::given(path("/PasswordVault/API/auth/LDAP/Logon/"))
        .and(body_partial_json(json!({ "username": "svc", "password": "svc-pass" })))
        .respond_with(ResponseTemplate::new(200).set_body_string("\"session-token\""))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/PasswordVault/API/Accounts/12_3"))
        .and(header("Authorization", "session-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "12_3", "userName": "root", "address": "web01", "secretType": "password",
            "platformAccountProperties": { "LogonDomain": "CORP" },
        })))
        .mount(&server)
        .await;
    Mock::given(path("/PasswordVault/API/Accounts/12_3/Password/Retrieve/"))
        .and(body_partial_json(json!({ "reason": "patching" })))
        .respond_with(ResponseTemplate::new(200).set_body_string("\"s3\\\"cret\""))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(path("/PasswordVault/API/Accounts/12_3/Password/Retrieve/"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "ErrorMessage": "Reason required" })))
        .mount(&server)
        .await;
    Mock::given(path("/PasswordVault/API/Accounts/12_3/CheckIn/"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[("Reason", "patching")])).await;
    let id = rig
        .save("providers", provider("cyberarkPvwa", &server, json!({ "method": "ldap", "autoCheckIn": true })))
        .await;
    let client = rig.core.pam_client(&id).unwrap();
    let resolved = client.fetch("12_3", &rig.core.prompter, None).await.unwrap();
    assert_eq!(resolved.login.password.expose(), "s3\"cret");
    assert_eq!((resolved.login.username.as_str(), resolved.login.domain.as_str()), ("root", "CORP"));
    drop(resolved);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(login(&rig, &id, "../Users").await.is_err());
}

#[tokio::test]
async fn cyberark_ccp_reads_by_object_name() {
    let server = MockServer::start().await;
    Mock::given(path("/AIMWebService/api/Accounts"))
        .and(query_param("AppID", "postern"))
        .and(query_param("Safe", "Linux"))
        .and(query_param("Object", "web 01&x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "Content": "s3cret", "UserName": "root" })))
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let options = json!({ "clientId": "postern", "scope": "Linux" });
    let id = rig.save("providers", provider("cyberarkCcp", &server, options)).await;
    let login = login(&rig, &id, "web 01&x").await.unwrap();
    assert_eq!((login.username.as_str(), login.password.expose()), ("root", "s3cret"));
}

#[tokio::test]
async fn redirects_and_plain_http_are_refused() {
    let server = MockServer::start().await;
    Mock::given(path("/oauth2/token"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "https://elsewhere.example/"))
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("providers", provider("secretServer", &server, json!({}))).await;
    assert!(login(&rig, &id, "1").await.unwrap_err().to_string().contains("redirected"));
    for url in ["http://pam.example.com", "http://127.0.0.1.example.com", "ftp://x"] {
        let id = rig.save("providers", provider("secretServer", &server, json!({ "url": url }))).await;
        assert_eq!(login(&rig, &id, "1").await.unwrap_err().code(), "invalid", "{url}");
    }
}

const TOKEN: &str = "tok";

async fn secret_server(server: &MockServer, rig: &Rig) -> String {
    let options = json!({ "method": "token", "token": { "$secret": TOKEN }, "autoCheckIn": true });
    rig.save("providers", provider("secretServer", server, options)).await
}

/// A secret with its launchers. It is read once per launch.
async fn secret(server: &MockServer, id: u32, more: Value, launchers: Value, reads: u64) {
    let mut body = json!({ "id": id, "name": format!("secret {id}"), "siteId": 3 });
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    Mock::given(method("GET"))
        .and(path(format!("/api/v1/secrets/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(reads)
        .mount(server)
        .await;
    Mock::given(path("/api/v2/launchers/secret"))
        .and(query_param("filter.secretId", id.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "records": launchers })))
        .mount(server)
        .await;
}

fn unix(host: &str) -> Value {
    json!([item("machine", host), item("username", "demo"), item("password", "demo-pass")])
}

#[tokio::test]
async fn folders_and_long_lists_come_in_pages() {
    let server = MockServer::start().await;
    let page = |skip: u32| {
        let folder =
            |id: u32, parent: i32| json!({ "id": id, "folderName": format!("f{id}"), "parentFolderId": parent });
        let records = if skip == 0 { json!([folder(1, -1), folder(2, 1)]) } else { json!([folder(3, 2)]) };
        ResponseTemplate::new(200).set_body_json(json!({ "records": records, "hasNext": skip == 0 }))
    };
    for skip in [0, 2] {
        Mock::given(path("/api/v1/folders"))
            .and(query_param("skip", skip.to_string()))
            .and(header("Authorization", "Bearer tok"))
            .respond_with(page(skip))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(path("/api/v2/secrets"))
        .and(query_param("filter.folderId", "2"))
        .and(query_param("filter.includeSubFolders", "false"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "records": [
            { "id": 7, "name": "db", "secretTemplateName": "SQL", "hasLauncher": false }, { "id": 8, "name": "web" },
        ]})))
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let id = secret_server(&server, &rig).await;
    let folders = rig.call("provider.folders", json!({ "id": id })).await;
    assert_eq!(
        folders,
        json!([{ "id": "1", "name": "f1", "parent": null }, { "id": "2", "name": "f2", "parent": "1" },
               { "id": "3", "name": "f3", "parent": "2" }])
    );
    let secrets = rig.call("provider.secrets", json!({ "id": id, "folder": "2" })).await;
    assert_eq!((&secrets[0]["launch"], &secrets[1]["launch"]), (&json!(false), &json!(true)));
    assert!(rig.core.call("provider.secrets", json!({ "id": id, "folder": "2&x=1" })).await.is_err());
}

#[tokio::test]
async fn typing_into_a_search_box_never_asks_for_a_password() {
    let server = MockServer::start().await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("providers", provider("secretServer", &server, json!({ "askOtp": true }))).await;
    let found = rig.call("provider.search", json!({ "id": id, "query": "web", "quiet": true })).await;
    assert_eq!(found, Value::Null);
    assert!(rig.prompts.lock().unwrap().is_empty() && server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_secret_knows_how_it_is_opened() {
    let server = MockServer::start().await;
    let launcher = |id: u32, name: &str| json!({ "launcherId": id, "launcherName": name });
    let rdp = launcher(1, "Remote Desktop");
    secret(&server, 1, json!({ "items": unix("web01:2222") }), json!([launcher(9, "PuTTY"), rdp]), 2).await;
    let ad = json!([item("domain", "CORP"), item("username", "ada"), item("password", "pw")]);
    secret(&server, 2, json!({ "items": ad }), json!([rdp]), 1).await;
    let mut listed = rdp.clone();
    listed["restrictedHost"] = true.into();
    listed["approvedList"] = true.into();
    listed["restrictedHosts"] = json!([{ "value": "dc01" }, { "value": "dc02" }]);
    secret(&server, 3, json!({ "items": ad }), json!([listed]), 2).await;
    let page = json!([item("url", "https://shop.example/login"), item("username", "a"), item("password", "b")]);
    secret(&server, 4, json!({ "items": page, "secretTemplateName": "Web Password" }), json!([]), 1).await;

    let rig = Rig::new(answers(&[("Computer", "dc02")])).await;
    let id = secret_server(&server, &rig).await;
    let launch = async |secret: &str, more: Value| {
        let mut params = json!({ "id": id, "secret": secret });
        for (key, value) in more.as_object().unwrap() {
            params[key] = value.clone();
        }
        rig.core.call("provider.launch", params).await
    };
    let opened = launch("1", json!({})).await.unwrap();
    let node = &opened["node"];
    assert_eq!((&node["protocol"], &node["host"], &node["port"]), (&json!("ssh"), &json!("web01"), &json!(2222)));
    assert_eq!((&node["name"], &node["auth"]["secretId"]), (&json!("secret 1"), &json!("1")));
    assert!(!opened.to_string().contains("demo-pass"), "the window needs no password");
    // The session that follows takes what was just read, and the next one reads again.
    for _ in 0..2 {
        assert_eq!(login(&rig, &id, "1").await.unwrap().password.expose(), "demo-pass");
    }
    assert!(rig.prompts.lock().unwrap().is_empty());

    // A domain account is good for many computers.
    let node = launch("2", json!({})).await.unwrap()["node"].clone();
    assert_eq!((&node["protocol"], &node["host"]), (&json!("rdp"), &json!("dc02")));
    assert_eq!(rig.prompts.lock().unwrap().last().unwrap()["fields"][0]["options"], json!([]));

    launch("3", json!({})).await.unwrap();
    assert_eq!(rig.prompts.lock().unwrap().last().unwrap()["fields"][0]["options"], json!(["dc01", "dc02"]));
    login(&rig, &id, "3").await.unwrap();
    let error = launch("3", json!({ "host": "web01" })).await.unwrap_err();
    assert!(error.to_string().contains("does not allow"), "{error}");

    let node = launch("4", json!({})).await.unwrap()["node"].clone();
    assert_eq!((&node["protocol"], &node["web"]["url"]), (&json!("web"), &json!("https://shop.example/login")));
}

#[tokio::test]
async fn a_launch_asks_for_the_reason_once_and_keeps_the_check_out() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/secrets/42"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "message": "Comment required" })))
        .expect(1)
        .mount(&server)
        .await;
    let body = json!({ "id": 42, "name": "root", "items": unix("web01"), "checkOutEnabled": true,
                       "sessionRecordingEnabled": true });
    Mock::given(path("/api/v1/secrets/42/restricted"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/api/v1/secrets/42/check-in"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[("Reason", "patching")])).await;
    let id = secret_server(&server, &rig).await;
    rig.call("provider.launch", json!({ "id": id, "secret": "42", "protocol": "ssh" })).await;
    let kinds = |rig: &Rig| rig.prompts.lock().unwrap().iter().map(|p| p["type"].clone()).collect::<Vec<_>>();
    assert_eq!(kinds(&rig), ["fields", "confirm"], "the reason, and that nothing is recorded");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!checked_in(&server).await);
    let client = rig.core.pam_client(&id).unwrap();
    let resolved = client.fetch("42", &rig.core.prompter, None).await.unwrap();
    assert_eq!(kinds(&rig).len(), 2);
    drop(resolved);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(checked_in(&server).await);
}

#[tokio::test]
async fn a_hidden_password_goes_through_the_proxy_only() {
    let server = MockServer::start().await;
    let items =
        json!([item("machine", "srv01"), item("username", "adm"), item("password", "*** Not Valid For Display ***")]);
    let launchers = json!([{ "launcherId": 1, "launcherName": "Remote Desktop" }]);
    secret(&server, 5, json!({ "items": items, "proxyEnabled": true }), launchers, 4).await;
    Mock::given(method("POST"))
        .and(path("/api/v1/secrets/rdpproxy"))
        .and(body_partial_json(json!({ "secretId": 5, "launcherType": 1, "machine": "srv01", "siteId": 3 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "host": "engine01.example:3390", "username": "once", "password": "temporary", "domain": "ss" })))
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let id = secret_server(&server, &rig).await;
    let node = rig.call("provider.launch", json!({ "id": id, "secret": "5" })).await["node"].clone();
    assert_eq!(node["auth"]["proxy"], true);
    let node: postern_core::model::Node = serde_json::from_value(node).unwrap();
    let proxied = rig.core.through_proxy(&node, None).await.unwrap().unwrap();
    assert_eq!((proxied.node.host.as_str(), proxied.node.port), ("engine01.example", Some(3390)));
    assert_eq!(proxied.user, "adm", "what the computer behind the proxy calls us");
    let login = proxied.resolved.login;
    assert_eq!((login.username.as_str(), login.password.expose(), login.domain.as_str()), ("once", "temporary", "ss"));
    let error = self::login(&rig, &id, "5").await.unwrap_err();
    assert!(error.to_string().contains("proxy"), "{error}");
    // What the user is not allowed to see is not copied as three stars either.
    let copy = json!({ "id": id, "secret": "5", "field": "password" });
    assert!(rig.core.call("provider.copy", copy).await.is_err());
    let client = rig.core.pam_client(&id).unwrap();
    assert_eq!(client.account("5", &rig.core.prompter).await.unwrap(), "adm", "the name is no secret");
}

#[tokio::test]
async fn whoever_wants_the_proxy_never_goes_around_it() {
    let server = MockServer::start().await;
    let launcher = |id: u32, name: &str| json!({ "launcherId": id, "launcherName": name });
    let telnet = launcher(3, "Telnet");
    secret(&server, 1, json!({ "items": unix("sw01"), "proxyEnabled": true }), json!([telnet]), 1).await;
    let both = json!([telnet, launcher(9, "PuTTY")]);
    secret(&server, 2, json!({ "items": unix("sw02") }), both, 2).await;
    let rig = Rig::new(answers(&[])).await;
    let id = secret_server(&server, &rig).await;
    let error = rig.core.call("provider.launch", json!({ "id": id, "secret": "1" })).await.unwrap_err();
    assert!(error.to_string().contains("SSH and RDP only"), "{error}");
    let node = rig.call("provider.launch", json!({ "id": id, "secret": "2", "proxy": true })).await["node"].clone();
    assert_eq!((&node["protocol"], &node["auth"]["proxy"]), (&json!("ssh"), &json!(true)));
    login(&rig, &id, "2").await.unwrap();
    let node = rig.call("provider.launch", json!({ "id": id, "secret": "2" })).await["node"].clone();
    assert_eq!((&node["protocol"], &node["auth"]["proxy"]), (&json!("telnet"), &json!(false)));
}

#[tokio::test]
async fn a_refused_password_is_not_repeated_while_someone_types() {
    let server = MockServer::start().await;
    Mock::given(path("/oauth2/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "error": "Login failed." })))
        .expect(2)
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("providers", provider("secretServer", &server, json!({}))).await;
    let search = |quiet: bool| rig.core.call("provider.search", json!({ "id": id, "query": "web", "quiet": quiet }));
    assert!(search(true).await.is_err());
    for _ in 0..3 {
        assert_eq!(search(true).await.unwrap(), Value::Null);
    }
    // On purpose, it is tried again.
    assert!(search(false).await.is_err());
}

#[tokio::test]
async fn a_lock_forgets_what_was_read_and_a_check_in_survives_the_sign_in() {
    let server = MockServer::start().await;
    let token = ResponseTemplate::new(200).set_body_json(json!({ "access_token": "tok", "expires_in": 1200 }));
    Mock::given(path("/oauth2/token")).respond_with(token).expect(2).mount(&server).await;
    let more = json!({ "items": unix("web01"), "checkOutEnabled": true });
    secret(&server, 42, more, json!([{ "launcherId": 9, "launcherName": "PuTTY" }]), 1).await;
    let check_in = || Mock::given(path("/api/v1/secrets/42/check-in"));
    // The server has ended the sign-in in the meantime.
    check_in().respond_with(ResponseTemplate::new(401)).up_to_n_times(1).expect(1).mount(&server).await;
    let done = ResponseTemplate::new(200).set_body_json(json!({}));
    check_in().respond_with(done).expect(1).mount(&server).await;
    let rig = Rig::new(answers(&[])).await;
    let id = rig.save("providers", provider("secretServer", &server, json!({ "autoCheckIn": true }))).await;
    let client = Arc::downgrade(&rig.core.pam_client(&id).unwrap());
    rig.call("provider.launch", json!({ "id": id, "secret": "42" })).await;
    assert!(!checked_in(&server).await);
    rig.core.lock();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(client.upgrade().is_none(), "nothing holds on to the passwords");
}

/// Needs the test bed: its SSH server stands in for the proxy of a distributed engine.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_runs_through_the_proxy() {
    if std::env::var_os("POSTERN_TESTBED").is_none() {
        return;
    }
    let server = MockServer::start().await;
    let launchers = json!([{ "launcherId": 9, "launcherName": "PuTTY" }]);
    let real = json!([item("machine", "db01.inside"), item("username", "root"), item("password", "the real one")]);
    secret(&server, 6, json!({ "items": real, "proxyEnabled": true }), launchers, 2).await;
    Mock::given(path("/api/v1/secrets/sshproxy"))
        .and(body_partial_json(json!({ "secretId": 6, "launcherType": 9, "machine": "db01.inside" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "host": "127.0.0.1", "port": 2201, "username": "demo", "password": "demo-pass" })))
        .expect(1)
        .mount(&server)
        .await;
    let rig = Rig::new(answers(&[])).await;
    let id = secret_server(&server, &rig).await;
    let node = rig.call("provider.launch", json!({ "id": id, "secret": "6" })).await["node"].clone();
    assert_eq!(node["host"], "db01.inside");
    let view = rig.open(json!({ "node": node, "cols": 100, "rows": 30 }));
    assert_eq!(view.connected().await, "root", "the account of the secret, not of the proxy");
    view.type_text("echo $((20+22))-ok\n").await;
    view.until_text("42-ok").await;
    // `sudo` on the server wants the password of the secret, and not the one for the proxy.
    view.type_text("read -rs x; echo \"<$x>\"\n").await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    rig.call("session.typePassword", json!({ "id": view.id(), "enter": true })).await;
    view.until_text("<the real one>").await;

    let launchers = json!([{ "launcherId": 1, "launcherName": "Remote Desktop" }]);
    secret(&server, 7, json!({ "items": unix("srv01.inside"), "proxyEnabled": true }), launchers, 1).await;
    Mock::given(path("/api/v1/secrets/rdpproxy"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "host": "127.0.0.1:3390", "username": "demo", "password": "demo-pass", "domain": "" })))
        .expect(1)
        .mount(&server)
        .await;
    let node = rig.call("provider.launch", json!({ "id": id, "secret": "7" })).await["node"].clone();
    rig.open(json!({ "node": node, "width": 800, "height": 600 })).connected().await;
}

#[tokio::test]
async fn a_link_from_the_website_leads_to_the_secret() {
    let server = MockServer::start().await;
    let records = |records: Value| ResponseTemplate::new(200).set_body_json(json!({ "records": records }));
    Mock::given(path("/api/v2/secrets"))
        .and(query_param("filter.scope", "Recent"))
        .respond_with(records(json!([{ "id": 1, "name": "one" }, { "id": 2, "name": "two" }])))
        .mount(&server)
        .await;
    Mock::given(path("/api/v1/secrets/launcher-sessions"))
        .respond_with(records(json!([
            { "secretId": 1, "active": true, "userName": "someone else" },
            { "secretId": 1, "active": false, "userName": "Ada" },
            { "secretId": 2, "active": true, "userName": "Ada" },
        ])))
        .mount(&server)
        .await;
    let me = ResponseTemplate::new(200).set_body_json(json!({ "id": 4, "userName": "ada", "displayName": "Ada" }));
    Mock::given(path("/api/v1/users/current")).respond_with(me).mount(&server).await;
    let code = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let theirs = "11111111-d9cb-469f-a165-70867728950e";
    let ended = "22222222-d9cb-469f-a165-70867728950e";
    let session = |code: &str, user: u32, end: &str| {
        json!({ "launcherSessionGuid": code, "secretId": 7, "secretName": "seven", "machineName": "srv07",
                "userId": user, "endDate": end, "active": false })
    };
    let recorded = json!([session(code, 4, ""), session(theirs, 5, ""), session(ended, 4, "2026-12-01T08:00:00")]);
    let rig = Rig::new(answers(&[])).await;
    let id = secret_server(&server, &rig).await;
    let link = |server: &str, code: &str| json!({ "link": format!("sslauncher:///?ssurl={server}&guid={code}") });
    let ask = async |link: Value| rig.core.call("website.open", link).await;

    let error = ask(link(&server.uri(), code)).await.unwrap_err();
    assert!(error.to_string().contains("allow"), "off until someone turns it on: {error}");
    assert!(server.received_requests().await.unwrap().is_empty());
    rig.core.update_settings(|s| s.website_launcher.on = true).unwrap();

    // Without the right to see recordings, what was used last has to do.
    let offer = ask(link(&server.uri(), code)).await.unwrap();
    assert_eq!((&offer["provider"], &offer["sure"]), (&json!(id), &json!(false)));
    assert_eq!((&offer["secrets"][0]["name"], &offer["secrets"][1]["name"]), (&json!("two"), &json!("one")));

    Mock::given(path("/api/v1/recorded-sessions")).respond_with(records(recorded)).mount(&server).await;
    let offer = ask(link(&server.uri(), code)).await.unwrap();
    assert_eq!((&offer["sure"], &offer["host"]), (&json!(true), &json!("srv07")));
    assert_eq!(
        offer["secrets"],
        json!([{ "id": "7", "name": "seven", "path": "", "kind": "", "folder": false,
                                          "launch": true }])
    );

    // Someone who may see all recordings can be sent the link of another person, or an old one.
    for code in [theirs, ended] {
        assert_eq!(ask(link(&server.uri(), code)).await.unwrap()["sure"], false);
    }

    // A page can write any address into such a link. Only servers that are set up here are asked.
    let before = server.received_requests().await.unwrap().len();
    let error = ask(link("https://evil.example", code)).await.unwrap_err();
    assert_eq!(error.code(), "not-found", "{error}");
    assert!(ask(json!({ "link": "sslauncher://" })).await.is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), before);
}
