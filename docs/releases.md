# Releasing Link

The application is Link. The only installed command is `mlink`. The Rust package, GitHub repository, profile and MCP namespace keep the name `link`.

## What users install

Check [GitHub Releases](https://github.com/novnski/link/releases) for available versions or [build from source](../README.md#install--build).

| Channel | Install or run |
| --- | --- |
| Homebrew | `brew install novnski/tap/link` |
| Mac desktop | [Download the app ZIP for your Mac](../desktop/README.md#install-the-released-app) and install it in Applications. |
| npm with Node.js 22 or newer | `npm install -g @novnski/link` |
| One-off npx | `npx @novnski/link --version` |
| npm beta, when published | `npx @novnski/link@beta --version` |
| Standalone | Download the matching archive and verify it against `SHA256SUMS` before unpacking. |
| Shell on macOS or Linux | Download `link-installer.sh` from the release, verify it and run `sh link-installer.sh`. |

Release archives cover Apple Silicon and Intel Macs, x64 and ARM64 glibc Linux, and x64 Windows. The npm tarball includes the five native binaries. It has no install script or registry dependencies. On each Mac, packaging also builds an ad hoc signed SwiftUI app with the CLI from that platform’s archive. The two desktop ZIPs travel in the same checksummed release artifact and stay out of npm and the Homebrew formula.

## Local rehearsal

Use stable Rust, Python 3.11+, Node 24, npm and [dist 0.34.0](https://github.com/axodotdev/cargo-dist/releases/tag/v0.34.0) on PATH. Run from the project root.

```sh
cargo build --locked
python3 scripts/release.py rehearse
python3 tests/install_e2e.py --brew
python3 tests/upgrade_e2e.py target/debug/mlink target/upgrade-e2e.json
```

Omit `--brew` without Homebrew. The upgrade check is for Unix. For a logged-in Mac, add `--launchd` to exercise a temporary login job, removed on exit. The test simulates a package upgrade with two copies of the current binary. Add `--previous /path/to/old/binary` to seed the account with a prior release. Run the [gateway check](../tests/README.md#gateway-and-credential-renewal) for credential and provider behavior.

Rehearsal replaces `target/release-assets/` with host-only files. Its npm manifest has `private: true`. Never publish those files. The install check uses a temporary home, offline npm, the local archive and a disposable Homebrew prefix. Homebrew may fetch its own metadata. Check `target/install-e2e.json` and `target/upgrade-e2e.json` for the results.

## One-time publishing setup

For an existing release channel, skip to the [regular release process](#routine-releases). These steps describe bootstrapping a new channel.

1. Merge the reviewed workflow into `main`. Enable [immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) **before** publishing. Create a GitHub environment named `release` with a required reviewer. Restrict the `release`, `npm` and `homebrew` environments to `main`. The publishing job uses the repository's short-lived GitHub token.
2. Create the public [tap](https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap) `novnski/homebrew-tap` with a README on `main`. Give that repository a dedicated write-enabled deploy key and store the private half as `HOMEBREW_TAP_DEPLOY_KEY` in Link's `homebrew` environment. The workflow writes only `Formula/link.rb`. A beta skips the tap.
3. Prepare a beta version such as `0.3.0-beta.1` in the root `Cargo.toml`, run `cargo check` and review the root package version change in `Cargo.lock`. Merge the version change. Run **Actions → Link release → Run workflow → bootstrap-beta** on that main commit. Review CI, all five install reports, the asset checksums and npm's dry run.
4. Approve the waiting release job in that same run. This publishes the GitHub prerelease only. Use the actual tag below. Verify the signed release asset and publish the exact tarball interactively with the npm account that controls `@novnski`. Confirm two-factor authentication is enabled. The first upload is public.

```sh
tag=v0.3.0-beta.1
file="novnski-link-${tag#v}.tgz"
gh release download "$tag" --repo novnski/link --pattern "$file"
gh release verify-asset "$tag" "$file" --repo novnski/link
npm publish "./$file" --access public --tag beta
npm trust github @novnski/link --repo novnski/link --file release.yml --env npm
```

[npm trust](https://docs.npmjs.com/cli/v11/commands/npm-trust/) needs npm 11.10+ and an existing package. Configure [trusted publishing](https://docs.npmjs.com/trusted-publishers/) when the next version is ready. Complete its first successful publish within two days of creating the trust relationship. No npm token belongs in GitHub secrets.

## Routine releases

1. Prepare the version in a reviewed change as above. Use `X.Y.Z-beta.N` for prereleases or `X.Y.Z` for stable releases. Match the numeric version in `desktop/Info.plist` and increment its bundle build number. Mac builds need Xcode with the macOS 26 SDK or newer.
2. Once the change lands on `main`, start **Actions → Link release → Run workflow → publish** once. The five native builds can run alongside Link CI. The workflow packages them once, runs npm's dry run, and tests the same artifact on all five platforms in parallel.
3. Review the commit, version, checksums, artifact ID and installation reports. Approve the waiting `release` job in that run. GitHub, npm and Homebrew download that exact artifact by ID.

The release checks the latest `ci.yml` push run for the exact main commit. A missing, failed or cancelled run blocks publication. If CI is still running after installation, the workflow waits up to 30 minutes. Rerun that commit's failed CI jobs if needed, then rerun failed jobs in the existing release run to keep the successful builds. A pull request or a different revision cannot satisfy the gate.

### Local Apple Silicon checks

If hosted Mac capacity is unavailable, temporarily set the repository variable `LINK_MACOS_RUNNER` to `local` before a push. Linux runs formatting and Clippy. On the same revision on an Apple Silicon Mac, run the [parallel end-to-end checks](../tests/README.md#cross-platform-ci-and-acceptance) and the build, test, formatting and Clippy commands from CI. Restore the previous variable after the runs start. This never registers a personal Mac as a runner.

If a main publish run already produced `release-assets` before an installation check failed, reuse it only after a workflow, installation test or release guide repair. Download the original artifact by ID, verify its digest, and run `python3 tests/install_e2e.py --assets /path/to/release-assets --brew --output target/install-e2e.json` locally. Pass the original artifact ID as `candidate_id` and the JSON receipt as `local_mac_report` to the new main publish run. The workflow checks the source comparison, archive digest and receipt against the checksum manifest. Intel Mac, Linux and Windows installations still run on hosted hardware. Review the local Mac test output alongside the other reports before approving. Leave both inputs blank for a normal release.

### Publication and recovery

Use `dry-run` only for a standalone rehearsal. A rehearsal on a separate branch runs its own CI. Its npm dry run works offline so you can test a version that already exists. The `publish` workflow checks version availability against the registry. Starting a second workflow creates a separate set of archives. A routine release needs only the one `publish` run.

The [workflow](../.github/workflows/release.yml) tags the approved commit, generates release notes, uploads the archives, installer, formula, npm tarball and checksums, then verifies the release attestation. npm uses the `beta` or `latest` tag. Stable releases also update the tap. The npm job verifies registry integrity and the npx command. The tap job checks the remote commit after pushing.

If a downstream channel fails, rerun the failed job on the same run. Keep the original release and tarball. Check for the same npm integrity or tap commit before retrying a partial publish. If an artifact itself is wrong, fix it in a new version. Never move a published tag or replace a released binary. For a rollback, follow the [backup and recovery guidance](operations.md#back-up-and-recover-an-installation).

## Choosing a Mac runner

GitHub-hosted runners are the default. Leave the repository Actions variable `LINK_MACOS_RUNNER` unset to use them. No Mac or extra setup is required.

For local checks on an Apple Silicon Mac, use the [parallel test command](../tests/README.md#cross-platform-ci-and-acceptance). This requires no runner registration and gives GitHub no access to your machine.

For automated jobs, use an isolated, disposable Apple Silicon Mac VM in a controlled runner group. GitHub [advises against self-hosted runners in public repositories](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners). Keep this public repository on hosted runners unless you can restrict the runner to the trusted workflows and isolate it from personal files, credentials and networks. Labels route jobs and do not enforce access control.

1. Provide fresh runners for the CI, build and installation jobs. Use the standard `self-hosted`, `macOS`, `ARM64` labels and the dedicated `link-release` label. Install Xcode command line tools, stable Rust with rustup, Homebrew, GitHub CLI and OpenSSL. Ensure the setup actions can provision Python 3.12 and Node 24.
2. Set `LINK_MACOS_RUNNER` to `self-hosted` in **Settings → Secrets and variables → Actions → Variables** before the main push. This selects the Mac for the trusted main CI job and the Apple Silicon release build and install checks. Pull requests, other branches, Intel Mac, Linux, Windows and all publishing jobs continue on GitHub-hosted runners.
3. To switch back, remove the variable before starting new jobs. An unavailable runner leaves selected jobs queued. There is no automatic failover for jobs already assigned to a runner label.
