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

The builds are not signed by Apple or Microsoft. To change that, add the secrets that [Tauri describes](https://tauri.app/distribute/sign/macos/) to the environment `release`, and pass them to the build step in `.github/workflows/release.yml`.
