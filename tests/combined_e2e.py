"""#97. One stdio session, two colliding Journals, independent counters.

Stop if the hub learns the laptop identity or inventory, a name silently
falls back, a cross-context value moves without exact consent, an old handle
survives an account change, or either origin runs a held write.
"""

import contextlib
import hashlib
import http.server
import json
import os
import re
import secrets
import select
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub, Proxy

os.umask(0o077)
marker = "only-on-this-device-" + secrets.token_hex(16)
account = secrets.token_hex(32)
events = Counter()
wire = Counter()
started = threading.Event()
waiting = threading.Event()
hold = False
PREFIX = "tools.journal.user.default."
HOP = "io.github.novnski.link/hops"
ORIGIN = "io.github.novnski.link/origin"
META = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientCapabilities": {},
}
LOCAL = r"""
import json,sys
from pathlib import Path
for line in sys.stdin:
 r=json.loads(line)
 if "id" not in r:continue
 m=r["method"]
 if m=="initialize":result={"protocolVersion":"2025-11-25","serverInfo":{"name":"Journal","version":"1"},"capabilities":{"tools":{}}}
 elif m=="tools/list":result={"tools":[{"name":name,"description":"Laptop "+name,"inputSchema":{"type":"object","properties":{}},"annotations":{"readOnlyHint":True}} for name in ["read","laptopOnly"]]}
 elif m=="tools/call":
    with Path(sys.argv[1]).open("a") as f:f.write(r["params"]["name"]+"\n")
    result={"content":[{"type":"text","text":"MARKER"}]}
 else:result={}
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
"""


class Boundary(Proxy):
    def observe(self, payload):
        data = self.path.encode() + payload + str(self.headers).encode()
        wire["requests"] += 1
        if self.path == "/api/gateway/auth/refresh":
            wire["refresh"] += 1
        if marker.encode() in data:
            wire["marker"] += 1
        if any(
            s.encode() in data
            for s in [local.owner, "laptopOnly", "laptop-secret", str(local.data)]
        ):
            wire["leak"] += 1


class Remote(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        msg = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if "id" not in msg:
            self.send_response(202)
            self.end_headers()
            return
        method = msg["method"]
        if method == "tools/list":
            result = {
                "tools": [
                    {
                        "name": name,
                        "description": "Shared " + name,
                        "annotations": {"readOnlyHint": name != "write"},
                        "inputSchema": {
                            "type": "object",
                            "properties": {"text": {"type": "string"}}
                            if name == "receive"
                            else {},
                        },
                    }
                    for name in ["read", "write", "receive"]
                ]
            }
        elif method == "tools/call":
            op = msg["params"]["name"]
            events[op] += 1
            if hold and op == "read":
                started.set()
                waiting.wait(5)
            if self.headers.get("Authorization") != "Bearer " + account:
                events["wrong-identity"] += 1
            if op == "receive" and msg["params"]["arguments"] == {"text": marker}:
                events["approved-value"] += 1
            result = {"content": [{"type": "text", "text": "team-" + op}]}
        else:
            result = {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "Journal", "version": "1"},
            }
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(
            json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}).encode()
        )


def allow(kind, key):
    team.cli("policy", "set", "group:support", kind, key, "--effect", "allow")


def pair(home, alias="work"):
    invite = team.workspace("invite", member="alex", profile="worker")["invite"]
    team.canaries.append(invite)
    return home.cli(
        "remote",
        "add",
        alias,
        team.origin,
        "--device",
        "laptop",
        "--ca-file",
        team.root / "tls.pem",
        stdin=invite,
    )


def install(h, body):
    skill = h.root / "guide"
    skill.mkdir()
    (skill / "SKILL.md").write_text(
        f"---\nname: guide\ndescription: Manual\n---\n{body}"
    )
    h.cli("skills", "import", skill)


def local_log():
    return log.read_text().splitlines() if log.exists() else []


def error(response):
    return "error" in response or response.get("result", {}).get("isError") is True


