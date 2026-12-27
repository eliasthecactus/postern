//! Questions the engine has to ask a person: host keys, passwords, one-time codes, reasons.

use std::{collections::HashMap, sync::Mutex, time::Duration};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::{
    error::{Error, Result},
    events::Emit,
    model::new_id,
};

const TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    pub label: String,
    pub secret: bool,
    pub value: String,
    pub optional: bool,
    /// The only answers there are. Empty when anything can be typed.
    pub options: Vec<String>,
}

impl Field {
    pub fn text(name: &str, label: &str, value: &str) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            secret: false,
            value: value.into(),
            optional: false,
            options: vec![],
        }
    }
    pub fn secret(name: &str, label: &str) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            secret: true,
            value: String::new(),
            optional: false,
            options: vec![],
        }
    }
    pub fn one_of(mut self, options: impl IntoIterator<Item = String>) -> Self {
        self.options = options.into_iter().collect();
        self
    }
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Choice {
    pub value: &'static str,
    pub label: &'static str,
}

impl Choice {
    pub fn new(value: &'static str, label: &'static str) -> Self {
        Self { value, label }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Prompt {
    Fields {
        title: String,
        message: String,
        fields: Vec<Field>,
    },
    /// A yes or no question about something that will run, or where a login will go.
    Confirm {
        title: String,
        message: String,
        detail: String,
        /// The text of the button that says yes.
        confirm: String,
    },
    /// Several ways to go on.
    Choice {
        title: String,
        message: String,
        detail: String,
        choices: Vec<Choice>,
    },
    /// First contact with a server, or a known server that shows a different key.
    Identity {
        scheme: String,
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        /// Fingerprints pinned earlier. Not empty means the identity changed.
        known: Vec<String>,
        detail: String,
    },
}

pub struct Prompter {
    emit: Emit,
    waiting: Mutex<HashMap<String, oneshot::Sender<Option<Value>>>>,
}

impl Prompter {
    pub fn new(emit: Emit) -> Self {
        Self { emit, waiting: Mutex::default() }
    }

    /// Shows the prompt and waits. Closing it, or five minutes of silence, is a cancellation.
    pub async fn ask(&self, session: Option<&str>, prompt: Prompt) -> Result<Value> {
        let id = new_id();
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id.clone(), tx);
        let guard = Withdraw { prompter: self, id: &id };
        (self.emit)("prompt", json!({ "id": id, "sessionId": session, "prompt": prompt }));
        let answer = tokio::time::timeout(TIMEOUT, rx).await;
        drop(guard);
        match answer {
            Ok(Ok(Some(value))) => Ok(value),
            _ => Err(Error::Cancelled),
        }
    }

    pub async fn fields(
        &self,
        session: Option<&str>,
        title: &str,
        message: &str,
        fields: Vec<Field>,
    ) -> Result<HashMap<String, String>> {
        let prompt = Prompt::Fields { title: title.into(), message: message.into(), fields };
        Ok(serde_json::from_value(self.ask(session, prompt).await?)?)
    }

    pub fn reply(&self, id: &str, answer: Option<Value>) {
        if let Some(tx) = self.waiting.lock().unwrap().remove(id) {
            let _ = tx.send(answer);
        }
    }

    pub fn cancel_all(&self) {
        self.waiting.lock().unwrap().clear();
    }
}

/// Takes the dialog down when the connection that asked goes away.
struct Withdraw<'a> {
    prompter: &'a Prompter,
    id: &'a str,
}

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        self.prompter.waiting.lock().unwrap().remove(self.id);
        (self.prompter.emit)("prompt-closed", json!({ "id": self.id }));
    }
}
