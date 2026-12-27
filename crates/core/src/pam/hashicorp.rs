//! HashiCorp Vault and OpenBao: key/value secrets, version 1 or 2.

use serde_json::{Value, json};

use super::{PamClient, SecretSummary, Token, assign, expect_ok, require_usable, send, text};
use crate::{
    error::{Error, Result},
    model::Login,
    prompt::Prompter,
    session::cert,
    state::Resolved,
};

/// In front of what is no secret to read but a role that signs keys.
const SIGN: &str = "ssh-sign:";

impl PamClient {
    fn vault_request(&self, method: reqwest::Method, url: String, token: &str) -> reqwest::RequestBuilder {
        let mut request = self.http.request(method, url).header("X-Vault-Request", "true");
        if !token.is_empty() {
            request = request.header("X-Vault-Token", token);
        }
        if !self.provider.namespace.is_empty() {
            request = request.header("X-Vault-Namespace", &self.provider.namespace);
        }
        request
    }

    async fn vault_token(&self, prompter: &Prompter) -> Result<String> {
        let mut slot = self.token.lock().await;
        if let Some(token) = slot.as_ref().filter(|t| t.is_valid()) {
            return Ok(token.value.expose().to_owned());
        }
        let base = self.secure_base(&self.provider.url)?;
        let (url, body) = match self.provider.method.as_str() {
            "ldap" | "userpass" => {
                let (user, password, _) = self.sign_in_password(prompter, false).await?;
                let url = format!("{base}/v1/auth/{}/login/{}", self.provider.method, segment(&user)?);
                (url, json!({ "password": password.expose() }))
            }
            "approle" => (
                format!("{base}/v1/auth/approle/login"),
                json!({ "role_id": self.provider.client_id, "secret_id": self.provider.client_secret.expose() }),
            ),
            _ => {
                let token = self.provider.token.expose().to_owned();
                if token.is_empty() {
                    return Err(Error::invalid("Enter a token for this Vault."));
                }
                *slot = Some(Token::new(token.as_str(), None));
                return Ok(token);
            }
        };
        let (status, body) = send(self.vault_request(reqwest::Method::POST, url, "").json(&body)).await?;
        let body = expect_ok(status, body, "Vault sign-in")?;
        let token = text(&body["auth"]["client_token"]);
        if token.is_empty() {
            return Err(Error::Auth("Vault returned no token.".into()));
        }
        let lifetime = body["auth"]["lease_duration"].as_u64().filter(|s| *s > 0);
        *slot = Some(Token::new(token.as_str(), lifetime));
        Ok(token)
    }

    fn mount(&self) -> Result<String> {
        let mount = self.provider.scope.trim_matches('/');
        segments(if mount.is_empty() { "secret" } else { mount })
    }

    /// Lists the folder named by the query. Vault has no search of its own.
    pub(super) async fn vault_search(&self, query: &str, prompter: &Prompter) -> Result<Vec<SecretSummary>> {
        let token = self.vault_token(prompter).await?;
        let base = self.secure_base(&self.provider.url)?;
        let (folder, filter) = query.rsplit_once('/').unwrap_or(("", query));
        let prefix = if folder.is_empty() { String::new() } else { format!("{}/", folder.trim_matches('/')) };
        let mut body = Value::Null;
        for kind in ["metadata/", ""] {
            let url = format!("{base}/v1/{}/{kind}{}?list=true", self.mount()?, segments(&prefix)?);
            let (status, answer) = send(self.vault_request(reqwest::Method::GET, url, &token)).await?;
            self.forget_if_expired(status).await;
            if status.as_u16() == 404 {
                continue;
            }
            body = expect_ok(status, answer, "Listing secrets")?;
            break;
        }
        let keys = body["data"]["keys"].as_array().cloned().unwrap_or_default();
        Ok(keys
            .iter()
            .filter_map(Value::as_str)
            .filter(|key| key.to_lowercase().contains(&filter.to_lowercase()))
            .map(|key| SecretSummary {
                launch: false,
                id: format!("{prefix}{key}"),
                name: key.trim_end_matches('/').to_owned(),
                path: prefix.clone(),
                kind: "KV".into(),
                folder: key.ends_with('/'),
            })
            .collect())
    }

