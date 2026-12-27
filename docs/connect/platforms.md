# Guacamole, Proxmox, vCenter

A **platform** is a folder that fills itself: Postern signs in to the system, asks what is there and shows it as entries. Add one with the platform button above the tree, or with a right click on a folder.

| | Guacamole | Proxmox VE | vCenter, ESXi |
|---|---|---|---|
| Shows | The connections your account may use | Machines, containers and nodes | Machines, in their folders |
| Double click | Opens the connection | Opens the console | Connects with SSH or RDP |
| Console | The connection itself | In a tab | VMware Remote Console, or the browser |
| Start, shut down, restart, stop | | Yes | Yes |

## Two logins

**Sign-in** is for the platform itself. It can be a [saved credential](/logins/), a secret [from your PAM system](/logins/#from-a-pam-system) or a password that is asked for every time. **Login for the machines** is what SSH and RDP use for the entries inside.

They are separate on purpose. The administrator's password of a hypervisor has no business in a guest.

## Staying up to date

Postern looks for changes after unlocking, every five minutes and when you click the round arrow. It adds what is new and removes what is gone. An empty answer removes nothing, because that usually means that an account lost its rights.

Entries are normal entries. You can rename them, give them their own login or move them to another folder, and a refresh leaves alone what you changed. Only deleting makes no sense for a single one, since it would come back.

The refresh in the background never asks you anything. If a platform needs a password or a one-time code from you, click the arrow yourself once.

## Guacamole

Enter the address you use in the browser, including the path, such as `https://guacamole.example.com/guacamole`. The screen arrives through Guacamole, so nothing else has to be reachable from your computer.

- One-time codes work. Store the seed, or type the code when asked.
- Sign-in through an identity provider (OpenID Connect, SAML) is not possible, because that needs a browser.
- What you copied goes to the other side when you click into its screen, and what is copied there arrives here.
- Files, printers and sound of a Guacamole session are not supported.

## Proxmox VE

Enter the host. Port 8006 is assumed. A user name without a realm belongs to `pam`, others are written like `anna@pve`.

An **API token** is the better choice for daily use, because it needs no one-time code and can be limited and revoked. Create it under Datacenter → Permissions → API Tokens, turn on **This is an API token**, and enter `anna@pve!postern` as its ID. For the list Proxmox wants the right `VM.Audit`, for consoles `VM.Console` and for the switches `VM.PowerMgmt`. The console of a node itself needs a real login instead of a token.

The menu of a machine offers more: a serial console as text, and connecting with SSH or RDP. For those Postern asks the guest agent for the current address, so it has to be installed in the machine. You can also enter a host yourself.

### The size of a console

- **Containers, nodes and serial consoles** are text. Rows and columns follow the window.
- **Machines** are a picture. It is scaled to the window and keeps its proportions, and Postern asks the machine for a resolution that fits. Whether the machine follows depends on its graphics card and driver: with **VirtIO-GPU** and its driver it usually does, with the standard VGA card and before the system has started it keeps its own size, and you see it larger or smaller.

## vCenter and ESXi

Enter the address of the vCenter server or of a single ESXi host. Windows machines become RDP connections, all others SSH. The address comes from VMware Tools.

VMware's console protocol is not public, so consoles open in one of VMware's own programs:

- **VMware Remote Console**, if it is installed. Postern hands it a ticket that works once, so you do not sign in again.
- **The browser**, on the page of the machine.

A free ESXi licence allows reading but not switching machines on or off.

## Certificates

Proxmox and ESXi usually have a certificate that they made themselves. Postern shows its fingerprint once and remembers it, as it does for [servers](/security#on-the-way-to-a-server). A certificate from a known authority is accepted without a question.

A platform is reached through the jump host or proxy that is set under **Route**, and so is every machine in it.

::: warning How far this is tested
Guacamole is tested with a real server (1.6.0), and vCenter with VMware's own API simulator. **Proxmox** is tested only against a stand-in that was written from the public API documentation. [Tell us](https://github.com/eliasthecactus/postern/issues) what does not work with yours.
:::
