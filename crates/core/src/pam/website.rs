//! Launches from the website of a Secret Server.
//!
//! A click there opens a link with a one-time code that only Delinea's own launcher can redeem. It names the server
//! but not the secret, so we ask the server which secret was launched, or used last. That can be a guess, and any
//! page can open such a link. So nothing is opened from here: a person sees the secret first and says yes.

use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use url::{Url, form_urlencoded};

use super::{PamClient, SecretSummary, delinea::summary, expect_ok, send, text};
use crate::{
    error::{Error, Result},
    model::{Provider, ProviderKind},
    prompt::Prompter,
    state::Core,
};

pub const SCHEME: &str = "sslauncher";

const NEWEST: [(&str, &str); 1] = [("sortBy[0].direction", "Desc")];

#[derive(Debug, Default, PartialEq, Eq)]
struct Link {
    /// Host and port of the server.
    server: Option<(String, Option<u16>)>,
    /// What identifies the launch.
    codes: Vec<String>,
}

fn place(url: &Url) -> Option<(String, Option<u16>)> {
    Some((url.host_str()?.to_lowercase(), url.port_or_known_default()))
}

impl Link {
    /// The format is not documented, so this looks at what the values are and not only at their names.
    fn parse(link: &str) -> Option<Self> {
        let (scheme, rest) = link.trim().split_once(':')?;
        if !scheme.eq_ignore_ascii_case(SCHEME) {
            return None;
        }
        let query = rest.split_once('?').map_or(rest, |(_, query)| query).trim_start_matches('/');
        let mut found = Self::default();
        for (name, value) in form_urlencoded::parse(query.as_bytes()) {
            let is_code = value.len() == 36
                && value
                    .chars()
                    .enumerate()
                    .all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() });
            if is_code {
                found.codes.push(value.to_lowercase());
            } else if found.server.is_none() && (name.eq_ignore_ascii_case("ssurl") || value.starts_with("http")) {
                found.server = Url::parse(&value).ok().as_ref().and_then(place);
            }
        }
        Some(found)
    }
}

/// What the website probably wanted to open.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub provider: String,
    /// The most likely one comes first.
    pub secrets: Vec<SecretSummary>,
    /// The server says that it was the first one.
    pub sure: bool,
    /// The computer that was chosen on the website, if the server knows.
    pub host: String,
}

impl PamClient {
    /// Whether this is the server that a link came from. On the Platform only a sign-in tells its address, so that is
    /// left for when no other one matches.
    async fn is_at(&self, server: &(String, Option<u16>), sign_in: bool, prompter: &Prompter) -> bool {
        let is = |address: &str| Url::parse(address).ok().as_ref().and_then(place).as_ref() == Some(server);
        match self.provider.kind {
            ProviderKind::SecretServer | ProviderKind::DelineaPlatform if !sign_in => is(&self.provider.url),
            ProviderKind::DelineaPlatform => {
                let Ok(token) = self.delinea_token(prompter).await else { return false };
                self.delinea_api(&token).await.is_ok_and(|api| is(&api))
            }
            _ => false,
        }
    }

    /// Who we are for the server: the ID, and the names it may use in lists.
    async fn own_account(&self, prompter: &Prompter) -> Result<(u64, [String; 2])> {
        let token = self.delinea_token(prompter).await?;
        let url = format!("{}/v1/users/current", self.delinea_api(&token).await?);
        let (status, body) = send(self.http.get(url).bearer_auth(&token)).await?;
        let body = expect_ok(status, body, "Reading the user")?;
        Ok((body["id"].as_u64().unwrap_or_default(), [text(&body["userName"]), text(&body["displayName"])]))
    }

    async fn newest(&self, list: &str, by: &str, more: &[(&str, &str)], prompter: &Prompter) -> Result<Vec<Value>> {
        let query = [&NEWEST[..], &[("sortBy[0].name", by)], more].concat();
        self.delinea_list(list, &query, 20, prompter).await
    }

