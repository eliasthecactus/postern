//! Connections that open outside a tab: external programs and the system's own RDP client.

use std::{path::Path, process::Stdio, sync::Arc};

use sha2::{Digest, Sha256};

use crate::{
    error::{Error, Result},
    model::*,
    prompt::Prompt,
    state::{Core, find_program},
};

impl Core {
    /// Asks once before a program named in the vault runs. Vaults can be shared or imported, so
    /// opening a connection must not be a way to run something unseen. `filled` are the arguments with the
    /// values of the entry, if these can change what the command does.
    pub async fn confirm_program(
        &self,
        program: &str,
        args: &[String],
        filled: Option<&[String]>,
        folder: &str,
        session: Option<&str>,
    ) -> Result<()> {
        let line =
            |args: &[String]| std::iter::once(program.to_owned()).chain(args.iter().cloned()).collect::<Vec<_>>();
        let command = line(args);
        // The folder counts too: "make" means something else in another place.
        let what = match filled {
            None => serde_json::to_vec(&(&command, folder))?,
            Some(filled) => serde_json::to_vec(&(&command, folder, filled))?,
        };
        let message = "This connection starts a program on your computer. You are asked once per command.";
        self.confirm_command(&what, message, shown(&filled.map_or(command, line), folder), session, false).await
    }

    /// The same for the program that a platform is reached with. `server` is where it runs, if that is not here.
    pub(crate) async fn confirm_tool(
        &self,
        words: &[String],
        server: Option<&str>,
        session: Option<&str>,
        quiet: bool,
    ) -> Result<()> {
        let message = match server {
            None => "This folder starts a program on your computer, with different arguments each time.".to_owned(),
            Some(server) => format!("This folder starts a program on {server}, with different arguments each time."),
        };
        self.confirm_command(&serde_json::to_vec(&("tool", words, server))?, &message, shown(words, ""), session, quiet)
            .await
    }

    async fn confirm_command(
        &self,
        what: &[u8],
        message: &str,
        detail: String,
        session: Option<&str>,
        quiet: bool,
    ) -> Result<()> {
        let key: String = Sha256::digest(what).iter().map(|b| format!("{b:02x}")).collect();
        if self.settings().trusted_programs.contains(&key) {
            return Ok(());
        }
        if quiet {
            return Err(Error::Cancelled);
        }
        let prompt = Prompt::Confirm {
            title: "Run this program?".into(),
            message: message.into(),
            detail,
            confirm: "Run it".into(),
        };
        if self.prompter.ask(session, prompt).await? != serde_json::Value::Bool(true) {
            return Err(Error::Cancelled);
        }
        self.update_settings(|s| s.trusted_programs.push(key)).map(drop)
    }

    pub async fn launch(self: &Arc<Self>, node: &Node) -> Result<()> {
        match node.protocol {
            Protocol::App => {
                let program = node.app.program.trim();
                if program.is_empty() {
                    return Err(Error::invalid("Enter a program for this connection."));
                }
                let args = &node.app.args;
                let named = args.iter().any(|a| a.contains("{username}") || a.contains("{domain}"));
                let login = if named { self.resolve_login(node, None).await?.login } else { Login::default() };
                let filled = args.iter().map(|a| fill(a, node, &login)).collect::<Result<Vec<_>>>()?;
                // Normally the command is agreed to once for all entries that use it. If someone else can change the
                // values, or if a shell could read more into them than a name, the values are part of the question.
                let values = [&node.host, &node.name, &login.username, &login.domain];
                let special = node.share.is_some() || !values.into_iter().all(|v| is_name(v));
                let shown = (special && filled != *args).then_some(filled.as_slice());
                self.confirm_program(program, args, shown, "", None).await?;
                spawn(program, &filled)?;
                self.record_opened(node, &login.username);
                Ok(())
            }
            Protocol::Rdp => {
                // The other program would have to type a password that works once, and we do not give it any.
                if self.is_proxied(node)? {
                    return Err(Error::invalid(
                        "The proxy of Secret Server works in Postern's own tabs only. Turn off the other program for this connection.",
                    ));
                }
                let login = self.resolve_login(node, None).await?.login;
                let file = std::env::temp_dir().join(format!("postern-{}.rdp", new_id()));
                write_private(&file, &rdp_file(node, &login))?;
                let path = file.to_string_lossy().into_owned();
                let started = if cfg!(windows) {
                    spawn("mstsc", std::slice::from_ref(&path))
                } else if cfg!(target_os = "macos") {
                    spawn("/usr/bin/open", std::slice::from_ref(&path))
                } else {
                    ["xfreerdp3", "xfreerdp", "remmina"]
                        .iter()
                        .find(|p| find_program(p).is_some())
                        .ok_or_else(|| Error::Io("No RDP client was found. Install FreeRDP or Remmina.".into()))
                        .and_then(|p| spawn(p, std::slice::from_ref(&path)))
                };
                // The client has read the file long before this. It holds no password.
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    let _ = std::fs::remove_file(file);
                });
                started?;
                self.record_opened(node, &login.username);
                Ok(())
            }
            _ => Err(Error::invalid("This connection opens in a tab.")),
        }
    }
}

