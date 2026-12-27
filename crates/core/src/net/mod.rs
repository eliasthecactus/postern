//! Plain TCP, proxies and small network tools.

use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    time::timeout,
};

use crate::error::{Error, Result};

pub mod tls;

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}
pub type BoxStream = Box<dyn Stream>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub async fn tcp(host: &str, port: u16) -> Result<TcpStream> {
    let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect((bare(host), port)))
        .await
        .map_err(|_| Error::Network(format!("{host}:{port} did not answer within 15 seconds.")))?
        .map_err(|e| Error::Network(format!("Cannot reach {host}:{port}: {e}")))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// `[::1]` as written in URLs becomes `::1`.
pub fn bare(host: &str) -> &str {
    host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host)
}

pub async fn socks5(proxy: (&str, u16), login: (&str, &str), host: &str, port: u16) -> Result<TcpStream> {
    let mut s = tcp(proxy.0, proxy.1).await?;
    let talk = async {
        let with_login = !login.0.is_empty();
        s.write_all(if with_login { &[5, 2, 0, 2] } else { &[5, 1, 0] }).await?;
        let mut reply = [0u8; 2];
        s.read_exact(&mut reply).await?;
        match reply {
            [5, 0] => {}
            [5, 2] if with_login => {
                let (user, pass) = (login.0.as_bytes(), login.1.as_bytes());
                if user.len() > 255 || pass.len() > 255 {
                    return Err(Error::invalid("The proxy login is too long."));
                }
                let mut auth = vec![1, user.len() as u8];
                auth.extend_from_slice(user);
                auth.push(pass.len() as u8);
                auth.extend_from_slice(pass);
                s.write_all(&auth).await?;
                s.read_exact(&mut reply).await?;
                if reply[1] != 0 {
                    return Err(Error::Auth("The SOCKS proxy refused the login.".into()));
                }
            }
            _ => return Err(Error::Network("The SOCKS proxy offers no usable sign-in method.".into())),
        }
        let name = bare(host).as_bytes();
        if name.len() > 255 {
            return Err(Error::invalid("The host name is too long."));
        }
        let mut request = vec![5, 1, 0, 3, name.len() as u8];
        request.extend_from_slice(name);
        request.extend_from_slice(&port.to_be_bytes());
        s.write_all(&request).await?;
        let mut head = [0u8; 4];
        s.read_exact(&mut head).await?;
        if head[1] != 0 {
            let why = match head[1] {
                2 => "not allowed by its rules",
                3 => "network unreachable",
                4 => "host unreachable",
                5 => "connection refused",
                _ => "general failure",
            };
            return Err(Error::Network(format!("The SOCKS proxy could not reach {host}:{port}: {why}.")));
        }
        let rest = match head[3] {
            1 => 4,
            4 => 16,
            _ => usize::from(s.read_u8().await?),
        } + 2;
        let mut skip = vec![0u8; rest];
        s.read_exact(&mut skip).await?;
        Ok(())
    };
    timeout(CONNECT_TIMEOUT, talk).await.map_err(|_| Error::Network("The SOCKS proxy did not answer.".into()))??;
    Ok(s)
}

pub async fn http_connect(proxy: (&str, u16), login: (&str, &str), host: &str, port: u16) -> Result<TcpStream> {
    if host.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::invalid("The host name contains invalid characters."));
    }
    let mut s = tcp(proxy.0, proxy.1).await?;
    let talk = async {
        let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
        if !login.0.is_empty() {
            let token = B64.encode(format!("{}:{}", login.0, login.1));
            request.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
        }
        request.push_str("\r\n");
        s.write_all(request.as_bytes()).await?;
        // One byte at a time, so nothing that belongs to the tunnelled protocol is swallowed.
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() > 16 * 1024 {
                return Err(Error::Network("The HTTP proxy sent an oversized reply.".into()));
            }
            head.push(s.read_u8().await?);
        }
        let line = String::from_utf8_lossy(&head).lines().next().unwrap_or_default().to_owned();
        match line.split_whitespace().nth(1) {
            Some(code) if code.starts_with('2') => Ok(()),
            Some("407") => Err(Error::Auth("The HTTP proxy refused the login.".into())),
            _ => Err(Error::Network(format!("The HTTP proxy answered {line:?}."))),
        }
    };
    timeout(CONNECT_TIMEOUT, talk).await.map_err(|_| Error::Network("The HTTP proxy did not answer.".into()))??;
    Ok(s)
}

/// Milliseconds until the port accepted a connection.
pub async fn probe(host: &str, port: u16) -> Option<u64> {
    let start = std::time::Instant::now();
    let attempt = timeout(Duration::from_secs(3), TcpStream::connect((bare(host), port))).await;
    matches!(attempt, Ok(Ok(_))).then(|| start.elapsed().as_millis() as u64)
}

pub async fn wake_on_lan(mac: &str) -> Result<()> {
    let digits: String = mac.chars().filter(char::is_ascii_hexdigit).collect();
    if digits.len() != 12 {
        return Err(Error::invalid("The MAC address needs twelve hexadecimal digits."));
    }
    let address: Vec<u8> =
        (0..6).map(|i| u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).unwrap()).collect();
    let mut packet = vec![0xff; 6];
    (0..16).for_each(|_| packet.extend_from_slice(&address));
    let socket = UdpSocket::bind(("0.0.0.0", 0)).await?;
    socket.set_broadcast(true)?;
    for port in [7, 9] {
        socket.send_to(&packet, ("255.255.255.255", port)).await?;
    }
    Ok(())
}
