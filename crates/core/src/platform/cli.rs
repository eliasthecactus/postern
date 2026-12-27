//! Systems that are reached through their own command-line programs: Docker, Kubernetes, Hyper-V, AWS, Azure and
//! Google Cloud. The program runs on this computer or on a server of an SSH connection, with the sign-in that it
//! has there. Postern never sees that.

use std::{collections::BTreeSet, fmt::Write, process::Stdio, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use portable_pty::CommandBuilder;
use serde_json::Value;
use tokio::{io::AsyncReadExt, sync::mpsc};

use super::{Asker, MAX_BODY, Machine, PlatformClient, remote, usable_address};
use crate::{
    error::{Error, Result},
    model::*,
    session::{Input, Session, pty, ssh},
    state::{Core, Resolved, find_program, program_path},
};

/// The program of Azure needs more than ten seconds even on a good day.
const PATIENCE: Duration = Duration::from_secs(120);
/// Bash if there is one. Small containers have only the other.
const SHELL: &str = "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi";
const VMCONNECT: u16 = 2179;

/// The console of a machine on Hyper-V, which is a remote desktop on the hypervisor.
pub(crate) struct Console {
    pub node: Node,
    pub login: Option<Resolved>,
    pub vm: String,
    /// With clipboard and a size that follows the window, if the machine is ready for that.
    pub enhanced: bool,
}

/// Something that a command names. Nothing in here can be an option or, on a server, a command of its own.
fn token(text: &str) -> Result<&str> {
    let good = !text.is_empty()
        && !text.starts_with('-')
        && text.chars().all(|c| c.is_alphanumeric() || "-_./:@()".contains(c));
    if good { Ok(text) } else { Err(Error::invalid("This entry is damaged. Refresh its folder.")) }
}

/// For the shell on a server.
fn quoted(words: &[String]) -> String {
    let plain = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@=,+".contains(c));
    let quote = |w: &String| if plain(w) { w.clone() } else { format!("'{}'", w.replace('\'', r"'\''")) };
    words.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// Text in a script for PowerShell, which takes some other characters for quotes, too.
fn powershell_text(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out + "'"
}

fn strings<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn group(id: String, name: &str) -> Machine {
    Machine { id, kind: "group", name: name.to_owned(), ..Machine::default() }
}

fn last_part(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

impl PlatformClient {
    /// The program with the options that choose what it works on.
    fn tool(&self) -> Result<Vec<String>> {
        let Platform { kind, program, scope, area, .. } = &self.platform;
        let (scope, area) = (scope.trim(), area.trim());
        if [scope, area].iter().any(|t| t.starts_with('-') || t.contains(char::is_control)) {
            return Err(Error::invalid("The settings of this folder contain characters that are not allowed there."));
        }
        let usual = match kind {
            PlatformKind::Docker => "docker",
            PlatformKind::Kubernetes => "kubectl",
            PlatformKind::Hyperv => "powershell",
            PlatformKind::Aws => "aws",
            PlatformKind::Azure => "az",
            PlatformKind::Gcloud => "gcloud",
            _ => return Err(Error::Internal("this platform has no program".into())),
        };
        let program = program.trim();
        // "sudo docker" are two words, and "C:\Program Files\..." is one.
        let mut words: Vec<String> = match program {
            "" => vec![usual.to_owned()],
            path if std::path::Path::new(path).is_file() => vec![path.to_owned()],
            words => words.split_whitespace().map(str::to_owned).collect(),
        };
        let mut option = |name: &str, value: &str| {
            if !value.is_empty() {
                words.extend([name.to_owned(), value.to_owned()]);
            }
        };
        match kind {
            PlatformKind::Docker => option("--context", scope),
            PlatformKind::Kubernetes => {
                option("--context", scope);
                option("--namespace", area);
            }
            PlatformKind::Aws => {
                option("--profile", scope);
                option("--region", area);
            }
            PlatformKind::Gcloud => option("--project", scope),
            // Azure wants its option at the end. That of Hyper-V is part of the script.
            _ => {}
        }
        Ok(words)
    }

    fn command(&self, args: &[&str]) -> Result<Vec<String>> {
        let mut words = self.tool()?;
        words.extend(args.iter().map(|a| (*a).to_owned()));
        let scope = self.platform.scope.trim();
        if self.platform.kind == PlatformKind::Azure && !scope.is_empty() {
            words.extend(["--subscription".to_owned(), scope.to_owned()]);
        }
        Ok(words)
    }

    /// The SSH connection to where the program runs, or nothing if that is here. Asks before the first time.
    async fn place(&self, who: Asker<'_>) -> Result<Option<Arc<ssh::SshConn>>> {
        who.core.agree(&self.node, true, who.session, who.quiet).await?;
        let gone = |e| match e {
            Error::NotFound(_) => Error::invalid(
                "The SSH connection on which the program of this folder runs is gone. Choose another one in its settings.",
            ),
            other => other,
        };
        let server = self.platform.run_on.as_deref().map(|id| who.core.node(id).map_err(gone)).transpose()?;
        if let Some(server) = &server
            && self.node.share.is_some()
            && server.share != self.node.share
        {
            return Err(Error::invalid("The SSH connection of this folder is not part of the shared vault."));
        }
        // The usual program is nothing that someone could have slipped into a vault. For a shared folder, the
        // question was asked above.
        if self.node.share.is_none() && !self.platform.program.trim().is_empty() {
            let mut shown = self.tool()?;
            if self.platform.kind == PlatformKind::Hyperv && !self.platform.scope.trim().is_empty() {
                shown.extend(["-ComputerName".into(), self.platform.scope.trim().to_owned()]);
            }
            let place = server.as_ref().map(|s| s.host.as_str());
            who.core.confirm_tool(&shown, place, who.session, who.quiet).await?;
        }
        let Some(server) = server else { return Ok(None) };
        if who.quiet && who.core.ssh_alive(&server).is_none() {
            return Err(Error::Cancelled);
        }
        who.core.ssh_connect(&server, who.session, 0).await.map(Some)
    }

    async fn run(&self, who: Asker<'_>, args: &[&str]) -> Result<String> {
        let words = self.command(args)?;
        let name = last_part(&words[0].replace('\\', "/")).to_owned();
        let conn = self.place(who).await?;
        // A question may have been open for a while.
        if !who.core.is_unlocked() {
            return Err(Error::Locked);
        }
        let work = async {
            match conn {
                None => here(&words).await,
                Some(conn) => there(&conn, &self.for_server(&words)).await,
            }
        };
        let late = |_| Error::Network(format!("{name} did not finish within {} seconds.", PATIENCE.as_secs()));
        let (ok, out, problem) = tokio::time::timeout(PATIENCE, work).await.map_err(late)??;
        if ok {
            return Ok(out);
        }
        let why = [problem.trim(), out.trim()].into_iter().find(|t| !t.is_empty()).unwrap_or("it did not say why");
        Err(Error::Protocol(format!("{name} failed: {}", why.chars().take(600).collect::<String>())))
    }

    /// PowerShell scripts are full of characters that the shell of a server would take for its own.
    fn for_server(&self, words: &[String]) -> String {
        match words.iter().position(|w| w == "-Command") {
            Some(at) if self.platform.kind == PlatformKind::Hyperv => {
                let script: Vec<u8> = words[at + 1].encode_utf16().flat_map(u16::to_le_bytes).collect();
                format!("{} -EncodedCommand {}", quoted(&words[..at]), STANDARD.encode(script))
            }
            _ => quoted(words),
        }
    }

    async fn json(&self, who: Asker<'_>, args: &[&str]) -> Result<Value> {
        let text = self.run(who, args).await?;
        let text = text.trim_start_matches('\u{feff}').trim();
        if text.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(text).map_err(|_| Error::Protocol(format!("The answer is not usable: {:.200}", text)))
    }

    async fn powershell(&self, who: Asker<'_>, script: &str) -> Result<Value> {
        let script = format!(
            "$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; \
             [Console]::OutputEncoding = [Text.Encoding]::UTF8; {script}"
        );
        self.json(who, &["-NoProfile", "-NonInteractive", "-Command", &script]).await
    }

    fn get_vm(&self, id: Option<&str>) -> Result<String> {
        let mut script = String::from("Get-VM");
        let scope = self.platform.scope.trim();
        if !scope.is_empty() {
            let _ = write!(script, " -ComputerName {}", powershell_text(scope));
        }
        if let Some(id) = id {
            let id =
                uuid::Uuid::parse_str(id).map_err(|_| Error::invalid("This entry is damaged. Refresh its folder."))?;
            let _ = write!(script, " -Id '{id}'");
        }
        Ok(script)
    }

    pub(super) async fn cli_list(&self, who: Asker<'_>) -> Result<Vec<Machine>> {
        match self.platform.kind {
            PlatformKind::Docker => {
                containers(&self.run(who, &["ps", "--all", "--no-trunc", "--format", "{{json .}}"]).await?)
            }
            PlatformKind::Kubernetes => {
                let mut args = vec!["get", "pods", "--output", "json"];
                if self.platform.area.trim().is_empty() {
                    args.push("--all-namespaces");
                }
                Ok(pods(&self.json(who, &args).await?))
            }
            PlatformKind::Hyperv => {
                let script = format!(
                    "$all = @({} | ForEach-Object {{ @{{ id = [string]$_.Id; name = $_.Name; state = [string]$_.State; \
                     addresses = @($_.NetworkAdapters | ForEach-Object {{ $_.IPAddresses }}) }} }}); \
                     ConvertTo-Json -Compress -Depth 4 -InputObject $all",
                    self.get_vm(None)?
                );
                Ok(hyperv(&self.powershell(who, &script).await?))
            }
            PlatformKind::Aws => {
                Ok(aws(&self.json(who, &["ec2", "describe-instances", "--output", "json", "--no-cli-pager"]).await?))
            }
            PlatformKind::Azure => {
                Ok(azure(&self.json(who, &["vm", "list", "--show-details", "--output", "json"]).await?))
            }
            PlatformKind::Gcloud => {
                Ok(gcloud(&self.json(who, &["compute", "instances", "list", "--format=json"]).await?))
            }
            _ => Err(Error::Internal("this platform has no program".into())),
        }
    }

    pub(super) async fn cli_power(&self, who: Asker<'_>, id: &str, action: &str) -> Result<()> {
        let sorry = |why: &str| Err(Error::Invalid(why.into()));
        match self.platform.kind {
            PlatformKind::Docker => {
                let name = token(id.strip_prefix("c/").unwrap_or_default())?;
                let paused = action == "start"
                    && self.run(who, &["inspect", "--format", "{{.State.Status}}", name]).await?.trim() == "paused";
                let verb = match action {
                    "start" if paused => "unpause",
                    "start" => "start",
                    "shutdown" => "stop",
                    "stop" => "kill",
                    "suspend" => "pause",
                    _ => "restart",
                };
                self.run(who, &[verb, name]).await?;
            }
            PlatformKind::Kubernetes => {
                return sorry("Kubernetes starts and stops pods by itself. Change the deployment instead.");
            }
            PlatformKind::Hyperv => {
                let vm = self.get_vm(Some(id))?;
                let verb = match action {
                    "start" => "if ($vm.State -eq 'Paused') { $vm | Resume-VM } else { $vm | Start-VM }",
                    "shutdown" => "$vm | Stop-VM",
                    "stop" => "$vm | Stop-VM -TurnOff",
                    "suspend" => "$vm | Save-VM",
                    "reboot" => "$vm | Stop-VM; $vm | Start-VM",
                    _ => "$vm | Restart-VM -Force",
                };
                self.powershell(who, &format!("$vm = {vm}; {verb}")).await?;
            }
            PlatformKind::Aws => {
                let id = token(id)?;
                let mut args = match action {
                    "start" => vec!["ec2", "start-instances"],
                    "shutdown" => vec!["ec2", "stop-instances"],
                    "stop" => vec!["ec2", "stop-instances", "--force"],
                    "suspend" => vec!["ec2", "stop-instances", "--hibernate"],
                    _ => vec!["ec2", "reboot-instances"],
                };
                args.extend(["--instance-ids", id, "--output", "json", "--no-cli-pager"]);
                self.run(who, &args).await?;
            }
            PlatformKind::Azure => {
                let id = token(id)?;
                let mut args = match action {
                    "start" => vec!["vm", "start"],
                    // A machine that is only stopped still costs as much as a running one.
                    "shutdown" => vec!["vm", "deallocate"],
                    "stop" => vec!["vm", "stop", "--skip-shutdown"],
                    "suspend" => vec!["vm", "deallocate", "--hibernate", "true"],
                    "reboot" => vec!["vm", "restart"],
                    _ => vec!["vm", "restart", "--force"],
                };
                args.extend(["--ids", id, "--no-wait"]);
                if args.contains(&"--force") {
                    args.pop();
                }
                self.run(who, &args).await?;
            }
            PlatformKind::Gcloud => {
                let (zone, name) = zoned(id)?;
                let verb = match action {
                    "start" => {
                        let state =
                            ["compute", "instances", "describe", name, "--zone", zone, "--format=value(status)"];
                        if self.run(who, &state).await?.trim() == "SUSPENDED" { "resume" } else { "start" }
                    }
                    "shutdown" | "stop" => "stop",
                    "suspend" => "suspend",
                    _ => "reset",
                };
                self.run(who, &["compute", "instances", verb, name, "--zone", zone, "--quiet"]).await?;
            }
            _ => return sorry("This is not possible here."),
        }
        Ok(())
    }

    /// The command for a shell in a machine, or for following the output of a container.
    fn shell(&self, id: &str, logs: bool) -> Result<Vec<String>> {
        if logs && !matches!(self.platform.kind, PlatformKind::Docker | PlatformKind::Kubernetes) {
            return Err(Error::invalid("Only containers have an output to follow."));
        }
        match self.platform.kind {
            PlatformKind::Docker => {
                let name = token(id.strip_prefix("c/").unwrap_or_default())?;
                if logs {
                    return self.command(&["logs", "--follow", "--tail", "2000", name]);
                }
                self.command(&["exec", "-it", "-e", "TERM=xterm-256color", name, "sh", "-c", SHELL])
            }
            PlatformKind::Kubernetes => {
                let parts: Vec<&str> = id.strip_prefix("pod/").unwrap_or_default().split('/').collect();
                let (space, pod, container) = match parts.as_slice() {
                    [space, pod] => (token(space)?, token(pod)?, None),
                    [space, pod, container] => (token(space)?, token(pod)?, Some(token(container)?)),
                    _ => return Err(Error::invalid("This entry is damaged. Refresh its folder.")),
                };
                let mut args = if logs {
                    vec!["logs", "--follow", "--tail", "2000", "--namespace", space, pod]
                } else {
                    vec!["exec", "--stdin", "--tty", "--namespace", space, pod]
                };
                args.extend(container.into_iter().flat_map(|c| ["--container", c]));
                if !logs {
                    args.extend(["--", "sh", "-c", SHELL]);
                }
                self.command(&args)
            }
            PlatformKind::Aws => self.command(&["ssm", "start-session", "--target", token(id)?]),
            PlatformKind::Azure => self.command(&["ssh", "vm", "--ids", token(id)?]),
            PlatformKind::Gcloud => {
                let (zone, name) = zoned(id)?;
                self.command(&["compute", "ssh", name, "--zone", zone])
            }
            _ => Err(Error::invalid("There is no shell for this machine. Open its console, or use SSH or RDP.")),
        }
    }
}

fn zoned(id: &str) -> Result<(&str, &str)> {
    let (zone, name) =
        id.split_once('/').ok_or_else(|| Error::invalid("This entry is damaged. Refresh its folder."))?;
    Ok((token(zone)?, token(name)?))
}

type Outcome = (bool, String, String);

async fn here(words: &[String]) -> Result<Outcome> {
    let mut command = tokio::process::Command::new(located(&words[0])?);
    command.args(&words[1..]).env("PATH", program_path());
    #[cfg(windows)]
    {
        // Otherwise a black window flashes up each time.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let failed = |e: std::io::Error| Error::Io(format!("{} could not be started: {e}", words[0]));
    let mut child = command.spawn().map_err(failed)?;
    let (stdout, stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let read = async |mut pipe: Box<dyn tokio::io::AsyncRead + Unpin + Send>, limit: usize| {
        let mut data = Vec::new();
        (&mut pipe).take(limit as u64 + 1).read_to_end(&mut data).await?;
        if data.len() > limit {
            return Err(Error::Protocol("The answer is too long.".into()));
        }
        Ok(String::from_utf8_lossy(&data).into_owned())
    };
    let (out, problem) = tokio::try_join!(read(Box::new(stdout), MAX_BODY), read(Box::new(stderr), 1 << 20))?;
    Ok((child.wait().await?.success(), out, problem))
}

async fn there(conn: &ssh::SshConn, command: &str) -> Result<Outcome> {
    use russh::ChannelMsg;
    let mut channel = conn.open_channel().await?;
    channel.exec(true, command).await?;
    channel.eof().await?;
    let (mut out, mut problem, mut ok) = (Vec::new(), Vec::new(), false);
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => out.extend_from_slice(&data),
            ChannelMsg::ExtendedData { data, .. } => problem.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => ok = exit_status == 0,
            ChannelMsg::Failure => {
                return Err(Error::Protocol("The server does not run single commands for this account.".into()));
            }
            _ => {}
        }
        if out.len() + problem.len() > MAX_BODY {
            return Err(Error::Protocol("The answer is too long.".into()));
        }
    }
    let text = |data: Vec<u8>| String::from_utf8_lossy(&data).into_owned();
    Ok((ok, text(out), text(problem)))
}

fn located(program: &str) -> Result<std::path::PathBuf> {
    find_program(program).ok_or_else(|| {
        Error::Invalid(format!(
            "The program {program:?} was not found on this computer. Install it, or choose a server where it runs in the settings of the folder."
        ))
    })
}

/// One line of JSON per container. Podman uses other names and types for some of it.
fn containers(text: &str) -> Result<Vec<Machine>> {
    let (mut found, mut projects) = (Vec::new(), BTreeSet::new());
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let item: Value = serde_json::from_str(line)
            .map_err(|_| Error::Protocol(format!("The answer is not usable: {line:.200}")))?;
        let name = item["Names"].as_str().or_else(|| item["Names"][0].as_str()).unwrap_or_default();
        let name = name.split(',').next().unwrap_or_default().trim_start_matches('/');
        if name.is_empty() {
            continue;
        }
        const PROJECT: &str = "com.docker.compose.project";
        let project = match &item["Labels"] {
            Value::String(labels) => {
                labels.split(',').find_map(|l| l.strip_prefix(PROJECT)?.strip_prefix('=')).unwrap_or_default()
            }
            labels => labels[PROJECT].as_str().unwrap_or_default(),
        };
        let place = (!project.is_empty()).then(|| format!("p/{project}"));
        projects.extend(place.clone().map(|id| (id, project.to_owned())));
        // "docker.io/library/nginx:1.29@sha256:..." is "nginx:1.29" to everyone.
        let image = last_part(strings(&item, "Image").split('@').next().unwrap_or_default());
        found.push(Machine {
            // Its number changes with every update of the image, and the name does not.
            id: format!("c/{name}"),
            kind: "container",
            name: name.to_owned(),
            group: place,
            protocol: Protocol::Container,
            tags: [image].iter().filter(|t| !t.is_empty()).map(|t| (*t).to_owned()).collect(),
            power: match strings(&item, "State") {
                "running" | "restarting" => "on",
                "paused" => "suspended",
                "" => "",
                _ => "off",
            },
            ..Machine::default()
        });
    }
    found.extend(projects.into_iter().map(|(id, name)| group(id, &name)));
    Ok(found)
}

fn pods(answer: &Value) -> Vec<Machine> {
    let (mut found, mut spaces) = (Vec::new(), BTreeSet::new());
    for item in list(&answer["items"]) {
        let (meta, phase) = (&item["metadata"], strings(&item["status"], "phase"));
        let (space, pod) = (strings(meta, "namespace"), strings(meta, "name"));
        // Jobs that are done stay in the list for a long time.
        if pod.is_empty() || space.is_empty() || matches!(phase, "Succeeded" | "Failed") {
            continue;
        }
        spaces.insert(space.to_owned());
        let containers: Vec<&str> = list(&item["spec"]["containers"]).map(|c| strings(c, "name")).collect();
        let labels = &meta["labels"];
        let app = ["app.kubernetes.io/name", "app", "k8s-app"].iter().find_map(|l| labels[l].as_str());
        for container in &containers {
            let several = containers.len() > 1;
            found.push(Machine {
                id: if several { format!("pod/{space}/{pod}/{container}") } else { format!("pod/{space}/{pod}") },
                kind: "container",
                name: if several { format!("{pod} ({container})") } else { pod.to_owned() },
                group: Some(format!("ns/{space}")),
                protocol: Protocol::Container,
                tags: app.into_iter().map(str::to_owned).collect(),
                power: if phase == "Running" { "on" } else { "off" },
                ..Machine::default()
            });
        }
    }
    found.extend(spaces.into_iter().map(|s| group(format!("ns/{s}"), &s)));
    found
}

fn hyperv(answer: &Value) -> Vec<Machine> {
    // An older PowerShell leaves out the brackets around a single one.
    let all = answer.as_array().cloned().unwrap_or_else(|| vec![answer.clone()]);
    let machines = all.iter().filter(|m| !strings(m, "id").is_empty()).map(|m| Machine {
        id: strings(m, "id").to_lowercase(),
        kind: "vm",
        name: strings(m, "name").to_owned(),
        protocol: Protocol::Hyperv,
        host: usable_address(list(&m["addresses"]).filter_map(|a| a.as_str().map(str::to_owned))),
        power: match strings(m, "state") {
            "Running" | "Starting" | "Stopping" | "RunningCritical" => "on",
            "Paused" | "Saved" | "Saving" | "Pausing" | "Resuming" => "suspended",
            _ => "off",
        },
        ..Machine::default()
    });
    machines.collect()
}

/// A machine in a cloud. Its screen is not to be had, so it opens the way its system is usually reached.
fn cloud(id: &str, name: &str, windows: bool, host: &str, power: &'static str) -> Machine {
    Machine {
        id: id.to_owned(),
        kind: "vm",
        name: if name.is_empty() { id.to_owned() } else { name.to_owned() },
        protocol: if windows { Protocol::Rdp } else { Protocol::Ssh },
        host: host.to_owned(),
        power,
        ..Machine::default()
    }
}

fn first<'a>(options: impl IntoIterator<Item = &'a str>) -> &'a str {
    options.into_iter().map(str::trim).find(|t| !t.is_empty()).unwrap_or_default()
}

