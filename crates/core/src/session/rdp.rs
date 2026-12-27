//! RDP through the IronRDP client engine.
//!
//! Frames go to the view as binary messages: a 12-byte little-endian header
//! `[kind, 0, x, y, width, height]` (kind as one byte, the rest as u16) followed by RGBA pixels.
//! Kind 1 is a screen region, kind 2 a pointer image whose hotspot takes the place of x and y.

pub mod clip;
pub mod devices;

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use ironrdp_client::{
    config::{ClipboardType, ConfigBuilder, Destination, TransportKind, VmConnectMode},
    output_channel::output_channel,
    rdp::{AutoReconnectDecision, RdpClient, RdpInputEvent, RdpInputSender, RdpOutputEvent},
};
use ironrdp_input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;

use self::clip::ClipboardShare;
use super::{Input, Session};
use crate::{
    error::{Error, Result},
    model::{KnownHost, Login, Node, Protocol},
    net::tls,
    pam::Proxied,
    platform::cli,
    prompt::Field,
    state::Core,
};

const FRAME: u8 = 1;
const POINTER: u8 = 2;

/// Compact input events from the canvas.
#[derive(Debug, Deserialize)]
#[serde(tag = "k", rename_all = "lowercase")]
enum ViewInput {
    Move {
        x: u16,
        y: u16,
    },
    Button {
        b: usize,
        d: bool,
    },
    Wheel {
        v: bool,
        n: i16,
    },
    Key {
        c: u16,
        d: bool,
    },
    /// A character without a key on the server's layout.
    Char {
        c: char,
    },
    /// The view lost focus: let go of everything that is held.
    Release,
    Sync {
        scroll: bool,
        num: bool,
        caps: bool,
    },
    Resize {
        w: u16,
        h: u16,
        scale: u32,
    },
    /// The local clipboard may have changed.
    Clipboard,
}

fn even(size: u16) -> u16 {
    size.clamp(200, 8192) & !1
}

pub(super) async fn run(core: &Arc<Core>, session: &Arc<Session>, mut rx: mpsc::Receiver<Input>) -> Result<()> {
    session.progress("Connecting");
    let mut screen = None;
    let (node, mut resolved, behind) = if session.node.protocol == Protocol::Hyperv {
        let console = cli::console(core, session).await?;
        screen = Some(Screen { vm: console.vm, enhanced: console.enhanced, own: console.login.is_none() });
        (console.node, console.login.unwrap_or_default(), None)
    } else {
        match core.through_proxy(&session.node, Some(&session.id)).await? {
            Some(Proxied { node, resolved, user }) => (node, resolved, Some(user)),
            None => (session.node.clone(), core.resolve_login(&session.node, Some(&session.id)).await?, None),
        }
    };
    if screen.as_ref().is_none_or(|s| !s.own) {
        complete_login(core, session, &mut resolved.login).await?;
    }
    let user = behind.unwrap_or_else(|| resolved.login.username.clone());
    let bridge = core.loopback_bridge(session, &node).await?;
    // Certificates accepted for this session only, next to the pinned ones.
    let accepted: Arc<Mutex<HashSet<String>>> = Arc::default();
    loop {
        let refused: Refused = Arc::default();
        let who = (&node, &resolved.login, user.as_str());
        let ended = connect(core, session, who, screen.as_ref(), bridge, &accepted, &refused, &mut rx).await;
        let Some((endpoint, fingerprint, why)) = refused.lock().unwrap().take() else { return ended };
        // The handshake stopped before any credential was sent. Ask, then start over.
        let (host, port) = split_endpoint(&endpoint, node.port_or_default());
        let seen = KnownHost {
            scheme: "rdp".into(),
            host,
            port,
            algorithm: "X.509".into(),
            fingerprint: fingerprint.clone(),
            ..KnownHost::default()
        };
        core.verify_identity(seen, Some(&session.id), &why).await?;
        accepted.lock().unwrap().insert(fingerprint);
    }
}

/// The screen of a machine on Hyper-V.
struct Screen {
    vm: String,
    enhanced: bool,
    /// Windows signs in to its own Hyper-V as the person at the keyboard.
    own: bool,
}

