//! The server behind shared vaults. It speaks WebSocket with JSON messages, see `postern-share`.

mod store;
pub mod tls;

use std::{
    convert::Infallible,
    io,
    path::Path,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::Duration,
};

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{Request, Response, StatusCode, body::Bytes, header, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use postern_share::{Ask, Call, Code, Entered, FEW, PROTOCOL, Refusal, Say, Standing, crypto, roster::Role};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpListener,
    sync::{Semaphore, watch},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role as Side, protocol::WebSocketConfig},
};

use store::{Denied, Space, Store};
use tls::Tls;

const MAX_CONNECTIONS: usize = 2000;
/// Large enough for the largest entry and for a new key for everyone.
const MAX_MESSAGE: usize = 2 * 1024 * 1024;
/// How much someone may send before they have said who they are.
const MAX_BEFORE: usize = 64 * 1024;
/// Whoever has not said who they are by then is sent away.
const PATIENCE: Duration = Duration::from_secs(15);
const PING: Duration = Duration::from_secs(25);
const SILENCE: Duration = Duration::from_secs(80);
const MAX_FAILURES: u32 = 5;
/// How far the clock of an app may be off, in seconds.
const CLOCK: i64 = 600;

pub struct Server {
    store: Store,
    key: String,
    run: String,
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// Creates an empty file that only we can read, or takes the rights of others away from an existing one.
fn private(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        options.open(path)?.set_permissions(std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    options.open(path).map(drop)
}

/// Creates a folder for us alone. One that is there already keeps the rights that somebody gave it.
fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

fn refusal<T>(code: Code, message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal { code, message: message.into() })
}

impl From<Denied> for Refusal {
    fn from(denied: Denied) -> Self {
        match denied {
            Denied::Outdated(message) => Refusal { code: Code::Outdated, message: message.into() },
            Denied::Refused(message) => Refusal { code: Code::Refused, message },
            Denied::Broken(e) => broken(&e),
        }
    }
}

fn broken(e: &anyhow::Error) -> Refusal {
    tracing::error!("{e:#}");
    Refusal { code: Code::Internal, message: "The server has a problem. Its log says more.".into() }
}

impl Server {
    pub fn open(data: &Path) -> Result<Arc<Self>> {
        let store = Store::open(data)?;
        let key = store.server_key()?;
        Ok(Arc::new(Self { store, key, run: crypto::encode(crypto::random::<9>()) }))
    }

    /// Needed to create shared vaults.
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn overview(&self) -> Result<Vec<String>> {
        self.store.overview()
    }

    pub fn backup(&self, to: &Path) -> Result<()> {
        self.store.backup(to)
    }

    pub async fn run(self: Arc<Self>, listener: TcpListener, tls: Option<Arc<Tls>>) {
        let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        loop {
            let place = places.clone().acquire_owned().await.expect("the semaphore stays open");
            let (stream, _) = match listener.accept().await {
                Ok(new) => new,
                Err(e) => {
                    // Usually too many open files. Trying again at once would only burn time.
                    tracing::warn!("a connection could not be accepted: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            };
            let _ = stream.set_nodelay(true);
            let (server, tls) = (self.clone(), tls.clone());
            tokio::spawn(async move {
                let _place = place;
                match tls {
                    None => server.serve(stream).await,
                    Some(tls) => {
                        let Ok(acceptor) = tls.acceptor() else { return };
                        if let Ok(Ok(stream)) = tokio::time::timeout(PATIENCE, acceptor.accept(stream)).await {
                            server.serve(stream).await;
                        }
                    }
                }
            });
        }
    }

    async fn serve(self: Arc<Self>, stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static) {
        // The connection counts until the end of the WebSocket session that it may become.
        let (done, mut open) = watch::channel(());
        let service = service_fn(move |request| {
            let (server, done) = (self.clone(), done.clone());
            async move { Ok::<_, Infallible>(server.answer(request, done)) }
        });
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(PATIENCE)
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades();
        // Ends with the upgrade, or when a visitor without one has had enough time.
        let _ = tokio::time::timeout(PATIENCE * 2, connection).await;
        while open.changed().await.is_ok() {}
    }

    fn answer(
        self: Arc<Self>,
        mut request: Request<hyper::body::Incoming>,
        done: watch::Sender<()>,
    ) -> Response<Full<Bytes>> {
        let text = |status: StatusCode, text: &'static str| {
            let mut response = Response::new(Full::new(Bytes::from_static(text.as_bytes())));
            *response.status_mut() = status;
            response
        };
        let path = request.uri().path();
        if path.ends_with("/health") {
            return text(StatusCode::OK, "ok\n");
        }
        if !path.ends_with("/v1") {
            return text(
                StatusCode::OK,
                "This is a Postern server. Enter its address in the app, under Settings and Shared vaults.\n",
            );
        }
        let headers = request.headers();
        // Only browsers send an origin, and no web page has any business here.
        if headers.contains_key(header::ORIGIN) {
            return text(StatusCode::FORBIDDEN, "Not for web pages.\n");
        }
        let upgrade = headers.get(header::UPGRADE).is_some_and(|u| u.as_bytes().eq_ignore_ascii_case(b"websocket"));
        let Some(key) = headers.get(header::SEC_WEBSOCKET_KEY).filter(|_| upgrade) else {
            return text(StatusCode::UPGRADE_REQUIRED, "This address is for the app.\n");
        };
        let accept = derive_accept_key(key.as_bytes());
        let upgraded = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let _done = done;
            let Ok(stream) = upgraded.await else { return };
            let config =
                WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
            let config = config.read_buffer_size(16 * 1024);
            let stream = Gate { stream: TokioIo::new(stream), left: Some(MAX_BEFORE) };
            let socket = WebSocketStream::from_raw_socket(stream, Side::Server, Some(config)).await;
            Session { server: self, nonce: crypto::encode(crypto::random::<24>()), who: None, failures: 0 }
                .talk(socket)
                .await;
        });
        let mut response = text(StatusCode::SWITCHING_PROTOCOLS, "");
        let headers = response.headers_mut();
        headers.insert(header::CONNECTION, header::HeaderValue::from_static("Upgrade"));
        headers.insert(header::UPGRADE, header::HeaderValue::from_static("websocket"));
        headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept.parse().expect("base64 is a valid header"));
        response
    }
}

