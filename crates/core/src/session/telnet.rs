//! Telnet with the options terminals need: echo, suppress-go-ahead, terminal type, window size.

use std::sync::Arc;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};

use super::{Input, Session};
use crate::{
    error::{Error, Result},
    state::Core,
};

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const ECHO: u8 = 1;
const SGA: u8 = 3;
const TTYPE: u8 = 24;
const NAWS: u8 = 31;

#[derive(Default)]
struct Parser {
    state: State,
    subnegotiation: Vec<u8>,
    naws: bool,
    answered: std::collections::HashSet<(u8, u8)>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    Data,
    Command,
    Option(u8),
    Sub,
    SubCommand,
}

impl Parser {
    /// Splits incoming bytes into terminal output and the replies the protocol calls for.
    fn feed(&mut self, input: &[u8], term: &str, size: (u16, u16)) -> (Vec<u8>, Vec<u8>) {
        let (mut text, mut reply) = (Vec::with_capacity(input.len()), Vec::new());
        for &byte in input {
            self.state = match (self.state, byte) {
                (State::Data, IAC) => State::Command,
                (State::Data, _) => {
                    text.push(byte);
                    State::Data
                }
                (State::Command, IAC) => {
                    text.push(IAC);
                    State::Data
                }
                (State::Command, DO | DONT | WILL | WONT) => State::Option(byte),
                (State::Command, SB) => {
                    self.subnegotiation.clear();
                    State::Sub
                }
                (State::Command, _) => State::Data,
                (State::Option(verb), option) => {
                    self.negotiate(verb, option, size, &mut reply);
                    State::Data
                }
                (State::Sub, IAC) => State::SubCommand,
                (State::Sub, _) => {
                    if self.subnegotiation.len() < 1024 {
                        self.subnegotiation.push(byte);
                    }
                    State::Sub
                }
                (State::SubCommand, SE) => {
                    if self.subnegotiation == [TTYPE, 1] {
                        reply.extend([IAC, SB, TTYPE, 0]);
                        reply.extend(term.bytes());
                        reply.extend([IAC, SE]);
                    }
                    State::Data
                }
                (State::SubCommand, _) => State::Sub,
            };
        }
        (text, reply)
    }

    fn negotiate(&mut self, verb: u8, option: u8, size: (u16, u16), reply: &mut Vec<u8>) {
        // Each request is answered once, or two eager peers would negotiate forever.
        if !self.answered.insert((verb, option)) {
            return;
        }
        match verb {
            DO if option == NAWS => {
                self.naws = true;
                reply.extend([IAC, WILL, NAWS]);
                reply.extend(window(size));
            }
            DO => reply.extend([IAC, if matches!(option, TTYPE | SGA) { WILL } else { WONT }, option]),
            WILL => reply.extend([IAC, if matches!(option, ECHO | SGA) { DO } else { DONT }, option]),
            _ => {}
        }
    }
}

fn window((cols, rows): (u16, u16)) -> Vec<u8> {
    let mut out = vec![IAC, SB, NAWS];
    for byte in [cols.to_be_bytes(), rows.to_be_bytes()].concat() {
        out.push(byte);
        if byte == IAC {
            out.push(IAC);
        }
    }
    out.extend([IAC, SE]);
    out
}

fn escape(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        out.push(byte);
        match byte {
            IAC => out.push(IAC),
            // A bare carriage return is CR NUL on the wire.
            b'\r' => out.push(0),
            _ => {}
        }
    }
    out
}

pub(super) async fn run(core: &Arc<Core>, session: &Arc<Session>, mut rx: mpsc::Receiver<Input>) -> Result<()> {
    session.progress("Connecting");
    let node = &session.node;
    let stream = core.dial(node, &node.host, node.port_or_default(), Some(&session.id), 0).await?;
    let (mut reader, mut writer) = tokio::io::split(stream);
    session.connected(core, "");
    let clamp = |cols: u32, rows: u32| (cols.clamp(1, 1000) as u16, rows.clamp(1, 1000) as u16);
    let mut size = clamp(session.request.cols, session.request.rows);
    let term = if node.terminal.term.is_empty() { "xterm-256color" } else { &node.terminal.term };
    let mut parser = Parser::default();
    let mut buffer = vec![0u8; 16 * 1024];
    loop {
        tokio::select! {
            input = rx.recv() => match input {
                Some(Input::Bytes(bytes)) => writer.write_all(&escape(&bytes)).await?,
                Some(Input::Resize { cols, rows }) => {
                    size = clamp(cols, rows);
                    if parser.naws {
                        writer.write_all(&window(size)).await?;
                    }
                }
                Some(Input::Json(_)) => {}
                None => return Ok(()),
            },
            read = async { session.flow.ready().await; reader.read(&mut buffer).await } => {
                let n = read.map_err(|e| Error::Network(format!("The connection was lost: {e}")))?;
                if n == 0 {
                    return Ok(());
                }
                let (text, reply) = parser.feed(&buffer[..n], term, size);
                if !reply.is_empty() {
                    writer.write_all(&reply).await?;
                }
                if !text.is_empty() {
                    session.output(text);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_across_packet_boundaries() {
        let mut parser = Parser::default();
        let (text, reply) = parser.feed(&[b'h', b'i', IAC], "xterm", (80, 24));
        assert_eq!((text.as_slice(), reply.len()), (&b"hi"[..], 0));
        let (_, reply) = parser.feed(&[DO, NAWS], "xterm", (80, 255));
        assert_eq!(reply, [IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, IAC, IAC, IAC, SE]);
        let (_, reply) = parser.feed(&[IAC, SB, TTYPE, 1, IAC, SE], "xterm", (80, 24));
        assert_eq!(reply, [&[IAC, SB, TTYPE, 0][..], b"xterm", &[IAC, SE]].concat());
        assert_eq!(parser.feed(&[IAC, WILL, ECHO], "x", (1, 1)).1, [IAC, DO, ECHO]);
        assert!(parser.feed(&[IAC, WILL, ECHO], "x", (1, 1)).1.is_empty(), "answered once");
        assert_eq!(parser.feed(&[IAC, IAC], "x", (1, 1)).0, [IAC]);
    }

    #[test]
    fn typed_bytes_are_escaped() {
        assert_eq!(escape(&[b'a', IAC, b'\r']), [b'a', IAC, IAC, b'\r', 0]);
    }
}
