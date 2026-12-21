"""#77. Two clients, a trusted reviewer and a mutable synthetic provider."""

import http.server
import json
import os
import re
import sys
import tempfile
import threading
from urllib.parse import parse_qs, urlencode, urlsplit

from shared_fixture import Hub

state = {"title": "A", "broken": False, "calls": 0}


class Remote(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, obj):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(obj).encode())

    def do_GET(self):
        if self.path == "/resource":
            self.respond(
                {"resource": base + "/protected", "authorization_servers": [base]}
            )
        elif self.path == "/.well-known/oauth-authorization-server":
            self.respond(
                {
                    "issuer": base,
                    "authorization_endpoint": base + "/login",
                    "token_endpoint": base + "/token",
                    "authorization_response_iss_parameter_supported": True,
                    "client_id_metadata_document_supported": True,
                }
            )
        else:
            self.send_error(404)

    def do_POST(self):
        if self.path == "/token":
            params = parse_qs(
                self.rfile.read(int(self.headers["Content-Length"])).decode()
            )
            assert params["client_id"] == [h.origin + "/.well-known/oauth-client.json"]
            self.respond(
                {
                    "access_token": "mock-token",
                    "token_type": "Bearer",
                    "expires_in": 3600,
                }
            )
            return
        if (
            self.path == "/protected"
            and self.headers.get("Authorization") != "Bearer mock-token"
        ):
            self.send_response(401)
            self.send_header(
                "WWW-Authenticate", f'Bearer resource_metadata="{base}/resource"'
            )
            self.end_headers()
            return
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        m = req["method"]
        if state["broken"]:
            self.send_response(503)
            self.end_headers()
            return
        if m == "tools/call":
            state["calls"] += 1
        body = {
            "server/discover": {
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": "read",
                        "description": state["title"],
                        "annotations": {"readOnlyHint": True},
                        "inputSchema": {"type": "object"},
                    }
                ]
            },
            "tools/call": {"content": [{"type": "text", "text": "provider-ok"}]},
        }[m]
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(
            json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": body}).encode()
        )


