//! Several people work in one shared vault at random, while the connection comes and goes and an older backup
//! is restored. In the end everyone has to have the same, and nothing that nobody deleted may be missing.
//! `POSTERN_SEED` repeats one run, `POSTERN_RUNS` makes more of them.

mod common;

use std::{collections::BTreeSet, time::Duration};

use common::{Rig, team::*};
use serde_json::{Value, json};

struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        ((self.0 >> 33) as usize) % sides
    }
    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.roll(from.len())]
    }
}

async fn entries(rig: &Rig, id: &str) -> Vec<Value> {
    let doc = doc(rig).await;
    let nodes = doc["nodes"].as_array().unwrap().iter();
    let mut all: Vec<Value> = nodes.filter(|n| n["share"] == id).cloned().collect();
    all.sort_by_key(|n| n["id"].as_str().unwrap().to_owned());
    for node in &mut all {
        // Everyone notes for themselves when they saw it.
        node["updatedAt"] = 0.into();
    }
    all
}

fn inside(nodes: &[Value], root: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::from([root.to_owned()]);
    while let Some(node) = nodes
        .iter()
        .find(|n| !found.contains(n["id"].as_str().unwrap()) && found.contains(n["parent"].as_str().unwrap_or("")))
    {
        found.insert(node["id"].as_str().unwrap().to_owned());
    }
    found
}

/// One random change by one person. Everything that is refused here would be a mistake of the engine.
async fn change(dice: &mut Dice, rig: &Rig, id: &str, who: usize, step: usize, gone: &mut BTreeSet<String>) -> String {
    let all = entries(rig, id).await;
    let folders: Vec<&Value> = all.iter().filter(|n| n["kind"] == "folder").collect();
    let others: Vec<&Value> = all.iter().filter(|n| n["id"] != id).collect();
    let folder = dice.pick(&folders)["id"].clone();
    let name = format!("{who}-{step}");
    let kind = if others.len() < 4 { 0 } else { dice.roll(10) };
    match kind {
        0..=2 => {
            let kind = if dice.roll(3) == 0 { "folder" } else { "connection" };
            rig.save("nodes", json!({ "name": name, "parent": folder, "kind": kind, "host": name })).await;
            format!("{who} adds {name}")
        }
        3..=6 => {
            let mut node = (*dice.pick(&others)).clone();
            let field = *dice.pick(&["host", "notes", "color", "mac"]);
            node[field] = name.clone().into();
            rig.save("nodes", node.clone()).await;
            format!("{who} edits {field} of {}", node["name"])
        }
        7 | 8 => {
            let node = *dice.pick(&others);
            let below = inside(&all, node["id"].as_str().unwrap());
            if below.contains(folder.as_str().unwrap()) {
                return format!("{who} rests");
            }
            let order = dice.roll(100) as f64;
            rig.call("node.move", json!({ "ids": [node["id"]], "parent": folder, "order": order })).await;
            format!("{who} moves {}", node["name"])
        }
        _ => {
            let node = *dice.pick(&others);
            let below = inside(&all, node["id"].as_str().unwrap());
            gone.extend(
                all.iter().filter(|n| below.contains(n["id"].as_str().unwrap())).map(|n| n["name"].to_string()),
            );
            rig.call("item.delete", json!({ "collection": "nodes", "ids": [node["id"]] })).await;
            format!("{who} deletes {} and {} more", node["name"], below.len() - 1)
        }
    }
}

async fn run(seed: u64) {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let mut site = Site::new().await;
    let olga = person().await;
    let id = create(&site, &olga).await;
    let ben = join(&olga, &id, "editor", "Ben").await;
    let cleo = join(&olga, &id, "editor", "Cleo").await;
    let people = [olga, ben, cleo];
    for rig in &people {
        rig.save("nodes", json!({ "name": "private", "host": "private" })).await;
    }

    let (mut plugged, mut backup, mut story, mut gone, mut added) = (true, None, vec![], BTreeSet::new(), vec![]);
    for step in 0..90 {
        match dice.roll(12) {
            0 if plugged => {
                site.unplug().await;
                plugged = false;
                story.push("unplugged".into());
            }
            0 | 1 if !plugged => {
                site.plug().await;
                plugged = true;
                story.push("plugged".into());
            }
            2 if backup.is_none() => {
                backup = Some(site.backup());
                story.push("backup".into());
            }
            3 if plugged && step > 50 && backup.is_some() => {
                site.restore(&backup.take().unwrap()).await;
                story.push("restored".into());
            }
            _ => {
                let who = dice.roll(people.len());
                let what = change(&mut dice, &people[who], &id, who, step, &mut gone).await;
                if what.contains("adds") {
                    added.push(format!("\"{who}-{step}\""));
                }
                story.push(what);
            }
        }
        tokio::time::sleep(Duration::from_millis(dice.roll(40) as u64)).await;
    }
    if !plugged {
        site.plug().await;
    }

    let mut last = String::new();
    for round in 0.. {
        for rig in &people {
            let _ = rig.core.call("share.connect", json!({ "id": id })).await;
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
        let mut all = vec![];
        for rig in &people {
            all.push(entries(rig, &id).await);
        }
        let now = serde_json::to_string(&all[0]).unwrap();
        let same = all.iter().all(|a| *a == all[0]);
        if same && now == last {
            break;
        }
        last = now;
        // Now and then an app is not told that its connection is gone. It notices after ten quiet seconds.
        if round == 75 {
            for (who, mine) in all.iter().enumerate() {
                eprintln!("{who}: {}", state(&people[who], &id).await);
                for node in mine.iter().filter(|n| !all[(who + 1) % all.len()].contains(n)) {
                    let fields = ["id", "name", "parent", "host", "notes", "color", "mac", "order"].map(|f| &node[f]);
                    eprintln!("   only here like this: {fields:?}");
                }
            }
            panic!("seed {seed}: not everyone has the same after\n{}", story.join("\n"));
        }
    }

    let all = entries(&people[0], &id).await;
    let reached = inside(&all, &id);
    assert_eq!(reached.len(), all.len(), "seed {seed}: something is in no folder\n{}", story.join("\n"));
    let there: BTreeSet<String> = all.iter().map(|n| n["name"].to_string()).collect();
    let lost: Vec<_> = added.iter().filter(|n| !gone.contains(*n) && !there.contains(*n)).collect();
    assert!(lost.is_empty(), "seed {seed}: nobody deleted {lost:?}\n{}", story.join("\n"));
    for rig in &people {
        assert_eq!(node(rig, "private").await["host"], "private");
        assert_eq!(state(rig, &id).await["stuck"].as_str().unwrap_or(""), "", "seed {seed}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn everyone_ends_up_with_the_same() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(seed) = number("POSTERN_SEED") {
        return run(seed).await;
    }
    let runs = (1..=number("POSTERN_RUNS").unwrap_or(6)).map(|seed| tokio::spawn(run(seed)));
    let mut failed = 0;
    for run in runs.collect::<Vec<_>>() {
        failed += u32::from(run.await.is_err());
    }
    assert_eq!(failed, 0, "runs that went wrong");
}
