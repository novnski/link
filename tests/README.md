# End-to-end checks

Run `cargo test --locked` for the compiled CLI, stdio, HTTP lifecycle, connector, TUI, application, sandbox and approval tests.

## Runtime, transport and connector regressions

Build the CLI and run each journey with a fresh, temporary profile. The scripts use Python 3.11 or newer, local fixtures and generated credentials. The last argument names a JSON receipt containing only passed checks.

```sh
cargo build --locked --release
LINK_CHECK_HISTORY=1 python3 tests/daemon_e2e.py target/release/mlink target/daemon-e2e.json
python3 tests/transport_e2e.py target/release/mlink target/transport-e2e.json
python3 tests/connectors_e2e.py target/release/mlink target/connectors-e2e.json
```

On Unix with Node.js installed, run `python3 tests/npm_wrapper_e2e.py` to check that the npm launcher forwards termination signals, waits for the child and preserves its exit status. It uses a temporary package directory and does not install anything.

The daemon journey checks script limits, account restrictions, rollback after a failed write, parallel requests, independent pauses and redacted activity. The transport journey runs a real stdio proxy against a loopback server, including a mismatched PID, standalone profile routing, sign-in link validation, HTTP errors and streaming responses. The connector journey checks policy order on import, upgrade and refresh, model and automatic approvals, authenticated OpenAPI downloads and typed GraphQL variables.

For a second GraphQL check, install `graphql-core==3.2.6` in a disposable Python environment and run the connector journey with `LINK_GRAPHQL_CORE=1`. This executes the generated documents against the reference server and checks the nested result. The default journey needs only the Python standard library.

## Gateway and credential renewal

For credential renewal, build the binary with `cargo build --locked`, then run the loopback test with Python 3.11 or newer on macOS or Linux.

```sh
python3 tests/gateway_e2e.py target/debug/mlink --output target/gateway-e2e.json
```

This creates an isolated profile with generated credentials, imports it into a real Link process and exercises the CLI and HTTP control plane. A local authorization server and a temporary browser handoff replace external accounts. The assertions cover single-flight rotation, status notifications, cancellation, stale callbacks, preservation after refusal, restart and credential storage. No real browser or accounts are needed. A successful run emits a JSON receipt containing only check names and results.
For the interactive journey install tmux and run the same check with `--tui`.

```sh
python3 tests/gateway_e2e.py target/debug/mlink --tui --output target/gateway-e2e.json
```

The additional journey uses a private tmux socket. It resolves an approval created by the CLI, inspects a filtered tool, changes an access rule and reads the result back through the gateway. It also resizes the live terminal, verifies mixed-script input and checks clean exit. A text capture of the synthetic connection screen is saved beside the JSON receipt.

## Unified terminal and Mac journeys

