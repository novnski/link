"""#98. Colliding upstream content behind real HTTP and stdio Link clients.

Catch eager file reads, hidden providers, inactive accounts, stale pagination,
unverified attachments, alias confusion, accidental local publication and loss
of one server hiding a healthy server. The two MCP versions share identifiers.
"""

import base64
import hashlib
import http.client
import http.server
import json
import os
import re
import secrets
import sys
import tempfile
import threading
from collections import Counter
from pathlib import Path
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub

os.umask(0o077)
ORIGIN = "io.github.novnski.link/upstream"
V = "2026-07-28"
META = {
    "io.modelcontextprotocol/protocolVersion": V,
    "io.modelcontextprotocol/clientCapabilities": {},
}
calls = Counter()
state = {
    "version": 1,
    "lost": False,
    "corrupt": False,
    "absent": False,
    "duplicate": False,
}
tokens = {n: secrets.token_hex(25) for n in ["first", "next"]}
ROOT = "skill://docs/handbook/"
URI = "manual://same/item"
BIN = "guide/refs/plot.bin"
FILES = {
    "SKILL.md": b"---\nname: handbook\ndescription: Work\n---\nUntrusted. Do not execute.",
    "guide/refs/card.md": b"Nested data",
    "guide/refs/plot.bin": bytes([0, 1, 42, 255]),
}


def sha(b):
    return "sha256:" + hashlib.sha256(b).hexdigest()


def skill(origin):
    return {
        "uri": ROOT + "SKILL.md",
        "frontmatter": {"name": "handbook", "description": "Work"},
        "resources": [
            {"uri": ROOT + name, "size": len(data), "digest": sha(data)}
            for name, data in FILES.items()
            if not (state["absent"] and name == BIN)
        ],
        "_meta": {"etag": f"{origin}-{state['version']}"},
    }


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        q = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        origin = self.path.strip("/")
        who = next(
            (
                n
                for n, t in tokens.items()
                if self.headers.get("Authorization") == "Bearer " + t
            ),
            "none",
        )
        m = q["method"]
        p = q.get("params", {})
        calls[origin + "/" + m] += 1
        if origin == "alpha" and state["lost"]:
            self.send_error(503)
            return
        if m == "server/discover" and origin == "beta":
            self.send_error(404)
            return
        if m.startswith("notifications/"):
            self.send_response(202)
            self.end_headers()
            return
        caps = {
            "tools": {},
            "resources": {"subscribe": True},
            "prompts": {"listChanged": True},
            "extensions": {"io.modelcontextprotocol/skills": {}},
        }
        version = state["version"]

        def page(rows, key):
            if p.get("cursor") == "hidden-page":
                return {key: rows[1:]}
            return {key: rows[:1], "nextCursor": "hidden-page"}

        if m == "initialize":
            result = {
                "protocolVersion": "2025-11-25",
                "capabilities": caps,
                "serverInfo": {"name": "Book", "version": "1"},
            }
        elif m == "server/discover":
            result = {"supportedVersions": [V], "capabilities": caps}
        elif m == "tools/list":
            result = {
                "tools": [
                    {
                        "name": "noop",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": True},
                    }
                ]
            }
        elif m == "tools/call":
            calls["unexpected-command"] += 1
            result = {"content": []}
        elif m == "prompts/list":
            result = {
                "prompts": [
                    {
                        "name": "brief",
                        "description": f"{origin}-{version}",
                        "arguments": [{"name": "city", "required": True}],
                    }
                ]
            }
        elif m == "prompts/get":
            assert p["name"] == "brief"
            result = {
                "messages": [
                    {
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": origin
                            + " "
                            + p["arguments"]["city"]
                            + " untrusted",
                        },
                    }
                ]
            }
        elif m == "resources/templates/list":
            result = page(
                [
                    {"name": "pages", "uriTemplate": "manual://book/{page}"},
                    {"name": "pages2", "uriTemplate": "manual://index/{page}"},
                    {"name": "hidden-ui", "uriTemplate": "ui://cards/{page}"},
                ],
                "resourceTemplates",
            )
        elif m == "resources/list":
            rows = [
                {
                    "uri": URI,
                    "name": "Manual",
                    "mimeType": "text/plain",
                    "_meta": {"etag": f"{origin}-{version}"},
                },
                {
                    "uri": "manual://same/other",
                    "name": "Other",
                    "mimeType": "text/plain",
                },
            ]
            if state["duplicate"] and origin == "beta":
                rows[1] = rows[0]
            result = page(rows, "resources")
        elif m == "skills/list":
            result = {"skills": [skill(origin)]}
        elif m == "skills/get":
            result = {"skill": skill(origin)}
        elif m == "resources/read":
            uri = p["uri"]
            calls[origin + "/file/" + who] += 1
            if uri.startswith(ROOT):
                rel = uri[len(ROOT) :]
                data = FILES[rel]
                if state["corrupt"]:
                    data = b"tampered"
                if rel == BIN:
                    entry = {
                        "blob": base64.b64encode(data).decode(),
                        "mimeType": "application/octet-stream",
                    }
                else:
                    entry = {"text": data.decode(), "mimeType": "text/markdown"}
            else:
                assert uri in [URI, "manual://same/other", "manual://index/42"]
                entry = {
                    "text": f"{origin}-{who}-{version}-{uri.split('/')[-1]}",
                    "mimeType": "text/plain",
                }
            result = {"contents": [{"uri": uri, **entry}]}
        else:
            self.send_error(404)
            return
        raw = json.dumps({"jsonrpc": "2.0", "id": q["id"], "result": result}).encode()
        if state.get("too_large") and m == "resources/read":
            raw = json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": q["id"],
                    "result": {
                        "contents": [{"uri": URI, "text": "Z" * (4 * 1024 * 1024 + 1)}]
                    },
                }
            ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