type Refused = Arc<Mutex<Option<(String, String, String)>>>;

fn split_endpoint(endpoint: &str, default_port: u16) -> (String, u16) {
    match endpoint.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') || host.starts_with('[') => {
            (crate::net::bare(host).to_owned(), port.parse().unwrap_or(default_port))
        }
        _ => (endpoint.to_owned(), default_port),
    }
}

async fn complete_login(core: &Core, session: &Session, login: &mut Login) -> Result<()> {
    // "DOMAIN\user" is split, "user@domain" goes to the server as it is.
    if let Some((domain, user)) = login.username.clone().split_once('\\') {
        login.domain = domain.to_owned();
        login.username = user.to_owned();
    }
    if !login.username.is_empty() && !login.password.is_empty() {
        return Ok(());
    }
    let mut fields = vec![Field::text("username", "User name", &login.username)];
    fields.push(Field::text("domain", "Domain", &login.domain).optional());
    fields.push(Field::secret("password", "Password").optional());
    let title = format!("Sign in to {}", session.node.name);
    let mut answer = core.prompter.fields(Some(&session.id), &title, "", fields).await?;
    login.username = answer.remove("username").unwrap_or_default();
    login.domain = answer.remove("domain").unwrap_or_default();
    login.password = answer.remove("password").unwrap_or_default().into();
    Ok(())
}

