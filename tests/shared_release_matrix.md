# Shared gateway release verification

Write the failure cases here before extending the journey. The required checks run in private temporary directories with local generated credentials, a disposable HTTPS authority, actual CLI processes and loopback providers. Each run creates fresh machine A and B directories. All browser actions are performed using authenticated HTTP forms. Never use production accounts for this suite.

| Scenario | Failure that stops acceptance | Independent evidence |
| --- | --- | --- |
| Installation and upgrade | A fresh host depends on old data, or removing the old executable disconnects clients | Distinct homes and the existing package replacement journey |
| Reviewed setup | The proposer creates a live server or skill before independent review, or a browser link can be replayed | Catalog before and after the owner decision, second POST refused |
| Two machine onboarding | B needs the owner token, local client files leak or scopes are mixed | Pairing order, device identities and device-only stdio without ambient token variables |
| Identity | A read uses a different person's provider account, an offboarded grant or the wrong API | Request headers recorded by the MCP, OpenAPI and GraphQL test providers |
| Visibility | A person learns another team's skill metadata, digest, tool, source or bytes | Filtered search, manifest and read results on each machine |
| Files | Reading installs a skill, a reference-only edit goes unnoticed, or sync overwrites an edit | Byte counts, SHA-256, quarantine, offline status and local files |
| Protocol and modes | Only one tool surface or protocol works, or a nested or batched call loses scope | Direct, per-app and code-mode requests over HTTP and stdio plus independent counters |
| Credentials | Consent, callback expiration, restart, silent renewal or browser reauthorization bypasses the intended account | Local issuer, actual token and API calls and the existing provider journeys |
| Overlapping names | B's local read-only journal and the team's HTTP journal share a name and a read operation. A pending team write runs or falls back after withdrawal | Separate MCP inventories and independent counters before and after revoke, disconnect, reconnect, replay and re-pair |
| Restart and recovery | Cached grants, old approvals or old devices work after restoration | Start a new host from the encrypted snapshot. Test denial, fresh pairing and a valid read |
| Cleanup | A raw path, link, private name, error payload or secret appears in the published report | Schema and allowlisted counters, explicit canaries, no subprocess logs or credential files |
| Optional integrations | An untested adapter, hybrid route, subscription or host is marked passed | Separate unsupported rows until the corresponding journey runs |

## Reproduce

From a clean checkout with stable Rust, OpenSSL and Python 3.12, run `sh scripts/verify-shared-release.sh`. This exports the exact committed tree twice, builds and exercises it in two independent temporary directories, and saves the two sanitized receipts under `target/shared-release/`. To run only the integrated journey, build the locked CLI and use `python3 tests/shared_release_e2e.py target/debug/mlink target/shared-release-e2e.json`. Full mode includes the companion upgrade, provider authorization, renewal, policy, browser, protocol and restoration checks. A failure stops the release. Optional staging requires its own receipt.

CI uploads only the sanitized JSON. Never upload the temporary directories, Docker volumes, private CA material, browser requests, command streams or archives.
