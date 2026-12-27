//! A shell on this computer.

use std::{
    io::{Read, Write},
    sync::Arc,
};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::json;
use tokio::sync::mpsc;

use super::{Input, Session};
use crate::{
    error::{Error, Result},
    state::Core,
};

pub(super) async fn run(core: &Arc<Core>, session: &Arc<Session>, rx: mpsc::Receiver<Input>) -> Result<()> {
    let options = &session.node.local;
    if !options.shell.trim().is_empty() {
        core.confirm_program(options.shell.trim(), &options.args, None, &options.cwd, Some(&session.id)).await?;
    }
    let mut command = if options.shell.trim().is_empty() {
        CommandBuilder::new_default_prog()
    } else {
        let mut command = CommandBuilder::new(options.shell.trim());
        command.args(&options.args);
        command
    };
    let cwd = if options.cwd.is_empty() { dirs::home_dir() } else { Some(options.cwd.clone().into()) };
    if let Some(cwd) = cwd {
        command.cwd(cwd);
    }
    start(core, session, rx, command).await
}

/// Runs a program in a terminal of this computer.
pub(crate) async fn start(
    core: &Arc<Core>,
    session: &Arc<Session>,
    mut rx: mpsc::Receiver<Input>,
    mut command: CommandBuilder,
) -> Result<()> {
    let failed = |e: anyhow::Error| Error::Io(format!("The program could not be started: {e}"));
    let size = |cols: u32, rows: u32| PtySize {
        cols: cols.clamp(1, 1000) as u16,
        rows: rows.clamp(1, 1000) as u16,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = native_pty_system().openpty(size(session.request.cols, session.request.rows)).map_err(failed)?;
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    let mut child = pair.slave.spawn_command(command).map_err(failed)?;
    drop(pair.slave);
    let mut killer = child.clone_killer();
    let mut reader = pair.master.try_clone_reader().map_err(failed)?;
    let mut writer = pair.master.take_writer().map_err(failed)?;
    session.connected(core, "");

    let (tx, mut output) = mpsc::channel::<Vec<u8>>(8);
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 32 * 1024];
        while let Ok(n) = reader.read(&mut buffer) {
            if n == 0 || tx.blocking_send(buffer[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let (keys, keys_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Ok(bytes) = keys_rx.recv() {
            if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                break;
            }
        }
    });
    let (exit_tx, mut exit) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = exit_tx.send(child.wait().map(|s| s.exit_code()).unwrap_or(1));
    });
    // Runs on every way out, including the task being dropped on cancel.
    let _guard = Finally(Some(move || {
        let _ = killer.kill();
    }));

    loop {
        tokio::select! {
            input = rx.recv() => match input {
                Some(Input::Bytes(bytes)) => { let _ = keys.send(bytes); }
                Some(Input::Resize { cols, rows }) => { let _ = pair.master.resize(size(cols, rows)); }
                Some(Input::Json(_)) => {}
                None => return Ok(()),
            },
            data = async { session.flow.ready().await; output.recv().await } => match data {
                Some(bytes) => session.output(bytes),
                None => {
                    if let Ok(status) = (&mut exit).await {
                        session.event(json!({ "type": "exit", "status": status }));
                    }
                    return Ok(());
                }
            },
            // On Windows the reader stays open after the shell ends.
            Ok(status) = &mut exit, if cfg!(windows) => {
                session.event(json!({ "type": "exit", "status": status }));
                return Ok(());
            }
        }
    }
}

struct Finally<F: FnMut()>(Option<F>);

impl<F: FnMut()> Drop for Finally<F> {
    fn drop(&mut self) {
        if let Some(mut f) = self.0.take() {
            f();
        }
    }
}
