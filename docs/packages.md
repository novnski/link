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
