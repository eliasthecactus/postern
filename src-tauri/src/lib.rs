//! The desktop shell. It passes calls to the engine and owns windows, menus and updates.

mod links;
mod rest;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use postern_core::{
    Clipboard, Core, Error, OpenRequest, Out,
    args::{self, Invocation, Parsed},
    model::Protocol,
    pam::SCHEME,
    state::WebsiteLauncher,
};
use serde_json::{Value, json};
use tauri::{
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder,
    ipc::{Channel, InvokeBody, InvokeResponseBody, Request},
};
use tauri_plugin_opener::OpenerExt;

type Engine = Arc<Core>;

#[tauri::command]
async fn rpc(core: State<'_, Engine>, method: String, params: Value) -> Result<Value, Error> {
    core.call(&method, params).await
}

#[tauri::command]
async fn session_open(
    core: State<'_, Engine>,
    request: OpenRequest,
    channel: Channel<InvokeResponseBody>,
) -> Result<String, Error> {
    let sink = Arc::new(move |out| {
        let _ = channel.send(match out {
            Out::Bytes(bytes) => InvokeResponseBody::Raw(bytes),
            Out::Event(event) => InvokeResponseBody::Json(event.to_string()),
        });
    });
    Ok(core.open_session(request, sink)?.id.clone())
}

/// Keystrokes and VNC traffic travel as a raw body with the session id in a header.
#[tauri::command]
async fn session_send(core: State<'_, Engine>, request: Request<'_>) -> Result<(), Error> {
    let id = request.headers().get("session").and_then(|v| v.to_str().ok()).unwrap_or_default();
    match request.body() {
        InvokeBody::Raw(bytes) => core.send_bytes(id, bytes.clone()).await,
        InvokeBody::Json(_) => Err(Error::Invalid("Session data has to be binary.".into())),
    }
}

/// Opens a web connection in the default browser, or in a private window that has no access to the app.
#[tauri::command]
async fn open_web(app: AppHandle, core: State<'_, Engine>, id: String) -> Result<(), Error> {
    let node = core.node(&id)?;
    if node.protocol != Protocol::Web {
        return Err(Error::Invalid("This is not a web connection.".into()));
    }
    let address = node.web_address()?;
    let failed = |e: String| Error::Io(format!("The page could not be opened: {e}"));
    if node.web.system_browser {
        app.opener().open_url(address.as_str(), None::<&str>).map_err(|e| failed(e.to_string()))?;
    } else {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let label = format!("web-{}", COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        WebviewWindowBuilder::new(&app, label, WebviewUrl::External(address))
            .title(format!("{} · Postern", node.name))
            .inner_size(1200.0, 820.0)
            .incognito(true)
            .on_navigation(|url| matches!(url.scheme(), "http" | "https" | "about" | "blob" | "data"))
            .build()
            .map_err(|e| failed(e.to_string()))?;
    }
    core.record_opened(&node, "");
    Ok(())
}

/// Opens the console of a vSphere machine: in VMware's console program, or on its page in the browser.
/// The window gets no address back, because the one for the program contains a one-time ticket.
#[tauri::command]
async fn open_console(app: AppHandle, core: State<'_, Engine>, id: String, browser: bool) -> Result<(), Error> {
    let address = core.call("platform.console", json!({ "id": id, "browser": browser })).await?;
    let address = address.as_str().unwrap_or_default();
    app.opener().open_url(address, None::<&str>).map_err(|_| {
        Error::Io(if browser {
            "The page could not be opened.".into()
        } else {
            "No program for vmrc links was found. Install VMware Remote Console, or open the console in the browser."
                .into()
        })
    })
}

/// Whether launches from the website of a Secret Server come here. With `take` that changes first.
#[tauri::command]
async fn website_links(core: State<'_, Engine>, take: Option<bool>) -> Result<bool, Error> {
    let core = core.inner().clone();
    let work = move || {
        let save = |on, before| core.update_settings(|s| s.website_launcher = WebsiteLauncher { on, before });
        let known = core.settings().website_launcher.before;
        // Who had the links is written down first and forgotten last, whatever goes wrong in between.
        match take {
            Some(true) => {
                let before = links::owner(SCHEME).or(known);
                save(false, before.clone())?;
                links::take(SCHEME).map_err(Error::Io)?;
                if !links::is_ours(SCHEME) {
                    return Err(Error::Io("The system did not hand these links to Postern.".into()));
                }
                save(true, before)?;
            }
            Some(false) => {
                save(false, known.clone())?;
                links::give_back(SCHEME, known).map_err(Error::Io)?;
                save(false, None)?;
            }
            None => {}
        }
        Ok(core.settings().website_launcher.on && links::is_ours(SCHEME))
    };
    tokio::task::spawn_blocking(work).await.map_err(|e| Error::Internal(e.to_string()))?
}

/// Links that macOS handed over before there was an engine.
static EARLY: Mutex<Vec<Invocation>> = Mutex::new(Vec::new());

/// macOS starts no second process with a link, but tells the one that runs.
#[cfg(target_os = "macos")]
fn opened(app: &AppHandle, urls: &[url::Url]) {
    for url in urls {
        let Ok(Parsed::Do(invocation)) = args::parse([url.to_string()], std::path::Path::new("/")) else { continue };
        if invocation.website.is_none() {
            continue;
        }
        match app.try_state::<Engine>() {
            Some(core) => core.invoke(invocation),
            None => EARLY.lock().unwrap().push(invocation),
        }
    }
    show(app);
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// The default menu closes the window on Cmd+W. Here that shortcut closes a tab, so the entry is left out.
#[cfg(target_os = "macos")]
fn menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{AboutMetadata, MenuBuilder, SubmenuBuilder};
    let about = AboutMetadata { license: Some("MIT".into()), ..AboutMetadata::default() };
    let application = SubmenuBuilder::new(app, "Postern")
        .about(Some(about))
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit").undo().redo().separator().cut().copy().paste().select_all().build()?;
    let window = SubmenuBuilder::new(app, "Window").minimize().maximize().fullscreen().build()?;
    MenuBuilder::new(app).items(&[&application, &edit, &window]).build()
}

/// Answers `--help` and mistakes in the terminal, without a window.
fn command_line() -> Option<Invocation> {
    let dir = std::env::current_dir().unwrap_or_default();
    let given = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned());
    let (text, code) = match args::parse(given, &dir) {
        Ok(Parsed::Nothing) => return None,
        Ok(Parsed::Do(invocation)) => return Some(invocation),
        Ok(Parsed::Help) => (args::HELP.to_owned(), 0),
        Ok(Parsed::Version) => (format!("Postern {}\n", env!("CARGO_PKG_VERSION")), 0),
        Err(problem) => (format!("{problem}\nTry: postern --help\n"), 2),
    };
    // A program with a window has no console on Windows, unless it asks for the one it was started from.
    #[cfg(windows)]
    // SAFETY: takes no pointers, and failing is fine.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
    // Written by hand, since `print!` panics when nobody listens.
    use std::io::Write;
    let _ = if code == 0 {
        std::io::stdout().write_all(text.as_bytes())
    } else {
        std::io::stderr().write_all(text.as_bytes())
    };
    std::process::exit(code)
}

