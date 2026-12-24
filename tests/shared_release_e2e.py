"""Release gate for #102. Failure matrix in shared_release_matrix.md.

One gateway and independent clean homes. Record only fixed labels, counts and
timings. Child receipts are checked locally and are never embedded as raw logs.
"""

import argparse
import base64
import http.server
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub

os.umask(0o077)
HERE = Path(__file__).resolve().parent
parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("output", type=Path)
mode = parser.add_mutually_exclusive_group()
mode.add_argument("--integrated-only", action="store_true")
mode.add_argument(
    "--companion-receipts",
    type=Path,
    help="Check companion results from the same CI invocation instead of running them again",
)
args = parser.parse_args()
binary = args.binary.resolve()
start = time.monotonic()
proof = {
    "version": 1,
    "result": "fail",
    "scenarios": {},
    "timingMs": {},
    "routes": {},
    "upstream": {},
}
states = proof["scenarios"]
timing = proof["timingMs"]
counts = Counter()
unknowns = []
keys = {
    who: secrets.token_hex(26) for who in ["engineering", "support", "robot", "rotated"]
}
TEAM = "tools.journal.user.default."
meta = {
    "_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    }
}
PUBLISHER = "engineering"
SUPPORT = "support"
LOCAL = r"""
import json,sys
from pathlib import Path
for line in sys.stdin:
    req=json.loads(line)
    if "id" not in req:continue
    method=req["method"]
    if method=="initialize":
        result={"protocolVersion":"2025-11-25","serverInfo":{"name":"Journal","version":"1"},"capabilities":{"tools":{}}}
    elif method=="tools/list":
        result={"tools":[{"name":name,"description":"Local read only","inputSchema":{"type":"object","properties":{}},"annotations":{"readOnlyHint":True}} for name in ["read","privateIndex"]]}
    elif method=="tools/call":
        name=req["params"]["name"]
        with Path(sys.argv[1]).open("a") as out:out.write(name+"\n")
        result={"content":[{"type":"text","text":"private-local-ok"}]}
    else:result={}
    print(json.dumps({"id":req["id"],"jsonrpc":"2.0","result":result}),flush=True)
"""


def checkpoint(label, condition):
    states[label] = "pass" if condition else "fail"
    assert condition, label
    print("PASS", label, flush=True)


def elapsed(since):
    return round((time.monotonic() - since) * 1000)


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, data):
        body = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def actor(self):
        header = self.headers.get("Authorization")
        return next(
            (name for name, token in keys.items() if header == "Bearer " + token),
            "unknown",
        )

    def do_GET(self):
        if self.path == "/rest":
            role = self.actor()
            counts["rest-" + role] += 1
            return self.reply({"actor": "rest-" + role})
        self.send_error(404)

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/graph":
            if "__schema" in req.get("query", ""):
                return self.reply(
                    {
                        "data": {
                            "__schema": {
                                "queryType": {"name": "Query"},
                                "mutationType": None,
                                "types": [
                                    {
                                        "name": "Query",
                                        "kind": "OBJECT",
                                        "fields": [
                                            {
                                                "name": "who",
                                                "args": [],
                                                "type": {
                                                    "name": "String",
                                                    "kind": "SCALAR",
                                                },
                                            }
                                        ],
                                    }
                                ],
                            }
                        }
                    }
                )
            role = self.actor()
            counts["graphql-" + role] += 1
            return self.reply({"data": {"who": "graph-" + role}})
        if "id" not in req:
            self.send_response(202)
            self.end_headers()
            return
        method = req["method"]
        if method == "tools/call":
            role = self.actor()
            name = req["params"]["name"]
            counts["http-" + ("write" if name == "write" else "read") + "-" + role] += 1
            result = {"content": [{"type": "text", "text": "team-" + role}]}
        elif method == "tools/list":
            result = {
                "tools": [
                    {
                        "name": name,
                        "description": "Shared journal " + name,
                        "inputSchema": {"type": "object", "properties": {}},
                        "annotations": {"readOnlyHint": name == "read"},
                    }
                    for name in ["read", "write"]
                ]
            }
        elif method == "server/discover":
            result = {
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
            }
        else:
            result = {
                "protocolVersion": "2025-11-25",
                "serverInfo": {"name": "Journal", "version": "1"},
                "capabilities": {"tools": {}},
            }
        self.reply({"id": req["id"], "jsonrpc": "2.0", "result": result})


