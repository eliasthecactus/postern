# Security

## Reporting a problem

Please use a [private report](https://github.com/eliasthecactus/postern/security/advisories/new), not a public issue. You get an answer as soon as someone has looked at it. There is no bounty.

Fixes go into the newest release only, and Postern offers that one by itself.

## What Postern protects

The [security page](https://eliasthecactus.github.io/postern/security) describes the vault format, what is checked on every connection, and what Postern does not protect against.

## Checking a download

Every file of a release has a build attestation that ties it to the source code and the workflow that built it:

```bash
gh attestation verify Postern_x64-setup.exe --repo eliasthecactus/postern
```

Updates inside the app carry a second, separate signature. The app refuses one that does not match.
