// Disposable loopback OIDC issuer for the directory lifecycle test.
// Only accepts generated fixtures, a single registered return URL and PKCE.
import { createServer } from "node:https";
import { readFileSync } from "node:fs";
import { createHash, randomBytes } from "node:crypto";
import { exportJWK, generateKeyPair, SignJWT } from "jose";

const fixture = () => JSON.parse(readFileSync(process.argv[2]));
const { issuer, clientId, secret, redirect, cert, key } = fixture();
const base = new URL(issuer);
if (
  base.protocol !== "https:" ||
  base.hostname !== "127.0.0.1" ||
  new URL(redirect).hostname !== "127.0.0.1"
)
  throw Error("loopback only");
const keys = await Promise.all([
  generateKeyPair("RS256"),
  generateKeyPair("RS256"),
]);
const pending = new Map();
const digest = (v) => createHash("sha256").update(v).digest("base64url");
const basic =
  "Basic " + Buffer.from(clientId + ":" + secret).toString("base64");
function json(res, data, status = 200) {
  res.writeHead(status, {
    "content-type": "application/json",
    "cache-control": "no-store",
  });
  res.end(JSON.stringify(data));
}
async function route(req, res) {
  const principal = fixture();
  if (principal.offline) return json(res, {}, 503);
  const url = new URL(req.url, issuer);
  const kid = principal.kid ?? 0;
  if (url.pathname === "/.well-known/openid-configuration")
    return json(res, {
      issuer,
      authorization_endpoint: issuer + "/authorize",
      token_endpoint: issuer + "/token",
      jwks_uri: issuer + "/keys",
      response_types_supported: ["code"],
      subject_types_supported: ["public"],
      id_token_signing_alg_values_supported: ["RS256"],
      scopes_supported: ["openid", "groups"],
      code_challenge_methods_supported: ["S256"],
    });
  if (url.pathname === "/keys")
    return json(res, {
      keys: [
        {
          ...(await exportJWK(keys[kid].publicKey)),
          kid: String(kid),
          alg: "RS256",
          use: "sig",
        },
      ],
    });
  if (url.pathname === "/authorize") {
    const q = url.searchParams;
    if (
      q.get("client_id") !== clientId ||
      q.get("redirect_uri") !== redirect ||
      q.get("code_challenge_method") !== "S256" ||
      !q.has("nonce") ||
      !q.has("state")
    )
      return json(res, {}, 400);
    const code = randomBytes(24).toString("hex");
    pending.set(code, { nonce: q.get("nonce"), pkce: q.get("code_challenge") });
    const back = new URL(redirect);
    back.search = new URLSearchParams({
      code,
      state: q.get("state"),
      iss: issuer,
    });
    res.writeHead(303, { location: back.href });
    return res.end();
  }
  if (url.pathname !== "/token" || req.headers.authorization !== basic)
    return json(res, {}, 401);
  let text = "";
  for await (const part of req) text += part;
  const fields = new URLSearchParams(text);
  const code = fields.get("code");
  const request = pending.get(code);
  pending.delete(code);
  if (
    !request ||
    fields.get("redirect_uri") !== redirect ||
    request.pkce !== digest(fields.get("code_verifier"))
  )
    return json(res, { error: "invalid_grant" }, 400);
  const id = await new SignJWT({
    groups: principal.groups,
    email: principal.email,
    email_verified: true,
    nonce: principal.badNonce ? "wrong" : request.nonce,
  })
    .setProtectedHeader({ alg: "RS256", kid: String(kid) })
    .setIssuer(principal.badIssuer ? issuer + "/another" : issuer)
    .setAudience(principal.badAudience ? "other-client" : clientId)
    .setSubject(principal.subject)
    .setIssuedAt()
    .setExpirationTime(
      Math.floor(Date.now() / 1000) + (principal.expired ? -120 : 300),
    )
    .sign(keys[kid].privateKey);
  return json(res, {
    id_token: id,
    token_type: "Bearer",
    access_token: randomBytes(32).toString("hex"),
    expires_in: 300,
  });
}
createServer({ cert: readFileSync(cert), key: readFileSync(key) }, (req, res) =>
  route(req, res).catch(() => json(res, {}, 400)),
).listen(Number(base.port), "127.0.0.1");
