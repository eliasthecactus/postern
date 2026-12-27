//! CyberArk: the PVWA web services and the Central Credential Provider.

use std::sync::Arc;

use serde_json::{Value, json};

use super::{Lease, PamClient, SecretSummary, Token, assign, expect_ok, reason, require_usable, send, text};
use crate::{
    error::{Error, Result},
    model::Login,
    prompt::{Field, Prompter},
    state::Resolved,
};

impl PamClient {
    fn pvwa(&self) -> Result<String> {
        let base = self.secure_base(&self.provider.url)?;
        Ok(if base.to_lowercase().ends_with("/passwordvault") { base } else { format!("{base}/PasswordVault") })
    }

    async fn pvwa_token(&self, prompter: &Prompter) -> Result<String> {
        let mut slot = self.token.lock().await;
        if let Some(token) = slot.as_ref().filter(|t| t.is_valid()) {
            return Ok(token.value.expose().to_owned());
        }
        let method = match self.provider.method.to_lowercase().as_str() {
            "ldap" => "LDAP",
            "radius" => "RADIUS",
            "windows" => "Windows",
            _ => "Cyberark",
        };
        let (username, password, otp) = self.sign_in_password(prompter, self.provider.ask_otp).await?;
        // RADIUS deployments take the code appended to the password after a comma.
        let password =
            if otp.is_empty() { password.expose().to_owned() } else { format!("{},{}", password.expose(), otp.trim()) };
        let request = self
            .http
            .post(format!("{}/API/auth/{method}/Logon/", self.pvwa()?))
            .json(&json!({ "username": username, "password": password, "concurrentSession": true }));
        let (status, body) = send(request).await?;
        let body = expect_ok(status, body, "CyberArk sign-in")?;
        let token = text(&body).trim_matches('"').to_owned();
        if token.is_empty() {
            return Err(Error::Auth("CyberArk returned no session token.".into()));
        }
        // PVWA sessions time out after 20 idle minutes unless configured otherwise.
        *slot = Some(Token::new(token.as_str(), Some(15 * 60)));
        Ok(token)
    }

    pub(super) async fn pvwa_search(&self, query: &str, prompter: &Prompter) -> Result<Vec<SecretSummary>> {
        let token = self.pvwa_token(prompter).await?;
        let request = self
            .http
            .get(format!("{}/API/Accounts", self.pvwa()?))
            .header("Authorization", token)
            .query(&[("search", query), ("limit", "50")]);
        let (status, body) = send(request).await?;
        self.forget_if_expired(status).await;
        let body = expect_ok(status, body, "Search")?;
        let found = body["value"].as_array().cloned().unwrap_or_default();
        Ok(found
            .iter()
            .map(|a| SecretSummary {
                launch: false,
                id: text(&a["id"]),
                name: format!("{}@{}", text(&a["userName"]), text(&a["address"])),
                path: text(&a["safeName"]),
                kind: text(&a["platformId"]),
                folder: false,
            })
            .collect())
    }

    pub(super) async fn pvwa_fetch(
        self: &Arc<Self>,
        id: &str,
        prompter: &Prompter,
        session: Option<&str>,
    ) -> Result<Resolved> {
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
            return Err(Error::invalid("CyberArk account ids look like 12_34."));
        }
        let token = self.pvwa_token(prompter).await?;
        let account_url = format!("{}/API/Accounts/{id}", self.pvwa()?);
        let (status, account) = send(self.http.get(&account_url).header("Authorization", &token)).await?;
        self.forget_if_expired(status).await;
        let account = expect_ok(status, account, "Reading the account")?;

        let retrieve = |why: Option<&str>| {
            let mut args = json!({ "ActionType": "connect" });
            if let Some(why) = why {
                args["reason"] = why.into();
            }
            self.http.post(format!("{account_url}/Password/Retrieve/")).header("Authorization", &token).json(&args)
        };
        let (mut status, mut body) = send(retrieve(None)).await?;
        if matches!(status.as_u16(), 400 | 403) {
            let title = format!("{} asks for a reason", self.provider.name);
            let fields = vec![Field::text("reason", "Reason", "")];
            let answer = prompter.fields(session, &title, &reason(status, &body), fields).await?;
            (status, body) = send(retrieve(answer.get("reason").map(String::as_str))).await?;
        }
        let secret = text(&expect_ok(status, body, "Retrieving the password")?);

        let mut login = Login { username: text(&account["userName"]), ..Login::default() };
        login.domain = text(&account["platformAccountProperties"]["LogonDomain"]);
        let kind = text(&account["secretType"]).to_lowercase();
        assign(&mut login, if kind == "key" { "privatekey" } else { "password" }, &secret);
        let mut resolved = require_usable(login, id)?;
        resolved.lease = Some(Lease::new(self, id));
        Ok(resolved)
    }

    pub(super) async fn pvwa_check_in(&self, secret_id: &str) -> Result<()> {
        let token = self.token.lock().await.as_ref().map(|t| t.value.clone());
        let Some(token) = token else { return Ok(()) };
        let url = format!("{}/API/Accounts/{secret_id}/CheckIn/", self.pvwa()?);
        let (status, body) = send(self.http.post(url).header("Authorization", token.expose())).await?;
        // Accounts without exclusive access have nothing to check in and say so with a 4xx.
        if status.is_server_error() { expect_ok(status, body, "Check-in").map(drop) } else { Ok(()) }
    }

    // Central Credential Provider

    async fn ccp_get(&self, object: &str) -> Result<(reqwest::StatusCode, Value)> {
        let base = self.secure_base(&self.provider.url)?;
        let base = if base.to_lowercase().contains("/aimwebservice") { base } else { format!("{base}/AIMWebService") };
        let mut query = vec![("AppID", self.provider.client_id.as_str()), ("Object", object)];
        if !self.provider.scope.is_empty() {
            query.push(("Safe", &self.provider.scope));
        }
        send(self.http.get(format!("{base}/api/Accounts")).query(&query)).await
    }

    pub(super) async fn ccp_ping(&self) -> Result<()> {
        let (status, body) = self.ccp_get("postern-connection-test").await?;
        // "Object not found" proves that the application id was accepted.
        if status.is_success() || body["ErrorCode"].is_string() && status.as_u16() == 404 {
            return Ok(());
        }
        expect_ok(status, body, "The test request").map(drop)
    }

    pub(super) async fn ccp_fetch(&self, object: &str) -> Result<Resolved> {
        let (status, body) = self.ccp_get(object).await?;
        let body = expect_ok(status, body, "Reading the account")?;
        let mut login = Login::default();
        for (key, value) in body.as_object().into_iter().flatten() {
            let name = if key.eq_ignore_ascii_case("content") { "password" } else { key.as_str() };
            let name = if name.eq_ignore_ascii_case("logondomain") { "domain" } else { name };
            assign(&mut login, name, &text(value));
        }
        if login.password.expose().contains("PRIVATE KEY-----") {
            login.private_key = std::mem::take(&mut login.password);
        }
        require_usable(login, object)
    }
}
