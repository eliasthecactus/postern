//! One connection to a server for shared vaults.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use postern_share::{Ask, Call, Code, Entered, Identity, PROTOCOL, Refusal, Say, Standing};
use serde_json::Value;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};
use url::Url;

use crate::{
    error::{Error, Result},
    model::*,
    net::{self, BoxStream, tls},
    state::Core,
};

const PATIENCE: Duration = Duration::from_secs(30);
/// The server says something at least every 25 seconds.
const SILENCE: Duration = Duration::from_secs(90);
const PORT: u16 = 7443;

/// Why the server did not do something, or why it could not be asked.
#[derive(Debug)]
pub enum Fail {
    Refused(Refusal),
    Lost(Error),
}

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        Fail::Lost(e)
    }
}

impl From<Fail> for Error {
    fn from(fail: Fail) -> Self {
        match fail {
            Fail::Refused(refusal) => Error::Protocol(refusal.message),
            Fail::Lost(e) => e,
        }
    }
}

impl Fail {
    pub fn is(&self, code: Code) -> bool {
        matches!(self, Fail::Refused(refusal) if refusal.code == code)
    }
}

/// How to treat a certificate that no authority vouches for and that is not known yet.
#[derive(Clone, Copy)]
pub enum Trust<'a> {
    /// Nobody is there to ask.
    Known,
    Ask,
    /// The invite says which one to expect.
    Expect(&'a str),
}

/// Reads an address as people type it. Without a port it is the usual one of the server, unless a scheme
/// says that this is an ordinary web address.
pub fn address(text: &str) -> Result<Url> {
    let bad = || Error::invalid("Enter the address of the server, for example postern.example.com.");
    let text = text.trim().trim_end_matches('/');
    let mut url = Url::parse(&if text.contains("://") { text.to_owned() } else { format!("https://{text}") })
        .map_err(|_| bad())?;
    let host = url.host_str().ok_or_else(bad)?.to_owned();
    let local = matches!(net::bare(&host), "localhost" | "127.0.0.1" | "::1");
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        return Err(Error::invalid("The address of the server has to begin with https."));
    }
    // The parser leaves out a port that is the usual one for the scheme, even if someone typed it.
    let place = text.split(['/', '?', '#']).next().unwrap_or_default().rsplit('@').next().unwrap_or_default();
    let typed = place.rsplit_once(':').is_some_and(|(host, _)| host.ends_with(']') || !host.contains(':'));
    if !text.contains("://") && !typed {
        url.set_port(Some(PORT)).map_err(|()| bad())?;
    }
    let _ = (url.set_username(""), url.set_password(None));
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

pub fn place(url: &Url) -> (String, u16) {
    (url.host_str().unwrap_or_default().to_owned(), url.port_or_known_default().unwrap_or(443))
}

pub struct Link {
    socket: WebSocketStream<BoxStream>,
    nonce: String,
    count: u64,
    /// Something changed since the last look.
    pub news: bool,
    /// The run of the server that we talk to.
    pub run: String,
    /// The length and the end of the member list at the time of entering, until someone has looked at it.
    pub list: Option<(u64, String)>,
}

impl Link {
    pub async fn open(core: &Core, server: &str, trust: Trust<'_>) -> Result<Self> {
        let url = address(server)?;
        let (host, port) = place(&url);
        let connect = async {
            let mut stream: BoxStream = Box::new(net::tcp(&host, port).await?);
            if url.scheme() == "https" {
                let (secure, shown) = tls::connect_unverified(stream, &host).await?;
                if let Some(problem) = &shown.problem {
                    check(core, (&host, port), &shown.certificate, problem, trust).await?;
                }
                stream = Box::new(secure);
            }
            let scheme = if url.scheme() == "http" { "ws" } else { "wss" };
            let authority = url.port().map_or_else(|| host.clone(), |port| format!("{host}:{port}"));
            let path = url.path().trim_end_matches('/');
            let request = format!("{scheme}://{authority}{path}/v1").into_client_request();
            let request = request.map_err(|_| Error::invalid("The address of the server is not usable."))?;
            let strange = || Error::Protocol(format!("There is no Postern server at {authority}."));
            let (socket, _) = tokio::time::timeout(PATIENCE, tokio_tungstenite::client_async(request, stream))
                .await
                .map_err(|_| Error::Network(format!("{authority} does not answer.")))?
                .map_err(|_| strange())?;
            let mut link = Self { socket, nonce: String::new(), count: 0, news: false, run: String::new(), list: None };
            match tokio::time::timeout(PATIENCE, link.hear()).await {
                Ok(Ok(Say::Hello { protocol: PROTOCOL, nonce, .. })) => link.nonce = nonce,
                Ok(Ok(Say::Hello { protocol, version, .. })) => {
                    let who = if protocol > PROTOCOL { "Update Postern" } else { "The server needs an update" };
                    return Err(Error::Protocol(format!("{who} to work together. The server runs version {version}.")));
                }
                _ => return Err(strange()),
            }
            Ok(link)
        };
        // A question about the certificate may take as long as it takes. The parts have their own limits.
        connect.await
    }

