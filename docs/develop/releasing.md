# Releasing

Versions follow [Semantic Versioning](https://semver.org). A new major version means that an older Postern cannot open the vault any more.

## Steps

1. Write what is new for users under **Unreleased** in `CHANGELOG.md`. It becomes the release notes, also in the app.
2. Set the version:

   ```bash
   node scripts/version.mjs 1.2.3
   ```

3. Review, commit, tag and push:

   ```bash
   git commit -am "Release 1.2.3" && git tag v1.2.3 && git push --follow-tags
   ```

   `--follow-tags` pushes annotated tags only. For a plain one, run `git push origin v1.2.3`.

The workflow does the rest: it runs all tests, builds for every platform into a draft, checks that the update file is complete, adds checksums, and publishes. If anything fails, nobody sees the draft. The container image of the server follows at the end, with the same programs that are in the release.

A version like `1.2.3-beta.1` becomes a pre-release, which the app does not offer as an update.

## The update key

Installed apps accept only updates that are signed with one key. Its public half is in `src-tauri/tauri.conf.json`. The private half is in the GitHub environment `release`, which only version tags can use.

::: danger If the key is lost
Installed apps can never be updated again, and everybody has to install the next version by hand. Keep a copy of the key and its password away from GitHub and away from the computer you work on.
:::

## Certificates

Without certificates from Apple and Microsoft, the systems [warn at the first start](/guide/install#the-warning-at-the-first-start). The release workflow is ready for both: add the values below to the GitHub environment `release`, and the next release is signed. `scripts/signing.sh` hands them on. If only some of them are there, the build stops and names the one that is missing.

### Apple

Needs a membership in the Apple Developer Program. Create a certificate of the kind **Developer ID Application**, and a key with the role Developer under App Store Connect › Users and Access › Integrations.

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE` | The certificate with its private key as `.p12`, in Base64: `base64 -i certificate.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | The password of that file |
| `APPLE_SIGNING_IDENTITY` | Its name, such as `Developer ID Application: Anna Example (ABCDE12345)` |
| `APPLE_API_ISSUER` | The issuer ID above the list of keys |
| `APPLE_API_KEY` | The ID of the key |
| `APPLE_API_KEY_P8` | The content of the `.p8` file, which can be downloaded only once |

### Windows

Needs an account for [Azure Artifact Signing](https://learn.microsoft.com/azure/artifact-signing/) with a certificate profile, and an app registration that has the role **Artifact Signing Certificate Profile Signer** there.

| Secret | Value |
|---|---|
| `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET` | The app registration |

| Variable | Value |
|---|---|
| `AZURE_SIGNING_ENDPOINT` | The address for the region, such as `https://weu.codesigning.azure.net` |
| `AZURE_SIGNING_ACCOUNT` | The name of the account |
| `AZURE_SIGNING_PROFILE` | The name of the certificate profile |

Windows may still warn for a while, until enough people have installed a signed version.

::: tip After the first signed release
Install it from the release page on a clean Mac and a clean Windows. Then change [Install](/guide/install), the README and the part about "damaged" in [the help](/troubleshooting#the-app), which describe the warnings. On a Mac that already has Postern, the system may ask once more about the keychain and the microphone, because the signature is a different one.
:::
