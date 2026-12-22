# Private team packages

A package is a reviewed, immutable script app with its instructions and tool schemas. Publishing makes a version visible to its approved audience. Installation selects a version per member. Runtime access still depends on the current profile, app, skill and account grants.

## Publish from a developer directory

Use a clean directory containing an entry point named `index.ts` or `index.js` and its JS or TS sources. Declare skills and their attachment files in the app. The exporter uses the manifest evaluator to derive the published operations, instructions, provider slots and destinations. Version 1 targets Link QuickJS, supports single-user text credential slots and excludes automatic schedules, provider installers and service credentials. Keep live databases, local settings, account data and credentials outside this directory. The exporter rejects private filenames, links, common embedded secret patterns and machine paths. Review the actual source before sharing. A pattern check cannot prove the absence of secrets.

```sh
mlink packages export reports --from ./reports --owner publisher --group support --out ./reports.json
mlink --remote work packages preview --file ./reports.json
mlink --remote work packages publish --file ./reports.json --expected '*'
```

The paired publisher needs the publish grant. The publisher name must match their workspace subject. Never send the returned review URL through an issue or log. A different reviewer signs in, inspects the code, instruction hashes, requested operations, schemas, destinations, account slots, dependencies and audience, then approves or declines. The old and new sources are included for review. Link revalidates the complete declaration and expected current revision within the publishing workflow. Changed state or a reused approval requires a fresh proposal.

Use `--require NAME=REVISION` for each dependency. Dependencies are exact immutable revisions. Publish required versions first. Install dependencies for each user before installing the dependent package. A change of audience, a missing pin or withdrawal of a dependency disables the affected chain. There are no install hooks or floating versions.

## Install and update

```sh
mlink --remote work packages list
mlink --remote work packages plan reports
mlink --remote work packages install reports --revision REVISION --accept REVISION --accounts-file -
mlink --remote work packages pin reports --revision REVISION
```

The plan supplies the derived app slug, manifest, active and installed digests and missing requirements. Ask the operator to grant the app and its skill source (`app/APP_SLUG`) only to intended members. For a new release use the new slug shown in its plan. A profile restricted to particular apps or skills must include that release. An existing broad grant does not replace the audience and installation checks.

Enter one object per account slot through a protected input stream. The following placeholder is for a slot called `report` with the declared method `token`. Omit the accounts flag for packages with no slots.

```json
{"report":{"method":"token","fields":{"token":"REPLACE_IN_PRIVATE_INPUT"}}}
```

Each member explicitly accepts the reviewed digest and provides their own fields. Link encrypts them in the workspace vault, binds the new account only to that subject and activates the version in one SQLite transaction. Account values are never part of the portable package. Network calls from the installed script are limited to reviewed provider destinations and remain subject to gateway network restrictions.

A published successor does not change any installation automatically. Use `packages unpin reports --revision OLD`, then `packages plan reports` and `packages update reports --revision NEW --accept NEW --accounts-file -` with renewed consent. A missing dependency, denied grant or failed update leaves the prior working version selected. Use `packages rollback reports --revision OLD --accept OLD` to select a previously installed revision with its still-authorized account. Rollback cannot undo provider actions. Use a reviewed `packages withdraw reports --expected NEW` to remove the package from discovery and execution. Persisted data remains available to the private operator for reconciliation.

## Propose a pinned skill from Git

Fetch a repository using your normal Git workflow. Choose the full commit object ID and a relative skill directory. No checkout, submodule, filter or install command runs during import.

```sh
mlink --remote work skills import-git --repo ./procedures --commit FULL_COMMIT_ID --subdir skills/runbook
```

The CLI reads only regular file blobs from the selected tree. The server applies its standard skill validation and requires independent publication review. The reviewer sees the commit and subdirectory. The published history preserves that supplied provenance. A symbolic branch, tag or link is rejected. To replace a version, pass its current ETag with `--expected`. A Git commit ID pins the proposed content in the local checkout. It does not establish publisher identity or a signed origin.

