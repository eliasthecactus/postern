//! Snippets: filling in their placeholders, and running one on many servers at once.

use std::{collections::HashMap, sync::Arc, time::Duration};

use futures_util::{StreamExt, stream};
use russh::ChannelMsg;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    error::{Error, Result},
    launch::is_name,
    model::*,
    state::Core,
};

/// So many servers are asked at the same time.
const AT_ONCE: usize = 8;
/// More output than that is for a file on the server.
const OUTPUT_LIMIT: usize = 512 * 1024;
const MAX_SERVERS: usize = 1000;

/// Puts the values of a connection in place of `{host}`, `{port}`, `{username}`, `{domain}` and `{name}`, and what
/// was typed in place of `{ask:Something}`. Everything else in braces is left alone, since shells have uses for them.
pub(crate) fn fill(body: &str, node: &Node, user: (&str, &str), answers: &HashMap<String, String>) -> Result<String> {
    let (username, domain) = user;
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find('{') {
        // `${host}` is a variable of the shell.
        let variable = rest[..at].ends_with('$');
        let inner = &rest[at + 1..];
        let end = inner.find(['}', '{', '\n']).filter(|end| inner[*end..].starts_with('}'));
        let Some(end) = end.filter(|_| !variable) else {
            out.push_str(&rest[..=at]);
            rest = inner;
            continue;
        };
        let word = &inner[..end];
        let port = node.port_or_default().to_string();
        let value = match word {
            "host" => Some(node.host.as_str()),
            "port" => Some(port.as_str()),
            "username" => Some(username),
            "domain" => Some(domain),
            "name" => Some(node.name.as_str()),
            _ => None,
        };
        // A shell will read this, and in a shared vault others choose the names.
        if value.is_some_and(|v| !is_name(v) || v.starts_with('-')) {
            return Err(Error::Invalid(format!(
                "{{{word}}} would become {:?}. A shell could read that as commands, so it was not filled in.",
                value.unwrap_or_default()
            )));
        }
        let typed = word.strip_prefix("ask:").map(|label| answers.get(label.trim()));
        let value = match (value, typed) {
            (Some(value), _) => Some(value),
            (_, Some(Some(typed))) => Some(typed.as_str()),
            (_, Some(None)) => return Err(Error::Invalid(format!("Enter something for {}.", word[4..].trim()))),
            _ => None,
        };
        out.push_str(&rest[..at]);
        match value {
            Some(value) => out.push_str(value),
            None => out.push_str(&rest[at..=at + 1 + end]),
        }
        rest = &inner[end + 1..];
    }
    Ok(out + rest)
}

#[derive(Default)]
struct Answer {
    output: Vec<u8>,
    cut: bool,
    status: Option<u32>,
    signal: bool,
}

impl Core {
    /// The domain in the login that is stored for a connection, if there is one.
    pub(crate) fn domain_of(&self, node: &Node) -> String {
        match self.effective_auth(node) {
            Ok(Auth::Inline { login }) => login.domain,
            Ok(Auth::Saved { credential_id }) => match self.credential_login(&credential_id) {
                Ok(CredentialSource::Login { login }) => login.domain,
                Ok(CredentialSource::Pam { secret }) => secret.domain,
                Err(_) => String::new(),
            },
            Ok(Auth::Pam { secret }) => secret.domain,
            _ => String::new(),
        }
    }