#[allow(clippy::too_many_arguments, reason = "all of it is needed again for the second try")]
async fn connect(
    core: &Arc<Core>,
    session: &Arc<Session>,
    (node, login, user): (&Node, &Login, &str),
    screen: Option<&Screen>,
    bridge: Option<u16>,
    accepted: &Arc<Mutex<HashSet<String>>>,
    refused: &Refused,
    rx: &mut mpsc::Receiver<Input>,
) -> Result<()> {
    let options = &node.rdp;
    let request = &session.request;
    let (width, height, scale) = if options.dynamic_size && request.width > 0 && request.height > 0 {
        (request.width, request.height, request.scale)
    } else {
        (options.width, options.height, options.scale)
    };
    let bad = |e: anyhow::Error| Error::invalid(format!("These RDP settings do not work: {e}"));

    let pinned: HashSet<String> = core.read(|doc| {
        Ok(doc
            .known_hosts
            .iter()
            .filter(|k| k.scheme == "rdp")
            .map(|k| format!("{}|{}", k.host, k.fingerprint))
            .collect())
    })?;
    let (check_accepted, check_refused, default_port) = (accepted.clone(), refused.clone(), node.port_or_default());
    // Called only for certificates the operating system does not already trust.
    let check = Arc::new(move |der: &[u8], endpoint: &str, why: &str| {
        let fingerprint = tls::fingerprint(der);
        let host = split_endpoint(endpoint, default_port).0.to_lowercase();
        if pinned.contains(&format!("{host}|{fingerprint}")) || check_accepted.lock().unwrap().contains(&fingerprint) {
            return true;
        }
        *check_refused.lock().unwrap() = Some((endpoint.to_owned(), fingerprint, tls::explain(why).to_owned()));
        false
    });

    let mut builder = ConfigBuilder::new()
        .with_destination(Destination::from_parts(crate::net::bare(&node.host), node.port_or_default()))
        .with_username(&login.username)
        .with_password(login.password.expose())
        .with_client_build(26100)
        .with_client_name("Postern")
        .with_client_dir("C:\\Windows\\System32\\mstscax.dll")
        .with_platform(platform())
        .with_desktop_width(even(width))
        .with_desktop_height(even(height))
        .with_desktop_scale_factor(scale.clamp(100, 500))
        // The old generic compression, not that of the graphics. IronRDP cannot read a compressed message while
        // the server restarts the desktop after a resize, which is when xrdp sends some.
        .with_compression(false)
        .with_credssp(options.nla)
        .with_tls(true)
        .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
        .with_certificate_validation_callback(check)
        .with_server_pointer(true)
        .with_pointer_software_rendering(false)
        .with_autologon(true)
        .with_administrative_session(options.admin_session)
        .with_keyboard_layout(options.keyboard_layout)
        // Not `Stub`, which would take the place of our own.
        .with_clipboard(if options.clipboard { ClipboardType::Enable } else { ClipboardType::Disable })
        .with_connection_timeout(Duration::from_secs(60))
        .with_tcp_connect_attempt_timeout(Duration::from_secs(15));
    #[cfg(feature = "sound")]
    {
        builder = builder.with_sound(options.sound).with_audio_capture(options.microphone);
    }
    let (devices, problems) = devices::prepare(options);
    for message in problems {
        session.event(json!({ "type": "notice", "message": message }));
    }
    builder = builder
        .with_rdpdr(devices.is_some())
        .with_ports(false)
        .with_printers(devices.as_ref().is_some_and(|d| d.printers));
    #[cfg(windows)]
    {
        builder = builder.with_smartcard(devices.as_ref().is_some_and(|d| d.smart_card));
    }
    if !login.domain.is_empty() {
        builder = builder.with_domain(&login.domain);
    }
    if let Some(screen) = screen {
        let mode = if screen.enhanced { VmConnectMode::Enhanced } else { VmConnectMode::Basic };
        builder = builder.with_vmconnect_mode(&screen.vm, mode).with_credssp(true).with_administrative_session(false);
        #[cfg(windows)]
        {
            builder = builder.with_vmconnect_current_user(screen.own);
        }
    }
    if let Some(port) = bridge {
        builder = builder.with_initial_tcp_destination(Destination::from_parts("127.0.0.1", port));
    }
    let gateway = options.gateway.host.trim();
    if !gateway.is_empty() {
        let endpoint = if gateway.contains(':') { gateway.to_owned() } else { format!("{gateway}:443") };
        let other = if options.gateway.credential_id.is_empty() {
            None
        } else {
            let credential_id = options.gateway.credential_id.clone();
            core.check_reach(
                session.node.share.as_deref(),
                &crate::model::Auth::Saved { credential_id: credential_id.clone() },
            )?;
            Some(core.resolve_credential(&credential_id, Some(&session.id)).await?.login)
        };
        let via = other.as_ref().unwrap_or(login);
        let user =
            if via.domain.is_empty() { via.username.clone() } else { format!("{}\\{}", via.domain, via.username) };
        builder = builder
            .with_transport(TransportKind::Gateway { endpoint, prefer_direct: options.gateway.prefer_direct })
            .with_gateway_username(user)
            .with_gateway_password(via.password.expose());
    }

    let (tx, mut events) = output_channel(64);
    let config = builder.build().map_err(bad)?;
    let mut client = RdpClient::new(config, tx).with_auto_reconnect(5).with_desktop_updates();
    let input = client.input_sender();
    let clipboard = options.clipboard.then(|| {
        let (sender, view) = (input.clone(), Arc::downgrade(session));
        let send = Box::new(move |message| {
            let _ = sender.send_clipboard(message);
        });
        let report = Box::new(move |event| {
            if let Some(session) = view.upgrade() {
                session.event(event);
            }
        });
        ClipboardShare::new(core.clipboard.clone(), options.clipboard_files, send, report)
    });
    if let Some(clipboard) = &clipboard {
        client = client.with_cliprdr_backend_factory(Box::new(clip::Factory(clipboard.clone())));
    }
    session.clipboard.lock().unwrap().clone_from(&clipboard);
    if let Some(devices) = devices {
        client = client.with_rdpdr_backend_factory(devices.factory);
    }
    // The client future is not `Send`, so it gets a thread with a small runtime of its own.
    let thread =
        std::thread::Builder::new().name("rdp".into()).spawn(
            move || match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime.block_on(client.run()),
                Err(e) => tracing::error!("no runtime for RDP: {e}"),
            },
        );
    thread.map_err(|e| Error::Internal(e.to_string()))?;
    let _close = CloseOnDrop(input.clone());

    let mut keys = Database::new();
    let mut failure = None;
    loop {
        tokio::select! {
            message = rx.recv() => match message {
                Some(Input::Json(value)) => {
                    let events = value.as_array().cloned().unwrap_or_else(|| vec![value]);
                    for event in events {
                        if let Ok(event) = serde_json::from_value::<ViewInput>(event) {
                            handle_input(event, &mut keys, &input, options.dynamic_size, clipboard.as_ref());
                        }
                    }
                }
                Some(_) => {}
                None => return Ok(()),
            },
            event = async { session.flow.ready().await; events.recv().await } => match event {
                Some(event) => {
                    if let Some(end) = handle_output(core, session, user, event, &mut failure) {
                        return end;
                    }
                }
                None => return failure.map_or(Ok(()), Err),
            },
        }
    }
}

