#!/usr/bin/env bash
# Takes the pictures for the README and the documentation, with demo servers that answer to made-up names.
set -euo pipefail
cd "$(dirname "$0")/.."
name=postern-demo
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT
docker build -q -t postern-testbed tests/testbed >/dev/null
docker rm -f "$name" >/dev/null 2>&1 || true
hosts=()
for host in web-01 web-02 db-01 files dc-01 kiosk core-switch bastion; do hosts+=(--add-host "$host.example.com:127.0.0.1"); done
# Only the proxy is reachable from outside. The app finds everything else through it.
docker run -d --rm -h web-01 --name "$name" "${hosts[@]}" -p 127.0.0.1:11080:1080 -p 127.0.0.1:18200:8200 postern-testbed >/dev/null
until docker logs "$name" 2>&1 | grep -qx ready; do sleep 0.5; done
POSTERN_SCREENSHOTS=1 npx playwright test screenshots "$@"
mkdir -p docs/public/screens
for shot in main-dark main-light rdp-dark rdp-light files start palette pam-login import providers security host-key shares secrets; do
  if [ -f "target/shots/$shot.png" ]; then cwebp -quiet -q 88 "target/shots/$shot.png" -o "docs/public/screens/$shot.webp"; fi
done
