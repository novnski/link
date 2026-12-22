"""#75. Disposable TLS browser and an OAuth issuer, without opening OS browsers."""

import base64
import hashlib
import http.server
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import threading
from collections import Counter
from urllib.parse import parse_qs, urlencode, urlsplit

from shared_fixture import Hub

stats = Counter()
proofs = {}
issued = {}
# Each isolated provider login remains usable during the multi-member journey.
active = set()
observed = []


class Issuer(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, obj, status=200):
        data = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/meta":
            self.send(
                {
                    "issuer": base,
                    "authorization_endpoint": base + "/authorize",
                    "token_endpoint": base + "/token",
                    "authorization_response_iss_parameter_supported": True,
                }
            )
            return
        self.send({}, 404)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path == "/mcp":
            req = json.loads(raw)
            bearer = self.headers.get("Authorization")
            if bearer != "Bearer " + issued["access_token"] and bearer not in active:
                self.send({}, 401)
                return
            m = req["method"]
            if m == "tools/call":
                stats["calls"] += 1
                observed.append(bearer)
                if stats["escalate"]:
                    stats["escalate"] = 0
                    self.send_response(403)
                    self.send_header(
                        "WWW-Authenticate",
                        'Bearer error="insufficient_scope", scope="write"',
                    )
                    self.end_headers()
                    return
            result = {
                "server/discover": {"supportedVersions": ["2026-07-28"]},
                "tools/list": {
                    "tools": [
                        {
                            "name": "read",
                            "inputSchema": {"type": "object"},
                            "annotations": {"readOnlyHint": True},
                        }
                    ]
                },
                "tools/call": {"content": [{"type": "text", "text": "complete-ok"}]},
            }.get(m, {})
            self.send({"jsonrpc": "2.0", "id": req["id"], "result": result})
            return
        form = {k: v[0] for k, v in parse_qs(raw.decode()).items()}
        mode = form["grant_type"]
        stats[mode] += 1
        assert form["resource"] == base + "/mcp"
        if mode == "authorization_code":
            assert form["redirect_uri"] == hub.origin + "/api/oauth/callback"
            proof = (
                base64.urlsafe_b64encode(
                    hashlib.sha256(form["code_verifier"].encode()).digest()
                )
                .decode()
                .rstrip("=")
            )
            assert proofs.pop(form["code"]) == proof
        elif stats["transient"]:
            stats["transient"] = 0
            self.send({"error": "temporarily_unavailable"}, 503)
            return
        elif form["refresh_token"] != issued.get("refresh_token"):
            self.send({"error": "invalid_grant"}, 400)
            return
        issued.update(
            access_token=secrets.token_hex(32), refresh_token=secrets.token_hex(32)
        )
        hub.canaries.extend(issued.values())
        self.send({**issued, "expires_in": 3600, "token_type": "Bearer"})


def start(link, session="", extra=""):
    path = urlsplit(link).path
    hdr = {"Cookie": session, "User-Agent": "Mobile Safari", "Origin": hub.origin}
    _, body = hub.request(path, headers=hdr, remote=True, raw=True)
    _, preview = hub.request(path, headers=hdr, remote=True, raw=True)
    assert body == preview and b"read" in body and extra.encode() in body
    hub.clean(body.decode())
    nonce = re.search(rb'name=csrf value="([a-f0-9]+)"', body)[1].decode()
    data = urlencode({"csrf": nonce}).encode()
    hdr["Content-Type"] = "application/x-www-form-urlencoded"
    headers, _ = hub.request(path, data, remote=True, raw=True, status=303, headers=hdr)
    hub.request(path, data, remote=True, raw=True, status=410, headers=hdr)
    cookie = headers["Set-Cookie"]
    assert all(
        k in cookie for k in ["__Host-", "Path=/", "HttpOnly", "Secure", "SameSite=Lax"]
    )
    url = urlsplit(headers["Location"])
    assert url.path == "/authorize"
    query = {k: v[0] for k, v in parse_qs(url.query).items()}
    assert (
        query["code_challenge_method"] == "S256" and query["resource"] == base + "/mcp"
    )
    code = secrets.token_hex(16)
    hub.canaries += [code, query["state"]]
    proofs[code] = query["code_challenge"]
    return {"code": code, "state": query["state"], "iss": base}, cookie.split(";")[0]


def callback(q, cookie, success):
    head, _ = hub.request(
        "/api/oauth/callback?" + urlencode(q),
        remote=True,
        status=303,
        raw=True,
        headers={"Cookie": cookie},
    )
    assert head["Location"] == "/api/oauth/" + ("connected" if success else "failed")


