//! 1Password and Bitwarden through their official command-line tools.
//!
//! Session keys travel in environment variables, never in arguments, which other users could list.

use std::process::Stdio;

use serde_json::Value;

use super::{PamClient, SecretSummary, Token, assign, require_usable, text};
use crate::{
    error::{Error, Result},
    model::Login,
    prompt::Prompter,
    state::{Resolved, find_program},
};

async fn run(program: &str, args: &[&str], env: &[(&str, &str)]) -> Result<String> {
    let path = find_program(program).ok_or_else(|| {
        Error::Pam(format!("The {program:?} command-line tool is not installed, or not in a standard location."))
    })?;
    let mut command = tokio::process::Command::new(path);
    command.args(args).envs(env.iter().copied()).stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), command.output())
        .await
        .map_err(|_| Error::Pam(format!("{program:?} did not finish within a minute.")))??;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Pam(format!("{program}: {}", message.trim().chars().take(300).collect::<String>())));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Ids are passed as arguments, so one that looks like an option is refused.
fn check_id(id: &str) -> Result<&str> {
    if id.starts_with('-') || id.chars().any(char::is_control) {
        return Err(Error::invalid("That is not a valid item id."));
    }
    Ok(id)
}

impl PamClient {
    async fn op(&self, args: &[&str]) -> Result<Value> {
        let mut all = args.to_vec();
        all.extend(["--format", "json"]);
        if !self.provider.scope.is_empty() {
            all.extend(["--account", check_id(&self.provider.scope)?]);
        }
        let token = self.provider.token.expose();
        let env: &[(&str, &str)] = if token.is_empty() { &[] } else { &[("OP_SERVICE_ACCOUNT_TOKEN", token)] };
        Ok(serde_json::from_str(&run("op", &all, env).await?)?)
    }

    pub(super) async fn op_search(&self, query: &str) -> Result<Vec<SecretSummary>> {
        let items = self.op(&["item", "list", "--categories", "Login,Server,SSH Key,Password"]).await?;
        let needle = query.to_lowercase();
        Ok(items
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| SecretSummary {
                launch: false,
                id: text(&i["id"]),
                name: text(&i["title"]),
                path: text(&i["vault"]["name"]),
                kind: text(&i["category"]),
                folder: false,
            })
            .filter(|s| s.name.to_lowercase().contains(&needle))
            .take(100)
            .collect())
    }

    pub(super) async fn op_fetch(&self, id: &str) -> Result<Resolved> {
        let item = self.op(&["item", "get", check_id(id)?]).await?;
        let mut login = Login::default();
        for field in item["fields"].as_array().into_iter().flatten() {
            let openssh = text(&field["ssh_formats"]["openssh"]["value"]);
            let value = if openssh.is_empty() { text(&field["value"]) } else { openssh };
            if field["type"] == "OTP" {
                assign(&mut login, "totp", &value);
                continue;
            }
            for name in [text(&field["purpose"]), text(&field["id"]), text(&field["label"])] {
                assign(&mut login, &name, &value);
            }
        }
        require_usable(login, id)
    }

    async fn bw_session(&self, prompter: &Prompter) -> Result<String> {
        if let Some(session) = self.provider.token.some() {
            return Ok(session.to_owned());
        }
        let mut slot = self.token.lock().await;
        if let Some(token) = slot.as_ref() {
            return Ok(token.value.expose().to_owned());
        }
        let mut password = self.provider.password.clone();
        if password.is_empty() {
            let fields = vec![crate::prompt::Field::secret("password", "Bitwarden master password")];
            let title = format!("Unlock {}", self.provider.name);
            let mut answer = prompter.fields(None, &title, "", fields).await?;
            password = answer.remove("password").unwrap_or_default().into();
        }
        let env = [("POSTERN_BW_PASSWORD", password.expose())];
        let session = run("bw", &["unlock", "--passwordenv", "POSTERN_BW_PASSWORD", "--raw"], &env).await?;
        let session = session.trim().to_owned();
        *slot = Some(Token::new(session.as_str(), None));
        Ok(session)
    }

    pub(super) async fn bw_search(&self, query: &str, prompter: &Prompter) -> Result<Vec<SecretSummary>> {
        let session = self.bw_session(prompter).await?;
        let search = format!("--search={query}");
        let raw = run("bw", &["list", "items", &search], &[("BW_SESSION", &session)]).await?;
        let items: Value = serde_json::from_str(&raw)?;
        Ok(items
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["login"].is_object() || i["sshKey"].is_object())
            .take(100)
            .map(|i| SecretSummary {
                launch: false,
                id: text(&i["id"]),
                name: text(&i["name"]),
                path: text(&i["login"]["username"]),
                kind: if i["sshKey"].is_object() { "SSH key" } else { "Login" }.into(),
                folder: false,
            })
            .collect())
    }

    pub(super) async fn bw_fetch(&self, id: &str, prompter: &Prompter) -> Result<Resolved> {
        let session = self.bw_session(prompter).await?;
        let raw = run("bw", &["get", "item", check_id(id)?], &[("BW_SESSION", &session)]).await?;
        let item: Value = serde_json::from_str(&raw)?;
        let mut login = Login::default();
        for key in ["username", "password", "totp"] {
            assign(&mut login, key, &text(&item["login"][key]));
        }
        assign(&mut login, "privatekey", &text(&item["sshKey"]["privateKey"]));
        for field in item["fields"].as_array().into_iter().flatten() {
            assign(&mut login, &text(&field["name"]), &text(&field["value"]));
        }
        require_usable(login, id)
    }
}