/// A host, user or display name that no shell would take for anything else.
pub(crate) fn is_name(text: &str) -> bool {
    !text.contains(" -") && text.chars().all(|c| c.is_alphanumeric() || " .,-_:@[]/+".contains(c))
}

/// The command as it would be typed, so that it is clear where one argument ends and the next begins.
fn shown(command: &[String], folder: &str) -> String {
    let plain = |s: &str| !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"');
    let words: Vec<String> = command.iter().map(|s| if plain(s) { s.clone() } else { format!("{s:?}") }).collect();
    let place = if folder.is_empty() { String::new() } else { format!("\nin {folder}") };
    words.join(" ") + &place
}

/// There is deliberately no `{password}`: other users can read command lines.
fn fill(argument: &str, node: &Node, login: &Login) -> Result<String> {
    let filled = argument
        .replace("{host}", &node.host)
        .replace("{port}", &node.port.map(|p| p.to_string()).unwrap_or_default())
        .replace("{username}", &login.username)
        .replace("{domain}", &login.domain)
        .replace("{name}", &node.name);
    // The command was agreed to with its placeholders. A host called "--config=..." must not change its meaning.
    if filled.starts_with('-') && !argument.starts_with('-') {
        return Err(Error::invalid(format!("{filled:?} would be read as an option by the program.")));
    }
    Ok(filled)
}

pub(crate) fn spawn(program: &str, args: &[String]) -> Result<()> {
    let path = find_program(program).ok_or_else(|| Error::NotFound(format!("The program {program:?}")))?;
    let mut child = std::process::Command::new(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::Io(format!("{program} could not be started: {e}")))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok(options.open(path)?.write_all(text.as_bytes())?)
}

/// `C:\` and nothing below it, as the list of drives in an `.rdp` file has it.
fn letter(path: &str) -> Option<String> {
    let mut chars = path.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    matches!(chars.as_str(), ":" | ":\\" | ":/").then(|| format!("{drive}:\\;"))
}

fn rdp_file(node: &Node, login: &Login) -> String {
    // A line break in a value could add settings of its own.
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let user =
        if login.domain.is_empty() { login.username.clone() } else { format!("{}\\{}", login.domain, login.username) };
    let mut lines = vec![
        format!("full address:s:{}:{}", clean(&node.host), node.port_or_default()),
        format!("username:s:{}", clean(&user)),
        format!("redirectclipboard:i:{}", u8::from(node.rdp.clipboard)),
        format!("audiomode:i:{}", if node.rdp.sound { 0 } else { 2 }),
        format!("administrative session:i:{}", u8::from(node.rdp.admin_session)),
        "authentication level:i:2".into(),
        "prompt for credentials:i:0".into(),
        format!("audiocapturemode:i:{}", u8::from(node.rdp.microphone)),
        format!("redirectprinters:i:{}", u8::from(node.rdp.printers)),
        format!("redirectsmartcards:i:{}", u8::from(node.rdp.smart_card)),
        format!("use multimon:i:{}", u8::from(node.rdp.all_monitors)),
        // Windows takes whole drives here. Folders are for the built-in client.
        format!("drivestoredirect:s:{}", node.rdp.drives.iter().filter_map(|d| letter(&d.path)).collect::<String>()),
    ];
    if !node.rdp.gateway.host.is_empty() {
        lines.push(format!("gatewayhostname:s:{}", clean(&node.rdp.gateway.host)));
        lines.push(format!("gatewayusagemethod:i:{}", if node.rdp.gateway.prefer_direct { 2 } else { 1 }));
        lines.push("gatewayprofileusagemethod:i:1".into());
    }
    lines.join("\r\n") + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_shown_without_ambiguity() {
        let shown = |command: &[&str], folder| shown(&command.iter().map(|s| (*s).into()).collect::<Vec<_>>(), folder);
        assert_eq!(shown(&["ssh", "-o", "A b", ""], "/tmp/x"), "ssh -o \"A b\" \"\"\nin /tmp/x");
        assert_eq!(shown(&["echo", "a\nrm"], ""), "echo \"a\\nrm\"");
    }

    #[test]
    fn values_that_a_shell_could_misread_are_noticed() {
        for good in ["", "web01.lan", "fe80::1", "[::1]", "Web server 2", "anna@corp", "Zürich, Büro"] {
            assert!(is_name(good), "{good}");
        }
        for bad in
            ["x; touch y", "$(id)", "`id`", "a|b", "a&b", "a>b", "x -o y", "a\nb", "%PATH%", "a'b", "a\"b", "a\\b"]
        {
            assert!(!is_name(bad), "{bad}");
        }
    }

    #[test]
    fn rdp_files_carry_no_password_and_no_injected_lines() {
        let mut node = Node { host: "srv\r\nalternate shell:s:cmd".into(), protocol: Protocol::Rdp, ..Node::default() };
        for path in ["D:\\", "C:\\Users", "/home/anna"] {
            node.rdp.drives.push(Drive { path: path.into(), ..Drive::default() });
        }
        let login = Login { username: "bob".into(), password: "tops3cret".into(), ..Login::default() };
        let text = rdp_file(&node, &login);
        assert!(!text.contains("tops3cret"));
        assert!(text.lines().any(|l| l == "drivestoredirect:s:D:\\;"), "{text}");
        assert!(!text.lines().any(|l| l.starts_with("alternate shell")));
    }
}
