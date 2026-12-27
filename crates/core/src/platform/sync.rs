//! Brings the entries of a platform's folder in line with what the platform reports.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde_json::{Value, json};

use super::{Asker, Listing, Machine};
use crate::{
    error::{Error, Result},
    model::*,
    state::Core,
    vault::Origin,
};

/// What has to change. Empty when the vault already says the same, so that nothing is written.
#[derive(Default)]
struct Plan {
    save: Vec<Node>,
    remove: Vec<String>,
}

fn plan(doc: &Document, platform: &str, found: &Listing) -> Plan {
    let machines = &found.machines;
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
    let groups: HashMap<&str, Option<&str>> = machines.iter().map(|m| (m.id.as_str(), m.group.as_deref())).collect();
    // A broken or hostile system can report groups that are inside each other. These go to the top.
    let circles = |id: &str| {
        let mut seen = HashSet::from([id]);
        let mut next = groups.get(id).copied().flatten();
        while let Some(group) = next {
            if !seen.insert(group) {
                return group == id;
            }
            next = groups.get(group).copied().flatten();
        }
        false
    };
    let place = |machine: &Machine| {
        let group = machine.group.as_deref().filter(|_| !circles(&machine.id));
        group.and_then(|g| ids.get(g).cloned()).unwrap_or_else(|| platform.to_owned())
    };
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
                parent: Some(place(machine)),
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
        // An empty one is there to be looked up.
        if node.host == said.host || node.host.trim().is_empty() {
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
    if !machines.is_empty() || found.sure {
        let unsure = |id: &str| found.silent.iter().any(|part| id.starts_with(part));
        let gone = known.iter().filter(|(id, _)| !ids.contains_key(*id) && !unsure(id));
        plan.remove = gone.map(|(_, n)| n.id.clone()).collect();
    }
    plan
}

fn carry_out(doc: &mut Document, plan: Plan) {
    let gone: HashSet<&String> = plan.remove.iter().collect();
    // What someone put into a group that no longer exists moves up instead of disappearing.
    let parents: HashMap<String, Option<String>> =
        doc.nodes.iter().filter(|n| gone.contains(&n.id)).map(|n| (n.id.clone(), n.parent.clone())).collect();
    doc.nodes.retain(|n| !gone.contains(&n.id));
    for node in &mut doc.nodes {
        let mut steps = 0;
        while let Some(up) = node.parent.as_ref().and_then(|p| parents.get(p)) {
            steps += 1;
            node.parent = if steps > parents.len() { None } else { up.clone() };
        }
    }
    let mut places: HashMap<String, usize> = doc.nodes.iter().enumerate().map(|(i, n)| (n.id.clone(), i)).collect();
    for node in plan.save {
        match places.get(&node.id) {
            Some(&i) => doc.nodes[i] = node,
            None => {
                places.insert(node.id.clone(), doc.nodes.len());
                doc.nodes.push(node);
            }
        }
    }
}

/// Runs with every change. Machines go with their platform, however it went. A group that was moved out of it
/// before stays as a normal folder, and so does what someone put into a group.
pub(crate) fn tidy(doc: &mut Document) {
    if doc.nodes.iter().all(|n| n.remote.is_none()) {
        return;
    }
    let platforms: HashSet<&str> = doc.nodes.iter().filter(|n| n.platform.is_some()).map(|n| n.id.as_str()).collect();
    let orphan = |n: &Node| n.remote.as_ref().is_some_and(|r| !platforms.contains(r.platform_id.as_str()));
    let orphans: HashMap<&str, &Node> = doc.nodes.iter().filter(|n| orphan(n)).map(|n| (n.id.as_str(), n)).collect();
    let others: HashSet<&str> =
        doc.nodes.iter().map(|n| n.id.as_str()).filter(|id| !orphans.contains_key(id)).collect();
    let mut kept = HashSet::new();
    for node in orphans.values().filter(|n| n.kind == NodeKind::Folder) {
        // It was moved if the way up ends at the top or in a folder of ours, and not where the platform was.
        let (mut at, mut steps) = (*node, 0);
        let moved = loop {
            let Some(parent) = at.parent.as_deref() else { break true };
            steps += 1;
            match orphans.get(parent) {
                Some(up) if steps <= orphans.len() => at = up,
                _ => break others.contains(parent),
            }
        };
        if moved {
            kept.insert(node.id.clone());
        }
    }
    let gone: HashSet<String> = orphans.keys().filter(|id| !kept.contains(**id)).map(|id| (*id).to_owned()).collect();
    doc.nodes.retain(|n| !gone.contains(&n.id));
    let known: HashSet<String> = doc.nodes.iter().map(|n| n.id.clone()).collect();
    for node in &mut doc.nodes {
        if kept.contains(&node.id) {
            node.remote = None;
        }
        // The folder of a shared entry may still be on its way.
        if node.share.is_none() && node.parent.as_ref().is_some_and(|p| !known.contains(p)) {
            node.parent = None;
        }
    }
}

impl Core {
    pub(super) async fn refresh_platform(self: &Arc<Self>, who: Asker<'_>, id: &str) -> Result<Value> {
        let client = self.platform_client(id)?;
        let found = client.list(who).await?;
        // The answer may have taken a while. By now the folder can be gone, or another vault open.
        let there = |doc: &Document| match doc.nodes.iter().any(|n| n.id == id && n.platform.is_some()) {
            true => Ok(()),
            false => Err(Error::Cancelled),
        };
        let (saved, removed) = self.read(|doc| {
            there(doc)?;
            let plan = plan(doc, id, &found);
            Ok((plan.save.len(), plan.remove.len()))
        })?;
        if saved + removed > 0 {
            self.mutate_from(Origin::Platform, |doc| {
                there(doc)?;
                let plan = plan(doc, id, &found);
                carry_out(doc, plan);
                Ok(())
            })?;
        }
        let machines = &found.machines;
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

    fn group(id: &str, inside: Option<&str>) -> Machine {
        let group = inside.map(str::to_owned);
        Machine { id: id.into(), kind: "group", name: id.into(), group, ..Machine::default() }
    }

    fn apply(doc: &mut Document, machines: &[Machine]) -> (usize, usize) {
        apply_without(doc, machines, &[])
    }

    fn apply_without(doc: &mut Document, machines: &[Machine], silent: &[&str]) -> (usize, usize) {
        let silent = silent.iter().map(|s| (*s).to_owned()).collect();
        let plan = plan(doc, "p", &Listing { machines: machines.to_vec(), silent, sure: false });
        let result = (plan.save.len(), plan.remove.len());
        carry_out(doc, plan);
        result
    }

    fn named<'a>(doc: &'a Document, name: &str) -> &'a Node {
        doc.nodes.iter().find(|n| n.name == name).unwrap()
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
    #[test]
    fn groups_inside_each_other_stop_nothing() {
        let mut doc = Document::default();
        let inside = Machine { group: Some("b".into()), ..machine("1", "web", "") };
        apply(&mut doc, &[group("a", Some("b")), group("b", Some("a")), group("self", Some("self")), inside.clone()]);
        for name in ["a", "b", "self"] {
            assert_eq!(named(&doc, name).parent.as_deref(), Some("p"), "{name}");
        }
        assert_eq!(named(&doc, "web").parent.as_ref(), Some(&named(&doc, "b").id));
        // Even if they are in the vault like that already.
        let ids = ["a", "b"].map(|n| named(&doc, n).id.clone());
        for (at, node) in [(1, "a"), (0, "b")] {
            doc.nodes.iter_mut().find(|n| n.name == node).unwrap().parent = Some(ids[at].clone());
        }
        apply(&mut doc, &[Machine { group: None, ..inside }]);
        assert_eq!((doc.nodes.len(), doc.nodes[0].parent.as_deref()), (1, None));
    }

    #[test]
    fn a_part_that_does_not_answer_keeps_its_entries() {
        let mut doc = Document::default();
        apply(&mut doc, &[machine("sql/c/1", "one", ""), machine("ldap/c/2", "two", "")]);
        assert_eq!(apply_without(&mut doc, &[machine("sql/c/1", "one", "")], &["ldap/"]), (0, 0));
        assert_eq!(apply(&mut doc, &[machine("sql/c/1", "one", "")]), (0, 1));
    }

    #[test]
    fn a_cleared_address_is_filled_in_again() {
        let mut doc = Document::default();
        apply(&mut doc, &[machine("1", "web", "10.0.0.1")]);
        doc.nodes[0].host.clear();
        apply(&mut doc, &[machine("1", "web", "10.0.0.2")]);
        assert_eq!(doc.nodes[0].host, "10.0.0.2");
    }

    #[test]
    fn machines_go_with_their_platform_and_everything_else_stays() {
        let platform = Node { id: "p".into(), platform: Some(Platform::default()), ..Node::default() };
        let mut doc = Document { nodes: vec![platform], ..Document::default() };
        let within = |g: &str, m: Machine| Machine { group: Some(g.into()), ..m };
        let all = [
            group("stays", None),
            group("inner", Some("stays")),
            group("goes", None),
            within("inner", machine("1", "web", "")),
            within("goes", machine("2", "db", "")),
        ];
        apply(&mut doc, &all);
        let note = Node {
            id: "n".into(),
            name: "note".into(),
            parent: Some(named(&doc, "goes").id.clone()),
            ..Node::default()
        };
        doc.nodes.push(note);
        doc.nodes.iter_mut().find(|n| n.name == "stays").unwrap().parent = None;
        tidy(&mut doc);
        assert_eq!(doc.nodes.len(), 7, "nothing happens while the platform is there");
        doc.nodes.retain(|n| n.id != "p");
        tidy(&mut doc);
        let mut names: Vec<_> = doc.nodes.iter().map(|n| n.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["inner", "note", "stays"]);
        assert!(doc.nodes.iter().all(|n| n.remote.is_none()));
        assert_eq!(named(&doc, "note").parent, None);
        assert_eq!(named(&doc, "inner").parent.as_ref(), Some(&named(&doc, "stays").id));
    }
}
