#!/usr/bin/env bash
# Starts (or stops) the containers with real servers that the integration tests talk to.
# Everything is published on the loopback interface only.
set -euo pipefail
cd "$(dirname "$0")/.."
name=postern-testbed
guacamole=1.6.0
vcsim=sha256:fd9c76af1d8188fb9b1aadd71ca3c5e6598d42cad3e8bbe76e21e9b88523431d

stop() {
  docker rm -f "$name" "$name-guacd" "$name-guacamole" "$name-vcsim" >/dev/null 2>&1 || true
  docker network rm "$name" >/dev/null 2>&1 || true
}

case "${1:-start}" in
  start)
    docker build -q -t "$name" tests/testbed >/dev/null
    stop
    docker network create "$name" >/dev/null
    ports=()
    for port in 2201 2202 2203 2204 2301 5901 5902 3389 3390 1080 8888 8200 8006; do ports+=(-p "127.0.0.1:$port:$port"); done
    # xrdp shows the folders of a client through FUSE, and that needs these rights.
    fuse=(--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined)
    docker run -d --rm -h testbed --network "$name" --network-alias testbed --name "$name" "${fuse[@]}" "${ports[@]}" "$name" >/dev/null
    docker run -d --rm --network "$name" --name "$name-guacd" "guacamole/guacd:$guacamole" >/dev/null
    docker run -d --rm --network "$name" --name "$name-guacamole" -p 127.0.0.1:8088:8080 -e "GUACD_HOSTNAME=$name-guacd" \
      -v "$PWD/tests/testbed/guacamole:/etc/guacamole:ro" -e GUACAMOLE_HOME=/etc/guacamole "guacamole/guacamole:$guacamole" >/dev/null
    docker run -d --rm --platform linux/amd64 --name "$name-vcsim" -p 127.0.0.1:8989:8989 "vmware/vcsim@$vcsim" \
      -l 0.0.0.0:8989 -username demo -password demo-pass -folder 1 -vm 3 >/dev/null
    for _ in $(seq 120); do
      if docker logs "$name" 2>&1 | grep -qx ready && curl -sfo /dev/null http://127.0.0.1:8088/guacamole/ \
        && curl -skfo /dev/null https://127.0.0.1:8989/about; then echo "The test bed is ready."; exit 0; fi
      sleep 0.5
    done
    docker logs "$name" >&2
    exit 1
    ;;
  stop) stop ;;
  *) echo "usage: $0 [start|stop]" >&2; exit 2 ;;
esac
