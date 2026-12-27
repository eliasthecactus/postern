//! Makes one folder like another. What will happen is worked out first and shown, and exactly that is done then.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    Disk, Look, MAX_DEPTH, MAX_ENTRIES, Meta, Side, Source, Spot,
    copy::{Progress, Task, by_name, unless},
    put,
};
use crate::{
    error::{Error, Result},
    model::new_id,
    state::Core,
};

/// So many plans are remembered. Someone may look at a few before they decide.
const PLANS_KEPT: usize = 4;
/// So many changes are shown.
const SHOWN: usize = 500;
/// Some disks count in steps of two seconds.
const SAME_TIME: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    New,
    Changed,
    /// Different, and the one that would be replaced is newer.
    Older,
}

struct Change {
    name: String,
    from: Spot,
    to: Spot,
    meta: Meta,
    old: Option<Meta>,
    state: State,
}

struct Plan {
    from: Side,
    to: Side,
    folder: String,
    dirs: Vec<Spot>,
    changes: Vec<Change>,
    /// What is only in the target.
    extra: Vec<(String, Spot, Meta)>,
}

#[derive(Default)]
pub struct Plans(Mutex<VecDeque<(String, Arc<Plan>)>>);

impl Plans {
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

pub(super) struct Order {
    plan: Arc<Plan>,
    /// Remove what is only in the target.
    delete: bool,
    /// Also replace files that are newer than ours.
    older: bool,
}

impl Order {
    pub fn sides(&self) -> (&Side, &Side) {
        (&self.plan.from, &self.plan.to)
    }
}

fn compare(new: &Meta, old: Option<&Meta>) -> Option<State> {
    let Some(old) = old else { return Some(State::New) };
    match new.modified.zip(old.modified) {
        Some((a, b)) if b > a + SAME_TIME => Some(State::Older),
        Some((a, b)) if a > b + SAME_TIME => Some(State::Changed),
        _ => (new.size != old.size).then_some(State::Changed),
    }
}

async fn plan(from: &Side, source: &str, to: &Side, target: &str) -> Result<Plan> {
    let (here, there) = (from.disk().await?, to.disk().await?);
    let (source, target) = (here.real(&from.spot(source)).await?, there.real(&to.spot(target)).await?);
    if from.is(to) && (source.holds(&target) || target.holds(&source)) {
        return Err(Error::invalid("One of these folders is inside of the other. Choose two separate ones."));
    }
    let folder = target.name();
    let mut plan = Plan { from: from.clone(), to: to.clone(), folder, dirs: vec![], changes: vec![], extra: vec![] };
    let mut queue = vec![(String::new(), source, target, true, 0)];
    let mut seen = 0;
    while let Some((base, source, target, exists, depth)) = queue.pop() {
        let mut old: HashMap<String, Meta> =
            if exists { by_name(there.children(&target).await?) } else { HashMap::new() };
        for child in here.children(&source).await? {
            seen += 1;
            if seen > MAX_ENTRIES || depth > MAX_DEPTH {
                return Err(Error::invalid("This folder is too large or too deep to compare."));
            }
            let place = target.child(&child.name)?;
            let name = format!("{base}{}", child.name);
            let found = old.remove(&child.name);
            match (child.meta.kind, found.as_ref().map(|m| m.kind)) {
                // Links and devices are left alone, on both sides.
                ("link" | "other", _) | (_, Some("link" | "other")) => {}
                ("dir", None | Some("dir")) => {
                    if found.is_none() {
                        plan.dirs.push(place.clone());
                    }
                    queue.push((format!("{name}/"), child.spot, place, found.is_some(), depth + 1));
                }
                ("file", None | Some("file")) => {
                    if let Some(state) = compare(&child.meta, found.as_ref()) {
                        let (from, meta) = (child.spot, child.meta);
                        plan.changes.push(Change { name, from, to: place, meta, old: found, state });
                    }
                }
                _ => {
                    return Err(Error::Invalid(format!(
                        "{name} is a folder on one side and a file on the other. Rename one of them first."
                    )));
                }
            }
        }
        for (name, meta) in old.into_iter().filter(|(_, m)| matches!(m.kind, "dir" | "file")) {
            plan.extra.push((format!("{base}{name}"), target.child(&name)?, meta));
        }
    }
    plan.changes.sort_by(|a, b| a.name.cmp(&b.name));
    plan.extra.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(plan)
}

impl Core {
    /// Works out what would make the target like the source.
    pub async fn compare_folders(&self, from: &Side, source: &str, to: &Side, target: &str) -> Result<Value> {
        let plan = Arc::new(plan(from, source, to, target).await?);
        let count = |state| plan.changes.iter().filter(|c| c.state == state).count();
        let bytes: u64 = plan.changes.iter().filter(|c| c.state != State::Older).map(|c| c.meta.size).sum();
        let mut shown: Vec<Value> = plan
            .changes
            .iter()
            .take(SHOWN)
            .map(|c| {
                let state = match c.state {
                    State::New => "new",
                    State::Changed => "changed",
                    State::Older => "older",
                };
                json!({ "name": c.name, "state": state, "size": c.meta.size })
            })
            .collect();
        shown.extend(plan.extra.iter().take(SHOWN).map(|(name, _, meta)| {
            let name = if meta.kind == "dir" { format!("{name}/") } else { name.clone() };
            json!({ "name": name, "state": "extra", "size": meta.size })
        }));
        let id = new_id();
        let answer = json!({
            "id": id, "new": count(State::New), "changed": count(State::Changed), "older": count(State::Older),
            "extra": plan.extra.len(), "folders": plan.dirs.len(), "bytes": bytes, "items": shown,
        });
        let mut plans = self.plans.0.lock().unwrap();
        plans.push_back((id, plan));
        while plans.len() > PLANS_KEPT {
            plans.pop_front();
        }
        Ok(answer)
    }