os.umask(0o077)
with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Remote) as server,
    Hub(tmp, sys.argv[1]) as h,
):
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    url = base + "/mcp"
    with h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1", LINK_APPROVALS="automatic"):
        h.cli("workspace", "init")
        h.cli("profiles", "create", "worker", "--allow", "example,other")
        for who in ["alex", "sam"]:
            h.cli("workspace", "add", who)
        h.cli(
            "policy", "set", "member:alex", "admin", "connections", "--effect", "allow"
        )
        h.cli("policy", "set", "member:sam", "app", "example", "--effect", "allow")
        h.cli("policy", "set", "member:sam", "app", "other", "--effect", "allow")
        proposer = h.enroll("alex", "client-b")["token"]
        reader = h.enroll("sam", "client-a")["token"]
        login = h.cli("browser-login")
        head, _ = h.request(
            "/session",
            urlencode({"code": login["code"]}).encode(),
            headers={"Origin": h.origin},
            remote=True,
            raw=True,
        )
        cookie = head["Set-Cookie"].split(";")[0]

        def tool(token, name, body):
            return h.rpc(token, "tools/call", {"name": name, "arguments": body})[
                "result"
            ]

        def propose(action, **kw):
            body = {"action": action, "slug": "example", **kw}
            return tool(proposer, "link_connections", body)["structuredContent"]

        def decide(proposal, action="approve", status=200, **extra):
            path = urlsplit(proposal["reviewUrl"]).path
            hdr = {
                "Cookie": cookie,
                "Origin": h.origin,
                "Content-Type": "application/x-www-form-urlencoded",
            }
            _, html = h.request(path, headers=hdr, remote=True, raw=True)
            assert proposal["preview"]["slug"].encode() in html
            token = re.search(rb'name=csrf value="([a-f0-9]+)"', html)[1].decode()
            old = {"csrf": token, "action": action, **extra}

            def post(code):
                return h.request(
                    path,
                    urlencode(old).encode(),
                    headers=hdr,
                    remote=True,
                    status=code,
                    raw=True,
                )

            _, result = post(status)
            if status in (200, 409):
                post(410)
            return result

        def visible():
            return tool(reader, "search", {"query": "read"})["structuredContent"][
                "items"
            ]

        h.check(
            "only authorized surface",
            "link_connections" in str(h.rpc(proposer))
            and "link_connections" not in str(h.rpc(reader)),
        )
        body = {"action": "add", "slug": "example", "url": url}
        h.check("reader denied", tool(reader, "link_connections", body)["isError"])
        for bad in (
            {"token": "bad"},
            {"command": "bad"},
            {"headers": {}},
            {"url": url + "?access_token=bad"},
        ):
            assert tool(proposer, "link_connections", {**body, **bad})["isError"]
        h.check("no credentials or commands", True)
        h.check(
            "JS cannot import",
            "example" not in str(visible())
            and "outside profile"
            in str(
                tool(
                    reader,
                    "execute",
                    {"code": 'return await tools.link.apps.importMcp({name:"bad"})'},
                )
            ),
        )
        plan = propose("add", url=url)
        h.check(
            "staged even when automatic",
            plan["status"] == "review-required" and not visible(),
        )
        decide(plan, "decline")
        assert not visible()
        plan = propose("add", url=url)
        decide(plan, status=400, slug="changed")
        state["title"] = "changed"
        decide(plan, status=409)
        h.check("schema drift rejected", not visible())
        add = propose("add", url=url)
        decide(add)
        h.check(
            "other machine sees tools",
            visible()[0]["path"] == "tools.example.user.default.read",
        )
        current = propose("inspect")["current"]
        older = propose("edit", label="Old", expected=current["revision"])
        accepted = propose("edit", label="New", expected=current["revision"])
        decide(accepted)
        decide(older, status=409)
        current = propose("inspect")["current"]
        h.check(
            "stable ID and updated label",
            current["label"] == "New" and current["id"] == older["current"]["id"],
        )
        h.cli("access", "tools.example.user.default.read", "block")
        state["broken"] = True
        result = tool(
            proposer,
            "link_connections",
            {
                "action": "refresh",
                "slug": "example",
                "expected": propose("inspect")["current"]["revision"],
            },
        )
        h.check("failed discovery rejected", result["isError"])
        state["broken"] = False
        revision = propose("inspect")["current"]["revision"]
        plan = h.cli(
            "proposal",
            "--file",
            "-",
            stdin=json.dumps(
                {"action": "refresh", "slug": "example", "expected": revision}
            ),
        )
        decide(plan)
        tool(
            reader,
            "call",
            {"calls": {"path": "tools.example.user.default.read", "input": {}}},
        )
        h.check("block retained", state["calls"] == 0)
        h.cli("connection", "add", "other", "--url", url)
        remove = propose("remove", expected=propose("inspect")["current"]["revision"])
        h.check("impact preview", remove["current"]["grants"] > 0)
        decide(remove)
        h.check(
            "selective withdrawal",
            all("example" not in i["path"] for i in visible())
            and any("other" in i["path"] for i in visible()),
        )
        h.check("unrelated permissions intact", "other" in str(h.cli("policy", "list")))
        h.check(
            "review history",
            any(
                v["operation"] == "proposal.connections"
                for v in h.cli("audit")["events"]
            ),
        )
        protected = propose("add", slug="secured", url=base + "/protected")
        result = decide(protected)
        path = urlsplit(re.search(rb'href="([^"]+)"', result)[1].decode()).path
        hdr = {"Cookie": cookie, "Origin": h.origin}
        _, preview = h.request(path, headers=hdr, remote=True, raw=True)
        csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', preview)[1].decode()
        head, _ = h.request(
            path,
            urlencode({"csrf": csrf}).encode(),
            headers=hdr,
            remote=True,
            raw=True,
            status=303,
        )
        nonce = head["Set-Cookie"].split(";")[0]
        params = parse_qs(urlsplit(head["Location"]).query)
        finish, _ = h.request(
            "/api/oauth/callback?"
            + urlencode({"state": params["state"][0], "code": "fixture", "iss": base}),
            headers={"Cookie": nonce},
            remote=True,
            raw=True,
            status=303,
        )
        h.check(
            "reviewed provider consent",
            finish["Location"] == "/api/oauth/connected"
            and h.cli("refresh", "secured")["toolCount"] == 1,
        )
        h.evidence["unexpectedWrites"] = state["calls"]
        h.save(sys.argv[2])
    server.shutdown()
