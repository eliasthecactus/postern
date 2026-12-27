# Install

Get the file for your system from the [latest release](https://github.com/eliasthecactus/postern/releases/latest).

| System | File |
|---|---|
| Windows 10 and 11 | `Postern_…_x64-setup.exe` |
| macOS 11 or newer, Apple silicon | `Postern_…_aarch64.dmg` |
| macOS 11 or newer, Intel | `Postern_…_x64.dmg` |
| Debian, Ubuntu and relatives | `.deb`, for `amd64` or `arm64` |
| Fedora, openSUSE and relatives | `.rpm`, for `x86_64` or `aarch64` |
| Any other Linux | `.AppImage` |

## The warning at the first start

Postern is not signed with a certificate from Microsoft or Apple. Those cost money every year, and this is a free project. Your system therefore warns you once.

**Windows** shows "Windows protected your PC". Choose **More info**, then **Run anyway**.

**macOS** says that Apple could not check the app. Close the message, open **System Settings › Privacy & Security**, scroll down and choose **Open Anyway**.

You do not have to take the file on trust. [Check it first](#check-a-download), it takes one command.

## Linux

::: code-group

```bash [Debian, Ubuntu]
sudo apt install ./Postern_*.deb
```

```bash [Fedora]
sudo dnf install ./Postern-*.rpm
```

```bash [AppImage]
chmod +x Postern_*.AppImage && ./Postern_*.AppImage
```

:::

The packages need WebKitGTK 4.1, which exists from Ubuntu 22.04 and Debian 12 onwards. To use a serial port, your user usually has to be in the group `dialout`:

```bash
sudo usermod -aG dialout $USER
```

Log out and in again afterwards.

## Updates

Postern looks for a new version when it starts and shows what is new. Nothing is installed until you say so. **Settings › Updates** has the same, and a switch that turns the check off.

Each update carries a signature that the app verifies before it installs anything. The key for it is not on GitHub's side of the download, so a swapped file is refused.

- With the `.deb` and `.rpm` packages, the system asks for an administrator's password.
- On macOS, the system may ask again whether Postern may use the keychain after an update, if you let [this computer open the vault without asking](/security#this-computer-without-asking). That is a consequence of the missing Apple certificate.

## Check a download

Every file is built on GitHub from the public source code, and GitHub signs a statement about it. With the [GitHub CLI](https://cli.github.com):

```bash
gh attestation verify Postern_0.3.0_x64-setup.exe --repo eliasthecactus/postern
```

The file `SHA256SUMS` of each release has the checksums of all files.

## Remove it

Uninstall it like any other program. Your vault stays, because it might be the only copy. [The vault file](/vault-file#where-things-are) tells you where it is.
