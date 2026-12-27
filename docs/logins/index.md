# How logins work

Every connection and every folder has a **Login**. It can be one of these:

| Login | When to use it |
|---|---|
| **Same as the folder** | The default. One login for everything in the folder. |
| **Saved credential** | One account for servers in different places. Change the password once under **Settings › Credentials**. |
| **From a PAM system or password manager** | The password lives there, and Postern fetches it when you connect. |
| **Only for this entry** | User name, password, key and one-time code, stored right here |
| **Ask every time** | Nothing is stored |
| **No login** | For what needs none |

## From a PAM system

![Choosing a secret from Secret Server](/screens/pam-login.webp)

1. Add the system under **Settings › PAM and passwords**, and choose **Test**.
2. On a connection or a folder, choose **From a PAM system or password manager** as the login, search for the secret, and pick it.

What happens when you connect:

1. Postern signs in to the PAM system, once per unlock.
2. It fetches the secret, over HTTPS only.
3. The login is used for the connection. It stays in memory and is never written to the vault.
4. When the last session that uses the secret ends, Postern hands it back, if the system knows check-outs. That also works while Postern is locked.

If the system wants a reason or a ticket number, Postern asks you and passes it on.

### What is stored

The address of the system and how you sign in to it. Leave the password empty and you are asked once per unlock. Then not even the login to your PAM system is in the vault.

### Which systems

| System | How it was tested |
|---|---|
| [Delinea Secret Server and Delinea Platform](/logins/delinea) | Against a simulated server, built from the public API documentation |
| [CyberArk PVWA and Central Credential Provider](/logins/cyberark) | Against a simulated server, built from the public API documentation |
| [HashiCorp Vault and OpenBao](/logins/vault) | Against a real OpenBao server, in every build |
| [1Password and Bitwarden](/logins/password-managers) | Uses their own command-line tools |

::: info You can help
Delinea and CyberArk are not available to the people who develop Postern. If you use one of them, [tell us](https://github.com/eliasthecactus/postern/issues) how it went, also when everything worked.
:::

## One-time codes

A login can hold the seed of a one-time code (TOTP). Postern then answers when a server asks for a code, and the menu of a session copies the current one. If a PAM secret has a field `totp` or `otp`, it is used the same way.

## Who can see a password?

You can, with the eye next to a stored one. Anyone who can use a password can find out what it is. To let people connect without that, use a PAM system that changes the password after every use. In a [shared vault](/share/) the same is true for everyone in it.
