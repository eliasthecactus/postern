//! vCenter and ESXi through their common SOAP API, which every edition has.

use std::{collections::HashMap, time::Instant};

use bytes::Bytes;
use http_body_util::Full;
use hyper::{Method, header};
use quick_xml::escape::escape;

use super::{Access, Asker, MAX_MACHINES, Machine, PlatformClient, encode, too_many};
use crate::{
    error::{Error, Result},
    import::xml::{self, Element},
    model::*,
    secret::Secret,
    state::Resolved,
};

const PAGE: usize = 500;

/// An object of the system, by type and id.
fn object(tag: &str, reference: &Element) -> String {
    let kind = reference.attr("type");
    format!("<{tag} type=\"{}\">{}</{tag}>", escape(kind), escape(reference.text.trim()))
}

fn named(tag: &str, kind: &str, id: &str) -> String {
    format!("<{tag} type=\"{kind}\">{}</{tag}>", escape(id))
}

fn missing(what: &str) -> Error {
    Error::Protocol(format!("The answer of the system has no {what}. Is this a vCenter or an ESXi host?"))
}

impl PlatformClient {
    /// One call. `Ok(Err(fault))` is an answer that says no.
    async fn soap(
        &self,
        who: Asker<'_>,
        cookie: &str,
        body: &str,
    ) -> Result<std::result::Result<(Element, Option<String>), (String, String)>> {
        let envelope = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><soapenv:Envelope xmlns:soapenv=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><soapenv:Body>{body}</soapenv:Body></soapenv:Envelope>"
        );
        let mut request = self
            .request(Method::POST, &format!("{}/sdk", self.base()))
            .header(header::CONTENT_TYPE, "text/xml; charset=utf-8")
            .header("SOAPAction", "urn:vim25/6.5");
        if !cookie.is_empty() {
            request = request.header(header::COOKIE, cookie);
        }
        let request = request.body(Full::new(Bytes::from(envelope))).map_err(|e| Error::invalid(e.to_string()))?;
        let reply = self.send(who, request).await?;
        let session = reply.headers.get_all(header::SET_COOKIE).iter().filter_map(|c| c.to_str().ok());
        let session = session
            .filter_map(|c| c.split(';').next())
            .find(|c| c.starts_with("vmware_soap_session="))
            .map(str::to_owned);
        let answer = xml::parse(&reply.text()).map_err(|_| missing("content"))?;
        let body = answer.child("Body").and_then(|b| b.children.first()).ok_or_else(|| missing("content"))?;
        if body.name == "Fault" {
            let kind =
                body.child("detail").and_then(|d| d.children.first()).map(|c| c.name.clone()).unwrap_or_default();
            return Ok(Err((kind, body.get("faultstring").to_owned())));
        }
        Ok(Ok((body.clone(), session)))
    }

    pub(super) async fn vsphere_sign_in(&self, who: Asker<'_>, resolved: Resolved) -> Result<Access> {
        let login = &resolved.login;
        let body = format!(
            "<Login xmlns=\"urn:vim25\">{}<userName>{}</userName><password>{}</password></Login>",
            named("_this", "SessionManager", &self.vsphere_content(who).await?.0),
            escape(&login.username),
            escape(login.password.expose())
        );
        match self.soap(who, "", &body).await? {
            Ok((_, Some(cookie))) => Ok(Access {
                token: Secret::new(cookie),
                extra: String::new(),
                username: login.username.clone(),
                since: Instant::now(),
                _login: resolved,
            }),
            Ok(_) => Err(missing("session")),
            Err((_, why)) => Err(Error::Auth(format!("Signing in was refused: {why}"))),
        }
    }

    /// The ids of the parts of the system. They differ between vCenter and ESXi.
    async fn vsphere_content(&self, who: Asker<'_>) -> Result<(String, Element)> {
        let body = format!(
            "<RetrieveServiceContent xmlns=\"urn:vim25\">{}</RetrieveServiceContent>",
            named("_this", "ServiceInstance", "ServiceInstance")
        );
        let (answer, _) = self.soap(who, "", &body).await?.map_err(|(_, why)| Error::Protocol(why))?;
        let content = answer.child("returnval").ok_or_else(|| missing("service content"))?.clone();
        Ok((content.get("sessionManager").to_owned(), content))
    }

    async fn vsphere(&self, who: Asker<'_>, body: &str, doing: &str) -> Result<Element> {
        let mut again = true;
        loop {
            let access = self.access(who).await?;
            match self.soap(who, access.token.expose(), body).await? {
                Ok((answer, _)) => return Ok(answer),
                Err((kind, _)) if again && kind.contains("NotAuthenticated") => {
                    self.forget(&access).await;
                    again = false;
                }
                Err((_, why)) => return Err(Error::Protocol(format!("{doing} failed: {why}"))),
            }
        }
    }

    /// Reads properties of everything in a view, page by page.
    async fn vsphere_properties(&self, who: Asker<'_>, collector: &Element, specs: &str) -> Result<Vec<Element>> {
        let doing = "Reading the machines";
        let this = object("_this", collector);
        let body = format!(
            "<RetrievePropertiesEx xmlns=\"urn:vim25\">{this}<specSet>{specs}</specSet><options><maxObjects>{PAGE}</maxObjects></options></RetrievePropertiesEx>"
        );
        let mut answer = self.vsphere(who, &body, doing).await?;
        let mut all = Vec::new();
        loop {
            let Some(page) = answer.children.into_iter().find(|c| c.name == "returnval") else { return Ok(all) };
            let token = page.get("token").to_owned();
            let before = all.len();
            all.extend(page.children.into_iter().filter(|c| c.name == "objects"));
            // A page with nothing on it would let this go on forever too.
            if token.is_empty() || all.len() == before {
                return Ok(all);
            }
            // There are folders next to the machines.
            if all.len() > 2 * MAX_MACHINES {
                return Err(too_many());
            }
            let body = format!(
                "<ContinueRetrievePropertiesEx xmlns=\"urn:vim25\">{this}<token>{}</token></ContinueRetrievePropertiesEx>",
                escape(&token)
            );
            answer = self.vsphere(who, &body, doing).await?;
        }
    }

    pub(super) async fn vsphere_list(&self, who: Asker<'_>) -> Result<Vec<Machine>> {
        let (_, content) = self.vsphere_content(who).await?;
        let part = |name: &str| content.child(name).ok_or_else(|| missing(name));
        let (collector, root, views) = (part("propertyCollector")?, part("rootFolder")?, part("viewManager")?);
        let body = format!(
            "<CreateContainerView xmlns=\"urn:vim25\">{}{}<type>VirtualMachine</type><type>Folder</type><recursive>true</recursive></CreateContainerView>",
            object("_this", views),
            object("container", root)
        );
        let view = self.vsphere(who, &body, "Reading the machines").await?;
        let view = view.child("returnval").ok_or_else(|| missing("view"))?;
        let paths = |kind: &str, list: &[&str]| {
            let all: String = list.iter().map(|p| format!("<pathSet>{p}</pathSet>")).collect();
            format!("<propSet><type>{kind}</type>{all}</propSet>")
        };
        let specs = format!(
            "{}{}<objectSet>{}<skip>true</skip><selectSet xsi:type=\"TraversalSpec\"><name>view</name><type>ContainerView</type><path>view</path><skip>false</skip></selectSet></objectSet>",
            paths(
                "VirtualMachine",
                &["name", "parent", "runtime.powerState", "guest.ipAddress", "config.guestId", "config.template"]
            ),
            paths("Folder", &["name", "parent"]),
            object("obj", view)
        );
        let found = self.vsphere_properties(who, collector, &specs).await;
        let _ = self
            .vsphere(who, &format!("<DestroyView xmlns=\"urn:vim25\">{}</DestroyView>", object("_this", view)), "")
            .await;
        Ok(machines(&found?))
    }

    /// Waits a moment for the task, because only its result says why something was not possible.
    async fn vsphere_task(&self, who: Asker<'_>, collector: &Element, task: &Element) -> Result<()> {
        let specs = format!(
            "<propSet><type>Task</type><pathSet>info.state</pathSet><pathSet>info.error</pathSet></propSet><objectSet>{}</objectSet>",
            object("obj", task)
        );
        for _ in 0..20 {
            let found = self.vsphere_properties(who, collector, &specs).await?;
            let info: HashMap<&str, &Element> = found.first().map(properties).unwrap_or_default();
            match info.get("info.state").map(|s| s.text.trim()) {
                Some("success") => return Ok(()),
                Some("error") => {
                    let why = info.get("info.error").map_or("", |e| e.get("localizedMessage"));
                    return Err(Error::Protocol(format!("That failed: {why}")));
                }
                _ => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
            }
        }
        Ok(())
    }

    pub(super) async fn vsphere_power(&self, who: Asker<'_>, id: &str, action: &str) -> Result<()> {
        let call = match action {
            "start" => "PowerOnVM_Task",
            "stop" => "PowerOffVM_Task",
            "reset" => "ResetVM_Task",
            "suspend" => "SuspendVM_Task",
            // These two ask the system inside, through VMware Tools.
            "shutdown" => "ShutdownGuest",
            _ => "RebootGuest",
        };
        let body = format!("<{call} xmlns=\"urn:vim25\">{}</{call}>", named("_this", "VirtualMachine", id));
        let answer = self.vsphere(who, &body, "That").await?;
        let Some(task) = answer.child("returnval") else { return Ok(()) };
        let (_, content) = self.vsphere_content(who).await?;
        let collector = content.child("propertyCollector").ok_or_else(|| missing("propertyCollector"))?;
        self.vsphere_task(who, collector, task).await
    }

    /// An address that opens the console: in VMware Remote Console with a ticket that works once, or the
    /// page of the machine in the browser.
    pub(super) async fn vsphere_console(&self, who: Asker<'_>, id: &str, browser: bool) -> Result<String> {
        let (manager, content) = self.vsphere_content(who).await?;
        if browser {
            let about = content.child("about").ok_or_else(|| missing("about"))?;
            let base = format!("{}://{}/ui", self.url.scheme(), self.authority());
            return Ok(if about.get("apiType") == "HostAgent" {
                format!("{base}/#/console/{}", encode(id))
            } else {
                format!(
                    "{base}/app/vm;nav=v/urn:vmomi:VirtualMachine:{}:{}/summary",
                    encode(id),
                    encode(about.get("instanceUuid"))
                )
            });
        }
        let body = format!(
            "<AcquireCloneTicket xmlns=\"urn:vim25\">{}</AcquireCloneTicket>",
            named("_this", "SessionManager", &manager)
        );
        let answer = self.vsphere(who, &body, "Asking for a console").await?;
        let ticket = answer.get("returnval").to_owned();
        Ok(format!("vmrc://clone:{}@{}/?moid={}", encode(&ticket), self.authority(), encode(id)))
    }
}

