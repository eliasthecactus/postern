use std::{net::SocketAddr, path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, bail};
use postern_server::{Server, tls::Tls};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const HELP: &str = "\
postern-server keeps shared Postern vaults in sync. It stores only encrypted content.

Usage: postern-server [command] [options]

Commands:
  serve           Runs the server. This is the default.
  key             Prints the key for creating shared vaults, and the fingerprint of the certificate.
  list            Lists the shared vaults with their members.
  backup FILE     Writes a copy of the database, also while the server runs.
  health          Succeeds if the server answers.

Options, also as environment variables:
  --data DIR      Where everything is kept             POSTERN_DATA    ./postern-data
  --listen ADDR   Address and port                     POSTERN_LISTEN  0.0.0.0:7443
  --cert FILE     Your own certificate (PEM)           POSTERN_CERT    a self-made one
  --key FILE      and its private key                  POSTERN_KEY
  --plain         No TLS, for use behind a proxy       POSTERN_PLAIN=1
";

struct Options {
    command: String,
    file: Option<PathBuf>,
    data: PathBuf,
    listen: SocketAddr,
    files: Option<(PathBuf, PathBuf)>,
    plain: bool,
}

fn options() -> Result<Options> {
    let mut args = std::env::args().skip(1);
    let variable = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let (mut data, mut listen) = (variable("POSTERN_DATA"), variable("POSTERN_LISTEN"));
    let (mut cert, mut key) = (variable("POSTERN_CERT"), variable("POSTERN_KEY"));
    let mut plain = variable("POSTERN_PLAIN").is_some_and(|v| v != "0");
    let mut words = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || args.next().map(Some).with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--data" => data = value()?,
            "--listen" => listen = value()?,
            "--cert" => cert = value()?,
            "--key" => key = value()?,
            "--plain" => plain = true,
            "--help" | "-h" => words.push("help".into()),
            "--version" | "-V" => words.push("version".into()),
            other if other.starts_with('-') => bail!("Unknown option {other}. Try --help."),
            _ => words.push(arg),
        }
    }
    let files = match (cert, key) {
        (Some(cert), Some(key)) => Some((cert.into(), key.into())),
        (None, None) => None,
        _ => bail!("A certificate needs its key, and the other way round."),
    };
    let mut words = words.into_iter();
    Ok(Options {
        command: words.next().unwrap_or_else(|| "serve".into()),
        file: words.next().map(PathBuf::from),
        data: data.unwrap_or_else(|| "postern-data".into()).into(),
        listen: listen.unwrap_or_else(|| "0.0.0.0:7443".into()).parse().context("The address to listen on is wrong")?,
        files,
        plain,
    })
}

async fn run() -> Result<()> {
    let options = options()?;
    match options.command.as_str() {
        "help" => print!("{HELP}"),
        "version" => println!("{}", env!("CARGO_PKG_VERSION")),
        "health" => health(options.listen).await?,
        "list" => Server::open(&options.data)?.overview()?.iter().for_each(|line| println!("{line}")),
        "backup" => Server::open(&options.data)?.backup(&options.file.context("Name a file for the backup.")?)?,
        "key" => {
            println!("Key for creating shared vaults: {}", Server::open(&options.data)?.key());
            if !options.plain {
                println!("Certificate: {}", Tls::open(options.files, &options.data)?.fingerprint());
            }
        }
        "serve" => {
            let server = Server::open(&options.data)?;
            let tls = if options.plain { None } else { Some(Tls::open(options.files, &options.data)?) };
            let listener = TcpListener::bind(options.listen).await;
            let listener = listener.with_context(|| format!("{} cannot be used", options.listen))?;
            println!("Postern server {} on {}", env!("CARGO_PKG_VERSION"), listener.local_addr()?);
            println!("Key for creating shared vaults: {}", server.key());
            match &tls {
                Some(tls) => println!("Certificate: {}", tls.fingerprint()),
                None => println!("Without TLS. Only a proxy that adds it should be able to reach this port."),
            }
            tokio::select! {
                () = server.run(listener, tls) => {}
                () = stopped() => println!("Stopping."),
            }
        }
        other => bail!("Unknown command {other}. Try --help."),
    }
    Ok(())
}

/// Any answer will do, TLS or not. The question is only whether somebody is there.
async fn health(address: SocketAddr) -> Result<()> {
    let ip = if address.ip().is_unspecified() { std::net::Ipv4Addr::LOCALHOST.into() } else { address.ip() };
    let talk = async {
        let mut stream = TcpStream::connect((ip, address.port())).await?;
        stream.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await?;
        let mut answer = [0; 1];
        stream.read(&mut answer).await
    };
    match tokio::time::timeout(std::time::Duration::from_secs(5), talk).await {
        Ok(Ok(_)) => Ok(()),
        _ => bail!("The server does not answer."),
    }
}

async fn stopped() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signals can be received");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
