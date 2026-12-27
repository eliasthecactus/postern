#!/usr/bin/env bash
# Starts (or stops) the container with real servers that the integration tests talk to.
# Everything is published on the loopback interface only.
set -euo pipefail
cd "$(dirname "$0")/.."
name=postern-testbed

case "${1:-start}" in
  start)
    docker build -q -t "$name" tests/testbed >/dev/null
    docker rm -f "$name" >/dev/null 2>&1 || true
    ports=()
    for port in 2201 2202 2203 2301 5901 5902 3389 3390 1080 8888 8200; do ports+=(-p "127.0.0.1:$port:$port"); done
    docker run -d --rm -h testbed --name "$name" "${ports[@]}" "$name" >/dev/null
    for _ in $(seq 60); do
      if docker logs "$name" 2>&1 | grep -qx ready; then echo "The test bed is ready."; exit 0; fi
      sleep 0.5
    done
    docker logs "$name" >&2
    exit 1
    ;;
  stop) docker rm -f "$name" >/dev/null ;;
  *) echo "usage: $0 [start|stop]" >&2; exit 2 ;;
esac