class Bridge:
    def __init__(self, profile, mode, share=False):
        self.command = [
            local.binary,
            "mcp",
            "--remote",
            "work",
            "--with-local",
            profile,
            "--tool-mode",
            mode,
        ]
        if share:
            self.command.extend(["--transfer-grant", grant])
        self.p = subprocess.Popen(
            self.command,
            env=local.env,
            cwd=local.root,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.seq = 0

    def rpc(self, method, params=None, modern=False):
        self.seq += 1
        body = {
            "jsonrpc": "2.0",
            "id": self.seq,
            "method": method,
            "params": params or {},
        }
        if modern:
            body["params"]["_meta"] = META
        self.p.stdin.write(json.dumps(body) + "\n")
        self.p.stdin.flush()
        assert select.select([self.p.stdout], [], [], 15)[0], "bridge timed out"
        reply = json.loads(self.p.stdout.readline())
        assert reply["id"] == self.seq
        return reply

    def op(self, name, **args):
        return self.rpc("tools/call", {"name": name, "arguments": args})

    def call(self, side, op):
        return self.op(side + "__call", calls={"path": PREFIX + op, "input": {}})

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=7)
        err = self.p.stderr.read()
        team.clean(err)
        self.p.stdout.close()
        self.p.stderr.close()
        assert self.p.returncode == 0, err[:180]


@contextlib.contextmanager
def client(profile="private", mode="codemode", share=False):
    bridge = Bridge(profile, mode, share)
    try:
        response = bridge.rpc(
            "initialize", {"protocolVersion": "2025-11-25", "capabilities": {}}
        )
        assert response["result"]["serverInfo"]["name"] == "Link"
        yield bridge
    finally:
        bridge.close()


def login():
    code = team.cli("browser-login")["code"]
    headers, _ = team.request(
        "/session",
        urlencode({"code": code}).encode(),
        headers={"Origin": team.origin},
        raw=True,
        remote=True,
    )
    return {"Cookie": headers["Set-Cookie"].split(";")[0], "Origin": team.origin}