def packet(method, params=None, modern=False):
    return {
        "jsonrpc": "2.0",
        "id": 11,
        "method": method,
        "params": {**(params or {}), **(meta if modern else {})},
    }


def operation(name, /, **data):
    return {"name": name, "arguments": data}


def call(path):
    return operation("call", calls={"path": path, "input": {}})


def command(home, *argv, input=None, bad=False, local=False):
    env = {
        k: v for k, v in os.environ.items() if not k.startswith(("LINK_", "EXECUTOR_"))
    }
    env.update(
        HOME=str(home), LINK_DATA_DIR=str(home / "data"), LINK_KEY_STORAGE="file"
    )
    if local:
        env.update(LINK_GATEWAY_TOKEN=private.owner)
    p = subprocess.run(
        [binary, *argv],
        cwd=home,
        env=env,
        capture_output=True,
        text=True,
        input=input,
        timeout=25,
        check=False,
    )
    for value in unknowns:
        assert value not in p.stdout + p.stderr
    if bad:
        assert (
            p.returncode != 0 or '"error"' in p.stdout or '"isError":true' in p.stdout
        )
        return True
    if p.returncode:
        raise AssertionError(("command", argv[0], "exit", p.returncode))
    return json.loads(p.stdout)


def stdio(home, msg, mode="codemode", local=False, bad=False):
    return command(
        home,
        "mcp",
        "--remote",
        "local" if local else "work",
        "--tool-mode",
        mode,
        input=json.dumps(msg) + "\n",
        local=local,
        bad=bad,
    )


def pair(hub, home, user):
    invite = hub.workspace("invite", member=user, profile="worker")["invite"]
    unknowns.append(invite)
    return command(
        home,
        "remote",
        "add",
        "work",
        hub.origin,
        "--device",
        home.name,
        "--ca-file",
        hub.root / "tls.pem",
        input=invite,
    )


def tool(home, params, local=False):
    result = stdio(home, packet("tools/call", params), local=local)
    if "result" not in result:
        raise AssertionError(
            ("no tool result", params["name"], result.get("error", {}).get("code"))
        )
    return result["result"]


def login():
    code = hub.cli("browser-login")["code"]
    unknowns.append(code)
    hdr, _ = hub.request(
        "/session",
        urlencode({"code": code}).encode(),
        remote=True,
        headers={"Origin": hub.origin},
        raw=True,
    )
    cookie = hdr["Set-Cookie"].split(";")[0]
    unknowns.append(cookie)
    return {
        "Cookie": cookie,
        "Origin": hub.origin,
        "Content-Type": "application/x-www-form-urlencoded",
    }


def prepare(url, action):
    unknowns.append(url)
    assert url.startswith(hub.origin + "/")
    path = urlsplit(url).path
    _, html = hub.request(path, headers=browser, remote=True, raw=True)
    csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', html)[1].decode()
    unknowns.append(csrf)

    def submit(status):
        hub.request(
            path,
            urlencode({"csrf": csrf, "action": action}).encode(),
            headers=browser,
            remote=True,
            status=status,
            raw=True,
        )

    return submit


def approve(plan):
    assert plan["status"] == "review-required"
    submit = prepare(plan["reviewUrl"], "approve")
    submit(200)
    submit(410)


def publish(ref, previous="*", name="guide", body="Stable", delete=False):
    top = f"---\nname: {name}\ndescription: Runbook\n---\n{body}"
    files = [
        {"path": p, "data": base64.b64encode(s.encode()).decode()}
        for p, s in [("SKILL.md", top), ("references/page.md", ref)]
    ]
    request = {
        "action": "delete" if delete else "import",
        "name": name,
        "expected": previous,
    }
    if not delete:
        request["files"] = files
    plan = tool(a, operation("link_skill_proposal", **request))
    assert not plan.get("isError")
    approve(plan["structuredContent"])
    return None if delete else hub.cli("skills", "show", name)