    /// Does what was planned, and nothing else.
    pub fn sync_folders(self: &Arc<Self>, id: &str, delete: bool, older: bool) -> Result<String> {
        let mut plans = self.plans.0.lock().unwrap();
        let at = plans.iter().position(|(known, _)| known == id);
        let (_, plan) = at
            .and_then(|at| plans.remove(at))
            .ok_or_else(|| Error::invalid("This comparison is too old. Compare the folders again."))?;
        drop(plans);
        let name = plan.folder.clone();
        Ok(self.transfer(name, Task::Sync(Order { plan, delete, older })))
    }
}

/// Someone else may have been at work since the comparison.
async fn untouched(disk: &Disk<'_>, spot: &Spot, then: Option<&Meta>) -> Result<bool> {
    let now = disk.find(spot).await?;
    Ok(match (&now, then) {
        (None, None) => true,
        // What is inside of a folder changes its date.
        (Some(now), Some(then)) if then.kind == "dir" => now.kind == "dir" && now.modified == then.modified,
        (Some(now), Some(then)) => (now.kind, now.size, now.modified) == (then.kind, then.size, then.modified),
        _ => false,
    })
}

pub(super) async fn carry_out(order: &Order, stop: &CancellationToken, progress: &mut Progress<'_>) -> Result<String> {
    let plan = &order.plan;
    let (from, to) = unless(stop, async { Ok((plan.from.disk().await?, plan.to.disk().await?)) }).await?;
    let wanted = |c: &&Change| order.older || c.state != State::Older;
    progress.total = plan.changes.iter().filter(wanted).map(|c| c.meta.size).sum();
    // Deleting comes first: taking things out of a folder does not touch what is copied later, but the other way
    // round the copies would change the dates that are compared here.
    let mut left = 0;
    if order.delete {
        for (_, spot, then) in &plan.extra {
            if unless(stop, untouched(&to, spot, Some(then))).await? {
                unless(stop, to.remove(spot)).await?;
            } else {
                left += 1;
            }
        }
    }
    for dir in &plan.dirs {
        unless(stop, async {
            match to.make_dir(dir).await {
                Err(e) if to.find(dir).await?.is_none_or(|m| m.kind != "dir") => Err(e),
                _ => Ok(()),
            }
        })
        .await?;
    }
    for change in plan.changes.iter().filter(wanted) {
        if !unless(stop, untouched(&to, &change.to, change.old.as_ref())).await? {
            left += 1;
            continue;
        }
        let mode = change.meta.mode.filter(|_| !matches!(to, Disk::Here));
        let look = Look { mode, modified: change.meta.modified };
        let source = Source::File(from, &change.from);
        put(&source, (to, &change.to, change.old.as_ref()), look, stop, &mut |n| progress.add(n)).await?;
    }
    Ok(match left {
        0 => String::new(),
        1 => "One file changed since the comparison and was left alone. Compare again to see it.".into(),
        n => format!("{n} files changed since the comparison and were left alone. Compare again to see them."),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn differences_are_judged_by_date_and_size() {
        let meta = |size, modified| Meta { kind: "file", size, modified: Some(modified), ..Meta::default() };
        assert_eq!(compare(&meta(1, 10), None), Some(State::New));
        assert_eq!(compare(&meta(1, 10), Some(&meta(1, 11))), None);
        assert_eq!(compare(&meta(2, 10), Some(&meta(1, 11))), Some(State::Changed));
        assert_eq!(compare(&meta(1, 20), Some(&meta(1, 10))), Some(State::Changed));
        assert_eq!(compare(&meta(1, 10), Some(&meta(1, 20))), Some(State::Older));
        let unknown = Meta { modified: None, ..meta(1, 0) };
        assert_eq!(compare(&unknown, Some(&meta(1, 20))), None);
    }

    #[tokio::test]
    async fn a_plan_names_everything_that_would_happen() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for path in ["a/sub/deep", "b/old"] {
            fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        for (path, text) in [("a/new", "1"), ("a/sub/deep/x", "2"), ("a/same", "3"), ("b/same", "3"), ("b/old/y", "4")]
        {
            fs::write(dir.path().join(path), text).unwrap();
        }
        let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let plan = super::plan(&Side::Here, &text(&a), &Side::Here, &text(&b)).await.unwrap();
        let changes: Vec<_> = plan.changes.iter().map(|c| (c.name.as_str(), c.state)).collect();
        assert_eq!(changes, [("new", State::New), ("sub/deep/x", State::New)]);
        assert_eq!(plan.dirs.len(), 2);
        assert_eq!(plan.extra.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["old"]);
        assert!(super::plan(&Side::Here, &text(&a), &Side::Here, &text(&a.join("sub"))).await.is_err());
    }
}