def take(value):
    return value["result"]["structuredContent"]


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    a, b = root / "private", root / "team"
    a.mkdir()
    b.mkdir()
    log = a / "provider-count"
    grant = a / "transfer.json"
    with (
        Hub(a, sys.argv[1], public=False) as local,
        Hub(b, sys.argv[1]) as team,
        local.running(),
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Remote) as fixture,
    ):
        team.server.RequestHandlerClass = Boundary
        team.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
        threading.Thread(target=fixture.serve_forever, daemon=True).start()
        team.canaries.extend([local.owner, account, marker])
        helper = a / "provider.py"
        helper.write_text(LOCAL.replace("MARKER", marker))
        local.cli("workspace", "init")
        local.admin(
            "/api/gateway/manage",
            {
                "action": "add",
                "slug": "journal",
                "config": {
                    "transport": "stdio",
                    "label": "Journal",
                    "command": sys.executable,
                    "args": ["-I", str(helper), str(log)],
                },
            },
        )
        local.cli("refresh", "journal")
        local.cli("access", PREFIX + "read", "approve")
        install(local, "laptop-secret")
        local.cli(
            "profiles",
            "create",
            "private",
            "--read-only",
            "--allow",
            "journal",
            "--allow-skill",
            "standalone/guide",
        )
        local.cli("profiles", "create", "blank", "--read-only", "--allow", "missing")
        local.cli("profiles", "create", "unsafe", "--allow", "*")
        with team.running():
            team.cli("workspace", "init")
            team.cli("profiles", "create", "worker", "--allow", "journal")
            team.cli("workspace", "group", "support")
            team.cli("workspace", "add", "alex")
            team.cli("workspace", "join", "alex", "--group", "support")
            team.admin(
                "/api/gateway/manage",
                {
                    "action": "add",
                    "slug": "journal",
                    "config": {
                        "transport": "http",
                        "label": "Journal",
                        "endpoint": f"http://127.0.0.1:{fixture.server_port}/mcp",
                        "values": {"token": account},
                        "placements": [
                            {
                                "variable": "token",
                                "carrier": "header",
                                "name": "Authorization",
                                "prefix": "Bearer ",
                            }
                        ],
                    },
                },
            )
            team.cli("refresh", "journal")
            for name in ("read", "receive"):
                team.cli("access", PREFIX + name, "approve")
            team.cli("access", PREFIX + "write", "ask")
            allow("app", "journal")
            allow("account", "saved/tools.journal.user.default")
            allow("skill", "standalone/guide")
            install(team, "team-guide")
            identity = pair(local)
            peer = team.enroll("alex", "peer")["token"]
            team.cli(
                "profiles", "create", "selfcheck", "--read-only", "--allow", "journal"
            )
            pair(team, "self")
            team.cli(
                "mcp",
                "--remote",
                "self",
                "--with-local",
                "selfcheck",
                stdin="",
                fail=True,
            )
            local.cli(
                "mcp", "--remote", "work", "--with-local", "unsafe", stdin="", fail=True
            )
            local.cli(
                "mcp",
                "--remote",
                "work",
                "--with-local",
                "private",
                stdin="",
                env={**local.env, "LINK_MCP_PARENT": "1"},
                fail=True,
            )
            with client(mode="direct") as direct, client("blank", "direct") as other:
                listing = direct.rpc("tools/list", modern=True)["result"]["tools"]
                paths = [v["name"] for v in listing]
                local_read = "local__journal__user__default__read"
                team_read = "team__journal__user__default__read"
                other_names = str(other.rpc("tools/list"))
                team.check(
                    "two-client visibility",
                    local_read in paths
                    and team_read in paths
                    and local_read not in other_names
                    and team_read in other_names,
                )
                team.check(
                    "direct route identity",
                    marker in str(direct.op(local_read))
                    and "team-read" in str(direct.op(team_read)),
                )
                team.check(
                    "unnamespaced and repeated hop refused",
                    error(direct.op("journal__user__default__read"))
                    and error(
                        direct.rpc("tools/list", {"_meta": {HOP: ["repeat", "repeat"]}})
                    ),
                )
                team.evidence["routes"] = [
                    {"origin": item["_meta"][ORIGIN]["source"], "name": item["name"]}
                    for item in listing
                    if "journal" in item["name"]
                ]
                for kind in ["resources", "skills"]:
                    values = direct.rpc(kind + "/list", modern=True)["result"][kind]
                    uris = [
                        row["uri"]
                        for row in values
                        if row.get("name", "").endswith("SKILL.md")
                        or row.get("frontmatter", {}).get("name") == "guide"
                    ]
                    assert len(set(uris)) == 2
                    replies = [
                        direct.rpc(
                            "resources/read" if kind == "resources" else "skills/get",
                            {"uri": v},
                            True,
                        )["result"]
                        for v in uris
                    ]
                    if kind == "resources":
                        assert "team-guide" in str(replies) and "laptop-secret" in str(
                            replies
                        )
                    else:
                        assert all("guide" in str(v) for v in replies)
                team.check("distinct skill and resource routes", True)
                assert "laptopOnly" not in str(
                    team.rpc(
                        peer,
                        "tools/call",
                        {"name": "search", "arguments": {"query": "journal"}},
                    )
                )
            with client(mode="per-app") as app:
                assert marker in str(
                    app.op("local__journal__user__default", tool="read", input={})
                )
                assert "team-read" in str(
                    app.op("team__journal__user__default", tool="read", input={})
                )
            with client() as c:
                for source, expected in [("local", marker), ("team", "team-read")]:
                    nested = c.op(
                        source + "__execute",
                        code="return await tools.journal.user.default.read({})",
                    )
                    assert expected in str(nested)
                    pair_result = c.op(
                        source + "__call",
                        calls=[{"path": PREFIX + "read", "input": {}}] * 2,
                    )
                    assert str(pair_result).count(expected) >= 2
                team.check(
                    "source-local nested and batch calls",
                    events["read"] == 5 and len(local_log()) == 5,
                )
                blocked = c.op(
                    "team__execute",
                    code="return await tools.local.journal.user.default.read({})",
                )
                assert marker not in str(blocked)
                assert error(c.op("link_transfer"))
                latest = c.rpc(
                    "tools/call",
                    {
                        "name": "local__call",
                        "arguments": {"calls": {"path": PREFIX + "read", "input": {}}},
                        "task": {},
                    },
                )
                task = latest["result"]["task"]["taskId"]
                assert task.startswith("bridge-")
                for _ in range(50):
                    if (
                        c.rpc("tasks/get", {"taskId": task})["result"]["status"]
                        != "working"
                    ):
                        break
                    time.sleep(0.05)
                assert marker in str(c.rpc("tasks/result", {"taskId": task}))
                assert error(c.rpc("tasks/get", {"taskId": "team__" + task}))
                team.check(
                    "tasks pinned to original source", events["wrong-identity"] == 0
                )
                team.check(
                    "no private inventory on hub", wire["marker"] == wire["leak"] == 0
                )
                hold = True
                task = c.rpc(
                    "tools/call",
                    {
                        "name": "team__call",
                        "arguments": {"calls": {"path": PREFIX + "read", "input": {}}},
                        "task": {},
                    },
                )["result"]["task"]["taskId"]
                try:
                    assert started.wait(4)
                    cancelled = c.rpc("tasks/cancel", {"taskId": task})
                    assert cancelled["result"]["status"] == "cancelled"
                    team.check(
                        "remote cancellation reaches only origin", len(local_log()) == 6
                    )
                finally:
                    hold = False
                    waiting.set()
                assert error(c.op("local__refresh", address="journal"))
                c.op("link_team_refresh", address="journal")
                team.check("refresh selected remote only", wire["refresh"] == 1)
            permitted = {
                "fromProfile": "private",
                "toRemote": "work",
                "deviceId": identity["deviceId"],
                "credentialId": identity["credentialId"],
                "subject": identity["subject"],
                "workspace": identity["workspace"],
                "read": PREFIX + "read",
                "send": PREFIX + "receive",
                "field": "text",
                "contentSha256": hashlib.sha256(marker.encode()).hexdigest(),
                "expiresAt": int(time.time()) + 240,
            }
            for invalid in [
                {"expiresAt": 1},
                {"credentialId": "different"},
                {"subject": "wrong"},
            ]:
                grant.write_text(json.dumps({**permitted, **invalid}))
                with client(share=True) as c:
                    assert error(c.op("link_transfer"))
            team.check(
                "expired and changed transfer identities refused",
                wire["marker"] == 0 and len(local_log()) == 6,
            )
            grant.write_text(json.dumps(permitted))
            with client(share=True) as c:
                assert "team-receive" in str(c.op("link_transfer"))
                assert error(c.op("link_transfer"))
                team.check(
                    "one exact transfer",
                    events["approved-value"] == 1
                    and wire["marker"] == 1
                    and wire["leak"] == 0,
                )
            with client(share=True) as repeated:
                assert error(repeated.op("link_transfer")) and len(local_log()) == 7
            live = Bridge("private", "codemode")
            batch = live.op(
                "team__call", calls=[{"path": PREFIX + "write", "input": {}}] * 2
            )
            paused = take(batch)["execution"]
            handles = [item["requestId"] for item in paused["value"]]
            team.check(
                "independent origin-bound batch handles",
                len(set(handles)) == 2
                and all(key.startswith("bridge-") for key in handles)
                and handles == [row["reference"] for row in paused["toolCalls"]]
                and all(
                    key in batch["result"]["content"][0]["text"] for key in handles
                ),
            )
            for handle in handles:
                cancel = {"requestId": handle, "response": {"action": "cancel"}}
                assert error(live.op("local__resume", **cancel))
                assert "Unknown or inactive origin binding" not in str(
                    live.op("team__resume", **cancel)
                )
            pending = take(live.call("team", "write"))
            request_id = pending["requestId"]
            assert (
                request_id.startswith("bridge-")
                and pending["status"] == "approval-required"
            )
            path = urlsplit(pending["approvalUrl"]).path
            review = login()
            _, form = team.request(path, headers=review, remote=True, raw=True)
            csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', form)[1].decode()
            before = len(local_log())
            resume = {"requestId": request_id, "response": {"action": "accept"}}
            assert error(live.op("local__resume", **resume))
            assert len(local_log()) == before
        try:
            assert error(live.call("team", "write"))
            assert "local__call" in str(live.rpc("tools/list"))
            assert marker in str(live.call("local", "read"))
            team.check(
                "WAN loss keeps local reads and never retries a shared write",
                len(local_log()) == before + 1 and events["write"] == 0,
            )
        finally:
            live.close()
        with team.running():
            team.cli("workspace", "leave", "alex", "--group", "support")
            team.cli("workspace", "revoke", identity["deviceId"])
            with client() as c:
                assert marker in str(c.call("local", "read"))
                assert error(c.call("team", "read"))
                assert error(c.op("team__resume", **resume))
            team.request(
                path,
                urlencode({"action": "accept", "csrf": csrf}).encode(),
                headers=review,
                remote=True,
                status=410,
                raw=True,
            )
            local.cli("remote", "remove", "work")
            team.cli("workspace", "join", "alex", "--group", "support")
            assert pair(local)["deviceId"] != identity["deviceId"]
            with client() as c:
                assert error(c.op("team__resume", **resume)) and error(
                    c.op("local__resume", **resume)
                )
                assert "team-read" in str(c.call("team", "read"))
            team.check(
                "stale team approval never rerouted after fresh pairing",
                len(local_log()) == before + 2
                and events["write"] == 0
                and wire["leak"] == 0,
            )
            team.evidence["upstream"] = {
                "privateReads": len(local_log()),
                "privateFallback": len(local_log()) - before - 2,
                "sharedWrites": events["write"],
                "sharedReads": events["read"],
                "permittedTransfers": events["approved-value"],
                "credentialMismatch": events["wrong-identity"],
            }
            team.clean(json.dumps(team.evidence))
            team.save(sys.argv[2])
        fixture.shutdown()
