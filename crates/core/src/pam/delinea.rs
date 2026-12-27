//! Delinea Secret Server, on its own or behind the Delinea Platform.

use std::sync::Arc;

use serde_json::{Value, json};

use super::{
    Lease, PamClient, SecretSummary, Token, assign, expect_ok,
    launcher::{Opened, number},
    reason, require_usable, send, text,
};
use crate::{
    error::{Error, Result},
    model::ProviderKind,
    prompt::{Field, Prompter},
    state::Resolved,
};

/// How many records to ask for at once.
const PAGE: usize = 500;

pub(super) fn summary(record: &Value) -> SecretSummary {
    SecretSummary {
        id: text(&record["id"]),
        name: text(&record["name"]),
        path: text(&record["folderPath"]),
        kind: text(&record["secretTemplateName"]),
        folder: false,
        launch: record["hasLauncher"] != false,
    }
}

impl PamClient {
    fn is_platform(&self) -> bool {
        self.provider.kind == ProviderKind::DelineaPlatform
    }

    pub(super) async fn delinea_token(&self, prompter: &Prompter) -> Result<String> {
        self.delinea_sign_in(Some(prompter)).await
    }

    /// Without a prompter, only what needs nobody at the keyboard.
    async fn delinea_sign_in(&self, prompter: Option<&Prompter>) -> Result<String> {
        let mut slot = self.token.lock().await;
        if let Some(token) = slot.as_ref().filter(|t| t.is_valid()) {
            return Ok(token.value.expose().to_owned());
        }
        let base = self.secure_base(&self.provider.url)?;
        if self.is_platform() {
            let form = [
                ("grant_type", "client_credentials"),
                ("scope", "xpmheadless"),
                ("client_id", self.provider.client_id.as_str()),
                ("client_secret", self.provider.client_secret.expose()),
            ];
            let url = format!("{base}/identity/api/oauth2/token/xpmplatform");
            let (status, body) = send(self.http.post(url).form(&form)).await?;
            self.signed_in(status);
            let body = expect_ok(status, body, "Platform sign-in")?;
            return Self::keep_token(&mut slot, &body);
        }
        let url = format!("{base}/oauth2/token");
        if let Some(refresh) = slot.as_ref().and_then(|t| t.refresh.some()) {
            let form = [("grant_type", "refresh_token"), ("refresh_token", refresh)];
            let (status, body) = send(self.http.post(&url).form(&form)).await?;
            if status.is_success() {
                return Self::keep_token(&mut slot, &body);
            }
        }
        if self.provider.method == "token" {
            let token = self.provider.token.expose().to_owned();
            if token.is_empty() {
                return Err(Error::invalid("Enter an API token for this Secret Server."));
            }
            *slot = Some(Token::new(token.as_str(), None));
            return Ok(token);
        }
        let (username, password, otp) = match prompter {
            Some(prompter) => self.sign_in_password(prompter, self.provider.ask_otp).await?,
            None if self.can_sign_in() => {
                (self.provider.username.clone(), self.provider.password.clone(), String::new())
            }
            None => return Err(Error::Auth(format!("The sign-in to {} has ended.", self.provider.name))),
        };
        let mut form = vec![("grant_type", "password"), ("username", &username), ("password", password.expose())];
        if !self.provider.domain.is_empty() {
            form.push(("domain", &self.provider.domain));
        }
        let mut request = self.http.post(&url).form(&form);
        if !otp.is_empty() {
            request = request.header("OTP", otp.trim());
        }
        let (status, body) = send(request).await?;
        self.signed_in(status);
        let body = expect_ok(status, body, "Secret Server sign-in")?;
        Self::keep_token(&mut slot, &body)
    }

    fn keep_token(slot: &mut Option<Token>, body: &Value) -> Result<String> {
        let value = text(&body["access_token"]);
        if value.is_empty() {
            return Err(Error::Auth(format!("Sign-in failed: {}", reason(reqwest::StatusCode::OK, body))));
        }
        let mut token = Token::new(value.as_str(), body["expires_in"].as_u64());
        token.refresh = text(&body["refresh_token"]).into();
        *slot = Some(token);
        Ok(value)
    }