/// Lets only so much through until we know who is there.
struct Gate<S> {
    stream: S,
    left: Option<usize>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Gate<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.stream).poll_read(cx, buf))?;
        let read = buf.filled().len() - before;
        if let Some(left) = &mut self.left {
            *left = left.checked_sub(read).ok_or(io::ErrorKind::InvalidData)?;
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Gate<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

struct Session {
    server: Arc<Server>,
    /// Signed by whoever enters, so a recorded signature is worth nothing on another connection.
    nonce: String,
    who: Option<(Arc<Space>, String)>,
    failures: u32,
}

impl Session {
    async fn talk<S: AsyncRead + AsyncWrite + Unpin>(mut self, mut socket: WebSocketStream<Gate<S>>) {
        let write = |say: &Say| Message::text(serde_json::to_string(say).expect("an answer is plain data"));
        let hello =
            Say::Hello { protocol: PROTOCOL, version: env!("CARGO_PKG_VERSION").into(), nonce: self.nonce.clone() };
        if socket.send(write(&hello)).await.is_err() {
            return;
        }
        let mut news: Option<watch::Receiver<u64>> = None;
        let mut ping = tokio::time::interval(PING);
        let deadline = tokio::time::sleep(PATIENCE);
        tokio::pin!(deadline);
        let mut heard = tokio::time::Instant::now();
        loop {
            let out = tokio::select! {
                message = socket.next() => {
                    heard = tokio::time::Instant::now();
                    match message {
                        Some(Ok(Message::Text(text))) => {
                            let Ok(call) = serde_json::from_str::<Call>(&text) else { break };
                            let before = self.who.as_ref().map(|(space, _)| space.id.clone());
                            let result = tokio::task::block_in_place(|| self.handle(call.ask));
                            if let Some((space, _)) = self.who.as_ref().filter(|(s, _)| Some(&s.id) != before.as_ref()) {
                                news = Some(space.news.subscribe());
                                socket.get_mut().left = None;
                            }
                            match result {
                                Ok(ok) => Say::Answer { n: call.n, ok },
                                Err(error) => {
                                    self.failures += u32::from(self.who.is_none());
                                    Say::Refusal { n: call.n, error }
                                }
                            }
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        _ => break,
                    }
                }
                () = async { match &mut news {
                    Some(news) => if news.changed().await.is_err() { std::future::pending().await },
                    None => std::future::pending().await,
                } } => Say::News { news: true },
                _ = ping.tick() => {
                    if heard.elapsed() > SILENCE || socket.send(Message::Ping(Bytes::new())).await.is_err() {
                        break;
                    }
                    continue;
                }
                () = &mut deadline, if self.who.is_none() => break,
            };
            // A reader who does not read must not hold on to a place forever.
            let sent = tokio::time::timeout(SILENCE, socket.send(write(&out))).await;
            if !matches!(sent, Ok(Ok(()))) || self.failures >= MAX_FAILURES {
                break;
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), socket.close(None)).await;
    }

    /// Looked up for every question, because rights can end while someone is connected.
    fn standing(space: &Space, id: &str) -> Option<Standing> {
        let state = space.state.lock().unwrap();
        let roster = &state.roster;
        if roster.member(id).is_some() && !roster.closed {
            Some(Standing::Member)
        } else if roster.members.contains_key(id) {
            Some(Standing::Former)
        } else if !roster.closed && roster.invites.get(id).is_some_and(|i| i.is_open(now())) {
            Some(Standing::Invited)
        } else {
            let mut asked = state.requests.iter().filter(|r| r.person.id == id);
            let open = |invite: &str| roster.invites.get(invite).is_some_and(|i| i.is_open(now()));
            asked.any(|r| open(&r.invite)).then_some(Standing::Waiting)
        }
    }

    fn handle(&mut self, ask: Ask) -> Result<Value, Refusal> {
        let store = &self.server.store;
        match ask {
            Ask::Create { space, server_key, first } => {
                if !bool::from(server_key.trim().as_bytes().ct_eq(self.server.key.as_bytes())) {
                    return refusal(Code::Refused, "This is not the key of the server.");
                }
                store.create(&space, &first)?;
                tracing::info!("shared vault {space} was created");
                return Ok(Value::Null);
            }
            Ask::Enter { space, id, sig } => {
                if crypto::verify(&id, &sig, "enter", &[&self.nonce, &space, &id]).is_err() {
                    return refusal(Code::Refused, "The signature is wrong.");
                }
                let unknown = "This server does not know the shared vault, or you are not a member of it.";
                let Some(found) = store.space(&space).map_err(|e| broken(&e))? else {
                    return refusal(Code::Unknown, unknown);
                };
                let Some(standing) = Self::standing(&found, &id) else { return refusal(Code::Unknown, unknown) };
                let (next, head) = {
                    let state = found.state.lock().unwrap();
                    (state.roster.next, state.roster.head.clone())
                };
                self.who = Some((found, id));
                return Ok(json!(Entered { standing, run: self.server.run.clone(), next, head }));
            }
            _ => {}
        }
        let Some((space, me)) = &self.who else { return refusal(Code::Refused, "Say first who you are.") };
        let standing = Self::standing(space, me);
        let member = standing == Some(Standing::Member);
        let role = space.state.lock().unwrap().roster.role(me).filter(|_| member);
        let not_allowed = || refusal(Code::Refused, "You are not allowed to do this.");
        match ask {
            Ask::Create { .. } | Ask::Enter { .. } => unreachable!(),
            Ask::Log { from } => {
                let last = match standing {
                    Some(Standing::Member | Standing::Invited) => u64::from(u32::MAX),
                    Some(Standing::Former) => space.state.lock().unwrap().last_for(me),
                    _ => return not_allowed(),
                };
                let entries = store.log(space, from.min(last + 1), last).map_err(|e| broken(&e))?;
                Ok(json!(entries))
            }
            Ask::Append { entry } => {
                let parsed: postern_share::Entry = match serde_json::from_str(&entry.body) {
                    Ok(parsed) => parsed,
                    Err(_) => return refusal(Code::Refused, "This entry is malformed."),
                };
                // Owners may bring back entries of others that got lost with a restored backup. The signature
                // and the place in the chain say whether an entry is genuine.
                let owner = role == Some(Role::Owner);
                if !matches!(standing, Some(Standing::Member | Standing::Invited)) || (parsed.by != *me && !owner) {
                    return not_allowed();
                }
                // The time decides whether an invite is still open, so it must not be made up.
                if (parsed.at - now()).abs() > CLOCK && !owner {
                    return refusal(Code::Refused, "The clock of this computer or of the server is wrong.");
                }
                store.append(space, &entry)?;
                Ok(Value::Null)
            }
            Ask::Items { after } => {
                if !member {
                    return not_allowed();
                }
                let (items, seq, more) = store.items(space, after).map_err(|e| broken(&e))?;
                Ok(json!(postern_share::Items { items, seq, more }))
            }
            Ask::Get { ids } => {
                if !member || ids.len() > FEW {
                    return not_allowed();
                }
                let items = store.get(space, &ids).map_err(|e| broken(&e))?;
                Ok(json!(postern_share::Items { items, seq: 0, more: false }))
            }
            Ask::Put { item } => {
                if role < Some(Role::Editor) || item.by != *me {
                    return not_allowed();
                }
                if item.verify(&space.id).is_err() {
                    return refusal(Code::Refused, "The signature is wrong.");
                }
                Ok(json!({ "seq": store.put(space, &item)? }))
            }
            Ask::Request { request } => {
                let asks = space.state.lock().unwrap().roster.invites.get(me).is_some_and(|i| i.approval);
                if standing != Some(Standing::Invited) || !asks || request.invite != *me {
                    return not_allowed();
                }
                if request.verify(&space.id).is_err() {
                    return refusal(Code::Refused, "The signature is wrong.");
                }
                store.request(space, request)?;
                Ok(Value::Null)
            }
            Ask::Requests {} | Ask::Refuse { .. } if role != Some(Role::Owner) => not_allowed(),
            Ask::Requests {} => Ok(json!(space.state.lock().unwrap().requests)),
            Ask::Refuse { id } => {
                store.refuse(space, &id).map_err(|e| broken(&e))?;
                Ok(Value::Null)
            }
        }
    }
}
