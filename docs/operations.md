# Operating Link

Use one long-running gateway per data directory. The CLI, terminal and native window read live state from it. The daemon owns approvals, sign-in attempts, downstream sessions and policy decisions. The default profile is `~/.link`. Set `LINK_DATA_DIR` consistently when using another profile.

## Start locally

Run `mlink service start --port 4312` and then `mlink service status`. Start the desktop or TUI after the service reports ready. The service binds to loopback by default. Keep the gateway on a trusted machine. A holder of its bearer can manage the profile, including changing tool permissions.

For stdio use `mlink mcp`. For HTTP use the reported MCP URL. Provide the contents of `gateway.token` as the bearer using the client's protected secret mechanism. Never put credentials in a URL. The local Link CLI discovers the registered endpoint and credential automatically. A separate explicit server can use `LINK_SERVER` and `LINK_SERVER_TOKEN`. Do not expose the unencrypted local HTTP listener to the network.

On macOS, first put the executable in a stable location. Run `mlink service install --port 4312` **instead of** starting an ordinary background process. If you already started one, stop it first. Installation creates a per-profile user LaunchAgent, starts it, and disables local activity history for that job. It uses the file-backed key and model approvals. Use `mlink service restart` after updating the binary. The registered job retains its endpoint. `mlink service stop` unloads the job for the current session. `mlink service uninstall` also removes its login registration and keeps the data directory.

The desktop reads the running gateway's endpoint and local bearer. It does not serve requests or open the credential database. See [desktop controls](../desktop/README.md). The terminal uses the active gateway when present. For a disposable offline app workspace, use `mlink --data-dir /path/to/scratch --standalone tui`.

## Host the shared gateway

See the [single-host Compose guide](../deploy/compose/README.md) for an isolated control plane, pinned storage identity, HTTPS, scoped invitations and tested restore commands. `LINK_ENCRYPTION_KEY_FILE` accepts a private file holding the 64-digit hexadecimal key and conflicts with an environment key. Set `LINK_INSTALLATION_ID` only for an explicitly initialized or adopted persistent installation.

## Serve behind a TLS proxy

Leave both settings unset for the local gateway. To publish selected routes, point a TLS reverse proxy at a **private** listener and set both values before starting `mlink serve`.

```sh
export LINK_PUBLIC_URL=https://link.example.com
export LINK_TRUSTED_PROXIES=127.0.0.1
export LINK_GATEWAY_TOKEN_FILE=/run/secrets/link-control
mlink serve
```

Use the canonical lowercase HTTPS origin, including a non-default external port when needed. The trusted list takes comma-separated individual peer IPs. Restrict the listener to the proxy and trusted local users. In a container network, use the actual source address of the TLS proxy. IP trust does not protect an exposed backend on its own.

The proxy must validate the incoming host, preserve that authority in Host, replace X-Forwarded-Host with the same authority, replace X-Forwarded-Proto with `https`, strip Forwarded and preserve the browser Origin. Rewrite or remove any other client-provided forwarding headers. Link checks the immediate socket peer. It never takes an external link's origin from request headers. Keep capability paths, query strings and credentials out of access logs.

