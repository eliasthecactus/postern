# Delinea

## Secret Server

Under **Settings › PAM and passwords**, add **Delinea Secret Server**.

| Field | Value |
|---|---|
| Address | As in your browser, with the path: `https://vault.example.com/SecretServer`. In the cloud: `https://example.secretservercloud.com` |
| Sign in with | **User name and password**, or an **API token** |
| Domain | For Active Directory accounts |
| Ask for a one-time code | Turn it on if your account needs a second factor |

Secret Server must allow its web services: **Admin › Configuration › Application › Enable Webservices**.

### An API token instead

Your user preferences in Secret Server can generate a token. Use one if you sign in to Secret Server through SAML or another identity provider, because an app cannot use those with a user name and password.

## Delinea Platform

Add **Delinea Platform** with the address `https://example.delinea.app`, and the client ID and secret of a service user. Postern asks the platform where your Secret Server is. If that does not work, enter its address yourself.

## Open a secret

Once a Secret Server or Platform is set up, its folders are in the sidebar below your connections. Postern signs in when you open them or search, not before.

![The folders of a Secret Server below the connections, with the menu of a secret](/screens/secrets.webp)

- **Double-click a secret**, or press <kbd>Enter</kbd> on it, to connect. The computer comes from the secret.
- **Search** with <kbd>⌘K</kbd> or <kbd>Ctrl+Shift+K</kbd>, or with the filter of the sidebar. Both look at the whole Secret Server. What you type goes there as soon as it has two letters, unless it contains `@`, `:`, `/` or `\`, because that could be an address with a password. A Secret Server from a [shared vault](/share/) gets nothing before you open it or choose **Search in** once. The filter of the sidebar searches only what you opened there.
- **Right-click** to open it in a split, to browse its files, to copy the password or the user name, or to save it as a connection of your own.

Which programs a secret opens with is decided by its launchers in Secret Server: PuTTY becomes an SSH session, Remote Desktop a desktop, a web launcher a page. If there are several, a double-click takes the first one Postern knows. The right-click menu has SSH, RDP and files for every secret.

If a secret is for many computers, such as an account of a domain, Postern asks which one. If Secret Server limits them to a list, you choose from that list.

If Secret Server wants a session to be recorded, Postern tells you that it cannot do that, and asks before it goes on. When you save such a secret as a connection, it asks then, and not again each time you connect. Sessions through the proxy are recorded by Secret Server itself, if it is set up that way.

## Through the proxy or a distributed engine

Some servers can be reached only by Secret Server or by one of its distributed engines. Then the session goes through their proxy:

- For a secret with **Enable Proxy**, Postern does that by itself.
- For others, right-click the secret and choose **Connect through the proxy**. If the secret has no launcher for SSH or RDP, that stops with a message. Postern does not go around the proxy.
- On a saved connection, turn on **Connect through the proxy of Secret Server** below the secret.

Postern asks Secret Server for a login that is good for this one session, and connects to the proxy with it. The proxy signs in to the server, so this also works if you may not see the password. If you may, Postern can type it when `sudo` asks.

This is for SSH, files over SFTP, and RDP. Someone has to set it up in Secret Server first: the SSH and RDP proxy, for engines in the settings of their site, and a firewall that lets you reach them. In the cloud, the SSH proxy works through an engine only. The RDP proxy uses port 3390 unless it was changed.

## Launches from the website

Under **Settings › PAM and passwords**, turn on **Open launches from the Secret Server website here**. From then on, a click on a launcher in your browser comes to Postern instead of Delinea's own launcher. Turn it off, and Delinea's launcher gets them back.

A click there gives the launcher a code that only Delinea's own program can redeem. So Postern asks Secret Server which secret it was:

- **If your sessions are recorded** and you may see the recordings, Secret Server knows it. It has to be your own launch, and one that has not ended. The secret is shown, and <kbd>Enter</kbd> connects.
- **Otherwise** Postern shows the secrets you used last, with the most likely one first. Look at the name before you press <kbd>Enter</kbd>, or search for another one.

It never connects by itself, because any page in your browser can open such a link. It also follows only links of a Secret Server that is set up in Postern. For Secret Server, what Postern opens is a session of its own, so your click on the website may be listed there as a launch that never started.

This needs the installed app. If you move it, turn the switch off and on again. When you uninstall Postern, Delinea's launcher gets the links back.

## Which fields are used

Postern goes by the names of the fields in the secret:

| Field in the secret | Used as |
|---|---|
| Username | User name |
| Domain | Domain |
| Password | Password |
| Private Key | SSH key, also as an attached file |
| Private Key Passphrase | Passphrase of the key |
| TOTP, OTP | One-time code |

Machine, Host, Server, Computer, IP address and URL say where to go when you [open the secret itself](#open-a-secret). On a connection of your own, the connection decides.

## Check-out, comments and tickets

- If a secret needs a **comment** or a **ticket number**, Postern asks for it.
- If it needs a **check-out**, Postern does that when you connect, and checks it in after the last session with it. Turn off **Check secrets in when the session ends** if you want to do that yourself. A password that you copied stays checked out until Secret Server ends that, because giving it back could change it.
- If it needs an **approval**, request it in Secret Server first. Postern shows what Secret Server says.

## If it does not work

| Message | Reason |
|---|---|
| Something about the certificate | Your Secret Server uses a certificate of your own authority. Install that on your computer, or paste it into **Certificate of a private CA**. |
| The sign-in was refused | Check the domain, and whether the account needs a one-time code or an API token |
| Secret Server does not hand out the password | You may use the secret, but not see its password. Connect [through the proxy](#through-the-proxy-or-a-distributed-engine). |
| Not found | The path is missing from the address, often `/SecretServer` |