fn properties(object: &Element) -> HashMap<&str, &Element> {
    let sets = object.children.iter().filter(|c| c.name == "propSet");
    sets.filter_map(|p| Some((p.get("name"), p.child("val")?))).collect()
}

fn machines(objects: &[Element]) -> Vec<Machine> {
    struct Folder<'a> {
        name: &'a str,
        parent: Option<&'a str>,
    }
    let mut folders: HashMap<&str, Folder<'_>> = HashMap::new();
    let mut out = Vec::new();
    for object in objects {
        let Some(id) = object.child("obj") else { continue };
        let found = properties(object);
        let text = |name: &str| found.get(name).map_or("", |v| v.text.trim());
        let parent = found.get("parent").filter(|p| p.attr("type") == "Folder").map(|p| p.text.trim());
        if id.attr("type") == "Folder" {
            folders.insert(id.text.trim(), Folder { name: text("name"), parent });
            continue;
        }
        if text("config.template") == "true" {
            continue;
        }
        let windows = text("config.guestId").starts_with("win");
        out.push(Machine {
            id: id.text.trim().to_owned(),
            kind: "vm",
            // Slashes in names arrive as %2f.
            name: text("name").replace("%2f", "/").replace("%25", "%"),
            group: parent.map(str::to_owned),
            protocol: if windows { Protocol::Rdp } else { Protocol::Ssh },
            host: text("guest.ipAddress").to_owned(),
            power: match text("runtime.powerState") {
                "poweredOn" => "on",
                "poweredOff" => "off",
                "suspended" => "suspended",
                _ => "",
            },
            ..Machine::default()
        });
    }
    // The outermost folder of a data center is called "vm" and shown nowhere, not even by VMware.
    let shown = |id: &str| folders.get(id).is_some_and(|f| f.parent.is_some());
    let mut groups: Vec<Machine> = Vec::new();
    for machine in &mut out {
        machine.group = machine.group.take().filter(|g| shown(g));
        let mut next = machine.group.clone();
        while let Some(id) = next {
            if groups.iter().any(|g| g.id == id) {
                break;
            }
            let folder = &folders[id.as_str()];
            let parent = folder.parent.filter(|p| shown(p)).map(str::to_owned);
            groups.push(Machine {
                id,
                kind: "group",
                name: folder.name.to_owned(),
                group: parent.clone(),
                ..Machine::default()
            });
            next = parent;
        }
    }
    groups.extend(out);
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_machines_are_told_apart() {
        let object =
            |kind: &str, id: &str, props: &str| format!("<objects><obj type=\"{kind}\">{id}</obj>{props}</objects>");
        let prop = |name: &str, value: &str| format!("<propSet><name>{name}</name><val>{value}</val></propSet>");
        let parent =
            |kind: &str, id: &str| format!("<propSet><name>parent</name><val type=\"{kind}\">{id}</val></propSet>");
        let text = format!(
            "<r>{}{}{}{}{}</r>",
            object("Folder", "group-v3", &(prop("name", "vm") + &parent("Datacenter", "dc-2"))),
            object("Folder", "group-v9", &(prop("name", "Web") + &parent("Folder", "group-v3"))),
            object(
                "VirtualMachine",
                "vm-1",
                &(prop("name", "a%2fb")
                    + &parent("Folder", "group-v9")
                    + &prop("config.guestId", "windows2019srv_64Guest")
                    + &prop("runtime.powerState", "poweredOn"))
            ),
            object(
                "VirtualMachine",
                "vm-2",
                &(prop("name", "c") + &parent("Folder", "group-v3") + &prop("guest.ipAddress", "10.0.0.9"))
            ),
            object("VirtualMachine", "vm-3", &(prop("name", "t") + &prop("config.template", "true"))),
        );
        let found = machines(&xml::parse(&text).unwrap().children);
        let seen: Vec<_> =
            found.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.group.as_deref(), m.power)).collect();
        assert_eq!(
            seen,
            [("group-v9", "Web", None, ""), ("vm-1", "a/b", Some("group-v9"), "on"), ("vm-2", "c", None, "")]
        );
        assert_eq!((found[1].protocol, found[2].protocol), (Protocol::Rdp, Protocol::Ssh));
        assert_eq!(found[2].host, "10.0.0.9");
    }
}