def grant(who, kind, target):
    hub.cli("policy", "set", who, kind, target, "--effect", "allow")


def link_accounts():
    hub.admin(
        "/v1/apps/import/openapi",
        {
            "name": "SupportDesk",
            "slug": "rest",
            "spec": json.dumps(
                {
                    "openapi": "3.0.3",
                    "servers": [{"url": base}],
                    "paths": {"/rest": {"get": {"operationId": "who"}}},
                }
            ),
        },
    )
    hub.admin(
        "/v1/apps/import/graphql",
        {"name": "EngineeringGraph", "slug": "graph", "endpoint": base + "/graph"},
    )
    for role in [PUBLISHER, SUPPORT, "robot"]:
        account = hub.admin(
            "/v1/accounts",
            {
                "label": "synthetic",
                "provider": "test",
                "hosts": ["127.0.0.1"],
                "method": "token",
                "fields": {"token": keys[role]},
            },
        )["id"]
        accounts[role] = account
        grant("member:" + role, "account", account)
        for app in ["journal", "rest", "graph"]:
            hub.admin(
                "/v1/bindings",
                {
                    "action": "set",
                    "subject": role,
                    "app": app,
                    "account": account,
                    "requirement": "remote",
                    "kind": "service" if role == "robot" else "personal",
                },
            )


def local_install():
    fixture = b / "mock.py"
    fixture.write_text(LOCAL)
    private.admin(
        "/api/gateway/manage",
        {
            "action": "add",
            "slug": "journal",
            "config": {
                "label": "Journal",
                "transport": "stdio",
                "command": sys.executable,
                "args": ["-I", str(fixture), str(counter)],
            },
        },
    )
    private.cli("refresh", "journal")


def observed():
    return counter.read_text().splitlines() if counter.exists() else []


def roster(home, local=False):
    result = tool(home, operation("search", query="journal"), local)
    return sorted(
        item["path"]
        for item in result["structuredContent"]["items"]
        if item["path"].startswith(TEAM)
    )


def sync(*flags):
    return command(
        b,
        "--remote",
        "work",
        "skills",
        "sync",
        "--dir",
        b / "active",
        "--source",
        "standalone",
        *flags,
    )


def browser_rpc(token, op):
    return hub.rpc(token, "tools/call", op, endpoint="/mcp?elicitation_mode=browser")[
        "result"
    ]


def rejection(r):
    return (
        r.get("isError") is True
        or "error" in r
        or r.get("structuredContent", {}).get("execution", {}).get("ok") is False
    )