fn platform() -> MajorPlatformType {
    if cfg!(windows) {
        MajorPlatformType::WINDOWS
    } else if cfg!(target_os = "macos") {
        MajorPlatformType::MACINTOSH
    } else {
        MajorPlatformType::UNIX
    }
}

struct CloseOnDrop(RdpInputSender);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.request_close();
    }
}

fn handle_output(
    core: &Arc<Core>,
    session: &Session,
    user: &str,
    event: RdpOutputEvent,
    failure: &mut Option<Error>,
) -> Option<Result<()>> {
    match event {
        RdpOutputEvent::Connected => session.connected(core, user),
        RdpOutputEvent::DesktopSize(size) => {
            session.event(json!({ "type": "size", "width": size.width, "height": size.height }));
        }
        RdpOutputEvent::DesktopUpdate(update) => {
            let (pixels, width, height, region) = update.into_parts();
            let (w, h) = (region.right - region.left + 1, region.bottom - region.top + 1);
            if region.left == 0 && region.top == 0 && w == width.get() && h == height.get() {
                session.event(json!({ "type": "size", "width": w, "height": h }));
            }
            session.frame(frame(FRAME, region.left, region.top, w, h, &pixels));
        }
        RdpOutputEvent::Image { buffer, width, height } => {
            let (w, h) = (width.get(), height.get());
            session.event(json!({ "type": "size", "width": w, "height": h }));
            session.frame(frame(FRAME, 0, 0, w, h, &buffer));
        }
        RdpOutputEvent::PointerDefault => session.event(json!({ "type": "pointer", "style": "default" })),
        RdpOutputEvent::PointerHidden => session.event(json!({ "type": "pointer", "style": "none" })),
        RdpOutputEvent::PointerBitmap(p) => {
            let mut out = header(POINTER, p.hotspot_x, p.hotspot_y, p.width, p.height);
            out.extend_from_slice(&p.bitmap_data);
            session.frame(out);
        }
        RdpOutputEvent::AutoReconnecting { attempt, maximum_attempts, response, .. } => {
            session.progress(&format!("Reconnecting, attempt {attempt} of {maximum_attempts}"));
            let _ = response.send(AutoReconnectDecision::Continue);
        }
        RdpOutputEvent::AutoReconnected => {
            session.event(json!({ "type": "status", "state": "connected", "username": user }));
        }
        RdpOutputEvent::ServerRedirected { target } => {
            session.event(json!({ "type": "notice", "message": format!("Redirected to {target}") }));
        }
        RdpOutputEvent::ConnectionFailure(e) => {
            *failure = Some(explain(&e));
        }
        RdpOutputEvent::Terminated(result) => {
            return Some(match (failure.take(), result) {
                (Some(e), _) => Err(e),
                (None, Ok(_)) => Ok(()),
                (None, Err(e)) => Err(Error::Network(format!("The RDP session ended: {}", chain(&e)))),
            });
        }
        _ => {}
    }
    None
}

fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        let inner_text = inner.to_string();
        if !text.contains(&inner_text) {
            text = format!("{text}: {inner_text}");
        }
        source = inner.source();
    }
    text
}

fn explain(error: &dyn std::error::Error) -> Error {
    let text = chain(error);
    let lower = text.to_lowercase();
    if ["logon", "credssp", "access denied", "accessdenied", "status_", "sspi", "ntlm"]
        .iter()
        .any(|w| lower.contains(w))
    {
        return Error::Auth(format!("The RDP server refused the sign-in: {text}"));
    }
    Error::Network(format!("The RDP connection failed: {text}"))
}

