// Single-operator authorization server. TLS terminates here. Browser proof is
// a one-use local operator code, independent of Link and downstream accounts.
import {
  createHmac,
  generateKeyPairSync,
  randomBytes,
  timingSafeEqual,
} from "node:crypto";
import { createServer } from "node:https";
import { lstatSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import { Provider, errors } from "oidc-provider";
import { database } from "./adapter.mjs";

process.umask(0o077);
const random = () => randomBytes(32).toString("hex");
const read = (path) => readFileSync(path, "utf8");
function verify(path, folder = false) {
  const m = lstatSync(path);
  if (
    (folder ? !m.isDirectory() : !m.isFile()) ||
    m.uid !== process.getuid() ||
    (m.mode & 0o077) !== 0
  )
    throw Error("private files required");
}
function https(text) {
  const u = new URL(text);
  return u.protocol === "https:" && !u.username && !u.password && !u.hash;
}
function settings(file) {
  verify(file);
  const s = JSON.parse(read(file));
  if (
    !isAbsolute(s.state) ||
    !https(s.issuer) ||
    new URL(s.issuer).origin !== s.issuer ||
    !Number.isInteger(s.port) ||
    s.port < 1 ||
    s.port > 65535 ||
    !s.subject ||
    !s.clients.length ||
    !s.resources.length ||
    !s.introspection.id ||
    s.introspection.secret.length < 24 ||
    s.resources.some(
      (u) =>
        !https(u) ||
        new URL(u).search ||
        !/^\/mcp(?:\/[a-z0-9_-]+)?$/.test(new URL(u).pathname),
    )
  )
    throw Error("invalid settings");
  const ids = new Set([s.introspection.id]);
  for (const c of s.clients) {
    if (
      !c.id ||
      ids.has(c.id) ||
      (!https(c.redirectUri) &&
        !/^http:\/\/127\.0\.0\.1:\d+\/[^#]*$/.test(c.redirectUri)) ||
      (c.metadata === true && !https(c.id))
    )
      throw Error("invalid client");
    ids.add(c.id);
  }
  return s;
}
function escapeHtml(s) {
  return String(s)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}
function fail(res, status = 400) {
  if (!res.headersSent)
    res.writeHead(status, {
      "content-type": "text/plain",
      "cache-control": "no-store",
    });
  res.end("Cannot continue this authorization. Start a new connection.");
}
async function form(req) {
  let data = "";
  for await (const part of req) {
    data += part;
    if (data.length > 4096) throw Error("body limit");
  }
  return new URLSearchParams(data);
}

async function serve(s, keys, store) {
  const staticClients = s.clients.filter((c) => !c.metadata);
  const docs = s.clients.filter((c) => c.metadata);
  const server = new Provider(s.issuer, {
    adapter: store.Adapter,
    cookies: {
      keys: [keys.cookie],
      short: { secure: true, sameSite: "lax", httpOnly: true },
      long: { secure: true, sameSite: "lax", httpOnly: true },
    },
    jwks: { keys: [keys.signing] },
    clients: [
      ...staticClients.map((c) => ({
        client_id: c.id,
        redirect_uris: [c.redirectUri],
        grant_types: ["authorization_code", "refresh_token"],
        response_types: ["code"],
        token_endpoint_auth_method: "none",
      })),
      {
        client_id: s.introspection.id,
        client_secret: s.introspection.secret,
        redirect_uris: [],
        grant_types: [],
        response_types: [],
        token_endpoint_auth_method: "client_secret_basic",
      },
    ],
    responseTypes: ["code"],
    ttl: {
      AccessToken: 300,
      AuthorizationCode: 90,
      Grant: 86400,
      RefreshToken: 86400,
      Session: 3600,
      Interaction: 300,
    },
    pkce: { required: () => true },
    rotateRefreshToken: true,
    issueRefreshToken: async (_ctx, client) =>
      client.grantTypeAllowed("refresh_token"),
    expiresWithSession: async () => false,
    extraTokenClaims: async () => ({ token_use: "access" }),
    findAccount: async (_ctx, id) =>
      id === s.subject
        ? { accountId: id, claims: async () => ({ sub: id }) }
        : undefined,
    features: {
      devInteractions: { enabled: false },
      registration: { enabled: false },
      revocation: { enabled: true },
      introspection: {
        enabled: true,
        allowedPolicy: async (_ctx, client, token) =>
          client.clientId === s.introspection.id &&
          token.kind === "AccessToken" &&
          s.resources.includes(token.aud),
      },
      clientIdMetadataDocument: {
        enabled: docs.length > 0,
        ack: "draft-03",
        allowFetch: async (_ctx, id) => docs.some((c) => c.id === id),
        allowClient: async (_ctx, client) =>
          docs.some(
            (c) =>
              c.id === client.clientId &&
              client.redirectUris.length === 1 &&
              client.redirectUris[0] === c.redirectUri,
          ),
      },
      resourceIndicators: {
        enabled: true,
        useGrantedResource: async () => true,
        getResourceServerInfo: async (_ctx, indicator, client) => {
          if (
            !s.resources.includes(indicator) ||
            !s.clients.some((c) => c.id === client.clientId)
          )
            throw new errors.InvalidTarget();
          return {
            scope: "mcp:access",
            audience: indicator,
            accessTokenFormat: "opaque",
            accessTokenTTL: 300,
          };
        },
      },
    },
    interactions: { url: (_ctx, i) => "/consent/" + i.uid },
  });
  const app = server.callback();
  async function review(req, res) {
    const { uid, prompt, params, session, grantId } =
      await server.interactionDetails(req, res);
    const client = s.clients.find((c) => c.id === params.client_id);
    if (
      req.url !== "/consent/" + uid ||
      !client ||
      client.redirectUri !== params.redirect_uri ||
      !s.resources.includes(params.resource) ||
      !params.scope?.split(" ").includes("mcp:access") ||
      !["login", "consent"].includes(prompt.name)
    )
      return fail(res);
    const nonce = createHmac("sha256", keys.form)
      .update(uid + ":" + prompt.name)
      .digest("base64url");
    const login = prompt.name === "login";
    if (req.method === "GET") {
      res.writeHead(200, {
        "content-type": "text/html; charset=utf-8",
        "content-security-policy":
          "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'self' " +
          new URL(client.redirectUri).origin,
        "cache-control": "no-store",
        "referrer-policy": "strict-origin",
        "x-content-type-options": "nosniff",
      });
      res.end(
        '<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Authorize Link</title><style>body{max-width:34rem;margin:8vh auto;padding:1.25rem;font:16px/1.55 system-ui;color:#183539;overflow-wrap:anywhere}button,input{font:inherit;padding:.65rem 1rem;margin:.5rem 0}button{background:#165c55;border:0;color:white;border-radius:.4rem}button:last-child{margin-left:.7rem;color:#244;background:#edf1f0}input{display:block;box-sizing:border-box;width:100%}</style><main><h1>' +
          (login ? "Sign in to Link" : "Allow this connection?") +
          "</h1><p>Client <strong>" +
          escapeHtml(client.id) +
          "</strong></p><p>Resource <strong>" +
          escapeHtml(params.resource) +
          '</strong></p><p>The client can use the tools and skills this profile allows. Each grant lasts up to one day and can be revoked earlier.</p><form method="post"><input type="hidden" name="nonce" value="' +
          nonce +
          '">' +
          (login
            ? '<label>One-time operator code<input type="password" name="code" autocomplete="one-time-code"></label><button name="choice" value="continue">Continue</button>'
            : '<button name="choice" value="approve">Allow access</button>') +
          '<button name="choice" value="deny">Deny</button></form></main></html>',
      );
      return;
    }
    if (
      req.method !== "POST" ||
      req.headers.origin !== s.issuer ||
      req.headers["content-type"]?.split(";")[0].trim().toLowerCase() !==
        "application/x-www-form-urlencoded"
    )
      return fail(res, 403);
    const data = await form(req);
    const submitted = Buffer.from(data.get("nonce") ?? "");
    const expected = Buffer.from(nonce);
    if (
      submitted.length !== expected.length ||
      !timingSafeEqual(submitted, expected)
    )
      return fail(res, 403);
    if (data.get("choice") === "deny")
      return server.interactionFinished(
        req,
        res,
        { error: "access_denied", error_description: "Consent denied" },
        { mergeWithLastSubmission: false },
      );
    if (login) {
      if (data.get("choice") !== "continue" || !store.consume(data.get("code")))
        return fail(res, 403);
      return server.interactionFinished(
        req,
        res,
        { login: { accountId: s.subject } },
        { mergeWithLastSubmission: false },
      );
    }
    if (data.get("choice") !== "approve" || session.accountId !== s.subject)
      return fail(res, 403);
    const grant = grantId
      ? await server.Grant.find(grantId)
      : new server.Grant({ accountId: s.subject, clientId: client.id });
    if (grant.clientId !== client.id || grant.accountId !== s.subject)
      return fail(res, 403);
    if (prompt.details.missingOIDCScope)
      grant.addOIDCScope(
        prompt.details.missingOIDCScope
          .filter((x) => ["openid", "offline_access"].includes(x))
          .join(" "),
      );
    grant.addResourceScope(params.resource, "mcp:access");
    const id = await grant.save();
    return server.interactionFinished(
      req,
      res,
      { consent: { grantId: id } },
      { mergeWithLastSubmission: true },
    );
  }
  const listener = createServer(
    { cert: read(s.cert), key: read(s.key) },
    (req, res) => {
      if (req.headers.host !== new URL(s.issuer).host) return fail(res, 400);
      if (req.url.startsWith("/consent/"))
        return review(req, res).catch(() => fail(res));
      return app(req, res);
    },
  );
  listener.listen(s.port, s.bind ?? "127.0.0.1");
}
async function main() {
  const [command, file] = process.argv.slice(2);
  const config = settings(file);
  const path = join(config.state, "keys.private.json");
  if (command === "init") {
    mkdirSync(config.state, { mode: 0o700 });
    const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
    const signing = {
      ...privateKey.export({ format: "jwk" }),
      kid: random(),
      use: "sig",
      alg: "RS256",
    };
    writeFileSync(
      path,
      JSON.stringify({
        signing,
        form: random(),
        cookie: random(),
        storage: random(),
        issuer: config.issuer,
        subject: config.subject,
      }),
      { mode: 0o600, flag: "wx" },
    );
    return;
  }
  verify(config.state, true);
  verify(path);
  const keys = JSON.parse(read(path));
  if (keys.issuer !== config.issuer || keys.subject !== config.subject)
    throw Error("issuer changed");
  const store = database(config.state, Buffer.from(keys.storage, "hex"));
  if (command === "login") {
    console.log(store.login());
    return;
  }
  if (command !== "serve") throw Error("command");
  await serve(config, keys, store);
}
main().catch((err) => {
  console.error(
    "Could not start the Link issuer. Check the private files, TLS configuration and client registrations.",
    err.name,
  );
  process.exitCode = 1;
});