    /// `{secret server}/api`. On the Platform the address comes from the vault broker.
    pub(super) async fn delinea_api(&self, token: &str) -> Result<String> {
        if !self.is_platform() {
            return Ok(format!("{}/api", self.secure_base(&self.provider.url)?));
        }
        let mut slot = self.base.lock().await;
        if slot.is_none() {
            let found = if self.provider.scope.is_empty() {
                let url = format!("{}/vaultbroker/api/vaults", self.secure_base(&self.provider.url)?);
                let (status, body) = send(self.http.get(url).bearer_auth(token)).await?;
                let body = expect_ok(status, body, "Looking up the vault")?;
                let vaults = body["vaults"].as_array().cloned().unwrap_or_default();
                let active = || vaults.iter().filter(|v| v["isActive"].as_bool().unwrap_or(true));
                let vault = active().find(|v| v["isDefault"] == true).or_else(|| active().next());
                let url = vault.map(|v| text(&v["connection"]["url"])).filter(|u| !u.is_empty());
                url.ok_or_else(|| Error::Pam("The platform lists no active vault.".into()))?
            } else {
                self.provider.scope.clone()
            };
            *slot = Some(self.secure_base(&found)?);
        }
        Ok(format!("{}/api", slot.as_ref().unwrap()))
    }

    /// The records of a list, in the newer form of it where the server has one.
    pub(super) async fn delinea_list(
        &self,
        name: &str,
        query: &[(&str, &str)],
        most: usize,
        prompter: &Prompter,
    ) -> Result<Vec<Value>> {
        let token = self.delinea_token(prompter).await?;
        let api = self.delinea_api(&token).await?;
        let mut version = if matches!(name, "secrets" | "launchers/secret") { "v2" } else { "v1" };
        let mut found = Vec::new();
        loop {
            let (skip, take) = (found.len().to_string(), (most - found.len()).min(PAGE).to_string());
            let request = self.http.get(format!("{api}/{version}/{name}")).bearer_auth(&token).query(query);
            let (status, body) = send(request.query(&[("skip", &skip), ("take", &take)])).await?;
            if version == "v2" && matches!(status.as_u16(), 404 | 405) {
                version = "v1";
                continue;
            }
            self.forget_if_expired(status).await;
            let mut body = expect_ok(status, body, "Reading the list")?;
            self.signed_in(status);
            let records = match body["records"].take() {
                Value::Array(records) => records,
                _ => Vec::new(),
            };
            let more = !records.is_empty() && body["hasNext"] == true;
            found.extend(records);
            if !more || found.len() >= most {
                return Ok(found);
            }
        }
    }

    pub(super) async fn delinea_search(&self, query: &str, prompter: &Prompter) -> Result<Vec<SecretSummary>> {
        let query = [("filter.searchText", query), ("filter.includeRestricted", "true")];
        Ok(self.delinea_list("secrets", &query, 50, prompter).await?.iter().map(summary).collect())
    }

    pub(super) async fn delinea_fetch(
        self: &Arc<Self>,
        id: &str,
        prompter: &Prompter,
        session: Option<&str>,
    ) -> Result<Resolved> {
        let id = number(id)?;
        let opened = self.opened(id, prompter, session).await?;
        if opened.hidden && opened.login.password.is_empty() && opened.login.private_key.is_empty() {
            return Err(Error::Pam(format!(
                "Secret Server does not hand out the password of “{}”. Connect through its proxy instead.",
                opened.name
            )));
        }
        let mut resolved = require_usable(opened.login, &id.to_string())?;
        resolved.lease = opened.lease;
        Ok(resolved)
    }

