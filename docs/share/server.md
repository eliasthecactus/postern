# Run the server

`postern-server` passes changes between the members of [shared vaults](/share/). It is one small program without other requirements, and everything it stores is encrypted by the apps.

It needs little: any Linux machine, container host or Windows server will do. Everyone has to reach it on one TCP port, `7443` unless you change it. If you can, keep it inside your network or VPN.

## With Docker

```yaml
# compose.yaml
services:
  postern-server:
    image: ghcr.io/eliasthecactus/postern-server:latest
    restart: unless-stopped
    ports: ["7443:7443"]
    volumes: ["data:/data"]
    read_only: true
    cap_drop: [ALL]
    security_opt: [no-new-privileges]
volumes:
  data:
```

```bash
docker compose up -d
```

```bash
docker compose exec postern-server postern-server key
```

The last command prints what you need in the app:

```
Key for creating shared vaults: KtR4…
Certificate: SHA256:4F:9A:…
```

## On Linux with systemd

Download `postern-server-linux-x64.tar.gz` or `postern-server-linux-arm64.tar.gz` from the [release page](https://github.com/eliasthecactus/postern/releases/latest). It runs on Ubuntu 22.04, Debian 12, RHEL 10 and newer.

```bash
tar -xzf postern-server-linux-x64.tar.gz
sudo install -m 755 postern-server /usr/local/bin/
sudo install -m 644 postern-server.service /etc/systemd/system/
sudo systemctl enable --now postern-server
sudo postern-server key --data /var/lib/postern-server
```

The service runs without any rights on the rest of the system. Your own settings go into `/etc/postern-server.env`, one per line.

## On Windows

`postern-server-windows-x64.zip` contains the same program. It runs in a console window and does not install itself as a service. The Task Scheduler can start it with the computer.

## The first shared vault

In the app, open **Settings › Shared vaults › New shared vault** and enter the address and the key. Without a port, `7443` is assumed.

Postern then shows the fingerprint of the certificate. It has to be the one that the server printed. Everyone who joins with an invite needs neither the key nor this check, because both are part of the invite.

The key is only needed to **create** shared vaults. Someone who has it can use space on your server, but gets into nothing.

## Settings

| Option | Variable | Default |
|---|---|---|
| `--data` | `POSTERN_DATA` | `./postern-data`, in the container `/data` |
| `--listen` | `POSTERN_LISTEN` | `0.0.0.0:7443`. For IPv6 use `[::]:7443`. |
| `--cert`, `--key` | `POSTERN_CERT`, `POSTERN_KEY` | A certificate that the server makes itself |
| `--plain` | `POSTERN_PLAIN=1` | Off |

## Certificates

**The self-made certificate** is fine. The apps remember its fingerprint and accept no other one. It lasts as long as the data folder does.

**Your own certificate**: point `--cert` and `--key` at the PEM files. A renewed one is picked up without a restart. If your computers do not trust the authority that issued it, invites contain its fingerprint, and a renewal would then need everyone's confirmation.

**Behind a reverse proxy**: start the server with `POSTERN_PLAIN=1`, and make sure that only the proxy reaches it. With Caddy this is all:

```
postern.example.com {
  reverse_proxy 127.0.0.1:7443
}
```

With nginx:

```nginx
location / {
  proxy_pass http://127.0.0.1:7443;
  proxy_http_version 1.1;
  proxy_set_header Upgrade $http_upgrade;
  proxy_set_header Connection "upgrade";
  proxy_read_timeout 120s;
}
```

In the app, write the address with the scheme then, `https://postern.example.com`, so that the port is 443. A path like `https://example.com/postern` works too.

## Backups

Every member has all entries, so little is lost with the server. A backup still saves you from inviting everyone again. This makes a clean copy while the server runs:

```bash
postern-server backup /backup/postern.db --data /var/lib/postern-server
```

It replaces the copy from the last time only when the new one is complete, so it can run every night. The files are readable only for the user that runs the server.

In Docker, write it into the volume, for example with `docker compose exec postern-server postern-server backup /data/copy.db`, and copy it from there.

To restore, stop the server, put the file into the data folder as `postern.db`, and remove `postern.db-wal` and `postern.db-shm`. Keep `server.crt` and `server.key` as well, or everyone is asked about a new certificate.

What happened after the backup comes back from the apps. For the list of members, an owner has to be online once. Until then the others see a message and keep working offline. Only someone who joined after the backup, while no owner was connected, may need a new invite.

::: warning If you removed someone after the backup was made
The restored server does not know that yet. Let an owner open the app before anyone else joins. From then on the person is out again, and whatever they wrote in between counts for nobody who was there before.
:::

### "The member list on the server is not the one that this computer knows"

After a restore, two owners can change the list of members before either has seen what the other did. Then there are two lists, and the server keeps the one that reached it first. Whoever has the other one sees this message, and their app changes nothing by itself. To get back together:

1. Agree on the list on the server. `postern-server list` shows it.
2. Whoever sees the message chooses **Leave**, then **End it here**. The entries stay as their own.
3. An owner sends them a new invite. When they are in, they can delete the copies.

The same message without a restore means that somebody has tampered with the server. Find out what happened before you go on.

## Updates

Replace the program or pull the new image, and restart. The apps reconnect by themselves. App and server do not need the same version. If they ever stop understanding each other, the app says which side needs an update.

## What the server can see

| It knows | It does not know |
|---|---|
| The names of members, their roles, and when they connect | Names and addresses of your servers |
| How many entries there are, their size, and who changed one when | Logins, passwords, notes |
| Who invited whom | The name of the shared vault, and what an entry is |

It cannot let anyone in either, because the apps check a signature by an owner for that. [How this works](/develop/sharing)

Someone who takes over the server can delete data, hold back changes, or show you an older state. Your entries stay in the apps.

## Good to know

- `postern-server list` shows the shared vaults with their members, `postern-server health` tells a monitoring system if it answers.
- A shared vault can have 20,000 entries and 1,000 members. Deleted entries count too, because the apps have to learn about them.
- The log goes to the console, so `journalctl` or `docker logs` shows it. `RUST_LOG=debug` makes it say more.