def integrated():
    global browser
    t = time.monotonic()
    archive = tmp / "release.mlb"
    archive_key = tmp / "archive.key"
    vault = hub.data / "keys.json"
    private.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    hub.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    target.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    with hub.running():
        legacy = hub.cli(
            "profiles", "create", "worker", "--allow", "journal,rest,graph"
        )["token"]
        unknowns.extend(
            [legacy, hub.owner, target.owner, private.owner, *keys.values()]
        )
        before = hub.rpc(legacy, endpoint="/mcp/worker")["result"]
        workspace = hub.cli("workspace", "init")["workspace"]
        checkpoint(
            "existing-profile-upgrade",
            before == hub.rpc(legacy, endpoint="/mcp/worker")["result"],
        )
        for user in [PUBLISHER, SUPPORT, "robot"]:
            hub.cli(
                "workspace",
                "add",
                user,
                "--role",
                "service" if user == "robot" else "member",
            )
        for role in [PUBLISHER, SUPPORT]:
            hub.cli("workspace", "group", role)
            hub.cli("workspace", "join", role, "--group", role)
            grant("group:" + role, "app", "journal")
            grant("group:" + role, "skill", "standalone/guide")
        grant("group:engineering", "app", "graph")
        grant("group:support", "app", "rest")
        grant("group:engineering", "skill", "standalone/design")
        for right in ["connections", "publish"]:
            grant("member:engineering", "admin", right)
        grant("member:robot", "app", "journal")
        pair(hub, a, PUBLISHER)
        browser = login()
        proposal = tool(
            a,
            operation(
                "link_connections",
                action="add",
                slug="journal",
                label="Journal",
                url=base + "/mcp",
            ),
        )["structuredContent"]
        assert not roster(a)
        approve(proposal)
        guide = publish("first")
        hidden = publish("only engineering", name="design", body="private-note")
        checkpoint(
            "independent-review",
            hub.cli("skills", "show", "guide")["revision"] == guide["revision"],
        )
        link_accounts()
        hub.cli("access", TEAM + "read", "approve")
        hub.cli("access", TEAM + "write", "ask")
        timing["gatewayAndFirstPublisher"] = elapsed(t)
        t = time.monotonic()
        with private.running():
            local_install()
            second = pair(hub, b, SUPPORT)
            bob = hub.enroll(SUPPORT, "browser")
            service = hub.enroll("robot", "automation")
            unknowns.extend([bob["token"], service["token"]])
            checkpoint(
                "second-device",
                second["workspace"] == workspace
                and second["subject"] == SUPPORT
                and service["caller"]["role"] == "service",
            )
            local_names = roster(b, True)
            network_names = roster(b)
            proof["routes"] = {
                "private": {
                    "label": "Journal",
                    "transport": "stdio",
                    "tools": local_names,
                },
                "team": {
                    "label": "Journal",
                    "transport": "http",
                    "tools": network_names,
                },
            }
            assert (
                hub.cli(
                    "proposal",
                    "--file",
                    "-",
                    stdin=json.dumps({"action": "inspect", "slug": "journal"}),
                )["current"]["label"]
                == "Journal"
            )
            assert any(
                c["label"] == "Journal · " + c["scope"] and c["transport"] == "stdio"
                for c in private.admin("/api/gateway/catalog")["servers"]
            )
            checkpoint(
                "same-name-distinct-inventories",
                local_names == [TEAM + "privateIndex", TEAM + "read"]
                and network_names == [TEAM + "read", TEAM + "write"],
            )
            assert "private-local-ok" in str(tool(b, call(TEAM + "read"), True))
            assert "team-support" in str(tool(b, call(TEAM + "read")))
            timing["secondMachineFirstRead"] = elapsed(t)
            checkpoint(
                "local-and-shared-read",
                observed() == ["read"] and counts["http-read-support"] == 1,
            )
            assert "team-engineering" in str(tool(a, call(TEAM + "read")))
            assert "team-robot" in str(
                hub.rpc(service["token"], "tools/call", call(TEAM + "read"))
            )
            checkpoint(
                "mcp-actor-identity",
                counts["http-read-engineering"] == counts["http-read-robot"] == 1,
            )
            assert "rest-support" in str(tool(b, call("tools.rest.who")))
            assert "graph-engineering" in str(tool(a, call("tools.graph.query.who")))
            checkpoint(
                "openapi-graphql-identity",
                counts["rest-support"] == counts["graphql-engineering"] == 1,
            )
            allowed = tool(b, operation("search", query="who"))
            assert "tools.graph" not in str(allowed)
            assert "tools.rest" not in str(tool(a, operation("search", query="who")))
            hidden_ref = "skill://standalone/design/SKILL.md"
            protected = stdio(b, packet("resources/read", {"uri": hidden_ref}, True))
            assert "error" in protected
            catalog = stdio(b, packet("skills/list", modern=True))
            checkpoint(
                "no-hidden-tools-or-skill-metadata",
                all(
                    word not in str(catalog) + str(protected)
                    for word in [
                        "only engineering",
                        "private-note",
                        hidden["revision"],
                        "standalone/design",
                    ]
                ),
            )
            current = stdio(
                a,
                packet(
                    "resources/read",
                    {"uri": "skill://standalone/guide/references/page.md"},
                    True,
                ),
            )
            checkpoint(
                "remote-only-reads",
                "first" in str(current) and not list(a.rglob("SKILL.md")),
            )
            assert sync("--dry-run")["downloads"] == 0 and not (b / "active").exists()
            assert sync()["downloads"] == 1 and sync()["downloads"] == 0
            ref = b / "active" / "guide" / "references" / "page.md"
            old = (ref.parent.parent / "SKILL.md").read_bytes()
            guide = publish("second", guide["etag"])
            checkpoint(
                "reference-only-refresh",
                sync()["downloads"] == 1
                and ref.read_text() == "second"
                and (ref.parent.parent / "SKILL.md").read_bytes() == old,
            )
            ref.write_text("local")
            guide = publish("third", guide["etag"], body="Published change")
            checkpoint(
                "conflict-survives-force",
                "conflict" in str(sync("--force")) and ref.read_text() == "local",
            )
            ref.write_text("second")
            assert sync()["downloads"] == 1 and ref.read_text() == "third"
            publish("", guide["etag"], delete=True)
            checkpoint(
                "removal-and-quarantine",
                "quarantine" in str(sync()) and not ref.exists(),
            )
            removed = hub.cli("skills", "history", "guide")["versions"][0]
            publish("fresh", removed["etag"], name="guide")
            assert sync()["downloads"] == 1
            for mode in ["codemode", "direct", "per-app"]:
                op = {
                    "codemode": call(TEAM + "read"),
                    "direct": operation("journal__user__default__read"),
                    "per-app": operation(
                        "journal__user__default", tool="read", input={}
                    ),
                }[mode]
                for modern in [False, True]:
                    assert "team-support" in str(
                        stdio(b, packet("tools/call", op, modern), mode)
                    ), (mode, modern)
                assert "team-support" in str(
                    hub.rpc(
                        bob["token"],
                        "tools/call",
                        op,
                        endpoint="/mcp?tool_mode=" + mode,
                    )
                )
            checkpoint(
                "two-protocols-three-tool-surfaces", counts["http-read-support"] == 10
            )
            batch = tool(
                b,
                operation(
                    "call",
                    calls=[
                        {"path": TEAM + "read", "input": {}},
                        {"path": "tools.rest.who", "input": {}},
                    ],
                ),
            )
            assert "team-support" in str(batch) and "rest-support" in str(batch)
            nested = tool(
                b,
                operation(
                    "execute", code="return await tools.journal.user.default.read({})"
                ),
            )
            checkpoint(
                "nested-and-batched-routing",
                "team-support" in str(nested) and counts["http-read-support"] == 12,
            )
            hub.admin(
                "/v1/bindings",
                {
                    "action": "rotate",
                    "account": accounts[SUPPORT],
                    "fields": {"token": keys["rotated"]},
                },
            )
            checkpoint(
                "targeted-credential-rotation",
                "team-rotated" in str(tool(b, call(TEAM + "read")))
                and "team-engineering" in str(tool(a, call(TEAM + "read"))),
            )
            pending = browser_rpc(bob["token"], call(TEAM + "write"))[
                "structuredContent"
            ]
            assert pending["status"] == "approval-required"
            request = pending["requestId"]
            submit = prepare(pending["approvalUrl"], "accept")
            resume = operation(
                "resume", requestId=request, response={"action": "accept"}
            )
            hub.cli("backup", "keygen", "--key-file", archive_key)
            saved = hub.cli("backup", "create", archive, "--key-file", archive_key)
            checkpoint(
                "pending-snapshot",
                saved["credentials"] >= 3 and saved["integrity"] == "ok",
            )
            hub.cli("workspace", "leave", SUPPORT, "--group", SUPPORT)
            submit(410)
            assert rejection(browser_rpc(bob["token"], resume))
            hub.cli("workspace", "revoke-all", SUPPORT)
            assert stdio(b, packet("tools/call", resume), bad=True)
            assert stdio(b, packet("tools/call", call(TEAM + "write")), bad=True)
            checkpoint(
                "no-private-fallback-after-revocation",
                observed() == ["read"]
                and not any(v for k, v in counts.items() if "write" in k),
            )
    checkpoint(
        "offline-start", sync("--offline")["offline"] and ref.read_text() == "fresh"
    )
    with hub.running(), private.running():
        assert stdio(b, packet("tools/call", resume), bad=True)
        assert observed() == ["read"]
        submit(410)
        assert "private-local-ok" in str(tool(b, call(TEAM + "read"), True))
        checkpoint("private-read-survives-reconnect", observed() == ["read", "read"])
        assert "team-engineering" in str(tool(a, call(TEAM + "read")))
        hub.request("/v1/me", token=bob["token"], remote=True, status=401, raw=True)
        command(b, "remote", "remove", "work")
        hub.cli("workspace", "join", SUPPORT, "--group", SUPPORT)
        fresh = pair(hub, b, SUPPORT)
        assert fresh["deviceId"] != second["deviceId"]
        assert rejection(tool(b, resume))
        browser = login()
        submit(410)
        hub.request(
            urlsplit(pending["approvalUrl"]).path,
            headers=browser,
            remote=True,
            status=410,
            raw=True,
        )
        assert "team-rotated" in str(tool(b, call(TEAM + "read")))
        checkpoint(
            "old-approval-rejected-after-new-pairing",
            observed() == ["read", "read"]
            and not any(v for k, v in counts.items() if "write" in k),
        )
        assert not list(a.rglob("SKILL.md"))
    hub.cli(
        "backup",
        "restore",
        archive,
        "--to",
        target.data,
        "--key-file",
        archive_key,
        "--vault-key-file",
        vault,
    )
    target.cli("backup", "activate", "--confirm", saved["id"], "--source-offline")
    with target.running():
        for token in [bob["token"], service["token"]]:
            target.request("/v1/me", token=token, remote=True, status=401, raw=True)
        target.cli("workspace", "leave", SUPPORT, "--group", SUPPORT)
        valid = target.enroll(PUBLISHER, "replacement")["token"]
        assert "team-engineering" in str(
            target.rpc(valid, "tools/call", call(TEAM + "read"))
        )
        restored = target.rpc(valid, "tools/call", resume)["result"][
            "structuredContent"
        ]
        checkpoint(
            "no-restored-approval",
            restored["status"] == "unavailable"
            and restored["reason"] == "not-found"
            and restored["requestId"] == request
            and not restored.get("pending"),
        )
        checkpoint(
            "restore-never-revives-old-session",
            not any(v for k, v in counts.items() if "write" in k)
            and observed() == ["read", "read"],
        )
    counts["local-read"] = len(observed())
    counts["local-fallback"] = len(observed()) - 2
    counts["team-writes"] = sum(
        v for k, v in counts.items() if k.startswith("http-write")
    )
    checkpoint("only-intended-accounts", all("unknown" not in k for k in counts))