    pub(super) async fn delinea_read(
        self: &Arc<Self>,
        id: u64,
        prompter: &Prompter,
        session: Option<&str>,
    ) -> Result<Opened> {
        let token = self.delinea_token(prompter).await?;
        let secret_url = format!("{}/v1/secrets/{id}", self.delinea_api(&token).await?);

        let (mut status, mut body) = send(self.http.get(&secret_url).bearer_auth(&token)).await?;
        self.forget_if_expired(status).await;
        let mut restricted = None;
        // Secrets that need a comment, a ticket, a check-out or a double lock refuse the plain read.
        if matches!(status.as_u16(), 400 | 403) {
            let why = reason(status, &body);
            let answer = prompter
                .fields(
                    session,
                    &format!("{} asks for a reason", self.provider.name),
                    &why,
                    vec![
                        Field::text("comment", "Reason", ""),
                        Field::text("ticketNumber", "Ticket number", "").optional(),
                        Field::secret("doubleLockPassword", "DoubleLock password").optional(),
                    ],
                )
                .await?;
            let mut args = json!({});
            for (key, value) in answer {
                if !value.is_empty() {
                    args[key] = value.into();
                }
            }
            let request = self.http.post(format!("{secret_url}/restricted")).bearer_auth(&token).json(&args);
            (status, body) = send(request).await?;
            restricted = Some(args);
        }
        let body = expect_ok(status, body, "Reading the secret")?;

        let mut opened = Opened::new(&body);
        opened.comment = restricted.as_ref().map(|args| text(&args["comment"])).unwrap_or_default();
        if ["checkOutEnabled", "checkoutEnabled", "checkedOut"].iter().any(|k| body[k] == true) {
            opened.lease = Some(Lease::new(self, &id.to_string()));
        }
        for item in body["items"].as_array().into_iter().flatten() {
            let (slug, name) = (text(&item["slug"]), text(&item["fieldName"]));
            let is_file = item["isFile"] == true || item["fileAttachmentId"].as_u64().is_some();
            let value = if is_file && slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !slug.is_empty() {
                self.delinea_file(&secret_url, &slug, restricted.as_ref(), &token).await?
            } else {
                text(&item["itemValue"])
            };
            // What stands in for something that the user may not see.
            if value.starts_with("*** Not Valid For Display") {
                opened.hidden = true;
                continue;
            }
            for field in [&slug, &name] {
                assign(&mut opened.login, field, &value);
                opened.note(field, &value);
            }
        }
        Ok(opened)
    }

    async fn delinea_file(&self, url: &str, slug: &str, restricted: Option<&Value>, token: &str) -> Result<String> {
        let request = match restricted {
            Some(args) => self.http.post(format!("{url}/restricted/fields/{slug}")).json(args),
            None => self.http.get(format!("{url}/fields/{slug}")),
        };
        let response = request.bearer_auth(token).send().await?;
        // An empty attachment slot answers with an error. The other fields are still useful.
        if !response.status().is_success() {
            return Ok(String::new());
        }
        let raw = response.text().await?;
        Ok(serde_json::from_str::<String>(&raw).unwrap_or(raw))
    }

    pub(super) async fn delinea_check_in(&self, secret_id: &str) -> Result<()> {
        // A session can last longer than the sign-in that it began with.
        for last in [false, true] {
            let token = self.delinea_sign_in(None).await?;
            let url = format!("{}/v1/secrets/{secret_id}/check-in", self.delinea_api(&token).await?);
            let (status, body) = send(self.http.post(url).bearer_auth(&token).json(&json!({}))).await?;
            if status != reqwest::StatusCode::UNAUTHORIZED || last {
                return expect_ok(status, body, "Check-in").map(drop);
            }
            // Keeps what renews it.
            if let Some(token) = self.token.lock().await.as_mut() {
                token.expires = Some(std::time::Instant::now());
            }
        }
        Ok(())
    }

    pub(super) async fn forget_if_expired(&self, status: reqwest::StatusCode) {
        if status == reqwest::StatusCode::UNAUTHORIZED {
            *self.token.lock().await = None;
            // A password can bring a new one, but this is the only one there is.
            if self.provider.method == "token" && !self.is_platform() {
                self.signed_in(status);
            }
        }
    }
}
