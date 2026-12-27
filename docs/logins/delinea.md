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

Machine and URL are not used. The connection decides where to go.

## Check-out, comments and tickets

- If a secret needs a **comment** or a **ticket number**, Postern asks for it.
- If it needs a **check-out**, Postern does that when you connect, and checks it in after the last session with it. Turn off **Check secrets in when the session ends** if you want to do that yourself.
- If it needs an **approval**, request it in Secret Server first. Postern shows what Secret Server says.

## If it does not work

| Message | Reason |
|---|---|
| Something about the certificate | Your Secret Server uses a certificate of your own authority. Install that on your computer, or paste it into **Certificate of a private CA**. |
| The sign-in was refused | Check the domain, and whether the account needs a one-time code or an API token |
| Not found | The path is missing from the address, often `/SecretServer` |
