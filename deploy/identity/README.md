# Authorize an OAuth client to use Link

This optional feature lets an OAuth client use a specific Link workspace profile. Link remains the protected MCP resource. The issuer handles authorization, and the workspace checks current access. Provider sign-in and browser sessions stay separate. Your bearer-based CLI, paired devices and local-only gateway need no new component.

## Set up the workspace

Start with a [trusted HTTPS gateway](../compose/README.md) and initialize its workspace once. Run the following as the local operator. Use a dedicated low-privilege member and an existing app. Grant only the required tools and account. The local recovery owner cannot be selected.

```sh
mlink profiles create reader --read-only --allow mail
mlink workspace add sam
mlink policy set member:sam app mail --effect allow
mlink policy set member:sam account saved/tools.mail.user.default --effect allow
mlink workspace oauth-device sam --profile reader
```

Record the device ID for disconnect and the returned credential ID for the mapping. This last command issues no bearer. Use one new binding per client and profile. Its default lifetime is 30 days, with `--lifetime` accepting seconds up to 90 days. Use `mlink workspace revoke DEVICE_ID` to revoke independently. To offboard the member use `mlink workspace disable sam`. An OAuth device cannot be rotated into a laptop token.

## Run the single-operator issuer

Use Node 24 on a Unix server, the pinned [oidc-provider](https://github.com/panva/node-oidc-provider) library and a private service account. This option lets the host operator sign in using a local one-time code. For multiple human accounts, use a directory-backed external issuer as described below. All paths in the configuration should be absolute. Use a dedicated issuer origin without a path. Serve HTTPS directly with a trusted certificate. Any reverse proxy must preserve the exact Host and use verified TLS to the issuer. Do not expose Link's control socket. Do not capture queries, bodies, session cookies or authentication headers in any proxy.

Install from this directory with `npm ci --ignore-scripts --omit=dev`. Create an owner-only `issuer.private.json` with mode 0600. Generate an independent random introspection secret, for example with `openssl rand -hex 32`. Keep it off the command line. Replace the placeholders and the callback with the exact registered values.

```json
{
  "issuer": "https://auth.example.org",
  "port": 8443,
  "bind": "127.0.0.1",
  "key": "/srv/identity/private.key",
  "cert": "/srv/identity/fullchain.pem",
  "state": "/srv/identity/private-state",
  "subject": "single-owner",
  "resources": ["https://link.example.org/mcp/reader"],
  "clients": [
    {"id": "my-assistant", "redirectUri": "https://assistant.example.org/callback"}
  ],
  "introspection": {"id": "link-resource", "secret": "REPLACE_WITH_A_RANDOM_PRIVATE_VALUE"}
}
```

Run `node provider.mjs init /srv/identity/issuer.private.json` once. It creates a new private directory with signing, cookie and storage keys. Never replace these on startup. Run one instance of `node provider.mjs serve /srv/identity/issuer.private.json` under a service manager. State includes SQLite and its WAL. The adapter encrypts stored payloads, hashes lookup handles and consumes codes atomically. Protect the directory, including its keys. Do not restore an old authorization database over a live one. Start with fresh keys and obtain new consent if authoritative state is lost.

On the client's authorization screen, verify the client ID and full MCP URL first. Run `node provider.mjs login /srv/identity/issuer.private.json` on the trusted operator terminal and enter the code only in the issuer's HTTPS form. It expires in two minutes and is consumed once. Confirm or deny consent. PKCE S256 and exact redirects are required. The server gives five-minute opaque access tokens and rotates refresh tokens within a one-day grant. The browser session lasts an hour. Use the issuer's advertised revocation endpoint for disconnect and revoke the Link device as well. Never give this operator code to another person or an assistant.

For an allowlisted [Client ID Metadata Document](https://modelcontextprotocol.io/specification/latest/basic/authorization), set `metadata` to `true` on the client, set `id` to its HTTPS document URL and register the matching single exact redirect URI. The maintained issuer checks the remote document. It rejects private destinations. This kit accepts public clients without shared client secrets. It leaves unrestricted dynamic registration disabled. For legacy registration-only clients, use an external issuer with vetted registration or a paired Link bridge.

## Connect the resource server

Set `LINK_INBOUND_OAUTH_FILE` for `mlink serve` to a private, service-owned JSON file with mode 0600. The introspection client ID and secret are shared only with the issuer. Add a grant for each approved issuer subject, client ID, resource path and Link credential ID. Use exactly the same subject string as the issuer. The named endpoint must match the credential's profile.

```json
{
  "issuer": "https://auth.example.org",
  "endpoint": "https://auth.example.org/token/introspection",
  "clientId": "link-resource",
  "secret": "REPLACE_WITH_A_RANDOM_PRIVATE_VALUE",
  "grants": [
    {
      "client": "my-assistant",
      "subject": "single-owner",
      "path": "/mcp/reader",
      "credential": "oauth_REPLACE_WITH_THE_RETURNED_IDENTIFIER"
    }
  ]
}
```

Restart Link after changing the file. An anonymous call to `/mcp/reader` now gets a bearer challenge with the protected resource metadata URL at `/.well-known/oauth-protected-resource/mcp/reader`. To serve `/mcp` as well, list its own full resource URL in the issuer and add an explicit path mapping. Only then does the generic discovery URL advertise it. A token for the named URL cannot authorize the root. Clients may retain their existing explicit bearer connections. An issuer outage denies OAuth requests without interrupting those devices.

An external issuer must support [RFC 7662 introspection](https://www.rfc-editor.org/rfc/rfc7662) over HTTPS using confidential client HTTP Basic authentication. Pin its exact issuer and endpoint. An optional `caFile` adds a private CA certificate. Require an active bearer access token with `iss`, exact single `aud`, `client_id`, `sub`, current `iat` and `exp`, and `mcp:access` in its scope. An optional `nbf` must be satisfied. ID tokens, sender-constrained grants and other audiences are rejected. Use an issuer which only reports access tokens as active bearer tokens, supports resource indicators throughout authorization and exchange, and reports revocation immediately. Link makes a bounded introspection request on every OAuth call, then resolves the live workspace identity. The inbound token is removed before tool handling.

## Hosted client verification

| Client | Verification and prerequisites |
| --- | --- |
| Independent MCP SDK 2.6.0 | Passed over loopback TLS with a separate issuer, synthetic mail endpoint, pre-registration and consent. A second run fetched a real public HTTPS metadata document. Both runs verified disconnection with a separate laptop still active. |
| ChatGPT | **Untested.** [OpenAI's connection guide](https://help.openai.com/en/articles/12584461-connecting-custom-mcp-servers-in-chatgpt) covers Business and Enterprise/Edu on web, workspace permissions and eligible Secure MCP Tunnels. Admins and owners control publishing. Copy the exact redirect URI from the [connection screen](https://developers.openai.com/plugins/build/auth). It may be specific to a callback ID or the stable `https://chatgpt.com/connector_platform_oauth_redirect` for eligible issuers. |
| Claude | **Untested.** Check the current [custom connector guide](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp). Remote connectors are offered on Free, Pro, Max, Ultra, Team and Enterprise, with a one-custom-connector limit on Free. Team and Enterprise need organization authorization. The documented pre-registered redirect is `https://claude.ai/api/mcp/auth_callback`. |

A cloud service cannot ordinarily reach your laptop, a loopback URL or a private tailnet. Use publicly trusted HTTPS or a vendor-supported private connection. Before claiming compatibility for any hosted plan, record client and plan, discovery, consent, one harmless scoped call, disconnect and rejection of a later call using an isolated tenant.

## Repeat the checks

Run `npm ci --ignore-scripts` here including development dependencies. From the repository root build with `cargo build --locked` and run `python3 tests/hosted_oauth_e2e.py target/debug/mlink target/hosted-oauth-e2e.json`. Only generated identities and local HTTPS listeners are used. The result separates inbound grants, upstream authorization and untested vendors.

For the public document variant, append `--cimd https://YOUR-DISPOSABLE-HOST/client.json`. Serve the following JSON on that exact path with the correct public identifier and `application/json` type. No credentials or real callbacks are needed. Remove the document after testing and confirm deletion.

```json
{
  "client_id": "https://YOUR-DISPOSABLE-HOST/client.json",
  "client_name": "Independent metadata client",
  "redirect_uris": ["https://fixture.example/callback"],
  "response_types": ["code"],
  "grant_types": ["authorization_code", "refresh_token"],
  "token_endpoint_auth_method": "none"
}
```
