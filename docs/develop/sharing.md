# How shared vaults work

For people who want to check the design, or change it. The code is in `crates/share` (what app and server agree on), `crates/server` and `crates/core/src/share`.

## The idea

The server is a mailbox, and nobody has to trust it. Everything that decides who belongs to a shared vault is signed by people, and everybody's app checks it again.

| Part | Protected by |
|---|---|
| Entries, credentials, snippets | XChaCha20-Poly1305 with the key of the vault, and a signature by the author |
| The list of members | A chain of signed entries, checked by the same code in the server and in every app |
| The key of the vault | X25519 to each member, once per epoch |
| The connection | TLS, and a signature over a number that the server picks for each connection |

## People

For every shared vault an app makes a random seed. Two keys come from it: Ed25519 for signatures, whose public half is the person's id, and X25519 for receiving keys. Someone who is in two shared vaults has two ids that cannot be linked.

The sixteen digits that people compare are a hash of the id.

## The list of members

Each entry of the list names the hash of the one before, so the server cannot leave one out, change the order, or show an invented one. There are entries for creating the vault, invites, people who join, roles, removals and new keys.

`Roster::apply` in `crates/share/src/roster.rs` is the only judge of what is allowed. An app starts from the id of the person who created the vault, which it learned from the invite, and applies one entry after the other.

## Invites

An invite is a key pair whose seed is in the code, together with the address of the server, the fingerprint of its certificate and the id of the creator.

- **Without approval**, the list contains the vault's key, encrypted to the invite. Whoever has the code can read it and sign their own entry into the list.
- **With approval**, the invite only allows asking. An owner's app adds the person and encrypts the key to them.

## Epochs

When somebody loses access, or the right to change entries, an owner's app makes a new key in the same step. The new epoch contains the key before it, encrypted with the new one, so members can read what is older. Nothing is encrypted again, because the person who left could have kept it anyway.

An entry counts only if its author was allowed to write in the epoch it belongs to. Every app also remembers the latest epoch in which it has read everything. A version that it does not know from an earlier epoch can only come from a server that was set back, perhaps from someone who has been removed since. It is not taken over, and an editor's app replaces it.

## Entries

The encrypted content is an object with the kind of the entry and its values. Defaults are left out, and fields that an app does not know are kept, so that different versions of Postern can work together. A deleted entry is an empty one, which only the apps can tell.

The server accepts version *n* + 1 of an entry only if it has version *n*. An app that is too late fetches the other version, combines the fields using the last common state, and tries again. If both changed the same field, the version on the server stays, and the other one becomes a copy. A login, or anything else that only makes sense as a whole, is one field.

The author's app puts the time into the signed part, always later than in the version before. After a restore the version numbers start again, so only the time decides which of two versions is the later one. An app that has the later one keeps it and sends it again, with its original time.

An app that cannot use a version keeps what it had and notes why: written by a newer Postern (it is never overwritten), damaged or not allowed (it may be replaced), or with the id of something outside the shared vault. One such entry does not stop the others.

## What a member can do to another

Someone who may edit is not automatically trusted with your computer or your other passwords:

- A shared entry can only use credentials, providers and jump hosts from the same shared vault. Everything else is refused at the moment of use, whatever the entry says.
- Before your own login, your PAM account, a startup command, a tunnel or your SSH agent is used for a shared entry in a way you have not agreed to yet, the app asks you. What you agreed to is stored in your vault as a hash of everything that matters: address, route, login, command and tunnels. The code is in `crates/core/src/agree.rs`.
- Programs from a shared entry need your consent, like all others, and again after each change.
- A login on a personal folder that contains a shared vault does not reach the entries in it.

## Limits of the design

- Someone who was a member and controls the server can show an old state to a person who has just joined, because that person has nothing to compare it with. The same is true after a restore, until an owner's app has been online.
- Someone who worked offline and is the first to reach a restored server can replace a change to the same entry that they had not seen yet.
- The server can hold back changes. The app notices a broken or a shorter list, not a missing message.
- There is no way to prove later who wrote what to someone outside.

## The protocol

WebSocket on `/v1`, with one JSON object per message. `crates/share/src/lib.rs` has all of them. The server says hello with its version and a random number, and the app answers with a signature over it. Before that signature the server accepts no more than 64 kB. After it the app asks and the server answers. The server speaks up only to say that there is something new.