    async fn hear(&mut self) -> Result<Say> {
        loop {
            let message = tokio::time::timeout(SILENCE, self.socket.next()).await;
            match message {
                Ok(Some(Ok(Message::Text(text)))) => {
                    return serde_json::from_str(&text)
                        .map_err(|_| Error::Protocol("The server said something that makes no sense.".into()));
                }
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {
                    // The answer to a ping is only written together with the next message, so push it out.
                    let _ = self.socket.flush().await;
                }
                _ => return Err(Error::Network("The connection to the server was lost.".into())),
            }
        }
    }

    pub async fn ask(&mut self, ask: Ask) -> std::result::Result<Value, Fail> {
        self.count += 1;
        let n = self.count;
        let call = serde_json::to_string(&Call { n, ask }).map_err(Error::from)?;
        let talk = async {
            let sent = self.socket.send(Message::text(call)).await;
            sent.map_err(|_| Error::Network("The connection to the server was lost.".into()))?;
            loop {
                match self.hear().await? {
                    Say::Answer { n: found, ok } if found == n => return Ok(ok),
                    Say::Refusal { n: found, error } if found == n => return Err(Fail::Refused(error)),
                    Say::News { .. } => self.news = true,
                    _ => {}
                }
            }
        };
        tokio::time::timeout(PATIENCE, talk)
            .await
            .unwrap_or_else(|_| Err(Error::Network("The server does not answer.".into()).into()))
    }

    pub async fn ask_for<T: serde::de::DeserializeOwned>(&mut self, ask: Ask) -> std::result::Result<T, Fail> {
        let answer = self.ask(ask).await?;
        Ok(serde_json::from_value(answer)
            .map_err(|_| Error::Protocol("The server said something that makes no sense.".into()))?)
    }

    /// Shows who we are, as a member or with an invite.
    pub async fn enter(&mut self, space: &str, me: &Identity) -> std::result::Result<Standing, Fail> {
        let id = me.id();
        let sig = me.sign("enter", &[&self.nonce, space, &id]);
        let entered: Entered = self.ask_for(Ask::Enter { space: space.to_owned(), id, sig }).await?;
        (self.run, self.list) = (entered.run, Some((entered.next, entered.head)));
        Ok(entered.standing)
    }

    /// Returns when something changed.
    pub async fn wait(&mut self) -> Result<()> {
        while !self.news {
            if let Say::News { .. } = self.hear().await? {
                self.news = true;
            }
        }
        Ok(())
    }
}

async fn check(core: &Core, at: (&str, u16), certificate: &[u8], problem: &str, trust: Trust<'_>) -> Result<()> {
    let seen = KnownHost {
        scheme: "https".into(),
        host: at.0.to_lowercase(),
        port: at.1,
        algorithm: "X.509".into(),
        fingerprint: tls::fingerprint(certificate),
        ..KnownHost::default()
    };
    if core.pinned("https", at.0, at.1)?.iter().any(|k| k.fingerprint == seen.fingerprint) {
        return Ok(());
    }
    match trust {
        Trust::Ask => core.verify_identity(seen, None, tls::explain(problem)).await,
        Trust::Expect(fingerprint) if fingerprint == seen.fingerprint => core.mutate(|doc| {
            doc.known_hosts.retain(|k| !(k.scheme == seen.scheme && k.host == seen.host && k.port == seen.port));
            doc.known_hosts.push(KnownHost { id: new_id(), added_at: now(), ..seen });
            Ok(())
        }),
        Trust::Expect(_) => Err(Error::HostKey(
            "This is not the server that the invite was made for. Ask for a new invite if the server was replaced."
                .into(),
        )),
        Trust::Known => Err(Error::HostKey(
            "The certificate of the server is not known on this computer. Connect again to look at it.".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_as_people_type_them() {
        let read = |text: &str| address(text).map(|u| u.to_string());
        assert_eq!(read(" vault.example.com ").unwrap(), "https://vault.example.com:7443/");
        assert_eq!(read("vault.example.com:9000").unwrap(), "https://vault.example.com:9000/");
        assert_eq!(read("https://example.com/postern/").unwrap(), "https://example.com/postern");
        assert_eq!(read("https://u:p@example.com").unwrap(), "https://example.com/");
        assert_eq!(read("http://127.0.0.1:7443").unwrap(), "http://127.0.0.1:7443/");
        assert!(read("http://example.com").is_err() && read("ftp://example.com").is_err() && read("").is_err());
        assert_eq!(place(&address("[::1]").unwrap()).1, 7443);
        assert_eq!(place(&address("[::1]:443").unwrap()).1, 443);
        assert_eq!(read("vault.example.com:443/x").unwrap(), "https://vault.example.com/x");
        assert_eq!(read("vault.example.com/x").unwrap(), "https://vault.example.com:7443/x");
    }
}
