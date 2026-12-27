//! What someone asked for on the command line.

use std::path::{Path, PathBuf};

use serde::Serialize;

pub const HELP: &str = "\
Postern, a remote connection manager

Usage: postern [options] [address]

  postern                            Open the window
  postern alice@web01.example.com    Connect with SSH
  postern rdp://desk.example.com     Connect with another protocol:
                                     ssh, sftp, rdp, vnc, telnet, http or https
  postern --open Production/web01    Open a saved connection, by its name or with its folders

Options:
  -o, --open <name>    Open a saved connection instead of an address
      --files          Show the files of the server (SSH only)
      --tunnels        Start the tunnels of the connection (SSH only)
      --vault <file>   Use this vault file
      --no-vault       Do not ask for the vault. Nothing is saved. Needs an address
  -h, --help           Show this help
  -V, --version        Show the version

If Postern is running already, its window does what you ask for.
A password cannot be given here, because other programs can see the command line.
";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invocation {
    /// An address, as in the quick-connect box.
    pub address: Option<String>,
    /// The name of a saved connection, optionally with the folders around it.
    pub open: Option<String>,
    /// `sftp` or `tunnel`.
    pub view: Option<&'static str>,
    pub vault: Option<PathBuf>,
    pub without_vault: bool,
    /// A link that the website of a Secret Server opened. The operating system starts us with it.
    pub website: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// Nothing in particular: just show the window.
    Nothing,
    Do(Invocation),
    Help,
    Version,
}

/// Reads the arguments after the program's name. Relative paths start at `dir`.
pub fn parse(args: impl IntoIterator<Item = String>, dir: &Path) -> Result<Parsed, String> {
    let mut out = Invocation::default();
    let mut args = args.into_iter();
    let mut options = true;
    while let Some(arg) = args.next() {
        // Whoever wrote the link gets to say nothing else.
        if is_website_link(&arg) {
            return Ok(Parsed::Do(Invocation { website: Some(arg), ..Invocation::default() }));
        }
        // Finder used to add this one.
        if arg.is_empty() || arg.starts_with("-psn_") {
            continue;
        }
        if !options || !arg.starts_with('-') {
            if out.address.replace(without_password(&arg)).is_some() {
                return Err("Give one address at a time.".into());
            }
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name.to_owned(), Some(value.to_owned())),
            _ => (arg, None),
        };
        let takes_value = matches!(name.as_str(), "-o" | "--open" | "--vault");
        if inline.is_some() && !takes_value {
            return Err(format!("{name} takes no value."));
        }
        let mut value = || {
            let value = inline.clone().or_else(|| args.next()).filter(|v| !v.trim().is_empty());
            value.ok_or_else(|| format!("{name} needs a value."))
        };
        match name.as_str() {
            "--" => options = false,
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "--version" => return Ok(Parsed::Version),
            "-o" | "--open" => out.open = Some(value()?),
            // Going through the components leaves out every "./".
            "--vault" => out.vault = Some(dir.join(value()?).components().collect()),
            "--no-vault" => out.without_vault = true,
            "--files" => out.view = Some("sftp"),
            "--tunnels" => out.view = Some("tunnel"),
            _ => return Err(format!("There is no option {name}.")),
        }
    }
    if out == Invocation::default() {
        return Ok(Parsed::Nothing);
    }
    if out.address.is_some() && out.open.is_some() {
        return Err("Give an address or --open, not both.".into());
    }
    if out.without_vault && (out.vault.is_some() || out.open.is_some()) {
        return Err("--no-vault does not go with --vault or --open.".into());
    }
    if (out.without_vault || out.view.is_some()) && out.address.is_none() && out.open.is_none() {
        return Err("Say what to connect to.".into());
    }
    Ok(Parsed::Do(out))
}

fn is_website_link(arg: &str) -> bool {
    arg.split_once(':').is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(crate::pam::SCHEME))
}

/// `ssh://alice:secret@web01` without the secret, which would be shown while the vault is locked.
fn without_password(address: &str) -> String {
    let (scheme, rest) = address.split_once("://").unwrap_or(("", address));
    // In the address of a page, an "@" further back belongs to the path.
    let web = matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https");
    let end = if web { rest.find('/').unwrap_or(rest.len()) } else { rest.len() };
    let Some(at) = rest[..end].rfind('@') else { return address.to_owned() };
    let user = rest[..at].split(':').next().unwrap_or_default();
    let start = &address[..address.len() - rest.len()];
    format!("{start}{user}{}", &rest[at..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Parsed, String> {
        parse(line.split_whitespace().map(str::to_owned), Path::new("/work"))
    }

    fn wish(line: &str) -> Invocation {
        match read(line) {
            Ok(Parsed::Do(wish)) => wish,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn addresses_names_and_options_are_told_apart() {
        assert_eq!(read(""), Ok(Parsed::Nothing));
        assert_eq!(read("-psn_0_12345"), Ok(Parsed::Nothing));
        assert_eq!(wish("alice@web01").address.as_deref(), Some("alice@web01"));
        let link = "SSLauncher:///?ssurl=https%3A%2F%2Fss.example&guid=1";
        assert_eq!(wish(link), Invocation { website: Some(link.into()), ..Invocation::default() });
        assert_eq!(wish("--open Production/web01 --files").view, Some("sftp"));
        assert_eq!(wish("--open=web01").open.as_deref(), Some("web01"));
        assert_eq!(wish("-- -odd").address.as_deref(), Some("-odd"));
        assert!(wish("--no-vault ssh://web01").without_vault);
        for name in ["team.postern", "./team.postern"] {
            let vault = wish(&format!("--vault {name}")).vault.unwrap();
            // As text, since paths with and without "./" are equal. Windows turns the first slash around.
            assert_eq!(vault.to_string_lossy().replace('\\', "/"), "/work/team.postern");
        }
        assert_eq!(read("web01 --help"), Ok(Parsed::Help));
        assert_eq!(read("-V"), Ok(Parsed::Version));
    }

    #[test]
    fn a_password_in_an_address_is_dropped() {
        for (given, kept) in [
            ("ssh://alice:secret@web01:2222", "ssh://alice@web01:2222"),
            ("alice:se@c/ret@web01", "alice@web01"),
            ("rdp://CORP\\bob@srv01", "rdp://CORP\\bob@srv01"),
            ("web01:2222", "web01:2222"),
            ("[fe80::1]:22", "[fe80::1]:22"),
            ("https://alice:secret@nas.local/a", "https://alice@nas.local/a"),
            ("https://nas.local/mail/a:b@c", "https://nas.local/mail/a:b@c"),
        ] {
            assert_eq!(wish(given).address.as_deref(), Some(kept));
        }
    }

    #[test]
    fn mistakes_are_reported_and_never_guessed() {
        for line in [
            "--password secret web01",
            "web01 web02",
            "--open",
            "--open=",
            "--files=yes web01",
            "web01 --open web02",
            "--no-vault",
            "--no-vault --open web01",
            "--no-vault --vault a.postern web01",
            "--tunnels",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }
}
