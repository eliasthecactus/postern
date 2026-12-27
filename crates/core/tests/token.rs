//! Keys that live on a YubiKey or another security key. Only the SSH agent talks to the token, so a stand-in for the
//! agent signs here the way a token does, and the real OpenSSH of the test bed checks the result.
#![cfg(unix)]

mod common;

use std::{io::Read, os::unix::net::UnixListener, time::Duration};

use base64::Engine;
use common::{Rig, answers};
use russh::keys::{
    PrivateKey,
    signature::Signer,
    ssh_key::{self, private::Ed25519Keypair},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const KIND: &str = "sk-ssh-ed25519@openssh.com";

fn text(out: &mut Vec<u8>, part: &[u8]) {
    out.extend((part.len() as u32).to_be_bytes());
    out.extend(part);
}

fn take<'a>(from: &mut &'a [u8]) -> &'a [u8] {
    let (length, rest) = from.split_at(4);
    let (part, rest) = rest.split_at(u32::from_be_bytes(length.try_into().unwrap()) as usize);
    *from = rest;
    part
}

/// The public half, as it is in the first line of `id_ed25519_sk.pub`.
fn public(pair: &Ed25519Keypair) -> Vec<u8> {
    let mut blob = Vec::new();
    text(&mut blob, KIND.as_bytes());
    text(&mut blob, &pair.public.0);
    text(&mut blob, b"ssh:");
    blob
}

/// An agent with a key whose token is somewhere else, and one whose token is touched right away.
fn agent(listener: UnixListener, absent: Vec<u8>, present: Ed25519Keypair) {
    let ours = public(&present);
    let key = PrivateKey::from(present);
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        loop {
            let mut length = [0; 4];
            if stream.read_exact(&mut length).is_err() {
                break;
            }
            let mut message = vec![0; u32::from_be_bytes(length) as usize];
            stream.read_exact(&mut message).unwrap();
            let mut answer = Vec::new();
            match message[0] {
                11 => {
                    answer.extend([12, 0, 0, 0, 2]);
                    for blob in [&absent, &ours] {
                        text(&mut answer, blob);
                        text(&mut answer, b"token");
                    }
                }
                13 => {
                    let mut rest = &message[1..];
                    let (blob, data) = (take(&mut rest), take(&mut rest));
                    if blob == ours {
                        // What the token signs: the application, that it was touched, how often it was used, the data.
                        let mut signed = Sha256::digest(b"ssh:").to_vec();
                        signed.extend([1, 0, 0, 0, 7]);
                        signed.extend(Sha256::digest(data));
                        let mut signature = Vec::new();
                        text(&mut signature, KIND.as_bytes());
                        text(&mut signature, key.try_sign(&signed).unwrap().as_bytes());
                        signature.extend([1, 0, 0, 0, 7]);
                        answer.push(14);
                        text(&mut answer, &signature);
                    } else {
                        answer.push(5);
                    }
                }
                _ => answer.push(5),
            }
            let mut framed = Vec::new();
            text(&mut framed, &answer);
            std::io::Write::write_all(&mut stream, &framed).unwrap();
        }
    }
}

#[test]
fn a_key_on_a_token_signs_in() {
    if std::env::var_os("POSTERN_TESTBED").is_none() {
        eprintln!("skipped: POSTERN_TESTBED is not set");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agent");
    let listener = UnixListener::bind(&socket).unwrap();
    // SAFETY: this is the only test here, and no other thread runs yet.
    unsafe { std::env::set_var("SSH_AUTH_SOCK", &socket) };
    let (absent, present) = (Ed25519Keypair::from_seed(&[1; 32]), Ed25519Keypair::from_seed(&[2; 32]));
    let line = |pair| format!("{KIND} {}", base64::engine::general_purpose::STANDARD.encode(public(pair)));
    let lines = [line(&absent), line(&present)];
    let gone = public(&absent);
    std::thread::spawn(move || agent(listener, gone, present));

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let rig = Rig::new(answers(&[])).await;
        let node = |auth: Value| {
            json!({ "name": "s", "kind": "connection", "protocol": "ssh", "host": "127.0.0.1", "port": 2201, "auth": auth })
        };
        let password = json!({ "mode": "inline", "username": "demo", "password": { "$secret": "demo-pass" } });
        let first = rig.save("nodes", node(password)).await;
        let body = format!("printf '%s\\n' '{}' '{}' >> ~/.ssh/authorized_keys", lines[0], lines[1]);
        rig.call("snippet.run", json!({ "ids": [first], "body": body, "answers": {}, "seconds": 20 })).await;
        for _ in 0..500 {
            if rig.events.lock().unwrap().iter().any(|(n, e)| n == "run" && e["state"] == "over") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let token = json!({ "mode": "inline", "username": "demo", "useAgent": true });
        let second = rig.save("nodes", node(token)).await;
        let view = rig.open(json!({ "nodeId": second }));
        view.until("a state", |s| s.events.iter().any(|e| ["connected", "ended"].contains(&e["state"].as_str().unwrap_or("")))).await;
        let events = view.state.lock().unwrap().events.clone();
        assert!(events.iter().any(|e| e["state"] == "connected"), "{events:?}");

        // The file of such a key only points to the token.
        let public = ssh_key::public::SkEd25519::new(ssh_key::public::Ed25519PublicKey([9; 32]), "ssh:");
        let file = ssh_key::private::SkEd25519::new(public, 1, vec![5; 64]).unwrap();
        let file = PrivateKey::new(file.into(), "token").unwrap().to_openssh(ssh_key::LineEnding::LF).unwrap();
        let pasted = json!({ "mode": "inline", "username": "demo", "privateKey": { "$secret": file.to_string() } });
        let third = rig.save("nodes", node(pasted)).await;
        let view = rig.open(json!({ "nodeId": third }));
        view.until("the end", |s| s.events.iter().any(|e| e["state"] == "failed" || e["state"] == "connected")).await;
        let events = view.state.lock().unwrap().events.clone();
        let message = events.iter().find(|e| e["state"] == "failed").unwrap()["message"].as_str().unwrap();
        assert!(message.contains("only points to it") && message.contains("ssh-add"), "{message}");
    });
}
