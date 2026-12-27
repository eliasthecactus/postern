//! Delinea Secret Server, on its own or behind the Delinea Platform.

use serde_json::{Value, json};

use super::{Lease, PamClient, SecretSummary, Token, assign, expect_ok, reason, require_usable, send, text};
use crate::{
    error::{Error, Result},
    model::{Login, ProviderKind},
    prompt::{Field, Prompter},
    state::Resolved,
};

impl PamClient {
    fn is_platform(&self) -> bool {
        self.provider.kind == ProviderKind::DelineaPlatform
    }

    async fn delinea_token(&self, prompter: &Prompter) -> Result<String> {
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
        let (username, password, otp) = self.sign_in_password(prompter, self.provider.ask_otp).await?;
        let mut form = vec![("grant_type", "password"), ("username", &username), ("password", password.expose())];
        if !self.provider.domain.is_empty() {
            form.push(("domain", &self.provider.domain));
        }
        let mut request = self.http.post(&url).form(&form);
        if !otp.is_empty() {
            request = request.header("OTP", otp.trim());
        }
        let (status, body) = send(request).await?;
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

    /// `{secret server}/api/v1`. On the Platform the address comes from the vault broker.
    async fn delinea_api(&self, token: &str) -> Result<String> {
        if !self.is_platform() {
            return Ok(format!("{}/api/v1", self.secure_base(&self.provider.url)?));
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
        Ok(format!("{}/api/v1", slot.as_ref().unwrap()))
    }

    pub(super) async fn delinea_search(&self, query: &str, prompter: &Prompter) -> Result<Vec<SecretSummary>> {
        let token = self.delinea_token(prompter).await?;
        let api = self.delinea_api(&token).await?;
        let request = self.http.get(format!("{api}/secrets")).bearer_auth(&token).query(&[
            ("filter.searchText", query),
            ("filter.includeRestricted", "true"),
            ("take", "50"),
            ("skip", "0"),
        ]);
        let (status, body) = send(request).await?;
        self.forget_if_expired(status).await;
        let body = expect_ok(status, body, "Search")?;
        let records = body["records"].as_array().cloned().unwrap_or_default();
        Ok(records
            .iter()
            .map(|r| SecretSummary {
                id: text(&r["id"]),
                name: text(&r["name"]),
                path: text(&r["folderPath"]),
                kind: text(&r["secretTemplateName"]),
                folder: false,
            })
            .collect())
    }

    pub(super) async fn delinea_fetch(
        &self,
        id: &str,
        prompter: &Prompter,
        session: Option<&str>,
    ) -> Result<Resolved> {
        // The id becomes part of the path, so only the numeric form is accepted.
        let id: u64 = id.trim().parse().map_err(|_| Error::invalid("Secret Server ids are numbers."))?;
        let token = self.delinea_token(prompter).await?;
        let secret_url = format!("{}/secrets/{id}", self.delinea_api(&token).await?);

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

        let mut login = Login::default();
        for item in body["items"].as_array().into_iter().flatten() {
            let slug = text(&item["slug"]);
            let is_file = item["isFile"] == true || item["fileAttachmentId"].as_u64().is_some();
            let value = if is_file && slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !slug.is_empty() {
                self.delinea_file(&secret_url, &slug, restricted.as_ref(), &token).await?
            } else {
                text(&item["itemValue"])
            };
            assign(&mut login, &slug, &value);
            assign(&mut login, &text(&item["fieldName"]), &value);
        }
        let mut resolved = require_usable(login, &id.to_string())?;
        if ["checkOutEnabled", "checkoutEnabled", "checkedOut"].iter().any(|k| body[k] == true) {
            resolved.lease = Some(Lease { provider_id: self.provider.id.clone(), secret_id: id.to_string() });
        }
        Ok(resolved)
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

    pub(super) async fn delinea_check_in(&self, lease: &Lease) -> Result<()> {
        let token = self.token.lock().await.as_ref().map(|t| t.value.clone());
        let Some(token) = token else { return Ok(()) };
        let api = self.delinea_api(token.expose()).await?;
        let url = format!("{api}/secrets/{}/check-in", lease.secret_id);
        let (status, body) = send(self.http.post(url).bearer_auth(token.expose()).json(&json!({}))).await?;
        expect_ok(status, body, "Check-in").map(drop)
    }

    pub(super) async fn forget_if_expired(&self, status: reqwest::StatusCode) {
        if status == reqwest::StatusCode::UNAUTHORIZED {
            *self.token.lock().await = None;
        }
    }
}