def refresh():
    r = hub.cli("auth", "refresh", "mail", "--link", "--json")["connections"][0]
    hub.clean(str(r))
    assert r["pendingUntil"] and r["authUrl"].startswith(hub.origin + "/oauth/start/")
    return r["authUrl"]


def run():
    return hub.admin(
        "/v1/tools/call",
        {"calls": {"path": "tools.mail.user.default.read", "input": {}}},
    )


os.umask(0o077)
with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Issuer) as upstream,
    Hub(tmp, sys.argv[1]) as hub,
):
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{upstream.server_port}"
    hub.env.update(
        LINK_BROWSER=str(hub.root / "must-never-launch"),
        LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1",
    )
    cfg = {
        "transport": "http",
        "endpoint": base + "/mcp",
        "oauth": {
            "issuer": base,
            "client": "public",
            "metadataUrl": base + "/meta",
            "redirect": hub.origin + "/api/oauth/callback",
            "resource": base + "/mcp",
            "scope": "read",
        },
    }
    with hub.running():
        add = hub.admin(
            "/api/gateway/manage", {"action": "add", "slug": "mail", "config": cfg}
        )
        hub.check("public callback registered", add["ok"])
        link = refresh()
        q, cookie = start(link)
        callback(q, "", False)
        assert not stats["authorization_code"]
    with hub.running():
        callback(q, cookie, True)
        callback(q, cookie, False)
        hub.check("restart and replay", stats["authorization_code"] == 1)
        hub.cli("refresh", "mail")
        assert "complete-ok" in str(run())
        hub.cli("auth", "refresh", "mail", "--silent", "--json")
        hub.check(
            "rotated grant used",
            "complete-ok" in str(run()) and stats["refresh_token"] == 1,
        )
        stats["transient"] = 1
        hub.cli("auth", "refresh", "mail", "--silent", "--json", fail=True)
        hub.check("transient grant preserved", "complete-ok" in str(run()))
        issued["refresh_token"] = "revoked"
        state = hub.cli("auth", "refresh", "mail", "--json")["connections"][0]
        hub.check("revoked requests consent", state["state"] == "waiting_for_browser")
        q, cookie = start(state["authUrl"])
        callback({k: v for k, v in q.items() if k != "iss"}, cookie, False)
        assert stats["authorization_code"] == 1
        q, cookie = start(refresh())
        callback(
            {"error": "access_denied", "state": q["state"], "iss": base}, cookie, False
        )
        hub.check("provider denied", stats["authorization_code"] == 1)
        q, cookie = start(refresh())
        hub.cli("auth", "cancel", "mail", "--json")
        callback(q, cookie, False)
        hub.check("cancelled", stats["authorization_code"] == 1)
        q, cookie = start(refresh())
        callback(q, cookie, True)
        stats["escalate"] = 1
        before = stats["calls"]
        scope = run()
        hub.clean(str(scope))
        auth_url = scope["execution"]["value"]["value"]["authUrl"]
        q, cookie = start(auth_url, extra="write")
        callback(q, cookie, True)
        hub.check(
            "scope upgrade no auto replay",
            stats["calls"] == before + 1 and "complete-ok" in str(run()),
        )
        call = {
            "name": "call",
            "arguments": {
                "calls": {
                    "path": "tools.link.coreTools.connections.refreshToken",
                    "input": {"address": "mail", "mode": "link"},
                }
            },
        }

        def packet(i, params):
            return {"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": params}

        plain = hub.admin("/mcp", packet(4, call))
        hub.check(
            "no URL capability uses link",
            "authUrl" in str(plain) and "inputRequests" not in str(plain),
        )
        meta = {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "fixture", "version": "1"},
            "io.modelcontextprotocol/clientCapabilities": {"elicitation": {"url": {}}},
        }
        http = {
            "Mcp-Method": "tools/call",
            "Mcp-Name": "call",
            "MCP-Protocol-Version": "2026-07-28",
        }
        modern = hub.admin("/mcp", packet(5, {**call, "_meta": meta}), headers=http)[
            "result"
        ]
        key, req = next(iter(modern["inputRequests"].items()))
        assert req["params"]["mode"] == "url"
        status = hub.admin(
            "/mcp",
            packet(
                6,
                {
                    **call,
                    "_meta": meta,
                    "inputResponses": {key: {"action": "accept"}},
                    "requestState": modern["requestState"],
                },
            ),
            headers=http,
        )
        hub.check("accept is not authentication", "waiting_for_browser" in str(status))
        init = {
            "jsonrpc": "2.0",
            "id": 7,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {"elicitation": {"url": {}}},
            },
        }
        with subprocess.Popen(
            [hub.binary, "mcp", "--elicitation-mode", "native"],
            cwd=hub.root,
            env=hub.env,
            text=True,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        ) as p:

            def stdio(msg):
                p.stdin.write(json.dumps(msg) + "\n")
                p.stdin.flush()
                return json.loads(p.stdout.readline())

            stdio(init)
            url = stdio(packet(8, call))
            hub.check(
                "legacy URL elicitation",
                url["method"] == "elicitation/create"
                and url["params"]["mode"] == "url"
                and "elicitationId" in url["params"],
            )
            ack = stdio(
                {"jsonrpc": "2.0", "id": url["id"], "result": {"action": "accept"}}
            )
            hub.check(
                "legacy acknowledgement is pending",
                ack["result"]["structuredContent"]["state"] == "waiting_for_browser",
            )
            p.stdin.close()
            p.wait(6)
        hub.clean(json.dumps([status, plain, modern, url]))
        q, cookie = start(refresh())
        edited = hub.admin(
            "/api/gateway/manage", {"action": "edit", "slug": "mail", "config": cfg}
        )
        assert edited["ok"]
        callback(q, cookie, False)
        hub.check("stale generation denied", stats["authorization_code"] == 3)
        hub.cli("workspace", "init")
        hub.cli("profiles", "create", "worker", "--allow", "mail")
        cfg["accountOwner"] = "alex"
        assert hub.admin(
            "/api/gateway/manage", {"action": "edit", "slug": "mail", "config": cfg}
        )["ok"]
        hub.cli("workspace", "add", "alex")
        hub.cli("workspace", "add", "sam")
        for member in ("alex", "sam"):
            hub.cli(
                "policy", "set", "member:" + member, "app", "mail", "--effect", "allow"
            )
        hub.cli(
            "policy",
            "set",
            "member:alex",
            "account",
            "saved/tools.mail.user.default",
            "--effect",
            "allow",
        )
        alex = hub.enroll("alex", "laptop")["token"]
        peer = hub.enroll("alex", "other")["token"]
        sam = hub.enroll("sam", "desk")["token"]

        def request_signin(who):
            return hub.request(
                "/api/gateway/auth/refresh",
                {"address": "mail", "mode": "link"},
                token=who,
                remote=True,
            )

        hub.check("another member cannot initiate", request_signin(sam)["ok"] is False)
        owned = request_signin(alex)["data"]["authUrl"]
        auth_code = hub.request("/v1/browser-login", {}, token=peer, remote=True)[
            "code"
        ]
        meta, _ = hub.request(
            "/session",
            urlencode({"code": auth_code}).encode(),
            headers={"Origin": hub.origin},
            remote=True,
            raw=True,
        )
        session = meta["Set-Cookie"].split(";")[0]
        q, cookie = start(owned, session)
        callback(q, cookie, True)
        hub.cli("refresh", "mail")

        def invoke(t):
            return hub.rpc(
                t,
                "tools/call",
                {
                    "name": "call",
                    "arguments": {
                        "calls": {"path": "tools.mail.user.default.read", "input": {}}
                    },
                },
            )

        hub.check(
            "both devices use the grant",
            all("complete-ok" in str(invoke(t)) for t in [alex, peer]),
        )
        hub.check(
            "unrelated member has no grant", "complete-ok" not in str(invoke(sam))
        )
        owned = request_signin(alex)["data"]["authUrl"]
        q, cookie = start(owned, session)
        hub.cli("workspace", "disable", "alex")
        callback(q, cookie, False)
        hub.check(
            "removed actor cannot finish sign-in", stats["authorization_code"] == 4
        )

        # Separate accounts must be independent of the owner's credentials,
        # use the provider on every call and survive a sibling's reauthorization.
        def review(**fields):
            change = {"action": "team", **fields}
            preview = hub.admin("/v1/library", change)
            assert hub.admin("/v1/library", {**change, "confirm": preview["confirm"]})[
                "applied"
            ]

        addr = "tools.mail.user.default"
        hub.cli("policy", "remove", "member:alex", "account", "saved/" + addr)
        hub.cli("workspace", "add", "ann")
        ann = hub.enroll("ann", "laptop")["token"]
        review(change="group", group="operations")
        for who in ("ann", "sam"):
            review(change="join", member=who, group="operations")
        review(change="delivery", address=addr, mode="individual")
        review(
            change="rules",
            address=addr,
            group="operations",
            tools={addr + ".read": "allow"},
        )

        def session_as(who):
            code = (
                hub.request("/v1/browser-login", {}, token=who, remote=True)
                if who
                else hub.admin("/v1/browser-login", {})
            )["code"]
            hub.canaries.append(code)
            headers, _ = hub.request(
                "/session",
                urlencode({"code": code}).encode(),
                remote=True,
                headers={"Origin": hub.origin},
                raw=True,
            )
            return headers["Set-Cookie"].split(";")[0]

        def grant(link, who):
            query, cookie = start(link, session_as(who))
            callback(query, cookie, True)
            auth = "Bearer " + issued["access_token"]
            active.add(auth)
            return auth

        def info(who):
            return hub.request("/client/v1/tui", token=who, remote=True)["servers"][0]

        assert info(ann)["auth"]["state"] == "sign_in_required"
        prior = len(observed)
        assert "complete-ok" not in str(invoke(ann)) and len(observed) == prior
        first = request_signin(ann)["data"]["authUrl"]
        other_link = request_signin(sam)["data"]["authUrl"]
        hub.request(
            urlsplit(first).path,
            headers={"Cookie": session_as(sam)},
            remote=True,
            status=403,
            raw=True,
        )
        token_a = grant(first, ann)
        assert info(ann)["auth"]["state"] == "connected"
        assert info(sam)["auth"]["state"] == "waiting_for_browser"
        token_b = grant(other_link, sam)
        assert token_a != token_b
        for who, want in [(ann, token_a), (sam, token_b), (ann, token_a)]:
            assert "complete-ok" in str(invoke(who)) and observed[-1] == want
            assert "member:" not in json.dumps(info(who))
        hub.check("two employee logins isolated on the same service", True)
        again = request_signin(ann)["data"]["authUrl"]
        q, cookie = start(again, session_as(ann))
        review(change="leave", member="ann", group="operations")
        callback(q, cookie, False)
        assert "complete-ok" not in str(invoke(ann))
        assert "complete-ok" in str(invoke(sam)) and observed[-1] == token_b
        hub.check("service membership removal invalidates pending provider login", True)
        hub.cli("workspace", "join", "ann", "--group", "operations")
        assert info(ann)["auth"]["state"] == "sign_in_required"
        hub.cli(
            "policy",
            "set",
            "member:sam",
            "account",
            "saved/" + addr,
            "--effect",
            "deny",
        )
        hub.cli("policy", "remove", "member:sam", "account", "saved/" + addr)
        assert info(sam)["auth"]["state"] == "sign_in_required"
        token_c = grant(request_signin(sam)["data"]["authUrl"], sam)
        assert "complete-ok" in str(invoke(sam)) and observed[-1] == token_c
        hub.cli("workspace", "leave", "sam", "--group", "operations")
        hub.cli("workspace", "join", "sam", "--group", "operations")
        assert info(sam)["auth"]["state"] == "sign_in_required"
        hub.check(
            "CLI deny and membership changes discard obsolete per-employee consent",
            True,
        )
        del cfg["accountOwner"]
        shared = "tools.tools.user.default"
        assert hub.admin(
            "/api/gateway/manage", {"action": "add", "slug": "tools", "config": cfg}
        )["ok"]
        org = grant(
            hub.cli("auth", "refresh", "tools", "--link", "--json")["connections"][0][
                "authUrl"
            ],
            None,
        )
        hub.cli("refresh", "tools")
        hub.cli("profiles", "create", "limited", "--allow", shared)
        shared_device = hub.enroll("sam", "shared-laptop", profile="limited")["token"]

        def company_call():
            return hub.rpc(
                shared_device,
                "tools/call",
                {
                    "name": "call",
                    "arguments": {"calls": {"path": shared + ".read", "input": {}}},
                },
            )

        assert "complete-ok" not in str(company_call())
        review(change="delivery", address=shared, mode="shared", label="Support team")
        assert "complete-ok" not in str(company_call())
        review(
            change="rules",
            address=shared,
            group="operations",
            tools={shared + ".read": "allow"},
        )
        assert "complete-ok" in str(company_call()) and observed[-1] == org
        assert info(shared_device)["providerAccount"] == "Support team"
        assert not info(shared_device)["auth"]["canRefresh"]
        hub.check("company credential requires explicit provision and team grant", True)
        stats["escalate"] = 1
        assert "insufficient_scope" in str(company_call())
        hub.check(
            "a member cannot force the company grant into reauthorization",
            "complete-ok" in str(company_call()) and observed[-1] == org,
        )
        review(
            change="rules",
            address=shared,
            group="operations",
            tools={shared + ".read": "ask"},
        )
        before = stats["calls"]
        hub.check(
            "team review enforced for a service named tools",
            "approval-required" in str(company_call()) and stats["calls"] == before,
        )
        hub.evidence["counts"] = dict(stats)
        hub.save(sys.argv[2])
    upstream.shutdown()
