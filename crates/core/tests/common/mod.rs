#![allow(dead_code, reason = "each test binary uses a part of this")]

pub mod team;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use postern_core::{Clipboard, Core, OpenRequest, Out, Session};
use serde_json::{Value, json};

/// Answers a prompt the way a person would. `None` closes the dialog.
pub type Answer = Arc<dyn Fn(&Value) -> Value + Send + Sync>;

pub struct Rig {
    pub core: Arc<Core>,
    pub prompts: Arc<Mutex<Vec<Value>>>,
    pub events: Arc<Mutex<Vec<(String, Value)>>>,
    dir: tempfile::TempDir,
}

/// Trusts every new host key, and fills fields by label from the given pairs.
pub fn answers(pairs: &[(&str, &str)]) -> Answer {
    let known: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    Arc::new(move |prompt| match prompt["type"].as_str() {
        Some("identity") => json!({ "decision": "always" }),
        Some("confirm") => json!(true),
        Some("choice") => prompt["choices"][0]["value"].clone(),
        _ => {
            let mut out = json!({});
            for field in prompt["fields"].as_array().unwrap() {
                let label = field["label"].as_str().unwrap();
                match known.get(label) {
                    Some(value) => out[field["name"].as_str().unwrap()] = value.clone().into(),
                    None if field["optional"] == true => {}
                    None => return Value::Null,
                }
            }
            out
        }
    })
}

impl Rig {
    pub async fn new(answer: Answer) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let slot: Arc<Mutex<Option<Arc<Core>>>> = Arc::default();
        let prompts: Arc<Mutex<Vec<Value>>> = Arc::default();
        let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let (inner, seen, all) = (slot.clone(), prompts.clone(), events.clone());
        let emit = Arc::new(move |name: &str, value: Value| {
            all.lock().unwrap().push((name.to_owned(), value.clone()));
            if name == "prompt" {
                seen.lock().unwrap().push(value["prompt"].clone());
                let core = inner.lock().unwrap().clone().unwrap();
                let reply = json!({ "id": value["id"], "answer": answer(&value["prompt"]) });
                tokio::spawn(async move { core.call("prompt.reply", reply).await.unwrap() });
            }
        });
        let core = Core::new(dir.path().to_owned(), emit, Clipboard::in_memory());
        *slot.lock().unwrap() = Some(core.clone());
        let rig = Self { core, prompts, events, dir };
        rig.call("vault.create", json!({ "path": null, "name": "Test", "password": "a long test password" })).await;
        rig
    }

    /// Where the engine keeps its settings.
    pub fn dir(&self) -> &std::path::Path {
        self.dir.path()
    }

    pub async fn call(&self, method: &str, params: Value) -> Value {
        self.core.call(method, params).await.unwrap_or_else(|e| panic!("{method}: {e}"))
    }

    /// Waits for a transfer and returns its last report.
    pub async fn finished(&self, id: &Value) -> Value {
        for _ in 0..1000 {
            let events = self.events.lock().unwrap().clone();
            let last = events.iter().rev().find(|(n, e)| n == "transfer" && &e["id"] == id).map(|(_, e)| e.clone());
            drop(events);
            if let Some(event) = last.filter(|e| e["state"] != "running") {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the transfer did not finish");
    }

    pub async fn save(&self, collection: &str, item: Value) -> String {
        self.call("item.save", json!({ "collection": collection, "item": item })).await.as_str().unwrap().to_owned()
    }

    pub fn open(&self, request: Value) -> View {
        let state: Arc<Mutex<Seen>> = Arc::default();
        let (sink_state, core) = (state.clone(), self.core.clone());
        let id: Arc<Mutex<Option<String>>> = Arc::default();
        let sink_id = id.clone();
        let session = self
            .core
            .open_session(
                serde_json::from_value::<OpenRequest>(request).unwrap(),
                Arc::new(move |out| {
                    let mut seen = sink_state.lock().unwrap();
                    match out {
                        Out::Bytes(bytes) => {
                            // Acknowledge at once, as a view that draws instantly would.
                            if let Some(id) = sink_id.lock().unwrap().as_ref()
                                && let Ok(session) = core.session(id)
                            {
                                session.flow.ack(bytes.len());
                            }
                            seen.bytes.extend(&bytes);
                            seen.frames.push(bytes);
                        }
                        Out::Event(event) => seen.events.push(event),
                    }
                }),
            )
            .unwrap();
        *id.lock().unwrap() = Some(session.id.clone());
        View { session, state }
    }
}

#[derive(Default)]
pub struct Seen {
    pub bytes: Vec<u8>,
    pub frames: Vec<Vec<u8>>,
    pub events: Vec<Value>,
}

pub struct View {
    pub session: Arc<Session>,
    pub state: Arc<Mutex<Seen>>,
}

impl View {
    pub fn id(&self) -> &str {
        &self.session.id
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.state.lock().unwrap().bytes).into_owned()
    }

    pub async fn until(&self, what: &str, check: impl Fn(&Seen) -> bool) {
        let started = Instant::now();
        while !check(&self.state.lock().unwrap()) {
            if started.elapsed() > Duration::from_secs(20) {
                let events = self.state.lock().unwrap().events.clone();
                panic!("waited for {what}. Events: {events:?}. Output: {:?}", self.text());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub async fn until_text(&self, text: &str) {
        self.until(text, |s| String::from_utf8_lossy(&s.bytes).contains(text)).await;
    }

    /// Waits for the session to connect and fails with its message if it does not.
    /// Returns the name of the account that is shown.
    pub async fn connected(&self) -> String {
        self.until("a state", |s| s.events.iter().any(|e| e["type"] == "status" && e["state"] != "connecting")).await;
        let events = self.state.lock().unwrap().events.clone();
        let connected = events.iter().find(|e| e["state"] == "connected").unwrap_or_else(|| panic!("{events:?}"));
        connected["username"].as_str().unwrap_or_default().to_owned()
    }

    /// Waits for the end and returns the last status event.
    pub async fn ended(&self) -> Value {
        let over = |e: &Value| e["state"] == "closed" || e["state"] == "failed";
        self.until("the end", |s| s.events.iter().any(over)).await;
        self.state.lock().unwrap().events.iter().rev().find(|e| over(e)).unwrap().clone()
    }

    pub async fn type_text(&self, text: &str) {
        self.session.send(postern_core::Input::Bytes(text.as_bytes().to_vec())).await.unwrap();
    }
}