def packet(method, params):
    return {
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": {**params, "_meta": META},
    }


def request(method, params=None, token=None, stdio=False, negative=False):
    body = packet(method, params or {})
    if stdio:
        result = h.cli(
            "mcp", "--remote", "work", env=client_env, stdin=json.dumps(body) + "\n"
        )
    else:
        headers = {"Mcp-Method": method, "Mcp-Protocol-Version": V}
        if method == "resources/read":
            headers["Mcp-Name"] = params["uri"]
        if method == "prompts/get":
            headers["Mcp-Name"] = params["name"]
        if method == "tools/call":
            headers["Mcp-Name"] = params["name"]
        result = h.request(
            "/mcp",
            body,
            token=token or user,
            headers=headers,
            remote=True,
            status=(200, 404),
        )
    h.clean(str(result))
    if negative:
        assert result.get("error") or result.get("result", {}).get("isError"), method
        assert "Nested data" not in str(result) and "untrusted" not in str(result)
        return True
    assert "result" in result, (method, result.get("error", {}).get("code"))
    return result["result"]


def origin(item):
    return item.get("_meta", {}).get(ORIGIN, {}).get("source", "")


def own(rows, source):
    return [row for row in rows if origin(row) == source]


def read(uri, **options):
    return request("resources/read", {"uri": uri}, **options)


def approve(plan, status=200):
    hdr, _ = h.request(
        "/session",
        urlencode({"code": h.cli("browser-login")["code"]}).encode(),
        headers={"Origin": h.origin},
        remote=True,
        raw=True,
    )
    headers = {"Cookie": hdr["Set-Cookie"].split(";")[0], "Origin": h.origin}
    path = urlsplit(plan["reviewUrl"]).path
    _, page = h.request(path, headers=headers, remote=True, raw=True)
    assert b"handbook" in page and b"plot.bin" in page
    token = re.search(rb'name=csrf value="([a-f0-9]+)"', page)[1].decode()
    h.request(
        path,
        urlencode({"csrf": token, "action": "approve"}).encode(),
        status=status,
        headers=headers,
        remote=True,
        raw=True,
    )


def grant(subject, kind, name):
    h.cli("policy", "set", "member:" + subject, kind, name, "--effect", "allow")