fn aws(answer: &Value) -> Vec<Machine> {
    let machines = list(&answer["Reservations"]).flat_map(|r| list(&r["Instances"]));
    let machines = machines.filter_map(|m| {
        let state = strings(&m["State"], "Name");
        // These are gone. The list has them for another hour.
        if matches!(state, "terminated" | "shutting-down") {
            return None;
        }
        let name = list(&m["Tags"]).find(|t| t["Key"] == "Name").map(|t| strings(t, "Value")).unwrap_or_default();
        let host = first([strings(m, "PublicIpAddress"), strings(m, "PrivateIpAddress")]);
        let windows = strings(m, "Platform").eq_ignore_ascii_case("windows");
        let power = if matches!(state, "running" | "pending") { "on" } else { "off" };
        let mut machine = cloud(strings(m, "InstanceId"), name, windows, host, power);
        machine.tags = vec![strings(m, "InstanceType").to_owned()];
        Some(machine)
    });
    machines.filter(|m| !m.id.is_empty()).collect()
}

fn azure(answer: &Value) -> Vec<Machine> {
    let (mut found, mut groups) = (Vec::new(), BTreeSet::new());
    for m in list(answer) {
        let (id, resources) = (strings(m, "id").to_lowercase(), strings(m, "resourceGroup"));
        if id.is_empty() {
            continue;
        }
        let one = |key| strings(m, key).split(',').next().unwrap_or_default();
        let windows = strings(&m["storageProfile"]["osDisk"], "osType").eq_ignore_ascii_case("windows");
        let power = match strings(m, "powerState") {
            "VM running" | "VM starting" => "on",
            "" => "",
            _ => "off",
        };
        let mut machine = cloud(&id, strings(m, "name"), windows, first([one("publicIps"), one("privateIps")]), power);
        if !resources.is_empty() {
            machine.group = Some(format!("rg/{}", resources.to_lowercase()));
            groups.insert((resources.to_lowercase(), resources.to_owned()));
        }
        found.push(machine);
    }
    let mut seen = BTreeSet::new();
    groups.retain(|(id, _)| seen.insert(id.clone()));
    found.extend(groups.into_iter().map(|(id, name)| group(format!("rg/{id}"), &name)));
    found
}