| Route | Internal loopback | Through the configured proxy |
|---|---|---|
| GET /health | Local process identity for daemon probes | Readiness only |
| /api/service, /v1/* and /api/gateway/* | Local service discovery or owner access | Private except for explicit device and member routes below |
| /v1/pair, /v1/me, /v1/workspace | Operator and enrollment actions | One-time pairing, authenticated device information and restricted delegated management |
| /mcp and /mcp/whoami | Owner tools and service information | No owner bearer access |
| /mcp/<profile> | Owner or matching profile | Matching scoped client only |
| /approve/… and /connect/… | Local capability pages when enabled | One-time review and setup, same-origin POST with CSRF validation |
| Provider callback and other metadata | Existing local routes | Private until a remote handler explicitly enables a route |

Proxy browser links use the public origin. Service records and local MCP bridges keep the internal URL. An unexpected host, untrusted peer or foreign Origin fails closed. Never give a public client the owner credential. For installations with untrusted users, require a separate authenticated review policy before sharing browser links.

### Server credential rotation

Use one source for server control. Prefer a private regular file owned by the serving user (0400 or 0600 on Unix), or inject `LINK_GATEWAY_TOKEN` directly into the foreground process. Supply a randomly generated opaque bearer with 32 to 4096 printable non-space ASCII characters. Do not reuse the encryption key or the outbound `LINK_SERVER_TOKEN`. An explicit source supersedes the ordinary gateway.token file. Specifying both explicit sources, an empty value or an unavailable mount stops startup. A direct injected value requires foreground serve. For a managed process use the protected mount.

A fresh local profile creates gateway.token if no override exists. When an override is used Link marks the directory with gateway.external and refuses to fall back to a stale file after a restart. Keep this marker with the profile. To rotate, replace the protected value and restart the service, then verify the old key fails and the new one can read the existing inventory. Restore the previous protected value and restart to undo rotation. For a deliberate return to file storage, stop the service and install a new protected gateway.token before removing the marker. Verify the volume and vault key before starting. A fresh empty directory is a new installation.

## Five-minute orientation for a new team

Start with a working HTTPS host from the [Compose guide](../deploy/compose/README.md). These are the first checks after deploying. Allow additional time for provisioning DNS, TLS, image builds and user sign-in.

1. Check private readiness on the host and public health from a second machine. Keep the operator credential on the host.
2. Create a profile with one read-only provider. Add a person, grant the specific app and skill, and deliver a one-use invitation privately. Give unattended work a separate service identity.
3. On the other computer pair with `mlink remote add work https://gateway.example.com --device laptop`. Check `mlink remote test work`, then run `mlink --remote work search` and a read whose account you can verify upstream. Connect an agent using `mlink mcp --remote work`.
4. Read a skill on demand or preview a local install using `mlink --remote work skills sync --dir "$HOME/.agents/skills" --dry-run`. Check the selected version, diff and requested permissions before installation. Review account and skill changes in a separate browser session.
5. Revoke a test device while a sample approval is pending. Verify the old browser action and resume fail, the authorized user can still read and no provider wrote data. Stop rollout on an unexpected identity, extra call, missing edit, leaked secret or failed recovery. Follow [rollback instructions](#planned-move-and-rollback) with a verified snapshot.

### What the release test verifies

The macOS debug fixture took 419 ms from gateway startup through the first reviewed provider and skill setup, then 147 ms for local fixture setup, pairing machine B and its first provider read. A full run took 14.70 seconds including companion checks. These are automated loopback measurements. Provisioning and human review time are excluded. Use the [repeatable release journey](../tests/shared_release_matrix.md) to measure your own environment.

| Surface | Verification boundary |
| --- | --- |
| HTTP and stdio | Synthetic legacy 2025-11-25 and modern 2026-07-28 traffic, direct tools, per-app tools and code mode |
| Local and team routes | Independent routes with the same journal display name and shared read path, tested across removal, reconnection and new pairing |
| Team credentials | Separate accounts at local MCP, OpenAPI and GraphQL test providers, service identity, rotation, consent and browser reauthorization |
| Skill delivery | On-demand reads without installation, selected synchronization, conflicts, removal and offline inspection |
| Linux host | Isolated Caddy CA, streaming, volume replacement, rollback and new-volume restore in the Compose job |
| Other clients and hosts | Require their own receipts. A fixture handshake cannot establish vendor-specific acceptance |

For a staging check, use explicitly approved test accounts. Verify TLS from a different machine, the actual client version, the expected identity at the provider, the callback after a restart, and a read after restore. Stop on consent mismatch or a stale grant. Capture only aggregate counts, timings and pass or fail by scenario. Remove temporary access and retain the old host offline until the new one passes.

## Shared workspace and device pairing

Single-user operation remains the default. Run these commands on the server as its local operator. Use a new test profile before enabling team access. Back up the whole profile before upgrading. To roll back, stop the service, restore the previous full profile and revoke any credentials issued since the restore point before allowing access.

```sh
mlink workspace init
mlink profiles create worker --allow example
mlink workspace add alex
mlink workspace group support
mlink workspace join alex --group support
mlink workspace invite alex --profile worker
mlink workspace inspect alex
```

Initialization adds a single workspace with the protected local owner. It preserves the current owner's data and all legacy profile behavior in place. The profile creation command prints a legacy token. Do not distribute it to members. A paired device uses the named profile as an upper bound, and enrollment alone does not grant any tools. Inspect `mlink workspace list` for groups, users, devices and legacy profile credentials. Replace shared legacy tokens by pairing individual devices, granting specific rights and rotating the old tokens.

Deliver an invitation privately. A client exchanges it once with `POST /v1/pair` over the validated TLS connection, providing `invite` and a `device` slug in the JSON body. Save the returned token in protected client storage. The server stores a digest. An authenticated `GET /v1/me` shows the current subject, role, groups, device, profile and expiry. Device tokens can use `/mcp` or their own named endpoint. A delegated admin can list or inspect the roster and add ordinary members and groups via `POST /v1/workspace`. The owner keeps invitations, grants, role creation and recovery private.

- `mlink workspace add NAME --role service` creates a noninteractive identity. Use `--role admin` for the limited directory administrator.
- Invitations last ten minutes by default. Use `--ttl` for up to 900 seconds and `--lifetime` for a device lifetime from one second to 90 days (30 days by default).
- `mlink workspace rotate DEVICE_ID` issues a replacement without extending expiry. `revoke DEVICE_ID` revokes one client. `revoke-all NAME` retires every pending invitation and active client. `disable NAME` also disables the subject. `leave NAME --group GROUP` removes membership.
- `mlink workspace recover` is a private operator action that restores the reserved local owner. If the control credential is lost, first restore access via the protected service configuration. Neither a device credential nor a delegated admin can recover the owner.

## Pair a second machine

On the gateway create a scoped invitation for each device. On a client, pipe the invitation from a protected source into `mlink remote add work https://link.example.com --device laptop`. For an internal certificate authority pass `--ca-file` with a public PEM certificate. The client verifies the TLS origin, workspace, assigned profile and a real tool listing before committing the pairing. Only a device token is accepted. The control secret and provider credentials stay at the gateway.

```sh
mlink remote list
mlink remote test work
mlink --remote work whoami
mlink mcp --remote work
mlink --remote work tui
mlink remote use work
mlink remote rotate work
mlink remote use local
mlink remote remove work --revoke
```

A named connection keeps its own encrypted credential in the client subdirectory under the selected data directory. The default uses the OS credential store for the wrapping key. On headless machines opt into `--key-storage file` for both setup and use, and protect the entire client directory. Do not put it into gateway backups. Removing a remote deletes its local sealed credential. Add `--revoke` while connected to invalidate that device on the server first. If the device is lost or offline, revoke its ID at the gateway. A lost rotation response requires fresh pairing.

The explicit `--remote work` wins over the saved default. Use `--remote local` to select the local service. Do not combine a named target with `--server`, LINK_SERVER or `--standalone`. Explicit server or standalone mode bypasses the saved default. Local service management is independent of remote selection. A pinned MCP client never follows the saved default, redirects, a different profile or a local service after failure. Administrative controls that require a server operator are unavailable through a paired client. The terminal shows the active remote and the allowed apps only.

## Combine a private laptop profile with a shared gateway

Use the data directory containing your running local service and a saved remote. Create a read-only local profile, review its allowlist and start the combined stdio bridge explicitly.

```sh
mlink --remote local profiles create personal --allow journal --read-only --allow-skill standalone/guide
mlink --remote work mcp --with-local personal
```

The remote retains its paired profile and account. A second user on this laptop can choose a different approved local profile. Use `local__search` and `team__search` to inspect each catalog. Identical paths can occur on both sides. The tool name and the origin metadata select the source. For example, use `team__call` for the shared operation and `local__call` for the private one. Direct and per-app modes use the same prefixes. Resource and skill URIs carry their origin. Each code execution and each Link call batch runs in just one source. Mixed JSON-RPC batches route individual requests independently. The server never receives the local inventory from Link.

The bridge verifies the registered daemon, rejects a writable local profile, rejects nested bridges and checks for the same workspace at both ends. It keeps only short-lived, in-process references to tasks, pending decisions and input rounds. Use the original bridge to collect results. Changing the selected origin or a credential cannot redirect a pending operation. A new bridge cannot resume a prior bridge's handle. Use the remote review page to authorize shared changes and `link_team_refresh` to request supported browser sign-in. Check partial catalog metadata after an outage. Reconnect and list again. Failed calls are never queued for replay. Keep native form mode and automatic sync on their separate, single-origin connections.

### Allow one reviewed transfer

A shared agent or external model that receives both results could choose to repeat information in a later input. Link cannot control the model's memory. Use separate clients for data that must never share a model context. Link itself provides no shared code scope, automatic copying or private-to-team fallback.

For an intentional transfer, create a private user-owned file with mode 0600. Inspect the exact source text, destination account, tool and input field. Use `mlink --remote work whoami` for the nonsecret binding identifiers. Set `contentSha256` to the 64-digit hexadecimal SHA-256 digest of the approved UTF-8 text and `expiresAt` to a short Unix-seconds deadline. This example is deliberately expired.

```json
{
  "fromProfile": "personal",
  "toRemote": "work",
  "workspace": "WORKSPACE_ID",
  "subject": "SUBJECT",
  "deviceId": "DEVICE_ID",
  "credentialId": "CREDENTIAL_ID",
  "read": "tools.journal.user.default.read",
  "send": "tools.notes.user.default.receive",
  "field": "text",
  "contentSha256": "EXPECTED_DIGEST",
  "expiresAt": 1
}
```

Pass the file with `--transfer-grant FILE`. Only the zero-argument `link_transfer` tool can use it. Link consumes the grant with a sibling `.used` receipt before the approved read. It passes only the verified text to the fixed input field. Normal server policy and approval still apply. A dropped response or changed value requires a fresh grant. Keep the file and receipt under the operator's control.

## Workspace policy

The local owner grants access. The device's named profile caps the set of apps or saved connections and can restrict them to read-only operations. Grants are additive across member and group, with an explicit deny taking precedence over any allow. Device rules can only narrow access. Service identities cannot accept interactions. Administrative builtins stay outside ordinary scoped catalogs.

```sh
mlink policy set group:support tool tickets.lookup --effect allow
mlink policy set group:support skill app/tickets/how-to-triage --effect allow
mlink policy set member:alex tool tickets.delete --effect deny
mlink policy list
mlink policy preview "$device_id" tool tickets.lookup
mlink policy remove member:alex tool tickets.delete
```

Use a stable member or group slug, or `device:ID` for a device denial. The preview reports the matched rules, profile and access decision. Provider approval and schema-change checks still apply at dispatch.

| Kind | Target and scope |
|---|---|
| tool | Full path without the leading tools. prefix, such as tickets.lookup |
| app | All present and future tools in an app, excluding unrelated skills |
| connection | Saved connection address without tools. prefix, including future operations |
| skill | One app/APP/NAME or standalone/NAME |
| source | All skills from app/APP or standalone, including future publications |
| account | Specific account ID, independent of permission to use a tool |
| admin | A specific delegated function such as review, publish, connections or audit. Requires a corresponding management endpoint. |

Changing a rule, profile or membership invalidates affected devices' pending work and remembered grants. Reconnect and submit a new request after a change. Link cannot recall data or undo calls already delivered to another service. Legacy profile credentials retain their original access. Pair individual devices before relying on per-person controls.

## Workspace accounts and storage

The selected account must satisfy both a binding and a current account permission. An app or tool grant alone never authorizes use of another member's personal account. Local operator links stay in the local profile. Add a separate account with the existing protected field-file workflow before binding it. Use `mlink policy set member:alex account "$account_id" --effect allow` and pass a protected JSON file to `mlink binding --file` or `--file -` on stdin.

```json
{"action":"set","subject":"alex","kind":"personal","app":"tickets","scope":"user","requirement":"desk","account":"ACCOUNT_ID"}
```

- Choose one account per subject, app and requirement. Use `kind` of personal, shared or service. Personal and service credentials are dedicated to their owners. To enable a shared account, select it explicitly and grant its ID for every intended user. Replace a selection with another set operation. Unset with the same subject, app, scope and requirement and the action `unset`. Missing grants and unlinked slots require reconnection.
- Native HTTP connectors and saved HTTP MCP use the `remote` slot. Per-member authorization replaces static owner headers. Saved credentials can be deliberately shared as a separate `account` grant for `saved/tools.APP.user.default`. Never place a private credential in a shared endpoint URL. Use a separate definition for each user-bound OAuth grant. Shared access to a provider requires explicit trust in its schemas and operations.
- Rotate a selected account via the protected bindings API using action `rotate`, account ID and replacement fields. Rotation invalidates affected pending actions and provider sessions on their next use. Previous credentials and labels are never returned by this API.
- SQL and cache state are partitioned by application, subject and selected account IDs. To share data, set action `collection` with app, subject and the same collection slug for each participant. Use `private` to return to private state. Changing a collection does not copy or erase prior data. Every participant must trust the app and its contributors.
- Pin a background report with action `schedule`, app, schedule name and the device ID of a noninteractive service identity. Grant the app and required account independently. `run` with app and schedule executes the same authorized job immediately and returns safe attribution. After a failed protected run, check access, account state and pinned deployment before scheduling again. An unbound legacy schedule continues to run under the local owner.

## Shared capacity and diagnostics

Inspect the running gateway with `mlink limits status`. A paired device sees only its own activity and permitted provider diagnostics. The local operator can configure rules. A user limit follows that person across devices. A provider limit covers the app slug and a tool limit covers the canonical operation without the `tools.` prefix.

```sh
mlink limits set user:alex --requests 120 --window-ms 60000 --concurrency 4 --work 800 --pending 8 --streams 2
mlink limits set service:batch --requests 30 --window-ms 60000
mlink limits set provider:docs --concurrency 8 --timeout-ms 5000
mlink limits set tool:docs.search --requests 20 --window-ms 10000
mlink limits suspend user:alex
mlink limits resume user:alex
mlink limits clear tool:docs.search
```

A set operation replaces the rule at that scope. All applicable rules must allow a dispatch. Clear a rule to return to defaults. Suspension prevents new work. To end a person's sessions and invalidate pending approvals immediately, revoke their devices or disable the workspace member. Raising a quota never changes access grants.

Shared defaults use fixed 60-second windows. Per actor, provider and tool respectively they allow 16, 64 and 32 concurrent invocations, 600, 4,000 and 1,200 calls, and 8,192, 65,536 and 32,768 work units. A dispatch costs one unit plus one per full 4 KiB of JSON input. Each extra HTTP call inside a script consumes another admission. Batch entries, JavaScript calls and service schedules are metered individually. Resuming an existing approval reacquires capacity without charging its initial admission twice. Personal mode leaves rate and work limits unset by default. Shared users can hold at most four concurrent code workers, eight event streams and 32 pending decisions by default. The server also caps aggregate streams and pending decisions.

There is no waiting admission queue. A denied call reports the reason and a retry delay where applicable. Do not automatically resend a write. Link respects provider [Retry-After](https://www.rfc-editor.org/rfc/rfc9110#section-10.2.3) on 429 and 503 responses with retry guidance. Three consecutive downstream failures or unknown outcomes trigger an increasing, jittered cooldown. A timeout after dispatch may mean a provider has already committed. Check the provider before starting another action. The client deadline also stops later script network and storage requests.

Use `mlink limits traces on` during an investigation. The latest 512 in-process spans correlate policy, dispatch and approval wait by trace ID with the workspace audit. Inputs, outputs, URLs, headers and credentials are excluded. Inspect discovery timestamps, latency, throttles, outstanding permits and cooldown in `limits status`. Use `mlink limits traces off` to turn off collection and clear the ring. Configured limits, suspension and the opt-in flag persist in SQLite. Live windows, cooldowns, counters, active workers and the trace ring restart empty. Existing review and audit retention policies remain in force. Monitor the running service, since a standalone CLI has its own in-memory counters.

## Workspace audit

An initialized workspace records a separate timeline, even when local call history is disabled. Personal mode keeps its previous activity settings. Inspect `mlink audit --health` for a rollback-only write probe and `mlink audit --limit 100` to read the first page. Pass the last non-null `next` value to `mlink audit --after ID`. Results are JSON, ordered by increasing ID and capped at 500 events per page. Protect exported metadata like any internal operational record.

A human device with an explicit `admin audit` allow can read `GET /v1/audit` over the trusted proxy. Other ordinary devices and services are excluded. The owner can revoke a reader's grant immediately. The trace ID ties nested tools, pending requests and their decisions together. Entries identify the device, subject, deployment, profile, redacted account alias, reviewer and outcome when applicable. No arguments, source, URL, account labels, response bodies or provider errors are included.

At most 50,000 events are kept. Entries over 90 days old are excluded from export and purged on the next write. There is no external retry queue. Enrollment, role and policy changes, connection changes and skill publication write audit entries in the same database transaction. If storage fails, those changes roll back. A tool must record an attempt before execution. A missing final record or an unknown result requires checking the upstream before retrying a write. Export before restoring an earlier backup. Workspace audit is operational history and does not provide tamper-proof external storage.

## Review connection proposals

In a shared HTTPS workspace use `mlink proposal --file -` or the `link_connections` MCP tool in code mode. The owner or an authorized non-service member with the `admin connections` grant may inspect managed HTTP connections and propose changes. An ordinary profile has no management tool. A proposal cannot run a local command, upload secret headers or grant itself access.

```json
{"action":"add","slug":"tickets","url":"https://mcp.example.com/mcp"}
```

Use `inspect` with the slug to obtain the current revision. Include that value as `expected` on edit, refresh and remove. An edit with only a label preserves the current authorization and catalog. An endpoint change needs a fresh discovery preview. Review the proposed destination, scopes, methods, affected profile count and current access rules. Only use provider registration when the separate registration decision is intentional.

The returned private review page is valid once. Sign in as the operator or a different authorized reviewer with both review and connections rights. Approval in this browser is required even in automatic mode. A changed schema, endpoint, authorization state or revision requires a new preview. Re-read the current connection after any interrupted operation. Existing local CLI file-based setup is still available for trusted operator configuration.

## Add an HTTP endpoint by URL

Run `mlink connection add tracker --url https://mcp.example.com/api/mcp --dry-run` first. The preview sends discovery requests and reads metadata without saving a connection, registering a client, calling a business tool or opening a browser. Remove `--dry-run` to persist a validated public catalog. Edit with the same arguments and `connection edit`. Malformed catalogs and failed metadata checks leave the last working definition intact.

For a protected resource, Link follows the advertised resource metadata or checks its path and origin. It verifies the resource and exact issuer and probes the standard OAuth and OpenID discovery locations. Keep endpoints HTTPS, free of embedded credentials and query strings. Private test hosts require a deliberate exception. The same destination checks apply to discovered metadata.

1. Use `--registration-file /protected/client.json` for a pre-existing registration. Specify the exact issuer and public client ID in `issuer` and `client`. A confidential registration can also supply `tokenEndpointAuthMethod` and `clientSecret` in that protected file. Keep it out of repositories and chat.
2. With a reachable public origin and a compatible provider, Link serves HTTPS Client ID Metadata Documents at the advertised URL. The returned redirect must exactly match the provider's registration.
3. Dynamic registration is a compatibility fallback. Confirm a provider that advertises it with `--register`. An issuer and callback pair reuses a successful registration. An interrupted attempt with an unknown outcome needs reconciliation and an explicit existing registration before retrying.
4. Without compatible registration, use the callback and issuer in the result to configure a provider application privately. If only a later operation needs login, review `connection edit NAME --url URL --authorize --dry-run` and rerun without the preview flag to request authorization. Link never retries a business operation during discovery.

## Reconnect a provider remotely

For an HTTPS gateway use `mlink auth refresh NAME --link` or call `coreTools.connections.refreshToken` with mode `link` on an authorized management connection. The default auto mode first tries silent renewal when possible. A revoked grant requires fresh consent. An unavailable provider can be retried later. Use `mlink auth status NAME --json`, `--wait` on refresh, and `mlink auth cancel NAME` for status and cancellation. Treat the displayed URL as private.

Register the gateway's exact redirect at the issuer. When issuer metadata declares the authorization response issuer parameter, use `/api/oauth/callback` and require the matching issuer on return. Without that support, use the issuer-specific callback suffix shown during discovery. Do not substitute a different host, port or path. Configure each personal saved OAuth connection with its own `accountOwner` member and give that member access to the relevant profile and saved grant. An unset owner means the local operator.

The proxy must forward the sign-in page, callback and completion routes. In a workspace first sign into Link in the browser that will complete the provider dialog. Only the explicit confirmation starts PKCE. The callback requires the same browser and valid account binding. A ten-minute handoff survives a normal restart. Cancellation, replacing a connection or removing privileges invalidates it. After additional scope approval, check status and decide whether it is safe to retry. No business operation is automatically replayed.

A capable modern client receives an input-required URL. With legacy native elicitation Link uses the client's declared URL support. Other clients get a link and status. Opening or accepting a link does not establish a grant. Keep the exchange, PKCE verifier, cookies and returned codes out of chat, diagnostics and proxy logs.

## Read a scoped skill catalog

A device uses its normal bearer for the following routes. A legacy profile client supplies its profile bearer and the matching `X-Link-Profile` header. Its administrator must opt into standalone skills with `mlink profiles edit NAME --allow-skill standalone/guide`. Multiple keys can be comma-separated. Grant a specific workspace member access with `mlink policy set member:alex skill standalone/guide --effect allow`. An explicit profile skill allowlist also caps member access. No grant is inferred from legacy app access.

- GET `/v1/skills/manifest` supplies visible file paths, byte lengths and digests. Keep the scope and digest with every complete inventory. Use `limit` up to 100 and follow `next` as `cursor`. Discard incomplete inventories on any error or 409. A first page alone cannot prove deletion.
- Send the quoted ETag in `If-None-Match` for a bodyless 304. Use `after` with the current digest and `waitMs` up to 20,000 for bounded waiting. Send `X-Link-Skills-Revision` on a compatible MCP request to receive a current or stale response hint.
- POST `/v1/skills/diff` with scope, digest and a complete `known` key-to-revision object. If `fullRefresh` is true, restart listing from the beginning. No history is inferred from a digest alone.
- GET `/v1/skills/content` with the encoded key and revision to obtain a pinned bundle, or include `file` for one raw file. A 409 means re-list and verify again. The existing `/v1/skills` app reader remains available to the local operator.

## Read without installing

Code mode and per-app mode support the Link `skills` tool. Use `query`, `cursor` and `limit` to list. Use `key` to resolve name collisions and `file` for a single nested file. The existing app and name form returns the original app content, including legacy aliases. A qualified key returns a versioned directory with a SKILL.md header. Supply `revision` to detect a stale copy. Binary files use a base64 blob.

For clients using the [beta MCP Skills extension](https://skills.extensions.modelcontextprotocol.io/specification/beta/skills), Link declares `io.modelcontextprotocol/skills` in modern discovery. The 2025-11-25 handshake enables it when the client requests the extension. `skills/list` and `skills/get` return metadata and a per-file manifest, and `resources/read` fetches one authorized file. The optional directory-read method is not advertised. These methods are independent of the tool listing mode, including direct mode. Existing UI resources keep their own namespace.

Use the exact URI from the manifest. Verify every file against its digest and size before use, refresh stale manifests and never execute a script because a skill describes it. Reads do not install a directory. Bulk transfer and updates are separate opt-in operations.

## Sync selected skills to a coding agent

Use a paired device. Choose a directory the client discovers and review the plan before installing anything. Running `mlink mcp` by itself never installs skills.

```sh
mlink --remote work skills sync --dir "$HOME/.agents/skills" --source standalone --dry-run
mlink --remote work skills sync --dir "$HOME/.agents/skills" --source standalone
mlink --remote work skills sync --dir "$HOME/.agents/skills" --offline
```

Repeat `--skill standalone/guide` or `--source app/reports` to select more entries. With no selector the explicit sync includes the entire visible catalog. Unselected installations are left in place while authorized. A name collision needs separate roots or an exact qualified selection. Use another root for each device, user, workspace and profile. The server does not receive your local edits.

A plan lists changed files, scripts, dependencies and requested tools. Use `skills pull standalone/guide --revision REVISION --out NEW_DIRECTORY` to inspect a proposed tree. Add `--trust REVISION` to the sync command only after reviewing that exact digest. Trust does not carry to future script or permission changes. Sync never runs downloaded files. Agents can follow instructions in Markdown, so review the publisher and instructions too. Use `--allow-updates` to record a selection, then use the identical selection with `--unattended` to apply routine changes. This sets a local policy and does not start a background job.

Link compares the local baseline even on a cached response. `--force` refreshes the listing and cannot overwrite local work. On a conflict, save your edits separately, compare them with the pinned remote tree and restore the previous baseline or choose a clean directory. A failed download leaves the installation intact. Rerun normal sync after an interrupted activation. Only one process may write per destination.

The private sibling directory named `.link-sync-…` contains the ownership records and recovery journal. A confirmed loss of access, a deleted skill or an explicit device rejection moves managed copies, including edits, outside discovery. The returned `quarantine` path lets you recover local work. Keep this directory private. A network failure leaves the last copy in place. Offline status reports the last verification time and cannot detect remote revocation or erase copies elsewhere.

## Stay current after sleep

Use a named gateway and review a selection before enabling automatic updates. All clients sharing one directory must use its recorded owner and selection.

```sh
mlink --remote work skills sync --dir "$HOME/.agents/skills" --source standalone --dry-run
mlink --remote work skills sync --dir "$HOME/.agents/skills" --source standalone --allow-updates
mlink --remote work skills watch --dir "$HOME/.agents/skills"
```

The foreground watcher prints one JSON record for each reconciliation, including the last successful verification, source, conflicts, pending review, bytes and transfer count. It coalesces notifications, periodically rechecks the conditional manifest and backs off on connection failures. A sleeping laptop reconciles against the latest authorized snapshot on reconnect. Use `--poll-only --interval-ms 300000` for a five-minute conditional check without a live stream. Stop foreground watch with Ctrl-C.

A persistent agent can instead use `mlink --remote work mcp --sync-skills DIRECTORY`. The bridges elect one active watcher for that directory. A peer takes over after the leader exits. Add `--sync-on-request` to let an idle server sleep. This mode opens no subscription, sends a validator on each ordinary request and finishes a needed check before returning the result. For on-demand reads, omit both flags. No skill directory is created in that mode.

Link rereads the authorized manifest before activating unattended downloads. It never installs a revision from a notification. Preserved edits and changed scripts still need manual review. Run `skills sync --offline --dir DIRECTORY` against the same remote for the last verified state. A new file is available to local readers after activation. Some agents cache their skill list until a new session or reload. Link cannot force a client to discard its own cached instructions. MCP reads query the current authorized version.

For a stateless client, call the `skills` tool with `{"action":"status"}` to get the scoped digest and known revisions. Pass the previous result under `baseline` to `{"action":"diff"}` for additions, updates and removals. An invalid baseline or changed identity requires a full refresh. On any compatible MCP request put the previous digest under `params._meta["io.github.novnski.link/skills"].digest` to request a compact stale notice in the corresponding result metadata. A client supplying its full previous status can receive a bounded diff. The HTTP alternative uses `X-Link-Skills-Revision` and returns the current validator and `X-Link-Skills-Status`. Unnegotiated requests carry no skill catalog hint.

## Private packages and Git imports

Use the [package workflow](packages.md) to publish a reviewed script and skills to a specific audience, pin a release, obtain individual account consent or propose an immutable Git skill tree.

## Remote skill authoring

Use `mlink skills push ./guide --create` to create a new standalone skill. Use `mlink skills pull guide --out ./copy/guide --revision "$digest"` to verify and extract into a new destination. An existing directory is never overwritten. Inspect drift with `mlink skills status ./guide` or `mlink skills diff ./guide`, then send a replacement with `mlink skills push ./guide --if-match "$etag"`. The revision pins the bytes, while the ETag protects a specific publication, including a rollback or tombstone.

The private owner API and authenticated publishers use POST /v1/skills/publish. A create requires If-None-Match with a single star. A replacement, rollback or delete requires a quoted If-Match value. A stale condition returns 412 and missing preconditions return 428. Resolve conflicts by fetching history and resubmitting an explicitly reviewed change. GET /v1/skills/history with a name returns scoped version metadata.

In a shared workspace a delegated publisher with the admin publish grant can propose a change. The code-mode `link_skill_proposal` tool always stages a browser review. Inspect changed bytes, scripts, tool suggestions and potential audiences. The current version, content and audience must still match on approval. Built-ins and app-owned skills remain separate. Protected files and key material are rejected on import. Check for other secrets in custom content before publishing.

## Standalone skills

Start with a folder named after the skill. It must contain a UTF-8 SKILL.md with [Agent Skills frontmatter](https://agentskills.io/specification) and instructions. Publish from the local owner account. The registry is private. Named profiles cannot use its administration route. Existing `mlink skills --app example --name guide` and `mlink skills --name execute` keep their meanings.

```sh
mlink skills import ./sample-guide
mlink skills search guide
mlink skills show sample-guide
mlink skills history sample-guide
mlink skills import ./sample-guide --if-match "$previous_etag"
mlink skills rollback sample-guide 1 --if-match "$current_etag"
mlink skills delete sample-guide --if-match "$rollback_etag"
```

Use the last observed `etag` for each update. An identical upload is a no-op. A revision identifies the bytes, while an ETag also includes the publication number. A rollback publishes another version. Deletion hides a skill from the active catalog. History and all file data are retained indefinitely for owner recovery, including after a deletion. Review content for credentials before publishing. A rollback does not undo an external action.

Imports read a directory, never an archive or installer. They accept up to 512 regular files, 2 MiB each and 10 MiB total. The header is limited to 16 KiB. Instructions and any allowed-tools value are inert metadata. Avoid links, platform-reserved names and ambiguous case or Unicode variants. File names use NFC UTF-8, slash separators and a portable case and compatibility collision check. Tree revisions hash the bytes of `link/skill/v1` and a NUL, followed in ascending UTF-8 path order by each path's four-byte big-endian byte length, normalized path bytes and raw SHA-256 file digest. Single-file digests cover unmodified bytes, including line endings. A digest checks consistency and confers no trust.

## Back up and recover an installation

Use the local CLI on the gateway host. Store the independent, randomly generated backup key and the original vault recovery key separately from the archive. A restored installation needs both. Use private directories on local storage with working cross-process file locks. Use absolute paths for unattended operation.

```sh
umask 077
mlink backup keygen --key-file /private/link-backup.key
mlink backup create /backups/link-001.mlb --key-file /private/link-backup.key
mlink backup inspect /backups/link-001.mlb --key-file /private/link-backup.key
mlink backup verify /backups/link-001.mlb --key-file /private/link-backup.key --vault-key-file /recovery/keys.json
```

Inspect authenticates the encrypted inventory. Verify reads every authenticated block, checks each digest and SQLite database, checks active script deployments and decrypts the saved accounts and connectors in private scratch storage. Always verify a completed backup. The version 1 archive supports up to 8,192 files and 64 GiB of input. Allow space for a temporary unencrypted database snapshot in the protected output directory. After a power loss, check for private `.link-recovery-*` directories and handle them like the original data.

Ordinary backup waits up to 15 seconds for active operations to finish. Close long-running standalone clients and answer outstanding prompts if it reports a busy profile. New requests can receive 503 while Link holds the exclusive snapshot lock. Link fences database writers and uses the [SQLite backup API](https://www.sqlite.org/backup.html) for the main database and every app, account and collection database. Stop independent database editors and configuration writers. The supported settings in `profile.json` are included. Supply environment settings, TLS, owner credentials, private client pairings and native executable dependencies independently. Service registrations, process IDs and machine-local client credentials are excluded. Writes after the snapshot boundary need a newer backup.

### Key recovery

- For file storage, protect the original `keys.json` with mode 0600 and pass its path through `--vault-key-file`. Recovery writes a private copy into the staged profile.
- For native storage, stop the source service. Use `mlink keys export-to-file`, protect a recovery copy and run `mlink keys migrate-to-keychain` before restarting. Restore with that recovery copy. At the final destination path run `mlink --data-dir NEW --key-storage file keys migrate-to-keychain` and verify `mlink --data-dir NEW --key-storage os keys status` before activation. A native key belongs to the canonical profile path.
- For an environment key, inject the same `LINK_ENCRYPTION_KEY` for backup, verification, recovery, activation and service startup. Omit `--vault-key-file`. No vault key file is created. A missing or wrong key prevents startup after recovery.

### Planned move and rollback

Stop the original service and disable automatic restarts for the move. Keep the existing directory. Choose a nonexistent destination on the new host. Use one target per handoff and transfer the archive and keys through separate protected channels.

```sh
mlink --data-dir OLD backup create /backups/move.mlb --key-file /private/link-backup.key --handoff
mlink backup restore /backups/move.mlb --key-file /private/link-backup.key --vault-key-file /recovery/keys.json --to NEW
mlink --data-dir NEW backup status
mlink --data-dir NEW backup activate --confirm BACKUP_ID
```

The source is fenced before a handoff archive is published. The destination cannot serve until activated. Activation is a separate operator decision. Keep a single authoritative archive and control physical access to the hosts. File locks cannot enforce exclusivity across independently cloned storage. During an interruption use `backup status` on each host. Preserve both directories. Finish a staged activation or retire the target to return to the source. Never delete a fence to start a second writer.

For rollback, stop the destination before retiring it. Transfer the authenticated receipt back to the source. A retired target stays fenced. New writes made on the destination are absent from the previous installation. Reconcile external effects and data before resuming. For a lossless reverse move, perform a fresh handoff of the current data to a new directory.

```sh
mlink --data-dir NEW backup retire /private/return.receipt --key-file /private/link-backup.key
mlink --data-dir OLD backup rollback /private/return.receipt --key-file /private/link-backup.key
```

### Disaster recovery

Restore an ordinary archive using the same restore command. Fence the old machine and storage independently before using `backup activate --confirm BACKUP_ID --source-offline`. Downtime lasts through restore, review, activation and re-enrollment. Data since the last successful snapshot may be lost. Restored device credentials, profile bearer tokens, pending decisions, browser and OAuth handoffs, invitations, grants and catalog cursors are invalid. Schedules stay disabled. Issue a fresh private control secret, review memberships, account links and rules against changes since the backup, rotate profile tokens, pair only approved devices and check provider access. Reauthorize expired or rotated provider grants. Rebind service identities and reconcile past writes before enabling scheduled work.

## Upgrade the CLI

Link's executable changed from `link` to `mlink`. The application, profile path, keychain identity, login job label and MCP server name are unchanged. Use the same profile and port throughout. Stop the service and back up the complete private profile before upgrading. If you still use the old binary, invoke it by its known absolute path to avoid the system `link` command.

1. Install `mlink` in a persistent location. Check `mlink --version`. Use a global npm install, Homebrew or the standalone binary for saved commands. An npx cache can be cleared.
2. For an existing macOS login job that points at the old executable, use `mlink service uninstall`, then `mlink service install --port 4312` with your original port. This preserves the profile. Otherwise restart your regular service with `mlink service start --port 4312`.
3. Check `mlink service status` and `mlink connections`. Preview changes with `mlink connect --client cursor --dry-run`, substituting your original clients and profile flags. Repeat without `--dry-run` to back up and verify the configuration. For custom client entries, update only the executable path and keep the existing arguments.

New Homebrew registrations use the stable `opt/link/bin/mlink` path after checking that it resolves to the running binary. Future upgrades within the same package manager normally need only a service restart. On Windows, stop the service before replacing the running executable.

## Migrate a single-user profile

Back up the source, stop changes to it and use an empty destination. The importer reads the source database, file-backed credentials and server-control token. It supports saved MCP connections and tools, their policies and supported public-client OAuth grants. It does not transfer account history or provision new providers. Other source schemas and confidential OAuth clients may require separate setup.

```sh
export LINK_DATA_DIR="$HOME/.link-import"
mlink import-executor --from /path/to/source --dry-run
mlink import-executor --from /path/to/source
mlink service start --port 4312
mlink connections
mlink auth status
```

The dry run may initialize an empty Link database and local vault key. It does not commit imported connections or the source bearer. Compare the resulting tool inventory with your source before redirecting any client. To preserve the old endpoint, stop the original service and use its port. OAuth callback ports must match the registered redirect. Avoid running two profiles that renew the same grant.

For recovery, stop Link first. Preserve the whole private profile, including the database, key material and any SQLite sidecar files. Restore the previous service and its client URL. A rotated refresh token can invalidate an older backup, in which case sign in again. Never attach a backup to an issue.

## Inspect and refresh

```sh
mlink auth status demo --json
mlink auth refresh demo --silent
mlink auth refresh demo --browser --wait
mlink auth cancel demo
mlink refresh demo
```

These are separate examples. Replace `demo` with a unique integration slug or full saved address. A plain `auth refresh` tries silent renewal when possible, then interactive sign-in if the provider supports it. `--silent` never opens a browser. `--browser` explicitly requests sign-in on the gateway machine. `--wait` follows the attempt until it ends. `mlink refresh` fetches tool definitions.

The last successful renewal belongs to the connection. A failed or cancelled attempt leaves it unchanged. A helper that can only verify an existing login records verification separately, so a check cannot falsely claim a token was renewed. An unavailable renewal method means the gateway has no supported way to replace that credential.

The optional `--helpers` import argument points to a private JSON map keyed by exact saved address. Each value must provide an absolute `program`, with optional `args`, `env`, `verifiedOnly` and `terminal`. Configure only trusted local programs. These run with the gateway user's privileges. Store sensitive inputs in a protected file. A terminal helper opens Terminal on macOS. On other Unix hosts `LINK_TERMINAL` can name an absolute launcher that accepts a script path. No caller can supply a helper program through the renewal tool.

## Change saved tool access

```sh
mlink access tools.demo.user.default
mlink access tools.demo.user.default ask
mlink access tools.demo.user.default.read approve
mlink access tools.demo.user.default.write block
mlink access tools.demo.user.default.read inherit
```

Use exact addresses from `mlink connections` and `mlink search`. An explicit tool rule takes precedence over a connection default. Choosing `inherit` removes the selected override and restores the next rule, ultimately falling back to the imported or discovered policy. A connection default affects future tools too. Changes are checked at execution time. Terminal and desktop editors reject stale writes and can reload the latest rule.

## Connector approvals and policy order

In `model` mode, OpenAPI GET and HEAD operations and generated GraphQL queries run without a prompt by default. MCP tools need a read-only hint and no destructive hint. Other operations, including raw GraphQL documents, request approval. In `automatic` mode Link skips approval prompts. An effective block still stops the call. Input requests still need a response.

Imported rules apply in ascending position order, with the rule ID breaking ties. The last matching ask or approve wins. Any matching block or deny wins within the imported rules. The first time Link opens an older profile, it reads the position from each stored policy and recomputes inherited choices in a transaction. Explicit local overrides are preserved. To undo an upgrade, stop the service and restore the complete pre-upgrade profile as described in the recovery instructions above.

## Outbound destinations

Link checks the resolved addresses of app fetches and connector requests and pins the validated addresses. For intentional loopback or private services, set `LINK_ALLOW_PRIVATE_HOSTS=127.0.0.1,internal.example` in the gateway environment before launch. Use only hosts you trust. Account host rules still apply. The local CLI control channel is separate.

## Authenticated OpenAPI and GraphQL calls

OpenAPI imports send the configured default headers with both the spec request and subsequent API calls. Spec downloads accept HTTPS and loopback HTTP, reject redirects and stop at 16 MiB. If an authenticated spec names a different API origin, choose the destination explicitly with `--base-url` or `baseUrl`. Keep credentials out of shell history. Link seals native connector settings under each app identity. Before upgrading, stop Link and back up the whole profile. The first open migrates existing settings in one transaction. Restore the matching key and database together if decryption fails. Old backups may still contain plaintext.

Linked tokens use `Authorization` with a `Bearer ` prefix by default. Choose a different name with `--auth-header X-API-Key` and optionally set `--auth-prefix 'Key '`. A custom header defaults to an empty prefix. The HTTP and built-in imports accept `authHeader` and `authPrefix`. Include the target host in the linked account's allowed hosts. A provider can narrow that list. Script apps receive opaque handles even for nested credentials and fields marked raw by an app.

Generated GraphQL operations use the argument types from introspection. Pass a selection such as `{ id details { name } }` in the `selection` field. For aliases, arguments inside a selection, fragments or directives, use the app's `graphql` tool with an explicit document and variables.

## Agent workflow

Discover `coreTools.connections.authStatus`, `coreTools.connections.refreshToken`, `coreTools.connections.cancelRefresh` or `coreTools.connections.refresh` through `search` and inspect the exact path with `describe`. Pass the saved address. Token renewal accepts `mode` values `silent`, `auto` and `browser`. Obtain user permission before opening a provider's interactive flow. Follow up with status to confirm success. Never ask a user to send the code or token to chat.

## Privacy and scope

The gateway has no product analytics or account sign-up. `LINK_ACTIVITY=off` disables local call history. When enabled, local history retains up to 5,000 calls. Each entry includes timing, outcome, up to 24 argument names and types, and a standardized failure summary. Argument values, raw exception messages and result bodies are omitted. The gateway still stores the configuration, keys, app data and renewal records needed for operation. Downstream programs have their own privacy and network behavior.

Use only trusted local apps and connectors. The saved-connection vault and controls apply to saved profiles. Native app-import paths have separate limitations tracked in [the issue list](https://github.com/novnski/link/issues). Keep sensitive configuration out of app source, CLI arguments, logs and screenshots.

## Pending requests and output limits

Direct approvals and input requests are sealed in the profile database for 15 minutes. Each decision can be claimed once. A deployment change invalidates the request. A restart ends paused JavaScript programs and reports `ended` on resume. Link runs up to 16 code-mode workers separately from the blocking pool.

Direct calls replay the handler using the ordered answers to earlier `ctx.elicit` prompts. Make work before each prompt idempotent and place irreversible changes after the last answer. Handle `decline` and `cancel` explicitly. Declining approval aborts the operation.

`LINK_MCP_MAX_RESULT_BYTES` controls the text and structured result budget for MCP call, execute and resume. The default is 65,536 bytes. Zero disables compaction. Intermediate JavaScript results and binary media blocks retain their contents. For large responses use execute to return only the rows or fields you need.

For OAuth providers with separate HTTPS origins, set `LINK_OAUTH_ENDPOINTS` to a JSON object mapping each exact issuer to its permitted endpoint URLs, for example `{"https://login.example.org":["https://api.example.org/token"]}`. Only add endpoints verified with the provider. Loopback HTTP remains restricted to the issuer origin.

## Import checks and catalog recovery

Run `mlink import-executor --from /path/to/export --dry-run` offline. Review compatibility counts and row diagnostics first. Use a new destination for address collisions. If interrupted, leave the source alone, stop Link, preserve the entire destination including sidecars, and repeat the dry run. A committed import reports a collision on retry. An uncommitted transaction rolls back and a matching control token may already exist. Never combine a database and key from different snapshots. Rotated remote tokens can require a fresh sign-in after restoring an older snapshot.

Native and saved tools appear in the shared connection catalog. Rows advertise their capabilities. The native catalog retains encrypted metadata across restarts. Refresh a native app by slug to update discovery. Failed discovery preserves its last usable catalog. Saved tool aliases are reserved across refreshes, and grants on deleted tools are removed.

## Create a saved connection

Use a private JSON file owned by the current user with mode 0600. For a remote public MCP server, use a file such as `{"label":"Example","transport":"http","endpoint":"https://api.example.org/mcp"}`. Supply secrets only inside this protected file. Optional `values` map keys are referenced by `placements` entries with `carrier`, `name`, `variable` and optional `prefix`.

```sh
mlink connection add demo --file /private/path/connection.json
mlink refresh demo
mlink connection edit demo --file /private/path/replacement.json
mlink connection remove demo
mlink connection remove demo --confirm tools.demo.user.default
```

Editing replaces the definition and clears the previous catalog and access overrides. Rediscover tools after an edit. The first remove command previews the affected address and tool count. The second confirms it. The authenticated control endpoint is `POST /api/gateway/manage` with `action`, `slug`, `config` or `confirm`.

For a registered OAuth public client, add an `oauth` object with `issuer`, `authorize`, `token`, `client`, `resource`, `redirect` and optional `scope`. Set `resource` to the exact MCP endpoint and register the gateway's loopback `/api/oauth/callback` URL. Use `mlink auth refresh demo --browser` for initial authorization. No grant is stored until the callback and token exchange succeed. After authorization use `mlink auth refresh demo --silent` when a refresh token was issued.

## Scoped stdio providers

A personal, loopback-only gateway can retain two recently used stdio children for up to ten seconds after a call. A third evicts the least recently used idle child. This reduces process launches when a task alternates between two providers. See the [measurements and memory tradeoff](benchmarks/README.md). Shared gateways require a [reviewed container companion](../deploy/providers/README.md) for command providers and keep the tighter isolation rules.

Use `--allow-read /absolute/project`, `--allow-write /absolute/output` and `--no-network` with `apps import-mcp`. For saved connections use `processScope` with `allowedReadPaths`, `allowedWritePaths` and `allowNetwork`. Include required runtime directories for interpreters outside system paths. The profile cannot overlap a granted directory. Existing definitions without a scope remain unscoped. An explicit `--unscoped` or `{"mode":"off"}` disables isolation.

macOS uses sandbox-exec. Linux requires Bubblewrap at `/usr/bin/bwrap`. A requested scope fails closed if the platform cannot apply it. The isolated provider test is `python3 tests/stdio_e2e.py target/release/mlink target/stdio.json`. It measures 300 calls across six clients, checks process reuse and waits for idle exit.

## Select the MCP tool list

The default `codemode` exposes six core tools. Use `mlink mcp --tool-mode per-app` for one router per app or saved connection. Pass `tool` and `input` to a router. Use `mlink mcp --tool-mode direct` for individual operations with their input schemas, plus `resume`. The HTTP equivalents use `/mcp?tool_mode=per-app` or `/mcp?tool_mode=direct`. Every mode uses the same approval and access checks.

For a persistent default, place `{"tool_mode":"direct","direct_max_tools":150,"max_result_bytes":65536}` in the profile's `profile.json`. Restart the gateway. Environment overrides are `LINK_TOOL_MODE`, `LINK_DIRECT_MAX_TOOLS` and `LINK_MCP_MAX_RESULT_BYTES`. A capped list includes a truncation notice. Unlisted names are rejected.

## Restrict where credentials can be sent

Declare placements on a provider's authentication method when a credential belongs to a specific header or query key.

```js
const key = secrets({
  fields: object({ token: string(), apiKey: string() }),
  placements: [
    bearer("token"),
    header("X-API-Key", "apiKey"),
    query("api_key", "apiKey"),
  ],
});
```

Use `bearer(fields.token)` in the Authorization header. Use the field handle itself in a custom header or query parameter. For Basic authentication declare `basic("username", "password")` and send `basic(fields.username, fields.password)`. To encode a single custom field declare `header("X-Encoded", base64("apiKey"))` and use `base64(fields.apiKey)` at the call site. Rust resolves values and performs encoding after checking the host and exact placement. Header names ignore case. Query keys are case sensitive.

Placement-bound handles expire after 60 seconds within the invocation. Link refuses path, body, TRACE and undeclared placements. Older methods without declarations retain host-only handles. Never put credential values in app source.

## Search index

Discovery indexes public tool metadata in SQLite FTS5 using weighted BM25 ranking. The last query term supports prefix search. Exact paths and tool names receive priority. The index stores top-level input names and descriptions, excluding full schemas, call inputs and query history. Deployment, rollback, import, refresh and removal update the corresponding entries.

## Client access and profile keys

Use the [client setup and compatibility matrix](clients.md) for named gateways, guided setup, shared skill discovery and version-specific verification.

Use `mlink profiles create coding --allow github,linear --read-only` to create a restricted `/mcp/coding` endpoint. Store its bearer immediately. Link retains a hash. Use `profiles edit`, `list`, `rotate-token` and `delete` to manage access. A member may be an app slug, a full saved connection address or `*`. Named profiles omit administrative builtins. Use `mlink mcp --profile coding` for local stdio.

Inspect `mlink clients`, then preview `mlink connect --client cursor,codex --profile coding --dry-run`. Omit the dry-run flag to back up each file and verify initialization. Use `mlink disconnect cursor codex` to remove the Link entries. The default transport is stdio. Codex HTTP setup uses `LINK_SERVER_TOKEN` from the client environment.

New interactive profiles use native key storage on macOS and Windows. Linux uses the Secret Service via secret-tool when available. Headless and CI profiles can choose `LINK_KEY_STORAGE=file`. Existing key files continue to work. Stop Link and back up your entire private profile before migrating. Check `mlink keys status`, then run `mlink keys migrate-to-keychain` or `mlink keys export-to-file`. The keychain entry is specific to the canonical profile path. Export before moving it. An explicit `LINK_ENCRYPTION_KEY` takes precedence.

## Review, activity and permissions

Use the desktop workspace (⌘J) or `mlink approvals list` to review requests. Saved tool descriptions and schemas are compared with their previous approved versions. Inspect the differences with `mlink access <path>`, Enter in the TUI, or Tool changes in the workspace. A changed operation pauses before execution. Blocked operations stay blocked.

The authenticated `/v1/diagnostics` endpoint reports discovery times and recent activity metadata without payloads. It does not probe providers. Set `LINK_ACTIVITY=off` to disable recording and omit prior activity from diagnostics.

## Browser review

Use `tools.link.accounts.createConnectLink` with the app slug, requirement, scope and method. Give the resulting local link to the account owner. Only the browser submits credentials. For interactive decisions use `/mcp?elicitation_mode=browser`. Open the returned approval URL, review the redacted input and choose an action. A subsequent MCP resume with just the request ID collects the result once. Links expire after ten minutes, use the configured public origin when enabled, and become unusable after a single decision.

Initialized workspaces require an authenticated browser on HTTPS. Obtain a private one-time code with `mlink browser-login` from the operator console or an authorized device. Open the returned /session page and submit the code within two minutes. Never put a code in a URL or an agent message. A secure host-only cookie lasts 15 minutes. To review a colleague's request, grant the reviewer `admin review` and have them sign in independently. A requester cannot review their own action through a member session. Account setup for the operator uses the operator session.

GET previews are inert. A POST must come from the same origin with a matching form nonce. Direct actions and one-time results are sealed in SQLite across normal restarts. A lost code-mode stack ends the request. Check the external outcome before starting over. An expired request, changed deployment, removed grant or superseded device needs a fresh review. To invalidate outstanding browser access, revoke the device or rotate the operator credential. Keep browser paths, codes, cookies and form bodies out of proxy logs.

## Native prompts and remembered approvals

Use `mlink approvals decide ID accept --scope session` for a timed grant or choose `once` or `always`. Review expiry with `mlink approvals grants`, clear timed grants with `mlink approvals grants clear` or revoke all remembered choices with `clear-all`. Session length defaults to one hour and can be set with `LINK_APPROVAL_SESSION_SECONDS`. TUI shortcuts on Approvals are a, s, w and c. MCP resume never creates a remembered grant.

For interactive clients, use `mlink mcp --elicitation-mode native` or `/mcp?elicitation_mode=native`. Advertise elicitation at initialization. HTTP clients must send the returned session ID, accept event streams and POST responses to server form requests on that session. The original call completes on the open stream.

## Protocol negotiation

An `initialize` handshake selects the legacy lifecycle. Even if an older Link client asks for 2026-07-28 during initialization, it receives 2025-11-25. Use the [2026 Streamable HTTP protocol](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) for stateless requests. Send the protocol version and client capabilities in each request's metadata, with matching HTTP routing headers. Client information is validated when supplied. Use `server/discover` for supported versions. The historical unversioned discovery call remains available to existing Link clients.

Modern listings and reads use private cache scope and immediate revalidation. A supported interaction returns [an input-required result](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr). Reply to the original operation with a new JSON-RPC ID, matching inputs and unchanged request state. Each state is short-lived, single-use and bound to the request and active scope. Link-specific clients can continue to use the explicit resume tool. A workspace action that requires an independent human decision cannot be self-approved by answering a form.

Saved HTTP providers are probed with modern discovery. For compatibility with processes requiring a handshake, saved stdio and native imports try legacy initialization first and handle a protocol rejection during negotiation. A terminated child is a startup failure. Link does not negotiate by replaying a business call.

## Use permitted upstream content

Link reads capabilities during MCP discovery. It forwards [prompt listings and retrieval](https://modelcontextprotocol.io/specification/2026-07-28/server/prompts), [resource and template listings and reads](https://modelcontextprotocol.io/specification/2026-07-28/server/resources), and the advertised MCP Skills extension. The bridge supports `prompts/list`, `prompts/get`, `resources/list`, `resources/templates/list`, `resources/read`, `skills/list` and `skills/get`. Both session-based 2025-11-25 and stateless 2026-07-28 providers use the same outward naming scheme. Existing tool-associated UI resources retain their separate `ui://` handling.

A member needs an applicable app or connection grant, their provider account where required, and an explicit content source grant. For a saved connection use `mlink policy set group:support source upstream/docs.user.default --effect allow`. For an imported app the target is `upstream/docs`. Include the same qualified source in a restricted profile's skill allowlist. Avoid blanket grants. Treat all returned text, including instructions and prompt messages, as untrusted data. Reading content never grants execution rights.

Use the names and URIs from the current listing. The upstream metadata records the source and validator. Opaque identifiers isolate accounts and connections with identical URLs. A stale cursor, changed binding or missing manifest entry requires a fresh listing. Partial listings identify unavailable authorized providers in `_meta["link/unavailable"]`. Follow `nextCursor`. Templates support a single simple variable with a bounded literal value. File reads return one listed item at a time. Skill attachments are verified against their declared size and SHA-256 digest. Responses larger than 4 MiB are refused. Discovery fetches metadata only. While subscribed, Link rechecks eligible provider metadata periodically to detect changes even when the provider offers no event channel.

Forwarded skills never enter the installation manifest directly. An authorized publisher can call `link_skill_proposal` with `action` set to `import-upstream`, the exact skill URI, the original name and the expected standalone ETag or `*` for creation. This explicit operation fetches and verifies the files. A separate reviewer sees the source, revision and intended publication. A changed manifest, revoked requester or stale destination requires a new proposal. Installed copies still follow the client's independent sync and trust policy.

## Subscribe to catalog changes

Use the [modern subscription protocol](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions) on a long-lived POST to the selected MCP endpoint with event-stream support, or over stdio. Request `toolsListChanged`, `resourcesListChanged` or `resourceSubscriptions` in the notification filter. The first notification acknowledges the accepted subset. Use its subscription ID to correlate interleaved messages. Link accepts up to 64 visible skill-file URIs and reports changed file contents separately from changes to the list. A fixed code-mode listing stays quiet when an operation behind it changes. Read the current catalog to refresh discovery.

Cancel by closing the POST stream or sending `notifications/cancelled` on stdio. Reconnect by resubscribing and reading current state. Modern clients must not use GET streams or replay IDs. Older HTTP clients can initialize a session, open one GET event stream for that same endpoint and credential, subscribe or unsubscribe to specific resources by POST and finish with DELETE. Legacy sessions expire after an hour. Link keeps no replay history. Plain legacy requests still work without a companion stream.

Changes are coalesced into a bounded diff per reader. A policy change, device removal or profile rotation ends the affected stream. Sign in again as necessary and reconcile the visible catalog. The private control endpoint `GET /api/gateway/subscriptions` reports aggregate stream counts and queue high-water marks.

## Extended MCP requests

Use `server/discover` to inspect supported versions. HTTP routing headers must agree with the JSON-RPC method and tool name. A `task` object in tools/call params starts a pollable call or execute job. Use `tasks/get`, `tasks/result` and `tasks/cancel` with the returned taskId. Jobs belong to the originating profile and expire after ten minutes. Cancellation cannot undo a write already delivered to a provider.

Upstream MCP Apps resources use namespaced ui:// addresses. Link forwards their HTML to the client and excludes app-only operations from model discovery.

## Provider-specific OAuth options

Keep OAuth configuration in an owner-only connection file. Set `metadataUrl` to issuer metadata, `clientMetadataUrl` to the public CIMD document, and `resource` to the MCP endpoint. A configured `client` takes precedence. Without one, Link uses advertised client metadata support or an advertised registration endpoint. Confidential clients also set `clientSecret` and `tokenEndpointAuthMethod` to `client_secret_basic` or `client_secret_post`. These options live in the encrypted connection definition.

Set `scopeSeparator`, `tokenRequestFormat` (form or json), `tokenResponsePath` (such as nested.access_token) and `revocationEndpoint` only as needed. Removal attempts revocation. On an insufficient-scope challenge, review the additional permission and start browser sign-in again. Link merges the requested scopes and leaves the retry to you.

To bind a script, set `scriptApp` and `requirement` on the saved connection. The script provider's OAuth endpoints and allowed host must match the grant. Start sign-in through the saved connection in Link, `mlink auth refresh NAME --browser`, or the app's one-time connection page. The script receives an opaque access-token handle and never receives a refresh token.