The connection-first journey starts a personal gateway without a client, observes legacy and modern requests over stdio and HTTP, uses a second HTTPS gateway to review a skill copy and checks provider and policy effects. The terminal icon test compares PNG bytes in a private pseudo-terminal, checks text fallback and verifies that disabling icons removes only Link’s graphics. Both write sanitized JSON receipts. If you refresh the bundled product marks, regenerate the terminal tiles with `node scripts/terminal-marks.cjs` and librsvg’s `rsvg-convert`. Each 48 × 48 image includes its own rounded white background, so transparent or dark artwork stays visible on selected rows and dark terminals. The normal build uses the checked-in assets. The [browser journey](../docs/console.md#verify-and-measure) also measures the rendered grid, hit targets, field and focus contrast, text spacing, reduced motion and keyboard access.

Use stable Rust, Python 3.11 or later, OpenSSL and tmux. The terminal journey drives a compiled binary in temporary homes. It verifies provider counts, the installed client’s MCP results, permission changes, explicit approvals, Unicode editing, mouse input, resize and recovery. The JSON report names the sanitized ANSI captures in a sibling `.screens` directory.

```sh
cargo +stable build --locked
python3 tests/connection_first_e2e.py target/debug/mlink target/connection-first-e2e.json
python3 tests/terminal_icons_e2e.py target/debug/mlink target/terminal-icons-e2e.json
python3 tests/unified_tui_e2e.py target/debug/mlink target/unified-tui.json
```

For SwiftUI, use a logged-in Mac with Xcode and macOS 26 or later for the native capture API. The production target remains macOS 13. The journey bundle includes an in-process driver and uses a separate bundle identifier. The normal bundle excludes the driver.

```sh
./desktop/build-macos.sh --journey
app="$PWD/desktop/target/journey/Link.app/Contents/MacOS/Link"
python3 tests/desktop_e2e.py target/debug/mlink "$app" target/native-e2e.json
LINK_TEST_DESKTOP="$app" python3 tests/final_e2e.py target/debug/mlink target/legacy-desktop.json
```

The Mac journey opens real windows against a synthetic provider and signed-in workspace, verifies native mouse and keyboard input, measures alignment and compares access with the terminal. It covers sign-in, a first catalog preview with no saved tools, manual setup, personal and paired catalogs, owner confirmation and independent publication review. Its capture records include window sizes and SHA-256 digests. For footprint limits and comparison with the original renderer see [the measurement guide](../desktop/bench/README.md).

## Reproduce release checks

Build with `cargo build --locked --release`. The full Unix journey uses Python 3.11+, tmux and a local pseudo-terminal. Its provider, browser and user login are fixtures. No external credentials are required.

```sh
python3 tests/gateway_e2e.py target/release/mlink --tui --terminal-helper --benchmark 1000 --output target/release-check.json
python3 tests/service_e2e.py target/release/mlink --output target/service-check.json
```

The benchmark expands the fixture to 300 tools, measures one cold query and runs 1,000 local requests across four clients, alternating HTTP search and QuickJS execution. It checks each path and removes the extra tools to verify index invalidation. The receipt includes timings in milliseconds. On macOS, `vmmap -summary PID` reports physical footprint and peak. Record RSS separately with `ps -p PID -o rss=` and measure the desktop PID independently.

To test macOS login management explicitly, run the following command from a logged-in graphical session. It briefly installs a unique test LaunchAgent for a temporary profile and removes it on exit.

```sh
python3 tests/service_e2e.py target/release/mlink --launchd --output target/launchd-check.json
```

For the installed desktop, open a disposable profile and verify connection search, a tool override, a changed connection default and restoration through Inherit. Verify the effective result independently with `mlink access` before and after tool discovery. Close the last window and check the original gateway PID is still ready.

## Public origin and server secret

Run `python3 tests/public_origin_e2e.py target/debug/mlink target/public-origin-e2e.json` with OpenSSL on PATH. The fixture uses a disposable test CA, two loopback listeners, the real gateway, scoped MCP calls, browser preview and POST, and a controlled secret rotation. The JSON receipt omits raw links, private paths and secret values. Run service_e2e.py and transport_e2e.py alongside it to check local clients.

## Standalone registry

Run `python3 tests/skill_registry_e2e.py target/debug/mlink target/skill-registry-e2e.json`. The journey compares file digests, exercises conflicts and rollback and interrupts a real transaction in a disposable database. The receipt contains only synthetic fixture checks and hashes.

## Verify workspace enrollment and revocation

Run `python3 tests/workspace_e2e.py target/debug/mlink target/workspace-e2e.json`. This journey checks an interrupted upgrade, independent device and service credentials, expiration, rotation and revocation across restarts against a temporary TLS gateway.

## Verify permissions across HTTP, stdio and code mode

Run `python3 tests/policy_e2e.py target/debug/mlink target/policy-e2e.json`. A local provider counts actual reads and writes across each exposure mode. This check also removes membership with a live input stream, pending approval and task.

## Verify account isolation at the upstream provider

Run `python3 tests/binding_e2e.py target/debug/mlink target/binding-e2e.json`. This journey verifies two different users and a service using real HTTP, OpenAPI, script and saved MCP requests. It also checks cached authorization after rotation and private versus shared app state.

## Verify private audit export and mandatory records

Run `python3 tests/audit_e2e.py target/debug/mlink target/audit-e2e.json`. The fixture uses a separate requester and local reviewer, a paginated audit-only reader, synthetic canaries and an interrupted audit store. It checks both batch and JS execution.

## Verify durable browser reviews and role changes

Run `python3 tests/review_e2e.py target/debug/mlink target/review-e2e.json`. The real HTTPS fixture races two decisions, restarts the gateway, rotates privileges, redeploys a target and verifies an independent provider write count. No forms, cookies or URLs are included in the receipt.

## Verify modern and legacy MCP interoperability

Run `python3 tests/mcp_versions_e2e.py target/debug/mlink target/mcp-versions-e2e.json`. The journey interleaves HTTP and stdio clients, issues two rounds of input, checks replay and header errors, and records actual writes. For an independent client, run `npm install --prefix target/shared/sdk --ignore-scripts --no-save --no-package-lock @modelcontextprotocol/client@2.6.0` then repeat the Python command with `--sdk` under Node 22 or newer. The SDK is a disposable test dependency and is not required to run Link.

## Verify remote provider consent

Run `python3 tests/remote_auth_e2e.py target/debug/mlink target/remote-auth-e2e.json`. The synthetic provider checks PKCE, issuer and resource binding, single-use callback recovery, rotation, denial, a requested scope change and no replay. Two enrolled clients use one account while another member remains excluded.

## Verify URL-first MCP and issuer discovery

Run `python3 tests/discovery_e2e.py target/debug/mlink target/discovery-e2e.json`. The fixture records synthetic paths, registration counts and public tool results. It includes broken metadata, conflicting issuer and resource claims, private destinations, provider-specific consent, pre-registration and a retry after dynamic registration.

## Verify independent review of connection changes

Run `python3 tests/proposal_e2e.py target/debug/mlink target/proposal-e2e.json`. Two synthetic clients, a separate reviewer and a changing provider exercise automatic approval mode, stale and altered requests, discovery failure, removal scope and a real browser consent exchange.

## Verify filtered manifests, pagination and deltas

Run `python3 tests/manifest_e2e.py target/debug/mlink target/manifest-e2e.json`. Two profiles and two devices receive separate inventories. The receipt records HTTP status and transferred bytes for private and visible updates, removed rights, stale pages and version-pinned reads.

## Verify concurrent skill authoring and independent publication

Run `python3 tests/author_e2e.py target/debug/mlink target/author-e2e.json`. Two local directories and two authenticated clients verify conditional requests, losing edits, approval races, retirement and recovery. The receipt lists immutable revisions, including the restored content digest.

## Verify on-demand skill reads and file integrity

Run `python3 tests/skill_stream_e2e.py target/debug/mlink target/skill-stream-e2e.json`. The test measures response bytes and proves a read-only client directory stays untouched. Add `--sdk` using the pinned client installed for the protocol test. The official SkillsClient verifies frontmatter and binary content. The final journey also reads a skill alongside existing UI resources.

## Verify named remotes and safe disconnect

Run `python3 tests/remotes_e2e.py target/debug/mlink target/remotes-e2e.json`. Two private CAs, distinct empty client homes, two remote targets and a local listener exercise pairing and pinned selection, rotation, removal and failure without fallback. Add `--tui` with tmux available to verify the actual terminal header and visible operations.

## Verify managed sync and recovery on disposable homes

Run `python3 tests/sync_e2e.py target/debug/mlink target/sync-e2e.json`. The test counts HTTPS responses, checks dirty files, colliding folders and links, kills a download, blocks a concurrent writer and interrupts activation by denying the final state write. It verifies recovery, offline status, pinned script approval and withdrawal. On Windows, use `target/debug/mlink.exe` and put OpenSSL on PATH.

## Verify consistent backup, recovery and migration

Run `python3 tests/backup_e2e.py target/debug/mlink target/backup-e2e.json`. This holds an authenticated write open between two SQLite operations, cancels one backup, tests a multi-block archive and restores into a clean home. It verifies database rows, actual provider access, authorization resets, environment keys, handoff and rollback. On a Mac with an unlocked login keychain add `--keychain` to verify recovery under a new native keychain identity. The test removes its one temporary key and never publishes an archive.

## Verify explicit volume initialization and readiness

Run `python3 tests/installation_e2e.py target/debug/mlink target/installation-e2e.json`. The process must refuse absent and mismatched secrets, unexpected volumes and second writers. The Linux job also runs `python3 tests/compose_e2e.py target/compose-e2e.json` against isolated Docker resources. To reuse a locally built image append its tag. The test binds HTTPS only on loopback, checks independent approval and a streamed input form, restarts on the original volume, exercises rollback and restores a separate new volume. Never supply an existing production project or volume.

## Verify the complete shared release

Run `sh scripts/verify-shared-release.sh` to test the committed tree twice. Read the [release failure matrix](shared_release_matrix.md) and [JSON schema](shared_release.schema.json). The single Linux CI run publishes a redacted receipt. Only required scenarios with passing evidence contribute to release acceptance. An unsupported optional integration remains unverified.

## Verify filtered MCP subscriptions and cleanup

Run `python3 tests/subscription_e2e.py target/debug/mlink target/subscription-e2e.json`. Runs modern request streams alongside legacy GET streams, alternate tool surfaces, role and credential changes, a slow subscriber, native cleanup and interleaved stdio listeners. Append `--sdk` after the SDK installation above to exercise the official JavaScript client. The private subscription metrics report aggregate counts only.

## Verify skill updates after missed notifications

Run `python3 tests/watch_e2e.py target/debug/mlink target/watch-e2e.json`. Run this journey on a disposable host to compare a connected bridge, conditional polling, a stateless reader and a watcher that slept through edits. It also closes a one-shot bridge, overlaps writers and changes a grant while the response is in flight. Measurements are for the local fixture only.

## Verify setup on ten client formats and owned removal

Run `python3 tests/clients_e2e.py target/debug/mlink target/clients-e2e.json`. All configurations launch a real generated bridge in isolated homes and read a scoped skill. This validates configuration compatibility, not an installed application. For installed-client acceptance, see the [versioned client matrix](../docs/clients.md).

## Verify local and shared tools through one bridge

Run `python3 tests/combined_e2e.py target/debug/mlink target/combined-e2e.json`. Uses two private profiles, a local stdio journal and an independent HTTP journal with overlapping operations. It checks direct and code-mode routing, per-app tools, separate resource URIs, cancellation, an explicitly permitted transfer, a network interruption and denial after re-pairing. Synthetic data only.

## Verify scoped prompts, resources and upstream skills

Run `python3 tests/upstream_e2e.py target/debug/mlink target/upstream-e2e.json`. Tests two colliding server catalogs over both generations, a native connector, a typed prompt, templates with pagination, nested file bytes, size and digest checks, subscription updates, credential switches, provider loss, stale import rejection and independent publication.

## Verify isolation under saturation and ambiguous outcomes

Run `python3 tests/limits_e2e.py target/debug/mlink target/limits-e2e.json`. The fixture compares provider counts for direct, batch, nested JavaScript and scheduled calls, pauses a write, holds a stream, injects Retry-After and repeated failures, checks an ambiguous commit and measures latency with and without tracing.

## Verify reviewed packages, dependency withdrawal and Git pins

Run `python3 tests/packages_e2e.py target/debug/mlink target/packages-e2e.json`. A disposable Git repository, two member accounts and a separate reviewer exercise pinned source, instruction and permission diffs, account isolation, transactional failure after staging and dependency withdrawal. The receipt contains a synthetic example package and two sanitized installation plans.

## Cloudflare recovery rehearsal

Use the [isolated deployment guide](../deploy/cloudflare/README.md) to exercise both the local Worker with Docker and the optional paid staging environment. The [redacted evidence](../deploy/cloudflare/evidence.json) separates both runs and includes teardown counts. These tests are operator-initiated and never provision resources in CI.

## Verify quarantined stdio providers and cleanup

Run `python3 tests/restricted_provider_e2e.py target/debug/mlink target/restricted-provider-e2e.json`. This journey needs Python 3.11+, a Unix host and a local Docker engine for Linux containers. It builds two synthetic images from a pinned base, exercises a real TLS client and removes the images and containers. See the [operator guide](../deploy/providers/README.md) for host setup and limits.

## Verify protected MCP resources with an independent OAuth client

Run `python3 tests/hosted_oauth_e2e.py target/debug/mlink target/hosted-oauth-e2e.json`. Install the locked SDK and issuer with `npm --prefix deploy/identity ci --ignore-scripts` using Node 24. The default journey stays on loopback HTTPS. For optional client metadata verification see the [inbound OAuth guide](../deploy/identity/README.md). Vendor-hosted clients require separate verification.

## Verify signed directory claims, group changes and offboarding

Run `python3 tests/directory_e2e.py target/debug/mlink target/directory-e2e.json`. Use the same locked Node 24 fixtures as the inbound OAuth test. Two local HTTPS issuers exercise verified identity boundaries, actual device and browser access, signing-key changes, a stale directory snapshot and revocation during an outage. See the [operator contract](../deploy/identity/directory.md).

## Verify the mobile console and scoped desktop catalog

Use Google Chrome, Node 24 and OpenSSL. Install the pinned fixture with `npm --prefix tests/browser ci --ignore-scripts`, then run `npm --prefix tests/browser run check` and `python3 tests/console_e2e.py target/debug/mlink target/console-e2e.json`. The browser journey switches between two real HTTPS gateways, races independent reviewers and verifies provider effects. It checks both themes, five viewport sizes, touch, keyboard, browser Back, session expiration, provider authorization, changes during discovery, publication conflicts and access after revocation. A successful run saves the redacted accessibility snapshots and a sibling `console/` directory with images.

Add `--terminal` with tmux to open local and paired interactive sessions. On a logged-in Mac the [console guide](../docs/console.md#verify-and-measure) shows how to include an isolated `--desktop` test window and measure release overhead.

## Two-device private deployment

The [private host guide](../deploy/volume/README.md) builds an isolated Linux image and runs `python3 tests/private_host_e2e.py target/private-host-e2e.json link-host:smoke`. The test creates an internal network, two real Tailscale nodes using a disposable local coordinator, three installation volumes and a temporary backup volume. It never changes a signed-in tailnet or public DNS. It is an opt-in operator journey.

## Verify promoted operations, projection and live caller permissions

Run `python3 tests/promote_e2e.py target/debug/mlink target/promote-e2e.json`. An explicit source and synthetic fixture are checked before independent publication. The live run checks a three-service join, scoped accounts, record counts, denied access, mid-program approval, changed MCP metadata, rollback and withdrawal. See [operation authoring](../docs/packages.md#turn-a-reviewed-program-into-one-operation).

## Verify workflow restart, approval, timers and uncertain delivery

Run `python3 tests/workflow_e2e.py target/debug/mlink target/workflow-e2e.json`. This fixture kills the real gateway after a provider accepts a write. It verifies one winner among concurrent reconciliation requests, encrypted checkpoints, stable delivery keys, browser approval, two schedule types, offboarding, expiry, backup and restore. See [the workflow contract](../docs/workflows.md).

## Verify signed intake and scoped subscriber delivery

Run `python3 tests/events_e2e.py target/debug/mlink target/events-e2e.json`. The synthetic [webhook journey](../docs/events.md) checks signature and replay handling, per-field access, stable delivery IDs, bounded intake, process replacement, receiver failures, manual redelivery, revocation and restoration. No public network, destination credentials or hosted provider is required.

## Verify first launch and the README client

Run `python3 tests/onboarding_e2e.py target/debug/mlink target/onboarding-e2e.json`. This starts a private service in a new home, checks the CLI help, exercises the README’s stdio client, reads the built-in Link skill and its saved alias, then verifies shutdown. No provider account or login job is needed.

## Container runtime

Build and run without networking to verify the glibc allocator, non-root identity, writable profile and JavaScript execution.

```sh
docker build -t link-local .
docker run --rm --network none --entrypoint /bin/sh link-local -ec 'test "$(id -u)" = 10001 && test -w /data && getconf GNU_LIBC_VERSION && mlink --standalone execute --code "return (new Array(20000).fill(1)).length" && test -s /data/link.db'
```

For a bind-mounted profile, give UID 10001 access to the intended directory before starting the container.

## Opt-in matched comparison

See the [local comparison method](../docs/benchmarks/README.md) for pinned installations, first connection and restart, multi-provider requests, scoped denials, simultaneous subscriptions and per-process memory accounting. The [published measurements](../docs/benchmarks/2026-12-21/results.md) are generated from synthetic receipts and kept out of routine CI.

## Larger discovery workload

```sh
python3 tests/gateway_e2e.py target/release/mlink --catalog-size 1000 --benchmark 1000 --tui --terminal-helper --output target/search-release.json
```

The receipt separates process footprint before and immediately after discovery from startup with the populated profile and the footprint after the search run. The test restarts the service between discovery and search, checks all 1,000 results across four clients and removes the expanded catalog to check invalidation. Use the same platform and build profile when comparing memory.

## Cross-platform CI and acceptance

[Link CI](https://github.com/novnski/link/actions/workflows/ci.yml) builds the locked Rust gateway, CLI and TUI and runs all Rust test targets on macOS, Windows and Linux for pull requests and main pushes. It can also be started manually. The macOS job checks formatting and Clippy. All three jobs run the disposable skill sync journey and publish JSON receipts for seven days. Unix jobs also run the gateway, identity, approval, remote, transport and catalog journeys. CI uses file-backed, disposable profiles so it never needs a real user's credential store.

```sh
cargo build --locked
LINK_KEY_STORAGE=file cargo test --locked --all-targets
python3 scripts/ci_e2e.py target/debug/mlink --jobs 4
```

The runner uses one built CLI and four independent test processes at a time. Each gets a temporary home. Use `--jobs 1` for a serial comparison or `--output PATH` to retain a separate set of receipts. Check `target/ci-e2e/summary.json` for individual timings and failures. A failed program, a missing receipt or invalid JSON fails the job. The saturation test runs alone. The Linux shared release journey checks the same invocation's 13 companion receipts and still runs the complete two-machine scenario. Its standalone command still runs all companions itself.

On Linux, prepare the pinned Node 24 dependencies with `npm --prefix deploy/identity ci --ignore-scripts` and `npm --prefix tests/browser ci --ignore-scripts` first. Use a CI host with Chrome and the Linux provider prerequisites. On Windows use `target/debug/mlink.exe`. The Compose recovery job remains separate.

On macOS the optional `tests/keychain_e2e.py` creates and removes two temporary profile keys in the login keychain. It verifies file-to-Keychain migration and reverse export. The native desktop journey is described in the [desktop guide](../desktop/README.md).