Packages use Link's `link-package/v1` manifest. Agent clients consume the selected app through MCP and can fetch or synchronize its authorized skill trees as described in the [client matrix](clients.md). They do not install the package manifest as a client-native plugin.

## Turn a reviewed program into one operation

Use `packages draft` for a recurring code-mode investigation. It reads only an explicit, private JSON document or stdin. Link does not mine earlier requests. Remove credentials, actual customer values, captured logs and provider outputs from the source. Replace arguments with named `input` fields. Supply a synthetic input and simulated responses in call order. Here is a short example for an existing app whose read operation uses the `source` account slot and connects to `orders.example.org`.

```json
{
  "operation": {
    "source": "const order=await tools.orders.read({id:input.id}); return {state:order.state}",
    "input": {"id":"string"},
    "output": {"state":"string"},
    "maxBytes": 512,
    "calls": [
      {
        "path":"tools.orders.read",
        "accounts":["source"],
        "destinations":["orders.example.org"],
        "effect":"read"
      }
    ]
  },
  "fixture": {
    "input":{"id":"demo-7"},
    "responses":[{"state":"ready","internal":"discarded"}],
    "expected":{"state":"ready"}
  }
}
```

From a paired publisher profile, run the following. The output file must be new. Treat its source as visible to authorized package users.

```sh
mlink --remote work packages draft summary --group support --file private-input.json --out reviewed.json
mlink --remote work packages preview --file reviewed.json
mlink --remote work packages publish --file reviewed.json --expected '*'
mlink --remote work packages versions summary
```

An independent reviewer sees the exact source, input and output schema, deployment identifiers, allowed dependencies, destinations and effects. A successful dry run records a digest, never the synthetic answers. An unpublished draft is eligible for review for a day. Failed attempts retain a bounded history of digests. The versions command lists failed, draft, expired, published, superseded and withdrawn states as applicable. Use the current package revision instead of `*` for updates. A new write needs a fresh publication review and a separate call-time decision.

Allow the revision's app slug in the profile and grant the member its `SLUG.run` tool or the whole app. An explicit deny on `SLUG.run` takes precedence. Check the plan for missing downstream permissions, then install the exact digest using the usual package commands. Invoke `tools.pkg-summary-REPLACE.run` using the full returned slug via a single MCP call, or bracket notation in code mode. For example, `return await tools["pkg-summary-REPLACE"].run({id:"demo-7"})`. Only declared scalar fields reach the caller. Input and output types are `string`, `number` or `boolean`. Each has at most 32 named fields. Source is limited to 32 KiB, input to 16 KiB, projected output to 32 KiB, and execution to the lower of the gateway budget and 16 ordered calls. Use one direct operation per call. The operation cannot discover arbitrary new tools, call other packages, or widen a script's declared destinations. Saved HTTP providers use the `remote` account requirement with their exact endpoint host. A changed dependency needs a fresh draft. Code-mode pauses use the live process. Durable, restartable work uses a separately declared workflow.

By default, the invoker needs current access to every dependency, including the underlying account bindings. A failure stops execution. Publishing, pinning and rollback never grant new rights.

### Explicit service-backed reads

For a deliberately narrow read projection, the source declaration must opt in with `"serviceBacked": true` before review. The operator then grants a specific installed revision to one member device and one separately authorized service device. Use `mlink binding --file -` on the private gateway with a request like this one.

```json
{"action":"grant-operation","revision":"REVIEWED_DIGEST","device":"MEMBER_DEVICE_ID","serviceDevice":"SERVICE_DEVICE_ID","lifetime":600}
```

The lifetime is in seconds, at most one day and never longer than either device. The service must already have permission for the underlying read-only calls and accounts. Operations requiring writes or interactive elevation are excluded. The member does not obtain the service's credentials or raw tools. Policy changes, revocation and expiry invalidate the grant. To withdraw it immediately, send `{"action":"revoke-operation","revision":"REVIEWED_DIGEST","device":"MEMBER_DEVICE_ID"}` to the same binding command. The workspace audit records issuance, identities, calls and revocation.
