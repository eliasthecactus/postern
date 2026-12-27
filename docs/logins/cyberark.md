# CyberArk

## With your own account (PVWA)

Under **Settings › PAM and passwords**, add **CyberArk (PVWA)**.

| Field | Value |
|---|---|
| Address | `https://pvwa.example.com/PasswordVault` |
| Sign in with | **CyberArk**, **LDAP**, **RADIUS** or **Windows** |

With RADIUS and a second factor, turn on **Ask for a one-time code when signing in**.

Search for accounts by address, user name or name. The account ID looks like `12_34`.

- If the platform wants a **reason**, Postern asks for it.
- With exclusive access, the account is checked in after the last session that uses it.
- Your account needs the permissions *List accounts* and *Retrieve accounts* on the safe.

## Without a person (Central Credential Provider)

Add **CyberArk Central Credential Provider**.

| Field | Value |
|---|---|
| Address | `https://ccp.example.com` |
| Application ID | As registered in CyberArk |
| Safe | Where the account is |

On a connection, enter the **object name** of the account. The provider has no search.

The provider decides by application ID, and usually by the address of your computer too. That means everyone at this computer gets the password. For people, PVWA is the better choice.

## Not supported

Sessions through PSM are ordinary RDP or SSH connections to the PSM server, and you can store them as such. Postern has no special support for them.
