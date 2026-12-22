// A real, independent MCP SDK client against isolated HTTPS listeners.
// No production credentials and no capture of request bodies or URLs.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import {
  auth,
  Client,
  StreamableHTTPClientTransport,
} from "@modelcontextprotocol/client";

const [file, resource, output, mode] = process.argv.slice(2);
const config = JSON.parse(readFileSync(file));
const { issuer } = config;
const { id, redirectUri, metadata } =
  config.clients[mode === "metadata" ? 1 : 0];
assert(
  [issuer, resource].every(
    (v) =>
      new URL(v).hostname === "127.0.0.1" && new URL(v).protocol === "https:",
  ),
);
assert.equal(redirectUri, "https://fixture.example/callback");
const step = (s) => console.log("STEP " + s);
const post = (u, fields) =>
  fetch(u, {
    method: "POST",
    body: new URLSearchParams(fields),
    redirect: "manual",
  });
const code = () =>
  execFileSync(process.execPath, ["provider.mjs", "login", file], {
    stdio: ["ignore", "pipe", "pipe"],
  })
    .toString()
    .trim();

async function browser(authorization, deny = false) {
  const cookies = new Map();
  let url = new URL(authorization);
  let body;
  let approved = false;
  for (let i = 0; i < 15; i++) {
    if (url.origin !== issuer) {
      assert.equal(url.origin + url.pathname, redirectUri);
      assert.equal(
        url.searchParams.get("state"),
        authorization.searchParams.get("state"),
      );
      assert(deny || approved);
      return url.searchParams;
    }
    const response = await fetch(url, {
      redirect: "manual",
      method: body ? "POST" : "GET",
      body,
      headers: {
        cookie: [...cookies].map(([k, v]) => k + "=" + v).join("; "),
        ...(body
          ? {
              origin: issuer,
              "content-type":
                "Application/X-Www-Form-Urlencoded ; charset=UTF-8",
            }
          : {}),
      },
    });
    body = undefined;
    for (const c of response.headers.getSetCookie()) {
      const [part] = c.split(";"),
        eq = part.indexOf("=");
      cookies.set(part.slice(0, eq), part.slice(eq + 1));
    }
    if ([302, 303].includes(response.status)) {
      url = new URL(response.headers.get("location"), url);
      await response.body?.cancel();
      continue;
    }
    const html = await response.text();
    if (response.status !== 200) {
      step("browser-" + response.status);
      throw Error("unexpected response");
    }
    assert(html.includes(resource) && html.includes(id));
    const nonce = html.match(/name="nonce" value="([a-zA-Z0-9_-]+)"/)[1];
    if (html.includes('name="code"')) {
      step("owner-login");
      body = new URLSearchParams({ nonce, code: code(), choice: "continue" });
    } else {
      step(deny ? "decline" : "consent");
      body = new URLSearchParams({ nonce, choice: deny ? "deny" : "approve" });
      approved = true;
    }
  }
  throw Error("redirect budget");
}
async function main() {
  const meta = await (
    await fetch(issuer + "/.well-known/oauth-authorization-server")
  ).json();
  if (mode === "revoke") {
    const granted = JSON.parse(readFileSync(output));
    for (const token of [granted.access_token, granted.refresh_token]) {
      const res = await post(meta.revocation_endpoint, {
        client_id: id,
        token,
      });
      assert.equal(res.status, 200);
    }
    return;
  }
  step("anonymous");
  const resp = await fetch(resource, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: "{}",
  });
  assert.equal(resp.status, 401);
  const resourceMetadataUrl = new URL(
    resp.headers
      .get("www-authenticate")
      .match(/resource_metadata="([^"]+)"/)[1],
  );
  let saved, verifier, redirect, discovery;
  let clientInfo = metadata ? undefined : { client_id: id, issuer };
  const p = {
    redirectUrl: redirectUri,
    clientMetadata: {
      client_name: "Link independent client",
      redirect_uris: [redirectUri],
      grant_types: ["authorization_code", "refresh_token"],
      response_types: ["code"],
      token_endpoint_auth_method: "none",
    },
    clientMetadataUrl: metadata ? id : undefined,
    saveClientInformation: (info) => {
      clientInfo = info;
    },
    clientInformation: () => clientInfo,
    tokens: () => saved,
    saveTokens: (tokens) => {
      saved = tokens;
    },
    saveCodeVerifier: (v) => {
      verifier = v;
    },
    codeVerifier: () => verifier,
    state: () => randomBytes(28).toString("hex"),
    redirectToAuthorization: (u) => {
      redirect = u;
    },
    saveDiscoveryState: (s) => {
      discovery = s;
    },
    discoveryState: () => discovery,
  };
  const opts = {
    serverUrl: resource,
    resourceMetadataUrl,
    scope: "mcp:access",
  };
  step("discovery");
  assert.equal(await auth(p, opts), "REDIRECT");
  assert.equal(redirect.origin, issuer);
  assert.equal(redirect.searchParams.get("resource"), resource);
  assert.equal(redirect.searchParams.get("code_challenge_method"), "S256");
  const wrong = new URL(redirect);
  wrong.searchParams.set("redirect_uri", redirectUri + "-changed");
  const bad = await fetch(wrong, { redirect: "manual" });
  assert(bad.status >= 400 && !bad.headers.get("location"));
  const missing = new URL(redirect);
  missing.searchParams.delete("code_challenge");
  missing.searchParams.delete("code_challenge_method");
  const denied = await fetch(missing, { redirect: "manual" });
  assert(
    denied.status >= 400 ||
      new URL(denied.headers.get("location")).searchParams.has("error"),
  );
  step("denial");
  const refused = await browser(redirect, true);
  assert.equal(refused.get("error"), "access_denied");
  assert.equal(await auth(p, opts), "REDIRECT");
  const ok = await browser(redirect);
  assert(ok.has("code"));
  step("exchange");
  assert.equal(
    await auth(p, {
      ...opts,
      authorizationCode: ok.get("code"),
      iss: ok.get("iss"),
    }),
    "AUTHORIZED",
  );
  assert(saved.refresh_token && saved.access_token);
  const tokenBefore = saved.refresh_token;
  step("rotate");
  assert.equal(await auth(p, opts), "AUTHORIZED");
  assert(saved.refresh_token && tokenBefore !== saved.refresh_token);
  step("mcp-call");
  const client = new Client(
    { name: "independent-client", version: "1.0.0" },
    { versionNegotiation: { mode: { pin: "2026-07-28" } } },
  );
  try {
    await client.connect(
      new StreamableHTTPClientTransport(new URL(resource), {
        requestInit: {
          headers: { Authorization: "Bearer " + saved.access_token },
        },
      }),
    );
    const value = await client.callTool({
      name: "call",
      arguments: { calls: { path: "tools.mail.user.default.read", input: {} } },
    });
    assert(JSON.stringify(value).includes("mail-read-only"));
  } finally {
    await client.close();
  }
  // Use an independent grant family for replay probes. An issuer may revoke
  // the entire family on reuse of a code or an older refresh token.
  writeFileSync(output, JSON.stringify(saved), { mode: 0o600 });
  saved = undefined;
  assert.equal(await auth(p, opts), "REDIRECT");
  const extra = await browser(redirect);
  const fields = {
    client_id: id,
    grant_type: "authorization_code",
    code: extra.get("code"),
    code_verifier: verifier,
    redirect_uri: redirectUri,
    resource,
  };
  const grant = await post(meta.token_endpoint, fields);
  assert.equal(grant.status, 200);
  const initial = await grant.json();
  const refresh = {
    client_id: id,
    grant_type: "refresh_token",
    refresh_token: initial.refresh_token,
    resource,
  };
  assert.equal((await post(meta.token_endpoint, refresh)).status, 200);
  assert((await post(meta.token_endpoint, refresh)).status >= 400);
  assert((await post(meta.token_endpoint, fields)).status >= 400);
  console.log(
    JSON.stringify({
      sdk: "@modelcontextprotocol/client 2.6.0",
      discovery: "protected resource",
      pkce: "S256",
      consent: "accepted and denied",
      redirectMismatch: "refused",
      refresh: "rotated",
      replay: "denied",
      call: "ok",
      network: "loopback HTTPS",
    }),
  );
}
main().catch((e) => {
  const source = e.stack
    ?.split("\n")
    .find((line) => line.includes("client-proof.mjs:"));
  step(
    "failed-" +
      e.name.replace(/[^A-Za-z]/g, "").slice(0, 30) +
      "-" +
      (source?.match(/mjs:(\d+)/)?.[1] ?? "unknown"),
  );
  process.exitCode = 1;
});
