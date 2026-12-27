//! Brings the entries of a platform's folder in line with what the platform reports.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde_json::{Value, json};

use super::{Asker, Machine};
use crate::{error::Result, model::*, state::Core};

/// What has to change. Empty when the vault already says the same, so that nothing is written.
#[derive(Default)]
struct Plan {
    save: Vec<Node>,
    remove: Vec<String>,
}

fn plan(doc: &Document, platform: &str, machines: &[Machine]) -> Plan {
    let mut plan = Plan::default();
    let known: HashMap<&str, &Node> = doc
        .nodes
        .iter()
        .filter_map(|n| Some((n.remote.as_ref().filter(|r| r.platform_id == platform)?.id.as_str(), n)))
        .collect();
    let mut ids: HashMap<&str, String> = HashMap::new();
    for machine in machines {
        ids.insert(&machine.id, known.get(machine.id.as_str()).map_or_else(new_id, |n| n.id.clone()));
    }
    let place = |group: Option<&str>| group.and_then(|g| ids.get(g).cloned()).unwrap_or_else(|| platform.to_owned());
    // Groups come first, and both are sorted the way people look for names.
    let mut sorted: Vec<&Machine> = machines.iter().collect();
    sorted.sort_by_key(|m| (m.kind != "group", m.name.to_lowercase()));
    for (index, machine) in sorted.into_iter().enumerate() {
        let now_remote = Remote {
            platform_id: platform.to_owned(),
            id: machine.id.clone(),
            kind: machine.kind.to_owned(),
            name: machine.name.clone(),
            host: machine.host.clone(),
            tags: machine.tags.clone(),
        };
        let Some(old) = known.get(machine.id.as_str()) else {
            plan.save.push(Node {
                id: ids[machine.id.as_str()].clone(),
                parent: Some(place(machine.group.as_deref())),
                order: index as f64 + 1.0,
                kind: if machine.kind == "group" { NodeKind::Folder } else { NodeKind::Connection },
                name: machine.name.clone(),
                host: machine.host.clone(),
                tags: machine.tags.clone(),
                protocol: machine.protocol,
                remote: Some(now_remote),
                updated_at: now(),
                ..Node::default()
            });
            continue;
        };
        let said = old.remote.as_ref().unwrap();
        // An address that is not reported at the moment, because the machine is off, is still the last one known.
        let now_remote = Remote {
            host: if machine.host.is_empty() { said.host.clone() } else { machine.host.clone() },
            ..now_remote
        };
        if *said == now_remote {
            continue;
        }
        let mut node = (*old).clone();
        if node.name == said.name {
            node.name.clone_from(&now_remote.name);
        }
        if node.host == said.host {
            node.host.clone_from(&now_remote.host);
        }
        if node.tags == said.tags {
            node.tags.clone_from(&now_remote.tags);
        }
        node.remote = Some(now_remote);
        node.updated_at = now().max(old.updated_at + 1);
        plan.save.push(node);
    }
    // An account that lost its rights sees an empty list. That is no reason to throw everything away.
    if !machines.is_empty() {
        let gone = known.iter().filter(|(id, _)| !ids.contains_key(*id));
        plan.remove = gone.map(|(_, n)| n.id.clone()).collect();
    }
    plan
}

impl Core {
    pub(super) async fn refresh_platform(self: &Arc<Self>, who: Asker<'_>, id: &str) -> Result<Value> {
        let client = self.platform_client(id)?;
        let machines = client.list(who).await?;
        let plan = self.read(|doc| Ok(plan(doc, id, &machines)))?;
        let (saved, removed) = (plan.save.len(), plan.remove.len());
        if saved + removed > 0 {
            self.mutate(|doc| {
                let gone: HashSet<&String> = plan.remove.iter().collect();
                // What someone put into a group that no longer exists moves up instead of disappearing.
                let parents: HashMap<String, Option<String>> = doc
                    .nodes
                    .iter()
                    .filter(|n| gone.contains(&n.id))
                    .map(|n| (n.id.clone(), n.parent.clone()))
                    .collect();
                doc.nodes.retain(|n| !gone.contains(&n.id));
                for node in &mut doc.nodes {
                    while let Some(up) = node.parent.as_ref().and_then(|p| parents.get(p)) {
                        node.parent.clone_from(up);
                    }
                }
                for node in plan.save {
                    match doc.nodes.iter_mut().find(|n| n.id == node.id) {
                        Some(old) => *old = node,
                        None => doc.nodes.push(node),
                    }
                }
                Ok(())
            })?;
        }
        let power: HashMap<&str, &str> = machines.iter().map(|m| (m.id.as_str(), m.power)).collect();
        let states: HashMap<String, &str> = self.read(|doc| {
            let mine = doc.nodes.iter().filter_map(|n| Some((n, n.remote.as_ref().filter(|r| r.platform_id == id)?)));
            Ok(mine
                .filter_map(|(n, r)| Some((n.id.clone(), *power.get(r.id.as_str())?)))
                .filter(|(_, p)| !p.is_empty())
                .collect())
        })?;
        (self.emit)("platform", json!({ "id": id, "power": states }));
        let total = machines.iter().filter(|m| m.kind != "group").count();
        Ok(json!({ "total": total, "changed": saved, "removed": removed }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(id: &str, name: &str, host: &str) -> Machine {
        Machine { id: id.into(), kind: "vm", name: name.into(), host: host.into(), ..Machine::default() }
    }

    fn apply(doc: &mut Document, machines: &[Machine]) -> (usize, usize) {
        let plan = plan(doc, "p", machines);
        let result = (plan.save.len(), plan.remove.len());
        doc.nodes.retain(|n| !plan.remove.contains(&n.id));
        for node in plan.save {
            doc.nodes.retain(|n| n.id != node.id);
            doc.nodes.push(node);
        }
        result
    }

    #[test]
    fn edits_survive_and_the_rest_follows_the_platform() {
        let mut doc = Document::default();
        assert_eq!(apply(&mut doc, &[machine("1", "web", "10.0.0.1"), machine("2", "db", "")]), (2, 0));
        assert_eq!(
            apply(&mut doc, &[machine("1", "web", "10.0.0.1"), machine("2", "db", "")]),
            (0, 0),
            "nothing to write"
        );
        let web = doc.nodes.iter_mut().find(|n| n.name == "web").unwrap();
        web.name = "Shop".into();
        web.favorite = true;
        apply(&mut doc, &[machine("1", "web-new", "10.0.0.2")]);
        assert_eq!(doc.nodes.len(), 1, "machines that are gone go away");
        let web = &doc.nodes[0];
        assert_eq!((web.name.as_str(), web.host.as_str(), web.favorite), ("Shop", "10.0.0.2", true));
        apply(&mut doc, &[machine("1", "web-new", "")]);
        assert_eq!(doc.nodes[0].host, "10.0.0.2", "the last address stays while a machine is off");
        assert_eq!(apply(&mut doc, &[]), (0, 0), "an empty answer removes nothing");
    }

    #[test]
    fn groups_become_folders_in_the_platform() {
        let mut doc = Document::default();
        let group = Machine { id: "g".into(), kind: "group", name: "G".into(), ..Machine::default() };
        let inside = Machine { group: Some("g".into()), ..machine("1", "a", "") };
        apply(&mut doc, &[inside, group]);
        let folder = doc.nodes.iter().find(|n| n.kind == NodeKind::Folder).unwrap();
        assert_eq!(folder.parent.as_deref(), Some("p"));
        assert_eq!(doc.nodes.iter().find(|n| n.name == "a").unwrap().parent.as_ref(), Some(&folder.id));
    }
}
