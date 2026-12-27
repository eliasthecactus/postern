#!/bin/bash
# "prepare" runs once while the image is built, "run" starts all servers.
set -eu

prepare() {
  for user in demo otp proxy; do
    adduser -D -s /bin/bash "$user"
    echo "$user:$user-pass" | chpasswd
  done
  mkdir -p /home/demo/.ssh /home/demo/files /run/sshd /etc/tb
  echo "hello from the test bed" > /home/demo/files/hello.txt
  head -c 3000000 /dev/zero | tr '\0' 'x' > /home/demo/files/large.bin
  cat > /home/demo/.bashrc <<'RC'
PS1='\[\e[1;32m\]\u@\h\[\e[0m\]:\[\e[1;34m\]\w\[\e[0m\]\$ '
alias ls='ls --color=auto'
RC
  cp /home/demo/.bashrc /home/demo/.bash_profile
  # Something to look at in the screenshots of the documentation.
  mkdir -p /home/demo/{backups,config,logs,www}
  printf 'server {\n    listen 443 ssl;\n    server_name shop.example.com;\n    root /var/www/shop;\n\n    location /api/ {\n        proxy_pass http://127.0.0.1:8080;\n    }\n}\n' > /home/demo/config/nginx.conf
  printf 'workers: 4\nlisten: 127.0.0.1:8080\n' > /home/demo/config/app.yaml
  for day in 21 22 23 24 25 26; do
    head -c $((day * 41373)) /dev/zero > "/home/demo/backups/shop-2026-12-$day.tar.zst"
    touch -d "2026-12-$day 03:15" "/home/demo/backups/shop-2026-12-$day.tar.zst"
  done
  : > /etc/motd
  # Asks every time, so that each test sees the question.
  printf 'Defaults timestamp_timeout=0\ndemo ALL=(ALL) ALL\n' > /etc/sudoers.d/demo
  chmod 440 /etc/sudoers.d/demo
  chown -R demo:demo /home/demo
  chmod 700 /home/demo/.ssh

  ssh-keygen -q -t ed25519 -N '' -f /etc/tb/ed25519
  ssh-keygen -q -t rsa -b 3072 -N '' -f /etc/tb/rsa

  # 2201: password and key. 2222: the same, reachable only through 2201.
  cat > /etc/tb/sshd_main <<'CONF'
Port 2201
ListenAddress 0.0.0.0
HostKey /etc/tb/ed25519
HostKey /etc/tb/rsa
PasswordAuthentication yes
KbdInteractiveAuthentication no
AllowTcpForwarding yes
AllowAgentForwarding yes
GatewayPorts clientspecified
Subsystem sftp internal-sftp
PidFile none
CONF
  sed -e 's/^Port .*/Port 22/' /etc/tb/sshd_main > /etc/tb/sshd_plain
  sed -e 's/^Port .*/Port 2222/' -e 's/^ListenAddress .*/ListenAddress 127.0.0.1/' /etc/tb/sshd_main > /etc/tb/sshd_inner

  # 2202: password, then a one-time code, both asked by PAM.
  cat > /etc/tb/sshd_otp <<'CONF'
Port 2202
HostKey /etc/tb/ed25519
UsePAM yes
PasswordAuthentication no
PubkeyAuthentication no
KbdInteractiveAuthentication yes
AuthenticationMethods keyboard-interactive
PidFile none
CONF
  cat > /etc/pam.d/sshd <<'CONF'
auth     requisite pam_unix.so
auth     required  pam_oath.so usersfile=/etc/tb/users.oath window=4 digits=6
account  required  pam_unix.so
session  required  pam_unix.so
CONF
  # Seed JBSWY3DPEHPK3PXP, as in the TOTP documentation.
  echo "HOTP/T30 otp - 48656c6c6f21deadbeef" > /etc/tb/users.oath
  chmod 600 /etc/tb/users.oath

  # 2203: what a ten-year-old switch would offer.
  cat > /etc/tb/sshd_legacy <<'CONF'
Port 2203
HostKey /etc/tb/rsa
KexAlgorithms diffie-hellman-group14-sha1
HostKeyAlgorithms ssh-rsa
Ciphers aes128-cbc
MACs hmac-sha1
PasswordAuthentication yes
KbdInteractiveAuthentication no
PidFile none
CONF

  # 2204: takes only certificates that OpenBao has signed, and shows one itself.
  ssh-keygen -q -t ed25519 -N '' -C 'host authority' -f /etc/tb/host_ca
  ssh-keygen -q -s /etc/tb/host_ca -I testbed -h -n 127.0.0.1,localhost,testbed /etc/tb/ed25519.pub
  cat > /etc/tb/sshd_cert <<'CONF'
Port 2204
HostKey /etc/tb/ed25519
HostCertificate /etc/tb/ed25519-cert.pub
TrustedUserCAKeys /etc/tb/user_ca.pub
AuthorizedKeysFile none
PasswordAuthentication no
KbdInteractiveAuthentication no
PidFile none
CONF

  # Files that belong to someone else, in a folder where demo may write.
  mkdir -p /srv/shared
  echo open > /srv/shared/open.txt
  echo closed > /srv/shared/closed.txt
  echo target > /srv/target.txt
  ln -s /srv/target.txt /srv/shared/link.txt
  chown otp:demo /srv/shared /srv/shared/open.txt
  chmod 775 /srv/shared
  chmod 664 /srv/shared/open.txt
  chmod 666 /srv/target.txt

  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj /CN=testbed \
    -keyout /etc/tb/tls.key -out /etc/tb/tls.crt 2>/dev/null
  chmod 644 /etc/tb/tls.key
  printf 'demo-vnc\n' | vncpasswd -f > /etc/tb/vncpasswd
  chmod 644 /etc/tb/vncpasswd

  cat > /etc/pam.d/vnc <<'CONF'
auth    required pam_unix.so
account required pam_unix.so
CONF

  sed -i -e 's/^security_layer=.*/security_layer=tls/' -e 's|^certificate=.*|certificate=/etc/tb/tls.crt|' \
    -e 's|^key_file=.*|key_file=/etc/tb/tls.key|' /etc/xrdp/xrdp.ini
  mkdir -p /home/demo/.icewm
  printf 'Theme="win95/default.theme"\n' > /home/demo/.icewm/theme
  printf 'DesktopBackgroundColor="rgb:1f/4e/5f"\nShowMailBoxStatus=0\nShowCPUStatus=0\nShowMEMStatus=0\nShowNetStatus=0\nTaskBarShowWorkspaces=0\n' > /home/demo/.icewm/prefoverride
  chown -R demo:demo /home/demo/.icewm
  cat > /etc/xrdp/startwm.sh <<'WM'
#!/bin/sh
xterm -T 'System load' -fa 'DejaVu Sans Mono' -fs 17 -geometry 92x24+90+80 -bg '#10151c' -fg '#d5dbe3' -e htop &
xterm -T 'Files' -fa 'DejaVu Sans Mono' -fs 17 -geometry 80x12+620+620 -bg white -fg black -e sh -c 'ls -la ~/backups; exec bash' &
exec icewm-session
WM
  chmod +x /etc/xrdp/startwm.sh
  [ -f /etc/xrdp/rsakeys.ini ] || xrdp-keygen xrdp auto >/dev/null
  winpr-hash3 -u demo -p demo-pass -f sam > /etc/tb/sam

  cat > /etc/tb/tinyproxy.conf <<'CONF'
Port 8888
Listen 0.0.0.0
BasicAuth proxy proxy-pass
MaxClients 50
CONF
  cat > /etc/tb/sockd.conf <<'CONF'
logoutput: stderr
internal: 0.0.0.0 port = 1080
external: eth0
external: lo
external.rotation: route
socksmethod: username
user.privileged: root
user.unprivileged: nobody
client pass { from: 0.0.0.0/0 to: 0.0.0.0/0 }
socks pass { from: 0.0.0.0/0 to: 0.0.0.0/0 }
CONF
}

