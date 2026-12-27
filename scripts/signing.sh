#!/usr/bin/env bash
# Prepares a release build for certificates of Apple and Microsoft, if there are any. Without them it changes
# nothing, and the builds are as they always were. docs/develop/releasing.md says where the values come from.
set -euo pipefail

pass_on() {
  # A value over several lines would end up as more than one variable.
  [[ "$2" != *$'\n'* ]] || { echo "::error::$1 must be a single line"; exit 1; }
  echo "$1=$2" >> "$GITHUB_ENV"
}
need() {
  for name in "$@"; do
    [ -n "${!name:-}" ] || { echo "::error::$name is missing"; exit 1; }
  done
}

case "$RUNNER_OS" in
  macOS)
    if [ -z "${APPLE_CERTIFICATE:-}" ]; then
      echo "No certificate from Apple. The app gets a signature without a name."
      exit 0
    fi
    need APPLE_CERTIFICATE_PASSWORD APPLE_SIGNING_IDENTITY APPLE_API_ISSUER APPLE_API_KEY APPLE_API_KEY_P8
    # Apple wants the key as a file.
    key="$RUNNER_TEMP/AuthKey_$APPLE_API_KEY.p8"
    (umask 077 && printf '%s\n' "$APPLE_API_KEY_P8" > "$key")
    pass_on APPLE_CERTIFICATE "$(printf '%s' "$APPLE_CERTIFICATE" | tr -d '\r\n ')"
    pass_on APPLE_CERTIFICATE_PASSWORD "$APPLE_CERTIFICATE_PASSWORD"
    pass_on APPLE_SIGNING_IDENTITY "$APPLE_SIGNING_IDENTITY"
    pass_on APPLE_API_ISSUER "$APPLE_API_ISSUER"
    pass_on APPLE_API_KEY "$APPLE_API_KEY"
    pass_on APPLE_API_KEY_PATH "$key"
    ;;
  Windows)
    if [ -z "${AZURE_CLIENT_ID:-}" ]; then
      echo "No certificate for Windows. The programs are not signed."
      exit 0
    fi
    need AZURE_CLIENT_SECRET AZURE_TENANT_ID AZURE_SIGNING_ENDPOINT AZURE_SIGNING_ACCOUNT AZURE_SIGNING_PROFILE
    cargo install artifact-signing-cli --version 0.12.0 --locked
    pass_on AZURE_CLIENT_ID "$AZURE_CLIENT_ID"
    pass_on AZURE_CLIENT_SECRET "$AZURE_CLIENT_SECRET"
    pass_on AZURE_TENANT_ID "$AZURE_TENANT_ID"
    # Tauri merges this file with the one for all systems, and calls the command for every program that it packs.
    node -e '
      const { AZURE_SIGNING_ENDPOINT: e, AZURE_SIGNING_ACCOUNT: a, AZURE_SIGNING_PROFILE: c } = process.env;
      const args = ["-e", e, "-a", a, "-c", c, "-d", "Postern", "%1"];
      const windows = { signCommand: { cmd: "artifact-signing-cli", args } };
      require("node:fs").writeFileSync("src-tauri/tauri.windows.conf.json", JSON.stringify({ bundle: { windows } }));
    '
    ;;
  *) echo "Nothing to sign with on $RUNNER_OS." ;;
esac