    /// Runs a command on many servers and reports each one as a `run` event.
    pub fn run_on_many(
        self: &Arc<Self>,
        ids: Vec<String>,
        body: String,
        answers: HashMap<String, String>,
        seconds: u64,
    ) -> Result<String> {
        if body.trim().is_empty() {
            return Err(Error::invalid("Enter a command."));
        }
        if ids.len() > MAX_SERVERS {
            return Err(Error::Invalid(format!("Choose at most {MAX_SERVERS} servers.")));
        }
        let nodes = ids.iter().map(|id| self.node(id)).collect::<Result<Vec<_>>>()?;
        if let Some(other) = nodes.iter().find(|n| !matches!(n.protocol, Protocol::Ssh | Protocol::Sftp)) {
            return Err(Error::Invalid(format!("{} is not an SSH connection.", other.name)));
        }
        let run = new_id();
        let stop = CancellationToken::new();
        self.transfers.lock().unwrap().insert(run.clone(), stop.clone());
        let (core, id) = (self.clone(), run.clone());
        let limit = Duration::from_secs(seconds.clamp(1, 86_400));
        tokio::spawn(async move {
            let (body, answers) = (Arc::new(body), Arc::new(answers));
            let work = nodes.into_iter().map(|node| {
                let (core, stop, id) = (core.clone(), stop.clone(), id.clone());
                let (body, answers) = (body.clone(), answers.clone());
                async move {
                    let report = |state: &str, more: Value| {
                        let mut event = json!({ "id": id, "nodeId": node.id, "state": state });
                        event.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
                        (core.emit)("run", event);
                    };
                    report("running", json!({}));
                    let mut answer = Answer::default();
                    let result = tokio::select! {
                        biased;
                        () = stop.cancelled() => Err(Error::Cancelled),
                        () = tokio::time::sleep(limit) => {
                            Err(Error::Protocol(format!("Stopped after {} seconds.", limit.as_secs())))
                        }
                        result = core.run_on(&node, &body, &answers, &mut answer) => result,
                    };
                    let output = String::from_utf8_lossy(&answer.output);
                    let more = json!({ "output": output, "cut": answer.cut, "status": answer.status });
                    match result {
                        Ok(()) if answer.status == Some(0) => report("done", more),
                        Ok(()) => {
                            let mut more = more;
                            more["message"] = match answer.status {
                                Some(status) => format!("Ended with status {status}."),
                                None if answer.signal => "It was ended by a signal.".into(),
                                None => "The server did not say how it ended.".to_owned(),
                            }
                            .into();
                            report("failed", more);
                        }
                        Err(e) => {
                            let mut more = more;
                            more["message"] = e.to_string().into();
                            report(if matches!(e, Error::Cancelled) { "cancelled" } else { "failed" }, more);
                        }
                    }
                }
            });
            stream::iter(work).buffer_unordered(AT_ONCE).collect::<Vec<()>>().await;
            core.transfers.lock().unwrap().remove(&id);
            (core.emit)("run", json!({ "id": id, "state": "over" }));
        });
        Ok(run)
    }

    async fn run_on(
        self: &Arc<Self>,
        node: &Node,
        body: &str,
        answers: &HashMap<String, String>,
        answer: &mut Answer,
    ) -> Result<()> {
        let conn = self.ssh_connect(node, None, 0).await?;
        // Signing in can take a while, and the vault may be locked by now.
        if !self.is_unlocked() {
            return Err(Error::Locked);
        }
        let command = fill(body, node, (&conn.username, &self.domain_of(node)), answers)?;
        let mut channel = conn.open_channel().await?;
        channel.exec(true, command).await?;
        // Nobody can answer a question here, so a program that reads its input gets the end of it at once.
        channel.eof().await?;
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    let room = OUTPUT_LIMIT.saturating_sub(answer.output.len());
                    answer.cut |= data.len() > room;
                    answer.output.extend_from_slice(&data[..data.len().min(room)]);
                }
                ChannelMsg::ExitStatus { exit_status } => answer.status = Some(exit_status),
                ChannelMsg::ExitSignal { .. } => answer.signal = true,
                ChannelMsg::Failure => {
                    return Err(Error::Protocol("The server does not run single commands for this account.".into()));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(body: &str) -> Result<String> {
        let node = Node { name: "Web 1".into(), host: "web.lan".into(), port: Some(2222), ..Node::default() };
        fill(body, &node, ("anna", ""), &[("Service".to_owned(), "nginx; date".to_owned())].into())
    }

    #[test]
    fn only_known_placeholders_are_filled() {
        assert_eq!(filled("ping {host} {port} {username} '{name}'").unwrap(), "ping web.lan 2222 anna 'Web 1'");
        assert_eq!(filled("systemctl restart {ask:Service}").unwrap(), "systemctl restart nginx; date");
        assert!(filled("x {ask:Other}").unwrap_err().to_string().contains("Other"));
        for same in ["echo ${host}", "awk '{print $1}'", "{{.Names}}", "{", "a { b }", "{ho\nst}", "${x}{", "{Host}"] {
            assert_eq!(filled(same).unwrap(), same);
        }
        assert_eq!(filled("{{host}}").unwrap(), "{web.lan}");
    }

    #[test]
    fn a_name_is_no_command() {
        let node = Node { name: "x; reboot".into(), ..Node::default() };
        assert!(fill("echo {name}", &node, ("", ""), &HashMap::new()).is_err());
        assert!(fill("echo {username}", &node, ("$(id)", ""), &HashMap::new()).is_err());
        assert!(fill("echo hi", &node, ("", ""), &HashMap::new()).is_ok());
    }
}
