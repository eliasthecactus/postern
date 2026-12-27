//! Serves the engine to a normal browser, for UI development and end-to-end tests.
//!
//! It listens on the loopback interface, wants a token on every request, and is never part of a release.

mod guard;

use std::{path::PathBuf, sync::Arc};

use axum::{
    Json, Router,
    extract::{
        Path, Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{any, post},
};
use futures_util::{SinkExt, StreamExt};
use postern_core::{
    Clipboard, Core, OpenRequest, Out,
    args::{self, Parsed},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

#[derive(Clone)]
struct App {
    core: Arc<Core>,
    events: broadcast::Sender<String>,
    token: Arc<str>,
}

#[derive(Deserialize)]
struct Auth {
    token: String,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let env = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_owned());
    // Whoever has the token can run commands here. `npm run bridge` and Playwright make up a new one every time.
    let token = env("POSTERN_TOKEN", "");
    assert!(token.len() >= 32, "POSTERN_TOKEN is missing. Start this with `npm run bridge`.");
    let dir = PathBuf::from(env("POSTERN_DIR", "target/devbridge"));
    std::fs::create_dir_all(&dir).expect("the data directory can be created");
    let (events, _) = broadcast::channel(256);
    let sender = events.clone();
    let core = Core::new(
        dir,
        Arc::new(move |event, payload| {
            let _ = sender.send(json!({ "event": event, "payload": payload }).to_string());
        }),
        // Tests must not touch what the developer has copied.
        Clipboard::in_memory(),
    );
    let ticking = core.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            ticking.tick();
        }
    });
    let app = App { core, events, token: token.into() };
    let router = Router::new()
        .route("/rpc/{method}", post(rpc))
        .route("/events", any(events_socket))
        .route("/session", any(session_socket))
        .layer(axum::middleware::from_fn(guard::only_local))
        .with_state(app);
    let address = format!("127.0.0.1:{}", env("POSTERN_PORT", "14210"));
    let listener = tokio::net::TcpListener::bind(&address).await.expect("the port is free");
    println!("bridge on {address}");
    axum::serve(listener, router).await.expect("the server runs");
}

async fn rpc(
    State(app): State<App>,
    Query(auth): Query<Auth>,
    Path(method): Path<String>,
    Json(params): Json<Value>,
) -> Response {
    if *auth.token != *app.token {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if method == "dev.website" {
        let _ = app.core.update_settings(|s| s.website_launcher.on = params["on"] == true);
        return Json(Value::Null).into_response();
    }
    // What a second start of the app hands to the first one.
    if method == "dev.invoke" {
        let given = params["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned));
        return match args::parse(given, std::path::Path::new("/")) {
            Ok(Parsed::Do(invocation)) => {
                app.core.invoke(invocation);
                Json(Value::Null).into_response()
            }
            other => (StatusCode::BAD_REQUEST, Json(json!({ "message": format!("{other:?}") }))).into_response(),
        };
    }
    match app.core.call(&method, params).await {
        Ok(value) => Json(value).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!(e))).into_response(),
    }
}

async fn events_socket(State(app): State<App>, Query(auth): Query<Auth>, upgrade: WebSocketUpgrade) -> Response {
    if *auth.token != *app.token {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    upgrade.on_upgrade(async move |mut socket| {
        let mut events = app.events.subscribe();
        while let Ok(event) = events.recv().await {
            if socket.send(Message::text(event)).await.is_err() {
                return;
            }
        }
    })
}

async fn session_socket(State(app): State<App>, Query(auth): Query<Auth>, upgrade: WebSocketUpgrade) -> Response {
    if *auth.token != *app.token {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    upgrade.on_upgrade(async move |socket| serve_session(app.core, socket).await)
}

/// First message: the open request. Then text is an event and binary is session data.
async fn serve_session(core: Arc<Core>, socket: WebSocket) {
    let (mut to_view, mut from_view) = socket.split();
    let Some(Ok(Message::Text(request))) = from_view.next().await else { return };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let opened = serde_json::from_str::<OpenRequest>(&request)
        .map_err(postern_core::Error::from)
        .and_then(|request| core.open_session(request, Arc::new(move |out| drop(tx.send(out)))));
    let session = match opened {
        Ok(session) => session,
        Err(e) => {
            let _ = to_view.send(Message::text(json!({ "type": "error", "error": e }).to_string())).await;
            return;
        }
    };
    let id = session.id.clone();
    let _ = to_view.send(Message::text(json!({ "type": "opened", "id": id }).to_string())).await;
    drop(session);
    let writer = tokio::spawn(async move {
        while let Some(out) = rx.recv().await {
            let message = match out {
                Out::Bytes(bytes) => Message::binary(bytes),
                Out::Event(event) => Message::text(event.to_string()),
            };
            if to_view.send(message).await.is_err() {
                return;
            }
        }
        let _ = to_view.close().await;
    });
    while let Some(Ok(message)) = from_view.next().await {
        if let Message::Binary(bytes) = message {
            let _ = core.send_bytes(&id, bytes.to_vec()).await;
        }
    }
    core.close_session(&id);
    writer.abort();
}
