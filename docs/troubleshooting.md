# When something does not work

## Connecting

**The host key has changed.** The server was reinstalled, or someone is in between. Ask the administrator before you go on. If the change is right, tick that you know why, and trust the new key.

**The server may only offer outdated algorithms.** Old equipment. Turn on **Allow outdated algorithms** under the SSH options of that connection.

**An RDP server refuses the login, but the password is right.** Check the **Domain**. For a local account, try `.` or the name of the computer. If the password has to be changed at the next login, do that with the system's own client first.

**RDP to an old or unusual server ends at once.** Try it without **Network Level Authentication**.

**A one-time code is refused the second time.** Many servers accept each code only once. Wait until the next one, at most 30 seconds.

**VNC: the server only offers sign-in methods that are not supported.** RealVNC servers often allow only their own. In the server's options, choose **VNC password** and allow connections with less encryption, then use a [jump host](/connect/routes#jump-hosts).

## The app

**The window is empty on Linux.** Some graphics drivers and WebKitGTK do not get along. Start Postern like this:

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 postern
```

**macOS: "Postern is damaged and can't be opened".** That is how macOS describes a downloaded app without an Apple certificate. [Check the download](/guide/install#check-a-download), then:

```bash
xattr -d com.apple.quarantine /Applications/Postern.app
```

**Unlocking with this device does not work on Linux.** It needs a keyring service such as GNOME Keyring or KWallet.

**I forgot the master password.** There is no way back into the vault. If you used **Unlock with this device**, open it that way and make an [export](/guide/import#export), then create a new vault from it.

## Report a problem

[Open an issue](https://github.com/eliasthecactus/postern/issues/new/choose), without real host names and passwords. With these, Postern writes down more about what it does:

```bash
RUST_LOG=postern=debug,postern_core=debug postern
```
