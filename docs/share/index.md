# Shared vaults

A shared vault is a folder that several people have. When one of them adds, changes or removes something in it, everyone else has the change a moment later.

![Members, invites and someone who would like to join](/screens/shares.webp)

It needs a small server that you run yourself, because somebody has to pass the changes on. The server sees only encrypted data. [Setting one up](/share/server) takes a few minutes, and only one person has to do it.

## Share something

1. Right-click a folder and choose **Share this folder**. To start with an empty one, use **Settings › Shared vaults › New shared vault**.
2. Enter your name as the others should see it, the address of the server, and its key. Whoever runs the server knows both.
3. Decide about the logins. Without **Share the logins too**, yours stay with you, and everyone else enters their own.

From now on, whatever you put into this folder is shared. Postern asks before you move something in or out.

## Invite people

**Settings › Shared vaults › Invite** makes a code that you send to the person. They paste it under **Join with an invite**.

| Choice | What it means |
|---|---|
| **Role** | What they may do, see below |
| **I approve everyone** | They ask to join, and get nothing before an owner agrees. This is the default. |
| **The invite is enough** | Whoever has the code is in at once. Treat it like a password. |
| **For more than one person** | One code for a whole team. Otherwise it works once. |
| **Valid for** | A day, a week, a month, or until you withdraw it |

When someone asks, a number appears next to the shared vault. Both sides see the same sixteen digits. Compare them on the phone, and you know that it is really this person who gets in.

## Roles

| | Can use | Can edit | Owner |
|---|---|---|---|
| Connect, and use the shared logins | Yes | Yes | Yes |
| Use a login of their own | Yes | Yes | Yes |
| Add, change and remove entries | | Yes | Yes |
| Invite, approve and remove people | | | Yes |

There can be several owners, and there should be at least two. Nobody else can let people in, not even the administrator of the server.

::: warning "Can use" is not "cannot see"
To sign in with a password, a computer has to know it. Someone who wants to can therefore find out every shared password, whatever their role. If that is a problem, let people use [their own logins](#a-login-of-your-own), or a [PAM system](#with-a-pam-system) that decides for each person and changes passwords after use.
:::

## A login of your own

In a shared connection or folder, **Login** has two sides. **The same for everyone** is part of the shared vault. **Only mine** is a login that nobody else sees, and it wins over the shared one. It also works if you may not change anything else.

On a folder it applies to everything inside.

Others can change where a shared connection leads. So before your own login goes somewhere new, Postern shows you the server, the way there and the login, and connects only when you agree. It does the same before it uses your PAM account, runs a startup command, opens a tunnel or lends out your SSH agent for a shared connection. You are asked once, and again after someone changes one of these things.

## With a PAM system

Share the provider under **Settings › PAM and passwords**, with **Belongs to**. Everyone then uses the same address and settings, but **signs in with their own account**. Your PAM system decides what each person may see, and its log shows who took what.

This is the safest way to work together: the shared vault says where the password is, and never contains it.

## Working offline

All entries are also in your own vault. Without the server you can connect, and change things too. The changes are sent when it is back.

If two people changed the same thing in the meantime, the change that reached the server first wins, and the other version is kept next to it as "… (my version)". Changes to different fields of an entry are simply combined. A login counts as one field, so nobody ends up with the user name of one and the password of the other.

If you may no longer edit when you come back, your unsent changes are not lost: they are in a folder of your own called "… (my version)".

An entry that the server does not accept, for example because the shared vault is full, holds up nothing else. **Settings › Shared vaults** says which one it is. An entry can hold about 380 kB of text.

## Different versions of Postern

They work together. If someone uses something that your version does not know yet, the entry stays as you had it, and Postern tells you to update when you try to change it.

## When someone leaves

Remove the person in the list of members. Their app deletes the entries as soon as it reaches the server, and everything after that is encrypted with a new key that they do not get. The invites they made stop working too.

What somebody already knew, they still know. **Change the passwords that were shared with them.** This is true for every tool of this kind.

## Leave, or end it

**Leave** removes the entries from your vault. **Delete for everyone** ends it: the server deletes its content, and you keep the entries as your own. If you are the last owner, make somebody else an owner first, or delete it.

If the server is gone for good, both still work on your side, and you can keep the entries. You can come back later with a new invite.