    async fn launched(&self, codes: &[String], prompter: &Prompter) -> Result<Offer> {
        let mut offer =
            Offer { provider: self.provider.id.clone(), secrets: Vec::new(), sure: false, host: String::new() };
        // Two of the lists need rights that not everyone has, and help only when they are there.
        let sessions = self.newest("recorded-sessions", "startDate", &[], prompter).await.unwrap_or_default();
        let launches = self.newest("secrets/launcher-sessions", "startDate", &[], prompter).await.unwrap_or_default();
        let (me, names) = if sessions.is_empty() && launches.is_empty() {
            Default::default()
        } else {
            self.own_account(prompter).await.unwrap_or_default()
        };
        // Whoever may see the recordings of others could be sent a link that another person launched. And a session
        // that has ended is not the one that was launched just now.
        let ours = |s: &&Value| {
            codes.contains(&text(&s["launcherSessionGuid"]).to_lowercase())
                && me > 0
                && s["userId"].as_u64() == Some(me)
                && (s["active"] == true || text(&s["endDate"]).is_empty())
        };
        if let Some(session) = sessions.iter().find(ours)
            && let Some(id) = session["secretId"].as_u64()
        {
            offer.secrets.push(SecretSummary {
                id: id.to_string(),
                name: text(&session["secretName"]),
                launch: true,
                ..SecretSummary::default()
            });
            offer.sure = true;
            offer.host = text(&session["machineName"]);
            return Ok(offer);
        }
        let recent = [("filter.scope", "Recent"), ("filter.includeRestricted", "true")];
        let recent = self.newest("secrets", "lastAccessed", &recent, prompter).await?;
        offer.secrets = recent.iter().map(summary).filter(|s| s.launch).collect();
        // A launch counts for more than a look, as long as it was ours.
        let ours = |l: &&Value| me > 0 && l["active"] == true && names.contains(&text(&l["userName"]));
        if let Some(last) = launches.iter().find(ours)
            && let Some(at) = offer.secrets.iter().position(|s| s.id == text(&last["secretId"]))
        {
            offer.secrets[..=at].rotate_right(1);
        }
        Ok(offer)
    }
}

impl Core {
    /// Finds out what a link from the website of a Secret Server is about. Asks nobody but the servers that are set
    /// up here.
    pub async fn website_link(self: &Arc<Self>, link: &str) -> Result<Offer> {
        if !self.settings().website_launcher.on {
            return Err(Error::invalid(
                "A website wants to open a secret in Postern. You can allow that under PAM and password managers.",
            ));
        }
        let link = Link::parse(link).ok_or_else(|| Error::invalid("This is not a link of a Secret Server."))?;
        let Some(server) = link.server else {
            return Err(Error::invalid("The link does not say which Secret Server it is from."));
        };
        // A shared account did not click on the website, and it could be somebody's bait.
        let personal = |p: &&Provider| p.share.is_none() || p.own_login;
        let providers: Vec<String> =
            self.read(|doc| Ok(doc.providers.iter().filter(personal).map(|p| p.id.clone()).collect()))?;
        for sign_in in [false, true] {
            for id in &providers {
                let client = self.pam_client(id)?;
                if client.is_at(&server, sign_in, &self.prompter).await {
                    return client.launched(&link.codes, &self.prompter).await;
                }
            }
        }
        Err(Error::NotFound(format!("The Secret Server {} among your PAM systems", server.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_name_a_server_and_a_launch() {
        let guid = "0F8FAD5B-D9CB-469F-A165-70867728950E";
        for link in [
            format!(
                "sslauncher:///?ssurl=https%3A%2F%2Fss.example%2FSecretServer%2F&guid={guid}&type=rdp&apiVersion=2"
            ),
            format!("SSLauncher://launch?type=rdp&sessionGuid={guid}&SsUrl=https://SS.example/"),
            format!("sslauncher:ssurl=https%3A%2F%2Fss.example&guid={guid}"),
        ] {
            let found = Link::parse(&link).unwrap();
            assert_eq!(found.server, Some(("ss.example".into(), Some(443))), "{link}");
            assert_eq!(found.codes, [guid.to_lowercase()], "{link}");
        }
        assert_eq!(Link::parse("sslauncher://"), Some(Link::default()));
        assert_eq!(Link::parse("https://ss.example/?guid=1"), None);
    }
}