pub fn run() {
    let asked = command_line();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, given, dir| {
            // The second process has checked these already.
            if let Ok(Parsed::Do(invocation)) = args::parse(given.into_iter().skip(1), dir.as_ref())
                && let Some(core) = app.try_state::<Engine>()
            {
                core.invoke(invocation);
            }
            show(app);
        }))
        .plugin(tauri_plugin_window_state::Builder::default().with_denylist(&[]).with_filter(|l| l == "main").build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu);
    builder
        .setup(|app| {
            let dir = match std::env::var_os("POSTERN_DIR") {
                Some(dir) => dir.into(),
                None => app.path().app_data_dir()?,
            };
            let handle = app.handle().clone();
            let core = Core::new(
                dir,
                Arc::new(move |event, payload| {
                    let _ = handle.emit_to("main", "core", json!({ "event": event, "payload": payload }));
                }),
                Clipboard::system(),
            );
            app.manage(core.clone());
            let resting = core.clone();
            rest::watch(move || resting.left_alone());
            for invocation in asked.into_iter().chain(EARLY.lock().unwrap().drain(..)) {
                core.invoke(invocation);
            }
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    // Reads the vault file, so it stays off the async threads.
                    let core = core.clone();
                    let _ = tokio::task::spawn_blocking(move || core.tick()).await;
                }
            });
            if let Some(window) = app.get_webview_window("main") {
                window.show()?;
                // Lets a development build be driven from outside, since macOS has no WebDriver for web views.
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("POSTERN_SCRIPT") {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(2));
                        let _ = window.eval(script);
                    });
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            rpc,
            session_open,
            session_send,
            open_web,
            open_console,
            website_links
        ])
        .on_window_event(|window, event| {
            // Web connection windows must not keep the app running without its main window.
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                window.app_handle().exit(0);
            }
        })
        .build(tauri::generate_context!())
        .expect("the window system is available")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &_event {
                opened(_app, urls);
            }
        });
}
