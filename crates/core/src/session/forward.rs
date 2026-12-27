//! Port forwarding: local, remote and dynamic (SOCKS5).

use std::sync::Arc;

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::{Session, ssh::SshConn};
use crate::{
    error::{Error, Result},
    model::{Forward, ForwardKind},
    state::Core,
};

fn bind_host(forward: &Forward) -> &str {
    if forward.bind_host.is_empty() { "127.0.0.1" } else { &forward.bind_host }
}

/// Starts one forward and reports the outcome to the session's view.
pub async fn start(core: &Arc<Core>, session: &Arc<Session>, forward: &Forward) {
    let result = try_start(core, session, forward).await;
    let (state, message, port) = match &result {
        Ok(port) => ("listening", String::new(), *port),
        Err(e) => ("failed", e.to_string(), forward.bind_port),
    };
    session.event(json!({
        "type": "forward", "id": forward.id, "state": state, "message": message, "port": port,
    }));
}

async fn try_start(core: &Arc<Core>, session: &Arc<Session>, forward: &Forward) -> Result<u16> {
    let conn = session.ssh.get().ok_or_else(|| Error::Protocol("The session is not connected yet.".into()))?.clone();
    if forward.kind == ForwardKind::Remote {
        let target = (forward.target_host.clone(), forward.target_port);
        let host = bind_host(forward).to_owned();
        let port = conn.listen_remote(&host, forward.bind_port).await?;
        conn.remote.lock().unwrap().insert(port, target);
        let cancel = session.cancel.clone();
        tokio::spawn(async move {
            cancel.cancelled().await;
            conn.remote.lock().unwrap().remove(&port);
            conn.unlisten_remote(&host, port).await;
        });
        return Ok(port as u16);
    }
    let _ = core;
    let host = bind_host(forward);
    let listener = TcpListener::bind((host, forward.bind_port))
        .await
        .map_err(|e| Error::Network(format!("Cannot listen on {host}:{}: {e}", forward.bind_port)))?;
    let port = listener.local_addr()?.port();
    let (forward, cancel) = (forward.clone(), session.cancel.clone());
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                () = cancel.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let Ok((client, _)) = accepted else { continue };
            let (conn, forward, cancel) = (conn.clone(), forward.clone(), cancel.clone());
            tokio::spawn(async move {
                tokio::select! {
                    () = cancel.cancelled() => {}
                    _ = serve(client, &conn, &forward) => {}
                }
            });
        }
    });
    Ok(port)
}

async fn serve(mut client: TcpStream, conn: &SshConn, forward: &Forward) -> Result<()> {
    let _ = client.set_nodelay(true);
    let mut remote = if forward.kind == ForwardKind::Dynamic {
        let (host, port) = socks_request(&mut client).await?;
        match conn.direct_tcpip(&host, port).await {
            Ok(remote) => {
                client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                remote
            }
            Err(e) => {
                client.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                return Err(e);
            }
        }
    } else {
        conn.direct_tcpip(&forward.target_host, forward.target_port).await?
    };
    tokio::io::copy_bidirectional(&mut client, &mut remote).await?;
    Ok(())
}

/// The server side of a SOCKS5 CONNECT without authentication.
async fn socks_request(client: &mut TcpStream) -> Result<(String, u16)> {
    let refuse = || Error::Protocol("Not a SOCKS5 request.".into());
    if client.read_u8().await? != 5 {
        return Err(refuse());
    }
    let mut methods = vec![0u8; usize::from(client.read_u8().await?)];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        client.write_all(&[5, 0xff]).await?;
        return Err(refuse());
    }
    client.write_all(&[5, 0]).await?;
    let mut head = [0u8; 4];
    client.read_exact(&mut head).await?;
    if head[..2] != [5, 1] {
        client.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(refuse());
    }
    let host = match head[3] {
        1 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        4 => {
            let mut ip = [0u8; 16];
            client.read_exact(&mut ip).await?;
            std::net::Ipv6Addr::from(ip).to_string()
        }
        3 => {
            let mut name = vec![0u8; usize::from(client.read_u8().await?)];
            client.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| refuse())?
        }
        _ => return Err(refuse()),
    };
    Ok((host, client.read_u16().await?))
}