    /// Lets Vault sign a new SSH key. The certificate is good for one user and, as Vault decides, not for long.
    /// `ssh-sign:ssh/admins/anna` is the engine, the role and the user.
    async fn vault_sign(&self, path: &str, prompter: &Prompter) -> Result<Resolved> {
        let parts: Vec<&str> = path.trim_matches('/').rsplitn(3, '/').collect();
        let [user, role, mount] = parts.as_slice() else {
            return Err(Error::invalid("Enter the SSH engine, the role and the user, for example ssh/admins/anna."));
        };
        let token = self.vault_token(prompter).await?;
        let base = self.secure_base(&self.provider.url)?;
        let (_, private, public) = cert::short_lived_key()?;
        let url = format!("{base}/v1/{}/sign/{}", segments(mount)?, segment(role)?);
        let request = json!({ "public_key": public, "valid_principals": user, "cert_type": "user" });
        let (status, body) = send(self.vault_request(reqwest::Method::POST, url, &token).json(&request)).await?;
        self.forget_if_expired(status).await;
        let body = expect_ok(status, body, "Signing the SSH key")?;
        let certificate = text(&body["data"]["signed_key"]);
        cert::parse(&certificate)?;
        let login =
            Login { username: (*user).to_owned(), private_key: private.into(), certificate, ..Login::default() };
        Ok(Resolved { login, lease: None })
    }

    pub(super) async fn vault_fetch(&self, path: &str, prompter: &Prompter) -> Result<Resolved> {
        if let Some(path) = path.strip_prefix(SIGN) {
            return self.vault_sign(path, prompter).await;
        }
        let token = self.vault_token(prompter).await?;
        let base = self.secure_base(&self.provider.url)?;
        let path = segments(path.trim_matches('/'))?;
        let mut last = None;
        for kind in ["data/", ""] {
            let url = format!("{base}/v1/{}/{kind}{path}", self.mount()?);
            let (status, body) = send(self.vault_request(reqwest::Method::GET, url, &token)).await?;
            self.forget_if_expired(status).await;
            if status.as_u16() == 404 {
                last = Some((status, body));
                continue;
            }
            let body = expect_ok(status, body, "Reading the secret")?;
            let fields = if kind.is_empty() { &body["data"] } else { &body["data"]["data"] };
            let mut login = Login::default();
            for (key, value) in fields.as_object().into_iter().flatten() {
                assign(&mut login, key, &text(value));
            }
            return require_usable(login, &path);
        }
        let (status, body) = last.unwrap();
        expect_ok(status, body, "Reading the secret")?;
        Err(Error::NotFound("The secret".into()))
    }
}

/// Percent-encodes one path segment and refuses anything that would leave the path.
fn segment(text: &str) -> Result<String> {
    if text.is_empty() || matches!(text, "." | "..") || text.contains('/') {
        return Err(Error::invalid(format!("{text:?} is not a valid path segment.")));
    }
    Ok(text
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect())
}

fn segments(path: &str) -> Result<String> {
    let folder = path.ends_with('/');
    let parts: Result<Vec<_>> = path.split('/').filter(|p| !p.is_empty()).map(segment).collect();
    let joined = parts?.join("/");
    Ok(if folder && !joined.is_empty() { joined + "/" } else { joined })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_escape_the_mount() {
        assert_eq!(segments("team a/db").unwrap(), "team%20a/db");
        assert_eq!(segments("x?list=true").unwrap(), "x%3Flist%3Dtrue");
        assert!(segments("../sys/seal").is_err());
        assert!(segment("a/b").is_err());
    }
}
