"""#78 independent OAuth MCP client and a real self-hosted issuer on disposable TLS.

Block wrong issuer, audience, expiry, scope, subject and client, inactive grants,
ID and upstream tokens, old profile paths, server outage and directory removal.
An inbound credential never reaches the synthetic downstream server. Reject missing
proof, wrong callbacks, denied consent, code replay and rotated refresh tokens.
"""

import contextlib
import http.server
import json
import os
import secrets
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs

from shared_fixture import Hub, free_port

os.umask(0o077)
deploy = Path(__file__).resolve().parents[1] / "deploy" / "identity"
fixture_secret = secrets.token_urlsafe(40)
observed = []
claims = {}
call = {
    "jsonrpc": "2.0",
    "id": 9,
    "method": "tools/call",
    "params": {
        "name": "call",
        "arguments": {"calls": {"path": "tools.mail.user.default.read", "input": {}}},
    },
}


class Endpoint(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/introspect":
            params = parse_qs(raw.decode())
            valid = params["token"] == [fixed]
            value = claims if valid else {"active": False}
        else:
            observed.append(
                self.headers.get("authorization") == "Bearer " + fixture_secret
            )
            req = json.loads(raw)
            result = {
                "server/discover": {
                    "supportedVersions": ["2026-07-28"],
                    "capabilities": {"tools": {}},
                },
                "tools/list": {
                    "tools": [
                        {
                            "name": "read",
                            "description": "Fixture",
                            "annotations": {"readOnlyHint": True},
                            "inputSchema": {"type": "object"},
                        }
                    ]
                },
                "tools/call": {"content": [{"type": "text", "text": "mail-read-only"}]},
            }.get(req["method"], {})
            value = {"jsonrpc": "2.0", "id": req.get("id"), "result": result}
        data = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


@contextlib.contextmanager
def serving(server, tls=False):
    if tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(root / "leaf.pem", root / "leaf.key")
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield f"{'https' if tls else 'http'}://127.0.0.1:{server.server_port}"
    finally:
        server.shutdown()
        server.server_close()


def node(*args):
    result = subprocess.run(
        ["node", *args],
        env=env,
        cwd=deploy,
        capture_output=True,
        timeout=55,
        check=False,
    )
    if result.returncode:
        # Only fixed diagnostic identifiers, never errors from a live OAuth response.
        safe = [
            line
            for line in result.stdout.decode().splitlines()
            if line.startswith("STEP ") and len(line) < 85
        ]
        raise AssertionError(
            ("identity fixture", args[0], result.returncode, safe[-4:])
        )
    return result.stdout


def runclient():
    result = node(
        "client-proof.mjs", str(idp), resource, str(root / "session.private.json")
    )
    return json.loads(result.decode().splitlines()[-1])


def try_access(token, path="/mcp/reader", status=401):
    return h.request(
        path, call, remote=True, token=token, status=status, raw=status != 200
    )


def login_server():
    return subprocess.Popen(
        ["node", "provider.mjs", "serve", str(idp)],
        env=env,
        cwd=deploy,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )


@contextlib.contextmanager
def issuer_process():
    with login_server() as proc:
        try:
            import http.client

            for _ in range(120):
                if proc.poll() is not None:
                    raise AssertionError("issuer boot")
                try:
                    conn = http.client.HTTPSConnection(
                        "127.0.0.1", issuer_port, context=h.tls, timeout=2
                    )
                    conn.request("GET", "/.well-known/oauth-authorization-server")
                    resp = conn.getresponse()
                    meta = json.loads(resp.read())
                    assert (
                        meta["issuer"] == issuer
                        and "S256" in meta["code_challenge_methods_supported"]
                    )
                    break
                except OSError:
                    time.sleep(0.05)
                finally:
                    conn.close()
            else:
                raise AssertionError("issuer timed out")
            yield
        finally:
            if proc.poll() is None:
                proc.terminate()
            out, err = proc.communicate(timeout=8)
            h.clean((out + err).decode(errors="replace"))


with (
    tempfile.TemporaryDirectory(prefix="link-issuer-") as tmp,
    Hub(tmp, sys.argv[1]) as h,
    serving(http.server.ThreadingHTTPServer(("127.0.0.1", 0), Endpoint)) as upstream,
):
    root = Path(tmp).resolve()
    metadata = len(sys.argv) == 5 and sys.argv[3] == "--cimd"
    doc_id = sys.argv[4] if metadata else "fixture-second"
    if metadata:
        assert doc_id.startswith("https://") and doc_id.endswith("/client.json")
    fixed = secrets.token_hex(32)
    env = {
        **os.environ,
        "NODE_EXTRA_CA_CERTS": str(root / "tls.pem"),
        "NODE_ENV": "production",
    }
    issuer_port = free_port()
    issuer = f"https://127.0.0.1:{issuer_port}"
    resource = h.origin + "/mcp/reader"
    canonical = h.origin + "/mcp"
    client = "fixture-app"
    secret = secrets.token_urlsafe(38)
    h.canaries.extend([secret, fixed, fixture_secret])
    idp = root / "issuer.private.json"
    authorize = root / "inbound.json"
    h.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    with h.running():
        h.request(
            "/.well-known/oauth-protected-resource/mcp",
            remote=True,
            status=404,
            raw=True,
        )
        h.cli("workspace", "init")
        h.cli("profiles", "create", "reader", "--allow", "mail")
        h.cli("profiles", "create", "other", "--allow", "example")
        h.cli("workspace", "add", "sam")
        h.cli("workspace", "add", "peer")
        assert h.admin(
            "/api/gateway/manage",
            {
                "action": "add",
                "slug": "mail",
                "config": {
                    "transport": "http",
                    "endpoint": upstream + "/mcp",
                    "values": {"token": fixture_secret},
                    "placements": [
                        {
                            "carrier": "header",
                            "name": "Authorization",
                            "variable": "token",
                            "prefix": "Bearer ",
                        }
                    ],
                },
            },
        )["ok"]
        h.cli("refresh", "mail")
        h.cli("access", "tools.mail.user.default.read", "approve")
        for member in ("sam", "peer"):
            h.cli(
                "policy", "set", "member:" + member, "app", "mail", "--effect", "allow"
            )
            h.cli(
                "policy",
                "set",
                "member:" + member,
                "account",
                "saved/tools.mail.user.default",
                "--effect",
                "allow",
            )
        device = h.enroll("sam", "laptop", "reader")["token"]
        peer = h.enroll("peer", "laptop", "reader")["token"]
        bound = h.cli("workspace", "oauth-device", "sam", "--profile", "reader")
        assert "token" not in bound
        doc_bound = h.cli("workspace", "oauth-device", "sam", "--profile", "reader")
        h.cli("workspace", "rotate", doc_bound["deviceId"], fail=True)
    idp.write_text(
        json.dumps(
            {
                "issuer": issuer,
                "port": issuer_port,
                "key": str(root / "leaf.key"),
                "cert": str(root / "leaf.pem"),
                "state": str(root / "issuer-state"),
                "subject": "single-owner",
                "resources": [canonical, resource],
                "clients": [
                    {"id": client, "redirectUri": "https://fixture.example/callback"},
                    {
                        "id": doc_id,
                        "redirectUri": "https://fixture.example/callback",
                        "metadata": metadata,
                    },
                ],
                "introspection": {"id": "link-resource", "secret": secret},
            }
        )
    )
    base = {
        "issuer": issuer,
        "endpoint": issuer + "/token/introspection",
        "clientId": "link-resource",
        "secret": secret,
        "caFile": str(root / "tls.pem"),
        "grants": [
            {
                "client": client,
                "subject": "single-owner",
                "credential": bound["credentialId"],
                "path": p,
            }
            for p in ["/mcp", "/mcp/reader"]
        ],
    }
    base["grants"].append(
        {
            "client": doc_id,
            "subject": "single-owner",
            "credential": doc_bound["credentialId"],
            "path": "/mcp/reader",
        }
    )
    authorize.write_text(json.dumps(base))
    h.env["LINK_INBOUND_OAUTH_FILE"] = str(authorize)
    authorize.chmod(0o644)
    h.refuses_start("publicly readable introspection configuration")
    authorize.chmod(0o600)
    node("provider.mjs", "init", str(idp))
    with h.running():
        for endpoint in ("/mcp", "/mcp/reader"):
            hdr, _ = try_access(None, endpoint)
            challenge = {k.lower(): v for k, v in hdr.items()}["www-authenticate"]
            path = "/.well-known/oauth-protected-resource" + endpoint
            assert 'resource_metadata="' + h.origin + path + '"' in challenge
            info = h.request(path, remote=True)
            assert (
                info["resource"] == h.origin + endpoint
                and info["authorization_servers"] == [issuer]
                and info["scopes_supported"] == ["mcp:access"]
            )
        h.check(
            "opt-in root and named challenges",
            h.request("/.well-known/oauth-protected-resource", remote=True)["resource"]
            == canonical,
        )
        h.request(
            "/.well-known/oauth-protected-resource/mcp/other",
            remote=True,
            status=404,
            raw=True,
        )
        assert "mail-read-only" in str(try_access(device, status=200))
        with issuer_process():
            meta_result = node(
                "client-proof.mjs",
                str(idp),
                resource,
                str(root / "cimd.private.json"),
                "metadata",
            )
            h.check(
                "allowlisted CIMD via SDK"
                if metadata
                else "second pre-registered SDK client",
                json.loads(meta_result.decode().splitlines()[-1])["call"] == "ok",
            )
            cimd_token = json.loads((root / "cimd.private.json").read_text())[
                "access_token"
            ]
            h.canaries.append(cimd_token)
            h.cli("workspace", "revoke", doc_bound["deviceId"])
            try_access(cimd_token)
            h.check(
                "disconnect just one hosted client",
                "mail-read-only" in str(try_access(device, status=200)),
            )
            sdk = runclient()
            h.check(
                "independent SDK discovers, obtains consent and calls a named tool",
                sdk["call"] == "ok",
            )
            token = json.loads((root / "session.private.json").read_text())[
                "access_token"
            ]
            h.canaries.append(token)
            assert "mail-read-only" in str(try_access(token, status=200))
            for p in ["/mcp", "/mcp/other"]:
                try_access(token, p)
            h.request("/v1/me", token=token, remote=True, status=401, raw=True)
            h.request(
                "/v1/browser-login", {}, token=token, remote=True, status=401, raw=True
            )
            try_access(fixture_secret)
            h.check("access has no browser or other profile authority", all(observed))
        try_access(token)
        h.check(
            "issuer loss denies grants, keeps independent devices",
            "mail-read-only" in str(try_access(device, status=200)),
        )
        with issuer_process():
            assert "mail-read-only" in str(try_access(token, status=200))
            node(
                "client-proof.mjs",
                str(idp),
                resource,
                str(root / "session.private.json"),
                "revoke",
            )
            try_access(token)
            h.check(
                "revocation survives issuer restart",
                "mail-read-only" in str(try_access(device, status=200)),
            )
    with serving(
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Endpoint), True
    ) as introspection:
        authorize.write_text(
            json.dumps({**base, "endpoint": introspection + "/introspect"})
        )
        now = int(time.time())
        valid = {
            "active": True,
            "iss": issuer,
            "aud": resource,
            "iat": now - 1,
            "exp": now + 120,
            "client_id": client,
            "sub": "single-owner",
            "scope": "mcp:access",
            "token_type": "Bearer",
        }
        with h.running():
            claims = valid
            assert "mail-read-only" in str(try_access(fixed, status=200))
            previous = len(observed)
            for bad in (
                {"active": False},
                {"iss": issuer + "/wrong"},
                {"aud": canonical},
                {"aud": [canonical, resource]},
                {"scope": "openid"},
                {"sub": "peer"},
                {"client_id": "other"},
                {"exp": now - 2},
                {"iat": now + 600},
                {"nbf": now + 600},
                {"token_type": "id_token"},
                {"token_use": "id"},
                {"cnf": {"jkt": "unsupported"}},
            ):
                claims = {**valid, **bad}
                try_access(fixed)
            h.check(
                "thirteen invalid grant variants fail before dispatch",
                len(observed) == previous,
            )
            claims = valid
            h.cli("workspace", "disable", "sam")
            try_access(fixed)
            try_access(device)
            h.check(
                "directory removal takes effect during token lifetime",
                "mail-read-only" in str(try_access(peer, status=200)),
            )
    h.evidence["clientReceipts"] = {
        "independent": sdk,
        "ChatGPT": {"status": "untested", "supportClaim": False},
        "Claude": {"status": "untested", "supportClaim": False},
    }
    h.evidence["trace"] = {
        "inbound": "TLS introspection + live credential binding",
        "upstreamRequests": len(observed),
        "ownUpstreamCredentialsOnly": all(observed),
    }
    h.clean(json.dumps(h.evidence))
    h.save(sys.argv[2])
