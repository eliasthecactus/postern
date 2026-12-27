# Jump hosts, proxies and tunnels

## Jump hosts

A server that is only reachable through another one: open the connection's **Route**, choose **Through an SSH connection (jump host)**, and pick the jump host from your connections.

- It works for SSH, SFTP, RDP, VNC and Telnet.
- A jump host can have a jump host of its own, up to eight in a row.
- Set it on a folder to apply it to everything inside.

The jump host sees only encrypted traffic. The login for the target goes to the target.

## Proxies

SOCKS5 and HTTP proxies (`CONNECT`), with or without a login. The proxy resolves the host name, so names that exist only on the other side work.

## Tunnels

A tunnel brings a port from one side of an SSH connection to the other. They are on the SSH connection, and **Tunnels** in the bar at the bottom of a session starts one when you need it.

| Direction | Use it for |
|---|---|
| From here | Reach a database behind the server at `localhost:5432` |
| From the server | Let the server reach something on your computer |
| SOCKS proxy | Point a browser at it and surf as if you were on the server |

A tunnel listens on `127.0.0.1`, so only your computer can use it. Enter `0.0.0.0` to open it to your network, and think twice before you do.

**Start with every session** opens it automatically. **Open tunnels only** in the menu of a connection opens them without a terminal.
