# Releasing Link

The application is Link. The only installed command is `mlink`. The Rust package, GitHub repository, profile and MCP namespace keep the name `link`.

## What users install

These commands apply once the corresponding packages are published. Check [GitHub Releases](https://github.com/novnski/link/releases) for the available versions. Until then, use the [source build](../README.md#install--build).

| Channel | Install or run |
| --- | --- |
| Homebrew | `brew install novnski/tap/link` |
| npm with Node.js 22 or newer | `npm install -g @novnski/link` |
| One-off npx | `npx @novnski/link --version` |
| npm beta | `npx @novnski/link@beta --version` |
| Standalone | Download the matching archive and verify it against `SHA256SUMS` before unpacking. |
| Shell on macOS or Linux | Download `link-installer.sh` from the release, verify it and run `sh link-installer.sh`. |

Use a persistent install to register MCP clients and login jobs. See [upgrading the CLI](operations.md#upgrade-the-cli) when moving from an old executable. The release covers Apple Silicon and Intel Macs, x64 and ARM64 glibc Linux, and x64 Windows. The npm tarball includes the five native binaries. It has no install script or registry dependencies. The desktop app is a separate build.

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

## First public release

1. Merge the reviewed workflow into `main`. Enable [immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) **before** publishing. Create a GitHub environment named `release` with a required reviewer. Restrict the `release`, `npm` and `homebrew` environments to `main`. The publishing job uses the repository's short-lived GitHub token.
2. Create the public [tap](https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap) `novnski/homebrew-tap` with a README on its default branch. Put a fine-grained token scoped to that repository with Contents read/write permission in the `homebrew` environment as `HOMEBREW_TAP_TOKEN`. The workflow writes only `Formula/link.rb`. A beta skips the tap.
3. Prepare a beta version such as `0.3.0-beta.1` in the root `Cargo.toml`, run `cargo check` and review the root package version change in `Cargo.lock`. Merge the version change. Run **Actions → Link release → Run workflow → dry-run**. Review CI, the five install reports, the asset checksums and npm's dry run.
4. Run `bootstrap-beta` on the same main commit and approve the release. This publishes the GitHub prerelease only. Use the actual tag below. Verify the signed release asset and publish the exact tarball interactively with the npm account that controls `@novnski`. Confirm two-factor authentication is enabled. The first upload is public.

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

Prepare the version in a reviewed change as above. Use `X.Y.Z-beta.N` for prereleases or `X.Y.Z` for stable releases. On the intended main commit, run `dry-run` first, then `publish`. Each run builds its own archives. The publish run tests those exact packages before approval. Verify the commit, version and checksums in the run summary before approving.

The [workflow](../.github/workflows/release.yml) tags the approved commit, generates release notes, uploads the archives, installer, formula, npm tarball and checksums, then verifies the release attestation. npm uses the `beta` or `latest` tag. Stable releases also update the tap. The npm job verifies registry integrity and the npx command. The tap job reads back the formula's Git blob ID.

If a downstream channel fails, rerun the failed job on the same run. Keep the original release and tarball. Check for the same npm integrity or tap blob before retrying a partial publish. If an artifact itself is wrong, fix it in a new version. Never move a published tag or replace a released binary. Follow the [profile recovery guidance](operations.md#migrate-a-single-user-profile) before downgrading a migrated database.