fn gcloud(answer: &Value) -> Vec<Machine> {
    let machines = list(answer).filter(|m| !strings(m, "name").is_empty()).map(|m| {
        let (name, zone) = (strings(m, "name"), last_part(strings(m, "zone")));
        let cards: Vec<&Value> = list(&m["networkInterfaces"]).collect();
        let outside = cards.iter().flat_map(|c| list(&c["accessConfigs"])).map(|a| strings(a, "natIP"));
        let inside = cards.iter().map(|c| strings(c, "networkIP"));
        let host = first(outside.chain(inside));
        let licenses = list(&m["disks"]).flat_map(|d| list(&d["licenses"])).filter_map(Value::as_str);
        let windows = licenses.into_iter().any(|l| l.contains("windows"));
        let power = match strings(m, "status") {
            "RUNNING" | "STAGING" | "PROVISIONING" => "on",
            "SUSPENDED" | "SUSPENDING" => "suspended",
            _ => "off",
        };
        let mut machine = cloud(&format!("{zone}/{name}"), name, windows, host, power);
        machine.tags = vec![zone.to_owned()];
        machine
    });
    machines.collect()
}

/// A tab with a shell in a container or machine.
pub(crate) async fn run(core: &Arc<Core>, session: &Arc<Session>, rx: mpsc::Receiver<Input>) -> Result<()> {
    session.progress("Connecting");
    let remote = remote(&session.node)?;
    let client = core.platform_client(&remote.platform_id)?;
    let words = client.shell(&remote.id, session.request.view.as_deref() == Some("logs"))?;
    let who = Asker { core, session: Some(&session.id), quiet: false };
    match client.place(who).await? {
        None => {
            let mut command = CommandBuilder::new(located(&words[0])?);
            command.args(&words[1..]);
            command.env("PATH", program_path());
            pty::start(core, session, rx, command).await
        }
        Some(conn) => ssh::shell(core, session, &conn, rx, Some(quoted(&words))).await,
    }
}

