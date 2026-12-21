# Organization sign-in and offboarding

Use this optional integration for a team with a trusted [OpenID Connect](https://openid.net/specs/openid-connect-core-1_0.html) directory. An organization login establishes a browser session for an invited member. A paired device or a separate [OAuth authorization](README.md) still determines how an agent connects. Local-only installations require no directory, SDK runtime or extra process.

## Configure one issuer

1. Set up the public HTTPS origin and workspace first. Keep the private operator credential available independently of directory login. Register `https://link.example.org/sso/callback` with your issuer, substituting your exact origin. Use the authorization code flow, a confidential client with HTTP Basic client authentication, PKCE S256 and RS256 ID tokens. Request the `openid` and `groups` scopes. The issuer must return a string array named `groups` in the signed ID token.
2. Create a Link profile and workspace groups, then grant each group the required tools and skills. Group mapping never assigns the workspace owner, administrator or service role. Do not include an administrative group for ordinary directory members.
3. Set `LINK_DIRECTORY_FILE` to an owner-only JSON file with mode 0600, outside your checkout. Use an independent random client secret at least 24 characters long. Use an optional `caFile` only for a private certificate authority. Restart the gateway after configuration changes.

```json
{
  "issuer": "https://id.example.org",
  "clientId": "link-directory",
  "secret": "REPLACE_WITH_DIRECTORY_CLIENT_SECRET",
  "groupMap": {"support-staff": "support", "engineers": "engineering"},
  "maxAgeSeconds": 300
}
```

The [Rust OIDC client](https://docs.rs/openidconnect/4.1.0/openidconnect/) rediscovers the issuer and keys at sign-in and callback so signing keys may rotate. Identity is the exact issuer and subject pair. Email is ignored. Link stores a digest of that pair, the local member, pinned profile ID, directory policy revision and verification deadline. A browser-only secure cookie binds the five-minute handoff. Link validates state, nonce, signature, issuer, audience and token times. The operator can always recover as `local` even if discovery fails.

## Invite and reconcile

The private CLI accepts a [SCIM 2.0 User](https://www.rfc-editor.org/rfc/rfc7643) snapshot inside a Link request. This is the input contract for an operator-controlled provisioning adapter. There is no public SCIM listener. Resolve any upstream changes to a complete User snapshot first. Use the immutable OIDC subject as `externalId` and translate your source revision to a strictly increasing positive decimal string per person. The numeric revision orders events, so an old delivery cannot restore access. Extra user attributes, including contact information, are ignored. Keep payloads out of logs.

```json
{
  "action": "invite",
  "member": "alex",
  "profile": "worker",
  "user": {
    "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
    "externalId": "DIRECTORY_SUBJECT_ID",
    "meta": {"version": "1"},
    "active": true,
    "groups": [{"value": "support-staff"}]
  }
}
```

1. Run `mlink directory --file -` with the JSON on standard input. The preview shows the local member, proposed group, profile restrictions, applicable rules and a revision. Check them and resubmit the same request with a top-level `confirm` field containing that revision. The operator can bind only a new member. A second binding to an existing identity, owner or administrator fails.
2. Have the invited person open `/session` and select organization sign-in. Link accepts exactly one mapped group. No match or conflicting mapped groups removes active authority. Unrelated unmapped groups do not grant anything. Once the person signs in, pair an ordinary device for the pinned profile using `mlink workspace invite alex --profile worker`. Deliver the single-use code privately.
3. For an automated change, submit `action` equal to `sync` with the same member, subject and profile and a higher revision. Apply only the exact reviewed preview. An adapter can compare the preview with its preapproved rules before confirming. A confirmed sync pins membership to the supplied group. A later signed login with a conflicting group denies access until the directory and provisioning record agree.
4. For a departure, sync the next version with `active` set to `false`. This removes the group, disables the member and revokes device, browser and pending approval authority. A stale snapshot cannot re-enable a disabled identity. For emergency removal run `mlink workspace disable alex` immediately. Use `mlink workspace revoke-all alex` to disconnect current sessions while preserving eligibility to sign in again.

## Refresh and recovery

Each successful directory sign-in refreshes access for at most `maxAgeSeconds` (2–900 seconds), bounded by the ID token expiration. A provisioning update alone cannot extend it. There is no hidden directory polling. Have the directory adapter deliver group and leave events on change. Otherwise a person must authenticate again before continuing past the bound. Existing calls may have external effects already. Subsequent requests and pending approvals are checked against live permissions. If the directory goes offline, previously verified access can continue until its deadline, then fails closed. The local operator remains available.

Changes to issuer, audience, mapping or maximum age invalidate old verification. Reconcile the affected bindings before using them. A new issuer requires a distinct enrollment. The audit stream uses fixed operations for invitation, verified login, rejected groups, reconciliation and disable. It excludes directory payloads, email and ID tokens.

Install the locked test dependencies with `npm --prefix deploy/identity ci --ignore-scripts`. Run `python3 tests/directory_e2e.py target/debug/mlink target/directory-e2e.json` after a locked build. The test uses two disposable TLS issuers and records group, approval, key rotation, expiry, recovery and offboarding results.