def companions():
    for name, file, checks in [
        ("package-upgrade", "upgrade", ["passed"]),
        (
            "private-packages",
            "packages",
            [
                "git pinned despite branch movement",
                "atomic activation and pin",
                "two personal identities",
                "lost dependency denies dependent execution",
            ],
        ),
        (
            "work-limits",
            "limits",
            [
                "direct and batch share budget",
                "JS loop same per-call charge",
                "uncertain write never replayed",
                "persistent failure isolated",
            ],
        ),
        (
            "upstream-content",
            "upstream",
            [
                "qualified prompt resource and skill reads",
                "no eager supporting files",
                "changed upstream invalidates approval",
                "commit notifications and revocation",
            ],
        ),
        (
            "combined-hybrid-endpoint",
            "combined",
            [
                "no private inventory on hub",
                "one exact transfer",
                "stale team approval never rerouted after fresh pairing",
                "tasks pinned to original source",
            ],
        ),
        (
            "client-installers",
            "clients",
            [
                "pinned after changing global default",
                "disconnect only managed data",
                "late handshake failure restored all configurations",
                "shared directory avoids duplicate installation",
            ],
        ),
        (
            "automatic-sync",
            "watch",
            [
                "one download for two agents",
                "three surfaces converge without downgrade",
                "short lived bridge revalidates before exit",
                "revocation before activation",
            ],
        ),
        (
            "subscriptions",
            "subscription",
            [
                "legacy and modern requested events only",
                "multiplexed local and proxy stdio with cancellation",
                "bounded streams and cleanup",
                "revocation terminates prior view",
            ],
        ),
        ("silent-renewal", "gateway", ["single_flight_refresh", "credential_rotation"]),
        (
            "consent-callback-and-reauthorization",
            "remote_auth",
            [
                "restart and replay",
                "revoked requests consent",
                "rotated grant used",
                "removed actor cannot finish sign-in",
            ],
        ),
        (
            "durable-browser-approval",
            "review",
            [
                "single claim",
                "receipt survives restart",
                "decline, expiry and revocation stop writes",
            ],
        ),
        (
            "multi-round-input",
            "mcp_versions",
            ["legacy interleaved two rounds", "modern discovery", "cancel"],
        ),
        (
            "interrupted-backup-rollback",
            "backup",
            [
                "single-writer handoff and authenticated rollback",
                "cancelled snapshot did not publish",
            ],
        ),
    ]:
        states[name] = "unsupported"
        if args.integrated_only:
            continue
        if args.companion_receipts:
            receipt = args.companion_receipts / (file.replace("_", "-") + "-e2e.json")
            data = json.loads(receipt.read_text())
            checkpoint(name, all(data.get(k) for k in checks))
            continue
        path = tmp / (file + ".json")
        options = ["--output"] if file == "gateway" else []
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("LINK_", "EXECUTOR_"))
        }
        env.update(LINK_KEY_STORAGE="file", HOME=str(tmp))
        result = subprocess.run(
            [sys.executable, HERE / (file + "_e2e.py"), binary, *options, path],
            env=env,
            cwd=tmp,
            capture_output=True,
            check=False,
            timeout=300,
        )
        assert result.returncode == 0, ("companion failed", name)
        data = json.loads(path.read_text())
        checkpoint(name, all(data.get(k) for k in checks))