run() {
  mkdir -p /run/sshd /var/run/xrdp /tmp/.X11-unix
  chmod 1777 /tmp/.X11-unix
  rm -f /tmp/.X*-lock /var/run/xrdp/*.pid
  hostname testbed 2>/dev/null || true
  for conf in main plain inner otp legacy; do /usr/sbin/sshd.pam -f "/etc/tb/sshd_$conf" -E "/var/log/sshd_$conf.log"; done
  telnetd -p 2301 -l /bin/login
  Xvnc :1 -geometry 1024x700 -rfbport 5901 -SecurityTypes VncAuth -PasswordFile /etc/tb/vncpasswd &
  Xvnc :2 -geometry 900x600 -AcceptSetDesktopSize=0 -rfbport 5902 -SecurityTypes X509Plain -PlainUsers demo -pam_service vnc \
    -X509Cert /etc/tb/tls.crt -X509Key /etc/tb/tls.key &
  sleep 1
  for display in 1 2; do
    DISPLAY=:$display xsetroot -solid '#2b3a55' 2>/dev/null || true
    DISPLAY=:$display xterm -geometry 90x24+60+60 -fa 'DejaVu Sans Mono' -fs 11 -e /bin/bash -l &
  done
  DISPLAY=:1 freerdp-shadow-cli3 /port:3390 /sec:nla /sam-file:/etc/tb/sam >/var/log/shadow.log 2>&1 &
  xrdp-sesman --nodaemon >/var/log/sesman.log 2>&1 &
  xrdp --nodaemon >/var/log/xrdp.log 2>&1 &
  tinyproxy -d -c /etc/tb/tinyproxy.conf >/var/log/tinyproxy.log 2>&1 &
  python3 /proxmox.py >/var/log/proxmox.log 2>&1 &
  sockd -f /etc/tb/sockd.conf >/var/log/sockd.log 2>&1 &
  bao server -dev -dev-root-token-id=root-token -dev-listen-address=0.0.0.0:8200 >/var/log/bao.log 2>&1 &
  sleep 2
  export BAO_ADDR=http://127.0.0.1:8200 BAO_TOKEN=root-token
  bao kv put -mount=secret servers/web username=demo password=demo-pass >/dev/null
  bao auth enable userpass >/dev/null
  bao secrets enable ssh >/dev/null
  bao write ssh/config/ca generate_signing_key=true >/dev/null
  echo '{ "key_type": "ca", "allow_user_certificates": true, "allowed_users": "demo", "default_extensions": { "permit-pty": "" }, "ttl": "5m" }' \
    | bao write ssh/roles/demo - >/dev/null
  bao read -field=public_key ssh/config/ca > /etc/tb/user_ca.pub
  /usr/sbin/sshd.pam -f /etc/tb/sshd_cert -E /var/log/sshd_cert.log
  echo 'path "secret/*" { capabilities = ["read", "list"] } path "ssh/sign/demo" { capabilities = ["update"] }' \
    | bao policy write reader - >/dev/null
  bao write auth/userpass/users/alice password=alice-pass policies=reader >/dev/null
  echo ready
  wait
}

"$1"