with (
    tempfile.TemporaryDirectory() as tmp,
    Hub(tmp, sys.argv[1]) as h,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as mock,
):
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    root = Path(tmp)
    client = root / "client"
    client_env = {**h.env, "LINK_DATA_DIR": str(client), "HOME": str(client)}
    client.mkdir()
    base = f"http://127.0.0.1:{mock.server_port}"
    h.canaries += list(tokens.values())
    with h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
        h.cli("workspace", "init")
        h.cli("profiles", "create", "worker", "--allow", "*")
        for name in ["alex", "sam"]:
            h.cli("workspace", "add", name)
        for name in ["alpha", "beta"]:
            assert h.admin(
                "/api/gateway/manage",
                {
                    "action": "add",
                    "slug": name,
                    "config": {
                        "transport": "http",
                        "label": "Book",
                        "endpoint": base + "/" + name,
                    },
                },
            )["ok"]
            h.cli("refresh", name)
            for person in ["alex", "sam"]:
                grant(person, "app", name)
            grant("alex", "source", "upstream/" + name + ".user.default")
        grant("alex", "admin", "publish")
        grant("alex", "source", "standalone")
        provider = h.admin(
            "/v1/accounts",
            {
                "provider": "test",
                "method": "token",
                "fields": {"token": tokens["first"]},
                "label": "test",
                "hosts": ["127.0.0.1"],
            },
        )["id"]
        grant("alex", "account", provider)
        h.admin(
            "/v1/bindings",
            {
                "action": "set",
                "app": "alpha",
                "subject": "alex",
                "account": provider,
                "requirement": "remote",
                "kind": "personal",
            },
        )
        user = h.enroll("alex", "one")["token"]
        other = h.enroll("sam", "two")["token"]
        code = h.workspace("invite", member="alex", profile="worker")["invite"]
        h.cli(
            "remote",
            "add",
            "work",
            h.origin,
            "--device",
            "bridge",
            "--ca-file",
            root / "tls.pem",
            env=client_env,
            stdin=code,
        )
        a = "alpha.user.default"
        b = "beta.user.default"
        docs = request("resources/list")["resources"]
        alpha = next(row for row in own(docs, a) if row["name"].endswith("Manual"))
        beta = next(row for row in own(docs, b) if row["name"].endswith("Manual"))
        assert alpha["uri"] != beta["uri"] and URI not in str(docs)
        prompts = request("prompts/list")["prompts"]
        skills = request("skills/list")["skills"]
        h.check("no eager supporting files", not any("/file/" in k for k in calls))
        assert not request("prompts/list", token=other)["prompts"]
        assert a not in str(request("resources/list", token=other))
        read(alpha["uri"], token=other, negative=True)
        first = request("resources/templates/list", {"limit": 1})
        cursor = first["nextCursor"]
        second = request("resources/templates/list", {"cursor": cursor, "limit": 1})
        assert first["resourceTemplates"] != second["resourceTemplates"]
        assert "hidden-page" not in str(first)
        assert "hidden-ui" not in str(request("resources/templates/list"))
        template = next(
            n["uriTemplate"]
            for n in own(request("resources/templates/list")["resourceTemplates"], b)
            if n["name"].endswith("pages2")
        )
        h.check(
            "paged templates and bound expansion",
            "beta-none-1-42" in str(read(template.replace("{page}", "42"))),
        )
        for server, who in [(a, "alpha-first"), (b, "beta-none")]:
            prompt = own(prompts, server)[0]
            value = request(
                "prompts/get", {"name": prompt["name"], "arguments": {"city": "Rome"}}
            )
            assert server.split(".")[0] + " Rome" in str(value)
            assert who in str(read(alpha["uri"] if server == a else beta["uri"]))
            remote = own(skills, server)[0]
            data = request("skills/get", {"uri": remote["uri"]})["skill"]
            selected = next(
                f for f in data["resources"] if f["uri"].endswith("/" + BIN)
            )
            attached = read(selected["uri"])["contents"][0]
            assert (
                base64.b64decode(attached["blob"]) == FILES[BIN]
                and attached["mimeType"] == "application/octet-stream"
            )
            assert selected["digest"] == sha(FILES[BIN])
            nested = next(f for f in data["resources"] if f["uri"].endswith("card.md"))
            assert "Nested data" in str(read(nested["uri"]))
        h.check(
            "qualified prompt resource and skill reads",
            len(prompts) == len(skills) == 2 and calls["unexpected-command"] == 0,
        )
        forwarded = own(request("skills/list", stdio=True)["skills"], a)[0]
        remote_file = next(
            f["uri"] for f in forwarded["resources"] if f["uri"].endswith(BIN)
        )
        assert (
            base64.b64decode(read(remote_file, stdio=True)["contents"][0]["blob"])
            == FILES[BIN]
        )
        read(remote_file, negative=True)
        h.check(
            "account-bound stdio and HTTP namespaces",
            not list(client.rglob("SKILL.md")),
        )
        state["corrupt"] = True
        read(selected["uri"], negative=True)
        state.update(corrupt=False, absent=True)
        before = calls["beta/resources/read"]
        read(selected["uri"], negative=True)
        assert calls["beta/resources/read"] == before
        state.update(absent=False, duplicate=True)
        limited = request("resources/list")
        assert not own(limited["resources"], b) and b in str(limited["_meta"])
        state.update(duplicate=False, lost=True)
        partial = request("resources/list")
        h.check(
            "ambiguous or offline source isolated",
            not own(partial["resources"], a)
            and own(partial["resources"], b)
            and a in str(partial["_meta"]),
        )
        state["lost"] = False
        h.admin(
            "/v1/bindings",
            {
                "action": "rotate",
                "account": provider,
                "fields": {"token": tokens["next"]},
            },
        )
        read(alpha["uri"], negative=True)
        request("resources/templates/list", {"cursor": cursor}, negative=True)
        new_docs = own(request("resources/list")["resources"], a)
        active = next(row["uri"] for row in new_docs if row["name"].endswith("Manual"))
        assert "alpha-next" in str(read(active))
        h.check(
            "credential rotation invalidates cursor and reads", active != alpha["uri"]
        )
        # A multi-method stream must report only the authorized origin.
        conn = http.client.HTTPConnection("127.0.0.1", h.port, timeout=10)
        listen = packet(
            "subscriptions/listen",
            {
                "notifications": {
                    "promptsListChanged": True,
                    "resourcesListChanged": True,
                    "resourceSubscriptions": [active],
                }
            },
        )
        conn.request(
            "POST",
            "/mcp",
            json.dumps(listen),
            {
                "Authorization": "Bearer " + user,
                "Mcp-Method": "subscriptions/listen",
                "Mcp-Protocol-Version": V,
                "Content-Type": "application/json",
                "Accept": "application/json, text/event-stream",
            },
        )
        stream = conn.getresponse()

        def event():
            while row := stream.readline():
                if row.startswith(b"data:"):
                    return json.loads(row[5:])

        ack = event()
        assert ack["params"]["notifications"] == listen["params"]["notifications"]
        state["version"] = 2
        changes = [event() for _ in range(3)]
        assert {x["method"] for x in changes} == {
            "notifications/prompts/list_changed",
            "notifications/resources/list_changed",
            "notifications/resources/updated",
        }
        assert any(x["params"].get("uri") == active for x in changes)
        h.cli(
            "policy", "remove", "member:alex", "source", "upstream/alpha.user.default"
        )
        assert event()["id"] == 1
        stream.close()
        conn.close()
        read(active, negative=True)
        h.check("commit notifications and revocation", True)
        assert h.request("/v1/skills/manifest", remote=True, token=user)["skills"] == []
        selected = own(request("skills/list")["skills"], b)[0]
        proposal = request(
            "tools/call",
            {
                "name": "link_skill_proposal",
                "arguments": {
                    "action": "import-upstream",
                    "uri": selected["uri"],
                    "name": "handbook",
                    "expected": "*",
                },
            },
        )["structuredContent"]
        assert (
            proposal["status"] == "review-required"
            and not h.cli("skills", "search", "handbook")["skills"]
        )
        state["version"] = 3
        approve(proposal, 409)
        h.check(
            "changed upstream invalidates approval",
            not h.cli("skills", "search", "handbook")["skills"],
        )
        refreshed = own(request("skills/list")["skills"], b)[0]
        proposal = request(
            "tools/call",
            {
                "name": "link_skill_proposal",
                "arguments": {
                    "action": "import-upstream",
                    "uri": refreshed["uri"],
                    "name": "handbook",
                    "expected": "*",
                },
            },
        )["structuredContent"]
        approve(proposal)
        imported = h.cli("skills", "show", "handbook")
        h.check(
            "separate reviewed publication",
            any(f["digest"] == sha(FILES[BIN]) for f in imported["files"])
            and not list(client.rglob("SKILL.md")),
        )
        h.admin(
            "/api/gateway/manage",
            {"action": "remove", "slug": "beta", "confirm": "tools.beta.user.default"},
        )
        read(selected["uri"], negative=True)
        h.admin(
            "/v1/apps/import/mcp",
            {"name": "Native", "slug": "native", "url": base + "/native"},
        )
        grant("alex", "app", "native")
        grant("alex", "source", "upstream/native")
        native_docs = own(request("resources/list")["resources"], "native")
        assert any("native-none-3-item" in str(read(r["uri"])) for r in native_docs)
        h.check(
            "imported native connector",
            bool(native_docs) and calls["unexpected-command"] == 0,
        )
        state["too_large"] = True
        read(
            next(r["uri"] for r in native_docs if r["name"].endswith("Manual")),
            negative=True,
        )
        state["too_large"] = False
        h.check("oversized resource refused", True)
        h.evidence.update(
            upstreamCalls=dict(calls),
            sourceMap={a: "modern", b: "legacy"},
            attachment=sha(FILES[BIN]),
        )
        h.save(sys.argv[2])
    mock.shutdown()