def emit():
    proof["upstream"] = dict(counts)
    timing["total"] = elapsed(start)
    schema = json.loads((HERE / "shared_release.schema.json").read_text())
    assert set(proof) == set(schema["required"])
    assert all(
        re.fullmatch(r"[a-z0-9-]+", n)
        and v in schema["properties"]["scenarios"]["additionalProperties"]["enum"]
        for n, v in states.items()
    )
    assert all(
        re.fullmatch("[a-z0-9-]+", n) and isinstance(count, int) and count >= 0
        for n, count in counts.items()
    )
    for route in proof["routes"].values():
        assert route["label"] == "Journal"
        assert all(re.fullmatch(r"[a-zA-Z0-9._-]+", path) for path in route["tools"])
    raw = json.dumps(proof, sort_keys=True, indent=2) + "\n"
    for v in [
        "Bearer ",
        "device_",
        "invite_",
        "https://",
        "http://",
        "/Users/",
        "/home/",
        "/tmp/",
        "private-note",
        str(tmp),
        str(Path.home()),
        *unknowns,
    ]:
        assert v not in raw, "A canary or private location reached the receipt"
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(raw)


with tempfile.TemporaryDirectory() as name:
    tmp = Path(name).resolve()
    a, b, server, restore = (
        tmp / x for x in ["machine-a", "machine-b", "server", "restored"]
    )
    for path in (a, b, server, restore):
        path.mkdir()
    counter = b / "observed.txt"
    accounts = {}
    for item in [
        "hosted-clients",
        "subscriptions",
        "client-installers",
        "combined-hybrid-endpoint",
        "cloudflare-host",
        "private-tailnet",
        "public-dns",
    ]:
        states[item] = "unsupported"
    states["release-journey"] = "fail"
    try:
        with (
            Hub(server, binary) as hub,
            Hub(b, binary, public=False) as private,
            Hub(restore, binary) as target,
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as api,
        ):
            threading.Thread(target=api.serve_forever, daemon=True).start()
            base = f"http://127.0.0.1:{api.server_port}"
            try:
                integrated()
            finally:
                api.shutdown()
        companions()
        states["release-journey"] = (
            "pass" if not args.integrated_only else "unsupported"
        )
        proof["result"] = "pass"
    finally:
        emit()
