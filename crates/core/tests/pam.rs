//! PAM connectors against mock servers that follow the vendors' public API documentation.

mod common;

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
