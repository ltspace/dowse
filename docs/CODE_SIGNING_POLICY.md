# Code Signing Policy

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

> Status: Policy published in preparation for SignPath Foundation open-source onboarding. Until SignPath Foundation certificate issuance is enabled in `.github/workflows/release.yml`, standalone GitHub Release installers remain unsigned and should be verified via `checksums.txt`.

## Scope

Once SignPath Foundation signing is active, the following official Windows release artifacts built from tagged commits (`v*`) on GitHub-hosted `windows-latest` runners via [`.github/workflows/release.yml`](../.github/workflows/release.yml) are eligible to be signed:

- `dowse_*_x64-setup.exe` (NSIS installer published on [GitHub Releases](https://github.com/ltspace/dowse/releases))
- `dowse-app.exe` (desktop overlay application executable)
- `dowse.exe` (CLI and read-only MCP server executable)

Explicitly **excluded** from SignPath signing:

- **Microsoft Store `.msix` packages**: re-signed separately by Microsoft during Partner Center certification.
- **Pull request builds, branch artifacts, local developer builds, and forks**: never submitted for release signing.

## Team roles and governance

`dowse` is maintained by a single developer (`@ltspace`):

| Role | GitHub Account | Responsibility |
|---|---|---|
| Maintainer / Committer | [`@ltspace`](https://github.com/ltspace) | Code authorship, releases, repository administration |
| Reviewer | [`@ltspace`](https://github.com/ltspace) | Pull request review and CI verification before merge |
| Approver | [`@ltspace`](https://github.com/ltspace) | Manual approval of SignPath release signing requests |

Security and access safeguards:

- Multi-factor authentication (MFA) is required for GitHub and SignPath accounts holding maintainer or approver roles.
- The `main` branch is protected: linear history is required, force-pushes and branch deletions are disabled, and all four CI checks (`frontend`, `test`, `audit`, `check-non-windows`) must pass before merging.
- Every release signing request originates exclusively from GitHub-hosted runners running `.github/workflows/release.yml` on tagged release commits (`v*`) and requires manual approval in SignPath.

## Build integrity and verification

- The repository is public and dual-licensed under **MIT** or **Apache-2.0** with zero proprietary or closed-source components.
- Automated CI checks run `cargo-deny` (`advisories`), `npm audit --audit-level=high`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, workspace tests, frontend checks, and release CLI/MCP smoke tests.
- Every GitHub Release publishes SHA-256 digests in `checksums.txt`.

## Privacy and security

`dowse` runs completely offline with no accounts, no telemetry, and no cloud uploads.

- Privacy Policy: [docs/PRIVACY.md](PRIVACY.md) · <https://lter.space/dowse/en/privacy/>
- Security Policy & vulnerability reporting: [`.github/SECURITY.md`](../.github/SECURITY.md)

## Contact

Questions regarding this policy can be raised at <https://github.com/ltspace/dowse/issues>.
