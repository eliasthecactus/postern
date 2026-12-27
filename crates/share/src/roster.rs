//! Who belongs to a shared vault, and with which rights.
//!
//! The member list is a chain of signed entries. Each one names the one before it, so entries cannot be left
//! out, reordered or rewritten without breaking the chain. [`Roster::apply`] is the only judge of what is
//! allowed, on the server and in every app.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    crypto::{self, Identity, Key},
};

const MAX_MEMBERS: usize = 1000;
const MAX_LOG: u64 = 100_000;
const MAX_BODY: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Sees and uses everything.
    #[default]
    Viewer,
    /// Changes entries too.
    Editor,
    /// Decides about members too.
    Owner,
}

/// Someone's public side. The proof is a signature with the key behind `id`, so nobody can be signed up with
/// a key that belongs to somebody else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: String,
    pub lock: String,
    pub name: String,
    pub proof: String,
}

impl Person {
    pub fn new(space: &str, me: &Identity, name: &str) -> Self {
        let (id, lock) = (me.id(), me.lock());
        let proof = me.sign("person", &[space, &lock, name]);
        Self { id, lock, name: name.to_owned(), proof }
    }

    pub fn verify(&self, space: &str) -> Result<()> {
        if self.name.trim().is_empty() || self.name.chars().count() > 80 || self.name.chars().any(char::is_control) {
            return Err(Error::Refused("Enter a name with at most 80 characters."));
        }
        // One unusable key would make every new key for the vault fail.
        crypto::check_lock(&self.lock)?;
        crypto::verify(&self.id, &self.proof, "person", &[space, &self.lock, &self.name])
    }
}

/// A new key for the shared vault, for everyone who is left.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rotation {
    pub epoch: u32,
    /// The new key, once for each member and each open invite that lets people in by itself.
    pub keys: BTreeMap<String, String>,
    /// The key before, encrypted with the new one. What was stored earlier stays readable that way.
    pub previous: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Op {
    Create {
        space: String,
        person: Person,
        key: String,
    },
    Invite {
        id: String,
        lock: String,
        role: Role,
        /// An owner has to confirm everyone who uses it.
        approval: bool,
        /// Zero means any number.
        uses: u32,
        /// Zero means never.
        expires: i64,
        /// The key of the vault, unless an owner confirms people anyway.
        key: Option<String>,
    },
    Revoke {
        id: String,
        /// Needed if the invite contained the key.
        rotation: Option<Rotation>,
    },
    /// By an owner, or by someone who holds an invite that needs no approval.
    Add {
        person: Person,
        role: Role,
        invite: String,
        key: String,
    },
    Role {
        id: String,
        role: Role,
        /// Needed if the right to change entries ends, or an invite that contains the key.
        rotation: Option<Rotation>,
    },
    Remove {
        id: String,
        rotation: Rotation,
    },
    /// An owner's app changes the key as soon as it sees this.
    Leave {},
    Rotate {
        rotation: Rotation,
    },
    Close {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub n: u64,
    /// The hash of the entry before.
    pub prev: String,
    pub at: i64,
    pub by: String,
    #[serde(flatten)]
    pub op: Op,
}

/// An entry as text, exactly as it was signed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed {
    pub body: String,
    pub sig: String,
}

