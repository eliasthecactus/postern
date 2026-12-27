#!/usr/bin/env bash
# Tries the server the way the documentation installs it: as a systemd service, and as a container. For Linux
# with systemd and Docker. Changes the system, so it is meant for the machines of GitHub.
set -euo pipefail
cd "$(dirname "$0")/.."
program=${1:?the program to try}

until_healthy() {
  for _ in $(seq 40); do if "$@"; then return; fi; sleep 0.5; done
  echo "The server does not answer." >&2
  return 1
}

echo "== systemd"
sudo install -m 755 "$program" /usr/local/bin/postern-server
sudo install -m 644 crates/server/postern-server.service /etc/systemd/system/
systemd-analyze verify /etc/systemd/system/postern-server.service
echo "POSTERN_LISTEN=127.0.0.1:7443" | sudo tee /etc/postern-server.env > /dev/null
sudo systemctl daemon-reload
sudo systemctl enable --now postern-server
until_healthy postern-server health --listen 127.0.0.1:7443 || { sudo journalctl -u postern-server --no-pager; exit 1; }
sudo postern-server key --data /var/lib/postern-server | tee key
grep -q "^Certificate: SHA256:" key
sudo postern-server backup /root/shared.db --data /var/lib/postern-server
sudo test -s /root/shared.db
curl -sk https://127.0.0.1:7443/health | grep -qx ok
sudo systemctl restart postern-server
until_healthy curl -sfko /dev/null https://127.0.0.1:7443/health
sudo postern-server key --data /var/lib/postern-server | diff key -
sudo systemctl stop postern-server

echo "== container"
arch=$(dpkg --print-architecture)
rm -rf target/image
mkdir -p "target/image/$arch" target/image/data
cp "$program" "target/image/$arch/postern-server"
docker build -q --build-arg TARGETARCH="$arch" -t postern-server -f crates/server/Dockerfile target/image
docker run -d --name postern-server -p 127.0.0.1:7443:7443 -v postern-server-check:/data \
  --read-only --cap-drop ALL --security-opt no-new-privileges postern-server
until_healthy curl -sfko /dev/null https://127.0.0.1:7443/health || { docker logs postern-server; exit 1; }
docker exec postern-server postern-server health
docker exec postern-server postern-server key | tee key
docker exec postern-server postern-server backup /data/copy.db
docker exec postern-server postern-server list
docker logs postern-server
docker restart postern-server > /dev/null
until_healthy curl -sfko /dev/null https://127.0.0.1:7443/health
docker exec postern-server postern-server key | diff key -
docker rm -f postern-server > /dev/null
docker volume rm postern-server-check > /dev/null
rm key
echo "Both work."
