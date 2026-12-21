"""#76. Discover public, protected, mixed and misconfigured endpoints via the real CLI."""

import http.server
import json
import os
import sys
import tempfile
import threading

from shared_fixture import Hub

requests = []
registered = []
seen_calls = []
protected = [
    "tenant",
    "bound",
    "legacy",
    "manual",
    "mismatch",
    "wrong",
    "private",
    "cross",
    "late",
]


class Issuer(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def write(self, data, status=200, headers=None):
        binary = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(binary)))
        for k, v in (headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(binary)

    def do_GET(self):
        p = self.path
        requests.append(["GET", p])
        slug = p.rsplit("/", 1)[-1]
        if (
            p.startswith("/resource/")
            or p == "/.well-known/oauth-protected-resource/tenant"
            or p == "/.well-known/oauth-protected-resource/late"
        ):
            self.write(
                {
                    "resource": base + ("/bad" if slug == "mismatch" else "/" + slug),
                    "authorization_servers": [base + "/org/" + slug],
                }
            )
        elif p.startswith(
            (
                "/.well-known/oauth-authorization-server/org/",
                "/.well-known/openid-configuration/org/",
            )
        ):
            if slug == "tenant" and "oauth-authorization-server" in p:
                self.write({}, 404)
                return
            cfg = {
                "issuer": base + "/org/" + slug,
                "authorization_endpoint": base + "/authorize",
                "token_endpoint": base + "/token",
                "authorization_response_iss_parameter_supported": True,
                "code_challenge_methods_supported": ["S256"],
            }
            if slug == "wrong":
                cfg["issuer"] = base + "/bad"
            if slug == "cross":
                cfg["token_endpoint"] = "https://example.invalid/token"
            if slug not in ("manual", "legacy"):
                cfg["client_id_metadata_document_supported"] = True
            if slug == "legacy":
                cfg["registration_endpoint"] = base + "/register"
            self.write(cfg)
        else:
            self.write({}, 404)

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        m = data.get("method", "register")
        requests.append([m, self.path])
        slug = self.path[1:]
        if slug == "register":
            registered.append(data)
            self.write({"client_id": "callback-client"}, 201)
            return
        if slug in protected and (slug != "late" or m == "tools/call"):
            challenge = 'Bearer scope="read"'
            if slug != "tenant":
                url = (
                    "http://127.0.0.2:1/invalid"
                    if slug == "private"
                    else base + "/resource/" + slug
                )
                challenge += ', resource_metadata="' + url + '"'
            self.write({}, 401, {"WWW-Authenticate": challenge})
            return
        if slug == "invalid":
            self.write({"error": "bad"})
            return
        if m == "tools/call":
            seen_calls.append(self.path)
        result = {
            "initialize": {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
            },
            "server/discover": {
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": "ping",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": True},
                    }
                ]
            },
            "tools/call": {"content": [{"type": "text", "text": "public-ok"}]},
        }.get(m, {})
        self.write({"jsonrpc": "2.0", "id": data.get("id"), "result": result})


os.umask(0o077)
with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Issuer) as upstream,
    Hub(tmp, sys.argv[1]) as h,
):
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{upstream.server_port}"
    with h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):

        def add(name, *flags, fail=False, action="add", route=None):
            return h.cli(
                "connection",
                action,
                name,
                "--url",
                base + "/" + (route or name),
                *flags,
                fail=fail,
            )

        def invoke(name):
            return h.admin(
                "/v1/tools/call",
                {"calls": {"path": f"tools.{name}.user.default.ping", "input": {}}},
            )

        h.check(
            "public preview",
            add("public", "--dry-run")["preview"]
            and h.cli("connections")["connections"] == [],
        )
        h.check(
            "one-step public",
            add("public")["toolCount"] == 1 and "public-ok" in str(invoke("public")),
        )
        private = h.root / "legacy.json"
        private.write_text(
            json.dumps({"endpoint": base + "/public", "transport": "http"})
        )
        h.cli("connection", "add", "advanced", "--file", private)
        h.check(
            "file parity",
            h.cli("refresh", "advanced")["toolCount"] == 1
            and "public-ok" in str(invoke("advanced")),
        )
        for name in ("mismatch", "wrong", "cross", "invalid"):
            h.check(
                "reject " + name,
                bool(add("public", action="edit", route=name, fail=True)),
            )
        h.check("original still works", "public-ok" in str(invoke("public")))
        h.check("private metadata refused", bool(add("private", fail=True)))
        result = add("tenant")
        h.check(
            "metadata fallback",
            result["registration"] == "cimd"
            and result["authUrl"].startswith(h.origin + "/oauth/start/"),
        )
        assert ["GET", "/.well-known/openid-configuration/org/tenant"] in requests
        meta = h.request("/.well-known/oauth-client.json", remote=True)
        h.check(
            "exact client id",
            meta["client_id"] == h.origin + "/.well-known/oauth-client.json"
            and meta["redirect_uris"] == [h.origin + "/api/oauth/callback"],
        )
        registered_file = h.root / "reg.json"
        registered_file.write_text(
            json.dumps(
                {"issuer": base + "/org/bound", "client": "local-pre-registration"}
            )
        )
        h.check(
            "configured registration first",
            add("bound", "--registration-file", registered_file)["registration"]
            == "pre-registered",
        )
        preview = add("legacy", "--dry-run", "--register")
        h.check(
            "preview never registers",
            preview["registration"] == "dynamic" and not registered,
        )
        h.check(
            "registration requires consent",
            add("legacy")["needsRegistration"] and not registered,
        )
        h.check(
            "dynamic registration",
            add("legacy", "--register")["authUrl"] and len(registered) == 1,
        )
        add("legacy", "--register", action="edit")
        h.check("does not register twice", len(registered) == 1)
        manual = add("manual")
        h.check(
            "manual guidance",
            manual["registration"] == "manual"
            and manual["redirect"] == h.origin + "/api/oauth/callback",
        )
        assert add("late")["toolCount"] == 1
        late = invoke("late")
        h.check("late consent", "oauth_discovery_required" in str(late))
        h.check(
            "explicit upgrade", add("late", "--authorize", action="edit")["needsSignIn"]
        )
        assert ["GET", "/resource/legacy"] in requests
        h.evidence["requests"] = requests
        h.evidence["registrationCount"] = len(registered)
        h.evidence["completedCalls"] = seen_calls
        h.save(sys.argv[2])
    upstream.shutdown()