pub(crate) async fn console(core: &Arc<Core>, session: &Arc<Session>) -> Result<Console> {
    let remote = remote(&session.node)?;
    let client = core.platform_client(&remote.platform_id)?;
    if client.platform.kind != PlatformKind::Hyperv {
        return Err(Error::invalid("This entry does not belong to Hyper-V."));
    }
    let vm =
        uuid::Uuid::parse_str(&remote.id).map_err(|_| Error::invalid("This entry is damaged. Refresh its folder."))?;
    let who = Asker { core, session: Some(&session.id), quiet: false };
    who.core.agree(&client.node, true, who.session, false).await?;
    let folder = &client.node;
    let scope = client.platform.scope.trim();
    // The hypervisor is another computer, the server of an SSH connection, or this computer. Through SSH, its port
    // for consoles does not even have to be open for others.
    let (host, via) = match &client.platform.run_on {
        _ if !scope.is_empty() => (scope.to_owned(), Via::Inherit),
        Some(id) => (core.node(id)?.host, Via::Ssh { connection_id: id.clone() }),
        None => ("localhost".to_owned(), Via::Direct),
    };
    let own = cfg!(windows) && host == "localhost" && matches!(client.platform.login(), Auth::Inherit | Auth::None);
    let login = if own { None } else { Some(client.login(who).await?) };
    let node = Node {
        id: session.node.id.clone(),
        name: session.node.name.clone(),
        share: folder.share.clone(),
        parent: Some(folder.id.clone()),
        host,
        port: Some(VMCONNECT),
        via,
        protocol: Protocol::Rdp,
        rdp: session.node.rdp.clone(),
        ..Node::default()
    };
    let enhanced = session.request.view.as_deref() == Some("enhanced");
    Ok(Console { node, login, vm: vm.to_string(), enhanced })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn names(machines: &[Machine]) -> Vec<(&str, &str, &str, &str)> {
        machines.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.host.as_str(), m.power)).collect()
    }

    fn client(kind: PlatformKind, change: impl FnOnce(&mut Platform)) -> PlatformClient {
        let mut platform = Platform { kind, ..Platform::default() };
        change(&mut platform);
        PlatformClient::new(Node { platform: Some(platform), ..Node::default() }).unwrap()
    }

    #[test]
    fn docker_and_podman_are_understood() {
        let text = r#"
{"ID":"1f","Image":"docker.io/library/nginx:1.29","Names":"shop-web-1","State":"running","Labels":"a=b,com.docker.compose.project=shop"}
{"ID":"2f","Image":"postgres@sha256:00","Names":"db","State":"exited","Labels":""}
{"Id":"3f","Image":"alpine","Names":["pod"],"State":"paused","Labels":{"com.docker.compose.project":"shop"}}
"#;
        let found = containers(text).unwrap();
        assert_eq!(
            names(&found),
            [
                ("c/shop-web-1", "shop-web-1", "", "on"),
                ("c/db", "db", "", "off"),
                ("c/pod", "pod", "", "suspended"),
                ("p/shop", "shop", "", ""),
            ]
        );
        assert_eq!((found[0].group.as_deref(), &found[0].tags), (Some("p/shop"), &vec!["nginx:1.29".to_owned()]));
        assert_eq!(found[1].tags, ["postgres"]);
        assert!(containers("Cannot connect").is_err() && containers("").unwrap().is_empty());
    }

    #[test]
    fn pods_are_in_their_namespaces() {
        let pod = |name: &str, phase: &str, containers: &[&str]| {
            let containers: Vec<_> = containers.iter().map(|c| json!({ "name": c })).collect();
            json!({ "metadata": { "name": name, "namespace": "shop", "labels": { "app": "web" } },
                    "spec": { "containers": containers }, "status": { "phase": phase } })
        };
        let all =
            [pod("web-1", "Running", &["web"]), pod("job", "Succeeded", &["x"]), pod("two", "Pending", &["a", "b"])];
        let found = pods(&json!({ "items": all }));
        assert_eq!(
            names(&found),
            [
                ("pod/shop/web-1", "web-1", "", "on"),
                ("pod/shop/two/a", "two (a)", "", "off"),
                ("pod/shop/two/b", "two (b)", "", "off"),
                ("ns/shop", "shop", "", ""),
            ]
        );
        let kube = client(PlatformKind::Kubernetes, |p| p.scope = "prod".into());
        let words = kube.shell("pod/shop/two/b", false).unwrap();
        assert_eq!(
            words[..11].join(" "),
            "kubectl --context prod exec --stdin --tty --namespace shop two --container b"
        );
        assert!(kube.shell("pod/shop/--help", false).is_err() && kube.shell("pod/shop", false).is_err());
    }

    #[test]
    fn machines_in_clouds_have_an_address_and_a_system() {
        let found = aws(&json!({ "Reservations": [{ "Instances": [
            { "InstanceId": "i-1", "State": { "Name": "running" }, "PublicIpAddress": "203.0.113.5",
              "PrivateIpAddress": "10.0.0.5", "Tags": [{ "Key": "Name", "Value": "web" }] },
            { "InstanceId": "i-2", "State": { "Name": "stopped" }, "PrivateIpAddress": "10.0.0.6", "Platform": "windows" },
            { "InstanceId": "i-3", "State": { "Name": "terminated" } },
        ] }] }));
        assert_eq!(names(&found), [("i-1", "web", "203.0.113.5", "on"), ("i-2", "i-2", "10.0.0.6", "off")]);
        assert_eq!((found[0].protocol, found[1].protocol), (Protocol::Ssh, Protocol::Rdp));

        let id = "/subscriptions/1/resourceGroups/Shop/providers/Microsoft.Compute/virtualMachines/web";
        let found = azure(&json!([{ "id": id, "name": "web", "resourceGroup": "Shop", "powerState": "VM deallocated",
            "publicIps": "", "privateIps": "10.1.0.4,10.1.0.5", "storageProfile": { "osDisk": { "osType": "Linux" } } }]));
        assert_eq!(names(&found), [(&*id.to_lowercase(), "web", "10.1.0.4", "off"), ("rg/shop", "Shop", "", "")]);
        let az = client(PlatformKind::Azure, |p| p.scope = "Test".into());
        assert_eq!(az.shell(&found[0].id, false).unwrap()[5..], ["--subscription", "Test"]);

        let found = gcloud(&json!([{ "name": "web", "zone": "https://x/zones/europe-west6-a", "status": "SUSPENDED",
            "networkInterfaces": [{ "networkIP": "10.2.0.2", "accessConfigs": [{ "natIP": "203.0.113.9" }] }] }]));
        assert_eq!(names(&found), [("europe-west6-a/web", "web", "203.0.113.9", "suspended")]);
    }

    #[test]
    fn hyperv_lists_one_or_many() {
        let one = json!({ "id": "0A1B", "name": "dc", "state": "Running", "addresses": ["fe80::1", "10.3.0.2"] });
        assert_eq!(names(&hyperv(&one)), [("0a1b", "dc", "10.3.0.2", "on")]);
        assert_eq!(hyperv(&json!([one, one])).len(), 2);
        assert!(hyperv(&Value::Null).is_empty());
        let hv = client(PlatformKind::Hyperv, |p| p.scope = "it's".into());
        assert_eq!(hv.get_vm(None).unwrap(), "Get-VM -ComputerName 'it''s'");
        assert!(hv.get_vm(Some("1' ; Remove-VM")).is_err());
        let words = ["powershell", "-NoProfile", "-Command", "a'b"].map(str::to_owned);
        assert_eq!(hv.for_server(&words), "powershell -NoProfile -EncodedCommand YQAnAGIA");
    }

    #[test]
    fn names_never_become_options_or_commands() {
        for bad in ["", "-v", "a b", "a;b", "$(id)", "a'b", "a\nb"] {
            assert!(token(bad).is_err(), "{bad:?}");
        }
        let words = ["docker", "a b", "it's", "$(id)", ""].map(str::to_owned);
        assert_eq!(quoted(&words), r"docker 'a b' 'it'\''s' '$(id)' ''");
        let docker = |scope: &str, program: &str| {
            client(PlatformKind::Docker, |p| (p.scope, p.program) = (scope.into(), program.into())).command(&["ps"])
        };
        assert_eq!(docker("prod", "sudo -n docker").unwrap().join(" "), "sudo -n docker --context prod ps");
        assert!(docker("--host=x", "").is_err() && docker("a\nb", "").is_err());
    }
}