impl Signed {
    pub fn new(space: &str, by: &Identity, entry: &Entry) -> Self {
        let body = serde_json::to_string(entry).expect("an entry is plain data");
        let sig = by.sign("log", &[space, &body]);
        Self { body, sig }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Member {
    pub name: String,
    pub lock: String,
    pub role: Role,
    pub since: i64,
    /// Whether this person still belongs to the vault.
    pub active: bool,
    /// The invite they came with.
    pub invite: String,
    /// The epochs in which this person could change entries: from, and up to but not including.
    pub wrote: Vec<(u32, Option<u32>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Invite {
    pub lock: String,
    pub role: Role,
    pub approval: bool,
    /// `None` means any number.
    pub uses: Option<u32>,
    pub expires: i64,
    pub at: i64,
    /// Who made it, and therefore knows its code.
    pub by: String,
}

impl Invite {
    pub fn is_open(&self, at: i64) -> bool {
        self.uses != Some(0) && (self.expires == 0 || at <= self.expires)
    }
}

/// The member list after all entries so far.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Roster {
    pub space: String,
    /// The number of the next entry.
    pub next: u64,
    pub head: String,
    pub epoch: u32,
    pub members: BTreeMap<String, Member>,
    pub invites: BTreeMap<String, Invite>,
    /// Someone left on their own and still knows the key.
    pub stale: bool,
    pub closed: bool,
}

/// Whose access ends with a new key.
#[derive(Clone, Copy, Debug)]
pub enum Without<'a> {
    Nobody,
    Member(&'a str),
    /// Someone who may only look from now on, and still gets the key.
    Rights(&'a str),
    Invite(&'a str),
}

pub fn key_context(space: &str, epoch: u32, receiver: &str) -> String {
    format!("{space}/{epoch}/{receiver}")
}

fn chain_context(space: &str, epoch: u32) -> String {
    format!("{space}/{epoch}/previous")
}

impl Roster {
    /// The empty list of a vault that was created by `root`, whose id is known from somewhere else.
    pub fn new(space: &str, root: &str) -> Self {
        Self { space: space.to_owned(), head: root.to_owned(), ..Self::default() }
    }

    pub fn member(&self, id: &str) -> Option<&Member> {
        self.members.get(id).filter(|m| m.active)
    }

    pub fn role(&self, id: &str) -> Option<Role> {
        self.member(id).map(|m| m.role)
    }

    /// Whether an entry of this epoch can come from this person. Also true for people who left later.
    pub fn may_have_written(&self, id: &str, epoch: u32) -> bool {
        self.members
            .get(id)
            .is_some_and(|m| m.wrote.iter().any(|(from, to)| epoch >= *from && to.is_none_or(|to| epoch < to)))
    }

    /// Everyone who gets a new key at the given time, with the public key to encrypt it to.
    pub fn receivers(&self, at: i64) -> BTreeMap<&str, &str> {
        let members = self.members.iter().filter(|(_, m)| m.active).map(|(id, m)| (id.as_str(), m.lock.as_str()));
        let invites = self.invites.iter().filter(|(_, i)| !i.approval && i.is_open(at));
        members.chain(invites.map(|(id, i)| (id.as_str(), i.lock.as_str()))).collect()
    }

    /// Whether a new role for someone needs a new key.
    pub fn needs_rotation(&self, id: &str, role: Role) -> bool {
        let before = self.role(id).unwrap_or_default();
        let ends = before >= Role::Editor && role < Role::Editor;
        ends || (role < before && self.clone().forget_invites(id))
    }

    /// Prepares the next entry.
    pub fn sign(&self, by: &Identity, at: i64, op: Op) -> Signed {
        let entry = Entry { n: self.next, prev: self.head.clone(), at, by: by.id(), op };
        Signed::new(&self.space, by, &entry)
    }

    /// A new key for everyone who still has access after the given change.
    pub fn rotation(&self, at: i64, without: Without, current: &Key) -> Result<(Rotation, Key)> {
        let (key, epoch) = (crypto::random_key(), self.epoch + 1);
        let mut after = self.clone();
        match without {
            Without::Nobody => {}
            Without::Member(id) => after.end(id, epoch),
            Without::Rights(id) => drop(after.forget_invites(id)),
            Without::Invite(id) => drop(after.invites.remove(id)),
        }
        let keys = after
            .receivers(at)
            .into_iter()
            .map(|(id, lock)| Ok((id.to_owned(), crypto::wrap(&key, lock, &key_context(&self.space, epoch, id))?)));
        let keys = keys.collect::<Result<_>>()?;
        let previous = crypto::seal(&key, &**current, &chain_context(&self.space, epoch));
        Ok((Rotation { epoch, keys, previous }, key))
    }

    /// The key of the epoch before the given rotation.
    pub fn previous_key(space: &str, rotation: &Rotation, key: &Key) -> Result<Key> {
        let plain = crypto::open(key, &rotation.previous, &chain_context(space, rotation.epoch))?;
        plain.as_slice().try_into().map(Key::new).map_err(|_| Error::Malformed)
    }

    /// Checks an entry and brings the list up to date. After an error nothing has changed.
    pub fn apply(&mut self, signed: &Signed) -> Result<Entry> {
        if signed.body.len() > MAX_BODY || self.next >= MAX_LOG {
            return Err(Error::Refused("The member list is too long."));
        }
        let entry: Entry = serde_json::from_str(&signed.body).map_err(|_| Error::Malformed)?;
        if entry.n != self.next || (entry.n > 0 && entry.prev != self.head) {
            return Err(Error::Outdated);
        }
        crypto::verify(&entry.by, &signed.sig, "log", &[&self.space, &signed.body])?;
        let mut next = self.clone();
        next.judge(&entry)?;
        next.next += 1;
        next.head = crypto::hash(signed.body.as_bytes());
        *self = next;
        Ok(entry)
    }

    fn judge(&mut self, entry: &Entry) -> Result<()> {
        if self.closed {
            return Err(Error::Refused("This shared vault was deleted."));
        }
        if let Op::Create { space, person, .. } = &entry.op {
            // Before the first entry, `head` holds the id of the only person who may write it.
            if entry.n != 0 || *space != self.space || entry.by != self.head || person.id != entry.by {
                return Err(Error::Refused("This is not the beginning of the member list."));
            }
            person.verify(space)?;
            self.epoch = 1;
            self.join(person, Role::Owner, entry.at);
            return Ok(());
        }
        if entry.n == 0 {
            return Err(Error::Refused("The member list has no beginning."));
        }
        let role = self.role(&entry.by);
        match &entry.op {
            Op::Leave {} if role.is_some() => {
                self.end(&entry.by, self.epoch + 1);
                self.stale = true;
                return self.still_has_an_owner();
            }
            Op::Add { person, role, invite, .. } if self.invites.contains_key(&entry.by) => {
                let used = &self.invites[&entry.by];
                if *invite != entry.by || used.approval || !used.is_open(entry.at) || used.role != *role {
                    return Err(Error::Refused("This invite is not valid any more."));
                }
                return self.add(person, *role, invite, entry.at);
            }
            _ if role != Some(Role::Owner) => {
                return Err(Error::Refused("Only an owner may change the member list."));
            }
            _ => {}
        }
        match &entry.op {
            Op::Create { .. } | Op::Leave {} => unreachable!(),
            Op::Invite { id, lock, role, approval, uses, expires, key } => {
                crypto::decode_key(id)?;
                crypto::check_lock(lock)?;
                if self.invites.contains_key(id) || self.members.contains_key(id) || key.is_none() != *approval {
                    return Err(Error::Malformed);
                }
                if *role == Role::Owner && !*approval {
                    return Err(Error::Refused("An invite for an owner needs approval."));
                }
                let invite = Invite {
                    lock: lock.clone(),
                    role: *role,
                    approval: *approval,
                    uses: (*uses > 0).then_some(*uses),
                    expires: *expires,
                    at: entry.at,
                    by: entry.by.clone(),
                };
                self.invites.insert(id.clone(), invite);
            }
            Op::Revoke { id, rotation } => {
                let invite = self.invites.remove(id).ok_or(Error::Refused("This invite does not exist any more."))?;
                self.rotate_if(!invite.approval, rotation.as_ref(), entry.at)?;
            }
            Op::Add { person, role, invite, .. } => {
                if !invite.is_empty() && !self.invites.get(invite).is_some_and(|i| i.is_open(entry.at)) {
                    return Err(Error::Refused("This invite is not valid any more."));
                }
                self.add(person, *role, invite, entry.at)?;
            }
            Op::Role { id, role, rotation } => {
                let needed = self.needs_rotation(id, *role);
                let member = self.members.get_mut(id).filter(|m| m.active);
                let member = member.ok_or(Error::Refused("This person is not a member."))?;
                let before = std::mem::replace(&mut member.role, *role);
                let (could, can) = (before >= Role::Editor, *role >= Role::Editor);
                let epoch = self.epoch;
                if can && !could {
                    member.wrote.push((epoch, None));
                }
                if could && !can {
                    close(&mut member.wrote, epoch + 1);
                }
                if *role < before {
                    self.forget_invites(id);
                }
                self.rotate_if(needed, rotation.as_ref(), entry.at)?;
                self.still_has_an_owner()?;
            }
            Op::Remove { id, rotation } => {
                if self.member(id).is_none() {
                    return Err(Error::Refused("This person is not a member."));
                }
                self.end(id, self.epoch + 1);
                self.rotate_if(true, Some(rotation), entry.at)?;
                self.still_has_an_owner()?;
            }
            Op::Rotate { rotation } => self.rotate_if(true, Some(rotation), entry.at)?,
            Op::Close {} => self.closed = true,
        }
        Ok(())
    }

    fn add(&mut self, person: &Person, role: Role, invite: &str, at: i64) -> Result<()> {
        person.verify(&self.space)?;
        if self.member(&person.id).is_some() || self.invites.contains_key(&person.id) {
            return Err(Error::Refused("This person is a member already."));
        }
        if self.members.values().filter(|m| m.active).count() >= MAX_MEMBERS {
            return Err(Error::Refused("This shared vault is full."));
        }
        if let Some(uses) = self.invites.get_mut(invite).and_then(|i| i.uses.as_mut()) {
            *uses -= 1;
        }
        self.join(person, role, at);
        self.members.get_mut(&person.id).expect("just added").invite = invite.to_owned();
        Ok(())
    }

    fn join(&mut self, person: &Person, role: Role, at: i64) {
        let member = self.members.entry(person.id.clone()).or_default();
        (member.name, member.lock) = (person.name.clone(), person.lock.clone());
        (member.role, member.since, member.active) = (role, at, true);
        if role >= Role::Editor {
            member.wrote.push((self.epoch, None));
        }
    }

    fn end(&mut self, id: &str, epoch: u32) {
        if let Some(member) = self.members.get_mut(id) {
            member.active = false;
            close(&mut member.wrote, epoch);
        }
        self.forget_invites(id);
    }

    /// Ends the invites whose code this person knows. They could come back with one, or read the next key.
    /// `true` says that the key was in one of them.
    fn forget_invites(&mut self, id: &str) -> bool {
        let used = self.members.get(id).map(|m| m.invite.clone()).unwrap_or_default();
        let known = |invite: &String, i: &Invite| i.by == id || (!i.approval && *invite == used);
        let with_key = self.invites.iter().any(|(invite, i)| !i.approval && known(invite, i));
        self.invites.retain(|invite, i| !known(invite, i));
        with_key
    }

    fn rotate_if(&mut self, needed: bool, rotation: Option<&Rotation>, at: i64) -> Result<()> {
        let Some(rotation) = rotation else {
            return if needed { Err(Error::Refused("A new key is missing.")) } else { Ok(()) };
        };
        let given: BTreeSet<&str> = rotation.keys.keys().map(String::as_str).collect();
        if rotation.epoch != self.epoch + 1 || given != self.receivers(at).into_keys().collect() {
            return Err(Error::Refused("The new key is not for the right people."));
        }
        self.epoch = rotation.epoch;
        self.stale = false;
        Ok(())
    }

    fn still_has_an_owner(&self) -> Result<()> {
        if self.members.values().any(|m| m.active && m.role == Role::Owner) {
            Ok(())
        } else {
            Err(Error::Refused("A shared vault needs an owner. Make someone else an owner first, or delete it."))
        }
    }
}

fn close(wrote: &mut [(u32, Option<u32>)], epoch: u32) {
    if let Some((_, to @ None)) = wrote.last_mut() {
        *to = Some(epoch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Someone {
        me: Identity,
        person: Person,
    }

    fn someone(name: &str) -> Someone {
        let me = Identity::generate();
        Someone { person: Person::new("s", &me, name), me }
    }

    struct Vault {
        roster: Roster,
        key: Key,
        owner: Someone,
    }

    fn vault() -> Vault {
        let owner = someone("Olga");
        let key = crypto::random_key();
        let mut roster = Roster::new("s", &owner.me.id());
        let wrapped = crypto::wrap(&key, &owner.me.lock(), &key_context("s", 1, &owner.me.id())).unwrap();
        let op = Op::Create { space: "s".into(), person: owner.person.clone(), key: wrapped };
        roster.apply(&roster.sign(&owner.me, 1, op)).unwrap();
        Vault { roster, key, owner }
    }

    impl Vault {
        fn apply(&mut self, by: &Identity, op: Op) -> Result<Entry> {
            let signed = self.roster.sign(by, 10, op);
            self.roster.apply(&signed)
        }
        fn own(&mut self, op: Op) -> Result<Entry> {
            let signed = self.roster.sign(&self.owner.me, 10, op);
            self.roster.apply(&signed)
        }
        fn add(&mut self, who: &Someone, role: Role) -> Result<Entry> {
            self.own(Op::Add { person: who.person.clone(), role, invite: String::new(), key: "k".into() })
        }
        fn rotation(&self, without: Without) -> Rotation {
            self.roster.rotation(10, without, &self.key).unwrap().0
        }
        fn invite(&mut self, role: Role, approval: bool, uses: u32, expires: i64) -> Identity {
            let invite = Identity::generate();
            let key = (!approval).then(|| "k".to_owned());
            let op = Op::Invite { id: invite.id(), lock: invite.lock(), role, approval, uses, expires, key };
            self.own(op).unwrap();
            invite
        }
    }

    const NOT_OWNER: Error = Error::Refused("Only an owner may change the member list.");

    #[test]
    fn only_the_known_creator_can_begin() {
        let (olga, eve) = (someone("Olga"), someone("Eve"));
        let mut roster = Roster::new("s", &olga.me.id());
        let op = |who: &Someone| Op::Create { space: "s".into(), person: who.person.clone(), key: "k".into() };
        assert!(roster.apply(&roster.sign(&eve.me, 1, op(&eve))).is_err());
        assert!(roster.apply(&roster.sign(&olga.me, 1, Op::Close {})).is_err());
        roster.apply(&roster.sign(&olga.me, 1, op(&olga))).unwrap();
        assert_eq!(roster.role(&olga.me.id()), Some(Role::Owner));
        assert!(roster.apply(&roster.sign(&olga.me, 1, op(&olga))).is_err());
    }

    #[test]
    fn entries_cannot_be_changed_replayed_or_left_out() {
        let mut v = vault();
        let (ben, cleo) = (someone("Ben"), someone("Cleo"));
        let before = v.roster.clone();
        let add = |who: &Someone| Op::Add {
            person: who.person.clone(),
            role: Role::Viewer,
            invite: String::new(),
            key: "k".into(),
        };
        let first = v.roster.sign(&v.owner.me, 2, add(&ben));
        let mut forged = first.clone();
        forged.body = forged.body.replace("viewer", "owner");
        assert_eq!(v.roster.apply(&forged), Err(Error::Signature));
        v.roster.apply(&first).unwrap();
        assert_eq!(v.roster.apply(&first), Err(Error::Outdated));
        let second = v.roster.sign(&v.owner.me, 3, add(&cleo));
        assert_eq!(before.clone().apply(&second), Err(Error::Outdated), "the first entry is missing");
        // Signed for another vault.
        let mut other = Roster { space: "t".into(), ..v.roster.clone() };
        assert_eq!(other.apply(&second), Err(Error::Signature));
        v.roster.apply(&second).unwrap();
    }

    #[test]
    fn rights_are_what_the_role_says() {
        let mut v = vault();
        let (editor, viewer, eve) = (someone("Ed"), someone("Vi"), someone("Eve"));
        v.add(&editor, Role::Editor).unwrap();
        v.add(&viewer, Role::Viewer).unwrap();
        let add = Op::Add { person: eve.person.clone(), role: Role::Owner, invite: String::new(), key: "k".into() };
        for who in [&editor, &viewer, &eve] {
            assert_eq!(v.apply(&who.me, add.clone()), Err(NOT_OWNER));
            let up = Op::Role { id: who.me.id(), role: Role::Owner, rotation: None };
            assert_eq!(v.apply(&who.me, up), Err(NOT_OWNER));
            assert_eq!(v.apply(&who.me, Op::Close {}), Err(NOT_OWNER));
        }
        assert!(v.roster.may_have_written(&editor.me.id(), 1) && !v.roster.may_have_written(&viewer.me.id(), 1));
        // The proof is for the name and keys that were signed, by the person themself.
        let mut renamed = eve.person.clone();
        renamed.name = "Olga".into();
        let op = Op::Add { person: renamed, role: Role::Viewer, invite: String::new(), key: "k".into() };
        assert_eq!(v.own(op), Err(Error::Signature));
        assert!(v.add(&editor, Role::Viewer).is_err(), "members are not added twice");
    }

    #[test]
    fn whoever_loses_access_loses_the_key() {
        let mut v = vault();
        let (ben, cleo) = (someone("Ben"), someone("Cleo"));
        v.add(&ben, Role::Editor).unwrap();
        v.add(&cleo, Role::Viewer).unwrap();
        let ben_id = ben.me.id();

        let everyone = v.rotation(Without::Nobody);
        assert!(v.own(Op::Remove { id: ben_id.clone(), rotation: everyone }).is_err(), "Ben would get the new key");
        let mut nobody = v.rotation(Without::Member(&ben_id));
        nobody.keys.clear();
        assert!(v.own(Op::Remove { id: ben_id.clone(), rotation: nobody }).is_err(), "Cleo would be locked out");
        assert!(v.own(Op::Role { id: ben_id.clone(), role: Role::Viewer, rotation: None }).is_err());

        let (rotation, key) = v.roster.rotation(10, Without::Member(&ben_id), &v.key).unwrap();
        let context = key_context("s", 2, &cleo.me.id());
        assert_eq!(*cleo.me.unwrap(&rotation.keys[&cleo.me.id()], &context).unwrap(), *key);
        assert_eq!(*Roster::previous_key("s", &rotation, &key).unwrap(), *v.key);
        v.own(Op::Remove { id: ben_id.clone(), rotation }).unwrap();
        assert_eq!(v.roster.role(&ben_id), None);
        assert!(v.roster.may_have_written(&ben_id, 1), "what Ben did before stays valid");
        assert!(!v.roster.may_have_written(&ben_id, 2));
        assert_eq!(v.apply(&ben.me, Op::Leave {}), Err(NOT_OWNER));

        v.add(&ben, Role::Editor).unwrap();
        assert!(v.roster.may_have_written(&ben_id, 2), "welcome back");
    }

    #[test]
    fn leaving_asks_for_a_new_key() {
        let mut v = vault();
        let ben = someone("Ben");
        v.add(&ben, Role::Editor).unwrap();
        v.apply(&ben.me, Op::Leave {}).unwrap();
        assert!(v.roster.stale && v.roster.member(&ben.me.id()).is_none());
        let rotation = v.rotation(Without::Nobody);
        v.own(Op::Rotate { rotation }).unwrap();
        assert!(!v.roster.stale && v.roster.epoch == 2);
        assert!(!v.roster.may_have_written(&ben.me.id(), 2));
    }

    #[test]
    fn one_owner_always_stays() {
        let mut v = vault();
        let ben = someone("Ben");
        let olga = v.owner.me.id();
        v.add(&ben, Role::Editor).unwrap();
        assert!(v.own(Op::Leave {}).is_err());
        assert!(v.own(Op::Role { id: olga.clone(), role: Role::Editor, rotation: None }).is_err());
        let rotation = v.rotation(Without::Member(&olga));
        assert!(v.own(Op::Remove { id: olga.clone(), rotation }).is_err());
        v.own(Op::Role { id: ben.me.id(), role: Role::Owner, rotation: None }).unwrap();
        v.own(Op::Leave {}).unwrap();
        assert_eq!(v.own(Op::Close {}), Err(NOT_OWNER));
        v.apply(&ben.me, Op::Close {}).unwrap();
        assert!(v.apply(&ben.me, Op::Leave {}).is_err(), "nothing comes after the end");
    }

    #[test]
    fn invites_let_in_whom_they_should() {
        let mut v = vault();
        let join = |who: &Someone, invite: &Identity, role| Op::Add {
            person: who.person.clone(),
            role,
            invite: invite.id(),
            key: "k".into(),
        };
        let (ben, cleo, dan) = (someone("Ben"), someone("Cleo"), someone("Dan"));

        let once = v.invite(Role::Viewer, false, 1, 0);
        assert!(v.apply(&once, join(&ben, &once, Role::Owner)).is_err(), "the invite decides about the role");
        assert_eq!(v.apply(&once, Op::Close {}), Err(NOT_OWNER));
        v.apply(&once, join(&ben, &once, Role::Viewer)).unwrap();
        assert!(v.apply(&once, join(&cleo, &once, Role::Viewer)).is_err(), "used up");

        let old = v.invite(Role::Viewer, false, 0, 9);
        assert!(v.apply(&old, join(&cleo, &old, Role::Viewer)).is_err(), "expired");
        assert!(!v.roster.receivers(10).contains_key(old.id().as_str()));

        let ask = v.invite(Role::Editor, true, 0, 0);
        assert!(v.apply(&ask, join(&cleo, &ask, Role::Editor)).is_err(), "an owner has to say yes");
        v.own(join(&cleo, &ask, Role::Viewer)).unwrap();
        v.own(Op::Revoke { id: ask.id(), rotation: None }).unwrap();
        assert!(v.own(join(&dan, &ask, Role::Viewer)).is_err(), "revoked");

        let open = v.invite(Role::Viewer, false, 0, 0);
        assert!(v.roster.receivers(10).contains_key(open.id().as_str()));
        assert!(v.own(Op::Revoke { id: open.id(), rotation: None }).is_err(), "this invite contained the key");
        let rotation = v.rotation(Without::Invite(&open.id()));
        v.own(Op::Revoke { id: open.id(), rotation: Some(rotation) }).unwrap();
        assert!(v.apply(&open, join(&dan, &open, Role::Viewer)).is_err());
    }

    #[test]
    fn nobody_comes_back_with_an_old_invite() {
        let mut v = vault();
        let (ben, again) = (someone("Ben"), someone("Ben again"));
        let shared = v.invite(Role::Editor, false, 0, 0);
        let (ask, other) = (v.invite(Role::Editor, true, 0, 0), v.invite(Role::Viewer, false, 0, 0));
        let join = |who: &Someone| Op::Add {
            person: who.person.clone(),
            role: Role::Editor,
            invite: shared.id(),
            key: "k".into(),
        };
        v.apply(&shared, join(&ben)).unwrap();
        let ben_id = ben.me.id();

        let mut demoted = Vault { roster: v.roster.clone(), key: v.key.clone(), owner: someone("nobody") };
        demoted.owner.me = Identity::parse(&v.owner.me.seed()).unwrap();
        let rotation = demoted.rotation(Without::Rights(&ben_id));
        assert!(rotation.keys.contains_key(&ben_id) && !rotation.keys.contains_key(&shared.id()));
        demoted.own(Op::Role { id: ben_id.clone(), role: Role::Viewer, rotation: Some(rotation) }).unwrap();
        assert!(demoted.apply(&shared, join(&again)).is_err(), "or Ben could change things again");

        let rotation = v.rotation(Without::Member(&ben_id));
        assert!(!rotation.keys.contains_key(&shared.id()), "Ben knows this invite and could read the key");
        v.own(Op::Remove { id: ben_id, rotation }).unwrap();
        assert!(v.apply(&shared, join(&again)).is_err());
        assert!(v.roster.invites.contains_key(&ask.id()) && v.roster.invites.contains_key(&other.id()));
    }

    #[test]
    fn a_key_that_can_receive_nothing_is_refused() {
        let mut v = vault();
        let zoe = Identity::generate();
        // The neutral point of the curve and one of order eight.
        let eight = "4Ot6fDtBuK4WVuP68Z_EatoJjeucMrH9hmIFFl9JuAA";
        for lock in [crypto::encode([0u8; 32]), eight.to_owned()] {
            let proof = zoe.sign("person", &["s", &lock, "Zoe"]);
            let person = Person { id: zoe.id(), lock: lock.clone(), name: "Zoe".into(), proof };
            let op = Op::Add { person, role: Role::Viewer, invite: String::new(), key: "k".into() };
            assert_eq!(v.own(op), Err(Error::Malformed));
            let (id, key) = (Identity::generate().id(), Some("k".to_owned()));
            let op = Op::Invite { id, lock, role: Role::Viewer, approval: false, uses: 0, expires: 0, key };
            assert_eq!(v.own(op), Err(Error::Malformed));
        }
    }

    #[test]
    fn an_invite_with_the_key_never_ends_without_a_new_key() {
        let mut v = vault();
        let (olga, ben) = (v.owner.me.id(), someone("Ben"));
        v.add(&ben, Role::Owner).unwrap();
        assert!(!v.roster.needs_rotation(&olga, Role::Editor));
        let (invite, ask) = (v.invite(Role::Viewer, false, 0, 0), v.invite(Role::Viewer, true, 0, 0));
        assert!(v.roster.needs_rotation(&olga, Role::Editor));
        let down = |rotation| Op::Role { id: olga.clone(), role: Role::Editor, rotation };
        assert!(v.apply(&ben.me, down(None)).is_err(), "Olga knows its code");
        let rotation = v.rotation(Without::Rights(&olga));
        v.apply(&ben.me, down(Some(rotation))).unwrap();
        assert!([invite, ask].iter().all(|i| !v.roster.invites.contains_key(&i.id())) && v.roster.epoch == 2);
        assert!(v.roster.may_have_written(&olga, 2), "an editor still writes");
    }
}
