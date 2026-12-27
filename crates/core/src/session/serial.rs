//! Serial consoles.

use std::{
    io::{ErrorKind, Read, Write},
    sync::Arc,
    time::Duration,
};

use serde_json::{Value, json};
use serialport::{DataBits, FlowControl, Parity, SerialPortType, StopBits};
use tokio::sync::mpsc;

use super::{Input, Session};
use crate::{
    error::{Error, Result},
    state::Core,
};

pub fn ports() -> Result<Value> {
    let ports = serialport::available_ports().map_err(|e| Error::Io(e.to_string()))?;
    Ok(ports
        .into_iter()
        // macOS lists each device twice. The "tty" twin blocks until carrier detect.
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .map(|p| {
            let label = match p.port_type {
                SerialPortType::UsbPort(usb) => usb.product.unwrap_or_default(),
                _ => String::new(),
            };
            json!({ "device": p.port_name, "label": label })
        })
        .collect())
}

pub(super) async fn run(core: &Arc<Core>, session: &Arc<Session>, mut rx: mpsc::Receiver<Input>) -> Result<()> {
    let o = &session.node.serial;
    if o.device.is_empty() {
        return Err(Error::invalid("Choose a serial device for this connection."));
    }
    let builder = serialport::new(&o.device, o.baud)
        .timeout(Duration::from_millis(50))
        .data_bits(match o.data_bits {
            5 => DataBits::Five,
            6 => DataBits::Six,
            7 => DataBits::Seven,
            _ => DataBits::Eight,
        })
        .parity(match o.parity.as_str() {
            "odd" => Parity::Odd,
            "even" => Parity::Even,
            _ => Parity::None,
        })
        .stop_bits(if o.stop_bits == 2 { StopBits::Two } else { StopBits::One })
        .flow_control(match o.flow.as_str() {
            "hardware" => FlowControl::Hardware,
            "software" => FlowControl::Software,
            _ => FlowControl::None,
        });
    let mut port = tokio::task::spawn_blocking(move || builder.open())
        .await
        .map_err(|e| Error::Internal(e.to_string()))?
        .map_err(|e| Error::Io(format!("{} could not be opened: {e}", o.device)))?;
    let mut reader = port.try_clone().map_err(|e| Error::Io(e.to_string()))?;
    session.connected(core, "");

    let (tx, mut output) = mpsc::channel::<std::io::Result<Vec<u8>>>(8);
    let cancel = session.cancel.clone();
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        while !cancel.is_cancelled() {
            let message = match reader.read(&mut buffer) {
                Ok(0) => continue,
                Ok(n) => Ok(buffer[..n].to_vec()),
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => continue,
                Err(e) => Err(e),
            };
            let failed = message.is_err();
            if tx.blocking_send(message).is_err() || failed {
                break;
            }
        }
    });
    let (keys, keys_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Ok(bytes) = keys_rx.recv() {
            if port.write_all(&bytes).is_err() {
                break;
            }
        }
    });
    loop {
        tokio::select! {
            input = rx.recv() => match input {
                Some(Input::Bytes(bytes)) => { let _ = keys.send(bytes); }
                Some(_) => {}
                None => return Ok(()),
            },
            data = async { session.flow.ready().await; output.recv().await } => match data {
                Some(Ok(bytes)) => session.output(bytes),
                Some(Err(e)) => return Err(Error::Io(format!("The serial device stopped answering: {e}"))),
                None => return Ok(()),
            },
        }
    }
}
