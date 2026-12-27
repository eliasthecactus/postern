#!/usr/bin/env python3
"""Behaves like the parts of the Proxmox VE API that Postern uses, written from its public documentation.

Proxmox itself does not run in a container. The consoles in here are real: the screen of machine 100 is the
VNC server of the test bed, and the text console of container 101 is a shell.
"""

import base64
import fcntl
import hashlib
import json
import os
import pty
import select
import socket
import ssl
import struct
import termios
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

USER, PASSWORD, CODE_USER = "root@pam", "demo-pass", "otp@pve"
TOKEN = "PVEAPIToken=root@pam!postern=11111111-2222-3333-4444-555555555555"
# A real server uses the ticket as the VNC password, of which only eight characters count.
SCREEN_TICKET = "demo-vnc:PVEVNC:ABCD+/=="
TEXT_TICKET = "PVEVNC:text+/=="
tickets = set()
machines = {
    "node/pve1": {"type": "node", "node": "pve1", "status": "online"},
    "qemu/100": {"type": "qemu", "node": "pve1", "vmid": 100, "name": "web", "status": "running", "tags": "prod;web"},
    "lxc/101": {"type": "lxc", "node": "pve1", "vmid": 101, "name": "db", "status": "running"},
    "qemu/102": {"type": "qemu", "node": "pve1", "vmid": 102, "name": "spare", "status": "stopped"},
    "qemu/900": {"type": "qemu", "node": "pve1", "vmid": 900, "name": "golden", "status": "stopped", "template": 1},
    "storage/pve1/local": {"type": "storage", "node": "pve1", "status": "available"},
}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, data=None, status=200, reason=None, **more):
        body = json.dumps({"data": data, **more}).encode()
        self.send_response(status, reason)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def signed_in(self, writes):
        if self.headers.get("Authorization") == TOKEN:
            return True
        cookies = dict(c.strip().split("=", 1) for c in self.headers.get("Cookie", "").split(";") if "=" in c)
        if unquote(cookies.get("PVEAuthCookie", "")) not in tickets:
            return False
        return not writes or self.headers.get("CSRFPreventionToken") == "csrf:token"

    def handle_any(self):
        length = int(self.headers.get("Content-Length") or 0)
        form = {k: v[0] for k, v in parse_qs(self.rfile.read(length).decode()).items()}
        url = urlsplit(self.path)
        path = url.path.removeprefix("/api2/json")
        writes = self.command == "POST"
        if path == "/access/ticket" and writes:
            return self.sign_in(form)
        if not self.signed_in(writes):
            return self.answer(status=401, reason="No ticket")
        if path == "/cluster/resources":
            return self.answer([{"id": k, **v} for k, v in machines.items()])
        parts = path.strip("/").split("/")
        if len(parts) < 3 or parts[:2] != ["nodes", "pve1"]:
            return self.answer(status=501, reason="Method not implemented")
        machine = None if len(parts) == 3 else machines.get("/".join(parts[2:4]))
        call = parts[2] if len(parts) == 3 else "/".join(parts[4:])
        if len(parts) > 3 and machine is None:
            return self.answer(status=500, reason="Configuration file does not exist")
        if call.startswith("status/") and writes:
            action = call.removeprefix("status/")
            if action == "start" and machine["status"] == "running":
                return self.answer(status=500, reason="VM %d already running" % machine["vmid"])
            machine["status"] = "running" if action in ("start", "resume", "reboot", "reset") else "stopped"
            return self.answer("UPID:pve1:task")
        if call == "vncproxy" and writes and form.get("websocket") == "1":
            return self.answer({"port": "5900", "ticket": SCREEN_TICKET, "user": USER})
        if call == "termproxy" and writes:
            return self.answer({"port": 5901, "ticket": TEXT_TICKET, "user": USER})
        if call == "agent/network-get-interfaces":
            addresses = [{"ip-address": "127.0.0.1"}, {"ip-address": "fe80::1"}, {"ip-address": "192.0.2.10"}]
            return self.answer({"result": [{"name": "eth0", "ip-addresses": addresses}]})
        if call == "interfaces":
            return self.answer([{"name": "lo", "inet": "127.0.0.1/8"}, {"name": "eth0", "inet": "192.0.2.11/24"}])
        if call == "vncwebsocket" and self.headers.get("Upgrade", "").lower() == "websocket":
            return self.console({k: v[0] for k, v in parse_qs(url.query).items()})
        return self.answer(status=501, reason="Method not implemented")

    do_GET = do_POST = handle_any

    def sign_in(self, form):
        name, password = form.get("username"), form.get("password")
        ticket = "PVE:%s:65A0+/==" % name
        if name == CODE_USER and password == PASSWORD:
            return self.answer({"ticket": "PVE:!tfa!challenge", "NeedTFA": 1, "username": name})
        second = name == CODE_USER and form.get("tfa-challenge") == "PVE:!tfa!challenge"
        if second and password.startswith("totp:") and len(password) == 11 or (name == USER and password == PASSWORD):
            tickets.add(ticket)
            return self.answer({"ticket": ticket, "CSRFPreventionToken": "csrf:token", "username": name})
        return self.answer(status=401, reason="authentication failure")

    # WebSocket

    def console(self, query):
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        self.send_response(101, "Switching Protocols")
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.send_header("Sec-WebSocket-Protocol", "binary")
        self.end_headers()
        self.wfile.flush()
        self.close_connection = True
        if query.get("vncticket") == SCREEN_TICKET:
            self.screen()
        elif query.get("vncticket") == TEXT_TICKET:
            self.text()

    def receive(self):
        """One message, or None at the end. Clients send short, unfragmented ones."""
        head = self.rfile.read(2)
        if len(head) < 2 or head[0] & 15 == 8:
            return None
        length = head[1] & 127
        if length == 126:
            length = struct.unpack(">H", self.rfile.read(2))[0]
        elif length == 127:
            length = struct.unpack(">Q", self.rfile.read(8))[0]
        mask = self.rfile.read(4)
        data = self.rfile.read(length)
        return bytes(b ^ mask[i % 4] for i, b in enumerate(data))

    def transmit(self, data):
        head = b"\x82" + (bytes([len(data)]) if len(data) < 126 else b"\x7e" + struct.pack(">H", len(data)))
        self.wfile.write(head + data)
        self.wfile.flush()

    def pump(self, source, deliver):
        """Copies both ways until one side ends."""
        while True:
            ready = [self.connection] if self.connection.pending() else select.select([self.connection, source], [], [])[0]
            if self.connection in ready:
                message = self.receive()
                if message is None:
                    return
                deliver(message)
            if source in ready:
                try:
                    data = source.recv(32768) if isinstance(source, socket.socket) else os.read(source, 32768)
                except OSError:
                    return
                if not data:
                    return
                self.transmit(data)

    def screen(self):
        with socket.create_connection(("127.0.0.1", 5901)) as server:
            self.pump(server, server.sendall)

    def text(self):
        if self.receive() != ("%s:%s\n" % (USER, TEXT_TICKET)).encode():
            return
        self.transmit(b"OK")
        pid, terminal = pty.fork()
        if pid == 0:
            os.execvp("login", ["login", "-f", "demo"])

        def deliver(message):
            kind, _, rest = message.partition(b":")
            if kind == b"0":
                length, _, text = rest.partition(b":")
                assert int(length) == len(text)
                os.write(terminal, text)
            elif kind == b"1":
                columns, rows = rest.split(b":")[:2]
                fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", int(rows), int(columns), 0, 0))

        self.pump(terminal, deliver)
        os.close(terminal)


# The reader keeps nothing back, so that waiting for the socket is enough.
Handler.rbufsize = 0
server = ThreadingHTTPServer(("0.0.0.0", 8006), Handler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain("/etc/tb/tls.crt", "/etc/tb/tls.key")
server.socket = context.wrap_socket(server.socket, server_side=True)
server.serve_forever()