fn header(kind: u8, x: u16, y: u16, w: u16, h: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + usize::from(w) * usize::from(h) * 4);
    out.extend([kind, 0]);
    for value in [x, y, w, h, 0] {
        out.extend(value.to_le_bytes());
    }
    out
}

/// Turns `0x00RRGGBB` words into opaque RGBA bytes.
fn frame(kind: u8, x: u16, y: u16, w: u16, h: u16, pixels: &[u32]) -> Vec<u8> {
    let mut out = header(kind, x, y, w, h);
    for pixel in pixels {
        let [_, r, g, b] = pixel.to_be_bytes();
        out.extend([r, g, b, 0xff]);
    }
    out
}

fn handle_input(
    event: ViewInput,
    keys: &mut Database,
    input: &RdpInputSender,
    resizable: bool,
    clipboard: Option<&Arc<ClipboardShare>>,
) {
    let operation = match event {
        ViewInput::Move { x, y } => Operation::MouseMove(MousePosition { x, y }),
        ViewInput::Button { b, d } => match MouseButton::from_idx(b) {
            Some(button) if d => Operation::MouseButtonPressed(button),
            Some(button) => Operation::MouseButtonReleased(button),
            None => return,
        },
        ViewInput::Wheel { v, n } => Operation::WheelRotations(WheelRotations { is_vertical: v, rotation_units: n }),
        ViewInput::Key { c, d } => {
            let code = Scancode::from_u16(c);
            if d { Operation::KeyPressed(code) } else { Operation::KeyReleased(code) }
        }
        ViewInput::Char { c } => {
            let events = keys.apply([Operation::UnicodeKeyPressed(c), Operation::UnicodeKeyReleased(c)]);
            let _ = input.try_send(RdpInputEvent::FastPath(events));
            return;
        }
        ViewInput::Release => {
            let _ = input.try_send(RdpInputEvent::FastPath(keys.release_all()));
            return;
        }
        ViewInput::Sync { scroll, num, caps } => {
            let event = ironrdp_input::synchronize_event(scroll, num, caps, false);
            let _ = input.try_send(RdpInputEvent::FastPath(smallvec::smallvec![event]));
            return;
        }
        ViewInput::Resize { w, h, scale } => {
            if resizable {
                let _ = input.try_send(RdpInputEvent::Resize {
                    width: even(w),
                    height: even(h),
                    scale_factor: scale.clamp(100, 500),
                    physical_size: None,
                });
            }
            return;
        }
        ViewInput::Clipboard => {
            // A large picture or a folder with many files takes a moment.
            if let Some(clipboard) = clipboard.cloned() {
                std::thread::spawn(move || clipboard.turn());
            }
            return;
        }
    };
    let events = keys.apply([operation]);
    if !events.is_empty() {
        let _ = input.try_send(RdpInputEvent::FastPath(events));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_become_opaque_rgba() {
        let out = frame(FRAME, 1, 2, 1, 1, &[0x0011_2233]);
        assert_eq!(out, [1, 0, 1, 0, 2, 0, 1, 0, 1, 0, 0, 0, 0x11, 0x22, 0x33, 0xff]);
    }

    #[test]
    fn endpoints_split_with_and_without_ports() {
        assert_eq!(split_endpoint("srv.lan:3390", 3389), ("srv.lan".into(), 3390));
        assert_eq!(split_endpoint("srv.lan", 3389), ("srv.lan".into(), 3389));
        assert_eq!(split_endpoint("[fe80::1]:3390", 3389), ("fe80::1".into(), 3390));
        assert_eq!(split_endpoint("fe80::1", 3389), ("fe80::1".into(), 3389));
    }

    #[test]
    fn view_input_parses() {
        let parsed: ViewInput = serde_json::from_str(r#"{"k":"key","c":57416,"d":true}"#).unwrap();
        assert!(matches!(parsed, ViewInput::Key { c: 0xE048, d: true }));
    }
}
