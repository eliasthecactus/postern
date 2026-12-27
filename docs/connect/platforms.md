# Platforms

A **platform** is a folder that fills itself: Postern signs in to the system, asks what is there and shows it as entries. Add one with the platform button above the tree, or with a right click on a folder.

| | Shows | Double click | Console | Power switches |
|---|---|---|---|---|
| **Guacamole** | The connections your account may use | Opens the connection | The connection itself | |
| **Proxmox VE** | Machines, containers and nodes | Opens the console | In a tab | Yes |
| **vCenter, ESXi** | Machines, in their folders | Connects with SSH or RDP | VMware Remote Console, or the browser | Yes |
| **Hyper-V** | Machines | Opens the screen | In a tab | Yes |
| **Docker, Podman** | Containers, grouped by their project | Opens a shell | | Yes |
| **Kubernetes** | Pods, grouped by namespace | Opens a shell | | |
| **Amazon EC2, Azure, Google Cloud** | Machines | Connects with SSH or RDP | | Yes |

The first three have an address and a sign-in of their own. For the others, Postern uses [their own programs](#docker-kubernetes-hyper-v-and-the-clouds).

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

## Docker, Kubernetes, Hyper-V and the clouds

For these, Postern runs the program that you would use yourself, with the sign-in it already has. No password or key of them gets into the vault.

| | Program | Before the first time |
|---|---|---|
| Docker, Podman | `docker`, or enter `podman` | |
| Kubernetes | `kubectl` | A context that works in a terminal |
| Hyper-V | `powershell`, with its Hyper-V module | Rights to manage Hyper-V |
| Amazon EC2 | `aws` | `aws configure` or `aws sso login` |
| Azure | `az` | `az login` |
| Google Cloud | `gcloud` | `gcloud auth login` |

- **Where it runs** is up to you: on this computer, or on a server that you have as an SSH connection. So Docker on a server needs nothing on your side, and neither does a Hyper-V host with OpenSSH.
- **Context, profile, region, subscription or project** choose what is shown. Left empty, the program decides, as it does in a terminal.
- **Containers and pods** open with `bash` if they have it, otherwise with `sh`. If a pod has several containers, each has its own entry.
- **Machines** connect with SSH or RDP to their public address, or to the private one if they have no other. Set a jump host under **Route** if that one is only reachable from inside.
- **Shut down** releases a machine on Azure, because one that is only stopped still costs money.
- When you enter a program yourself, Postern asks before it runs it for the first time.

### The screen of a Hyper-V machine

It is a remote desktop on the Hyper-V host itself, on port 2179, so the **login of the folder** is the one of the host. It also shows a machine that does not start. **Enhanced session** gives clipboard and a size that follows the window, if the machine is ready for it.

## Certificates

Proxmox and ESXi usually have a certificate that they made themselves. Postern shows its fingerprint once and remembers it, as it does for [servers](/security#on-the-way-to-a-server). A certificate from a known authority is accepted without a question.

A platform is reached through the jump host or proxy that is set under **Route**, and so is every machine in it.

::: warning How far this is tested
Guacamole and Proxmox VE were tried with real servers, Docker with a real engine, and vCenter with VMware's own API simulator. **Hyper-V, Kubernetes, Amazon, Azure and Google Cloud** were tested only with recorded answers of their programs. [Tell us](https://github.com/eliasthecactus/postern/issues) what does not work with yours.
:::
