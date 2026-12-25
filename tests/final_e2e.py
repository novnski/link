"""Compiled CLI and isolated loopback service. No existing accounts or client files."""

import contextlib
import json
import os
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import tomllib

binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
proof = []
os.umask(0o077)


def check(name, passed):
    if not passed:
        raise AssertionError(name)
    proof.append(name)
    print("PASS", name, flush=True)


def cli(*args, fail=False, stdin=None):
    out = subprocess.run(
        [binary, *args],
        input=stdin,
        cwd=root,
        env=env,
        timeout=12,
        text=True,
        capture_output=True,
        check=False,
    )
    if bool(out.returncode) != fail:
        raise RuntimeError((args[0], out.returncode, out.stderr[:160]))
    if fail:
        return out.stderr
    return json.loads(out.stdout)


def api(path, payload=None, bearer=None, status=200, extra=None, raw=False):
    h = {
        "Content-Type": "application/json",
        "Authorization": "Bearer " + (key if bearer is None else bearer),
        **(extra or {}),
    }
    data = (
        payload
        if isinstance(payload, bytes)
        else json.dumps(payload).encode()
        if payload is not None
        else None
    )
    try:
        r = urlopen(Request(base + path, data, headers=h), timeout=10)
    except HTTPError as e:
        r = e
    with r:
        body = r.read()
        if r.status != status:
            raise RuntimeError((path[:42], r.status, body[:140]))
        return body.decode() if raw or not body else json.loads(body)


def rpc(method, params=None, endpoint="/mcp", bearer=None, **kw):
    return api(
        endpoint,
        {"jsonrpc": "2.0", "id": 11, "method": method, "params": params or {}},
        bearer,
        **kw,
    )


def tool(name, args, endpoint="/mcp", bearer=None):
    result = rpc("tools/call", {"name": name, "arguments": args}, endpoint, bearer)[
        "result"
    ]
    return result.get("structuredContent", result)


def call(path, **args):
    return api("/v1/tools/call", {"calls": {"path": "tools." + path, "input": args}})


def deploy(slug, source):
    return api(
        "/v1/apps",
        {
            "name": slug,
            "slug": slug,
            "files": [{"path": "index.ts", "content": source}],
        },
    )


APP = """
import {defineApp,query,mutation,object,string,router} from "apps";
export default defineApp({}, {tools:router({
ping:query({input:object({})},async()=>42),
write:mutation({approval:"Review <tag> & change",input:object({target:string()})},async(c,a)=>a.target),
prompt:query({input:object({})},async(c)=>c.elicit({message:"Name?",requestedSchema:{type:"object",properties:{name:{type:"string"}}}}))
})});
"""


@contextlib.contextmanager
def service():
    global key
    with subprocess.Popen(
        [binary, "serve"],
        env=env,
        cwd=root,
        stderr=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
    ) as proc:
        try:
            for _ in range(250):
                if proc.poll() is not None:
                    raise RuntimeError(proc.stderr.read(180))
                try:
                    key = (profile / "gateway.token").read_text().strip()
                    if api("/health")["pid"] == proc.pid:
                        break
                except OSError:
                    pass
                time.sleep(0.02)
            else:
                raise RuntimeError("startup timeout")
            yield proc
        finally:
            proc.terminate()
            proc.wait(6)


def links_and_grants():
    import re
    from urllib.parse import urlencode, urlsplit

    def visit(link, fields):
        path = urlsplit(link).path
        page = api(path, bearer="", raw=True)
        csrf = re.search(r'name=csrf value="([a-f0-9]+)"', page)[1]
        api(path, b"csrf=invalid", bearer="", status=403, raw=True)
        reply = api(
            path,
            urlencode({"csrf": csrf, **fields}).encode(),
            bearer="",
            extra={"Content-Type": "application/x-www-form-urlencoded", "Origin": base},
            raw=True,
        )
        api(path, bearer="", status=410, raw=True)
        return page, reply

    deploy(
        "setup",
        """
import {defineApp,defineProvider,router,query,object,string,secrets} from "apps";
const svc=defineProvider({name:"Sample",hosts:["example.test"],auth:{token:secrets({fields:object({secret:string()})})}});
export default defineApp({user:{accounts:{sample:svc}}},{tools:router({test:query({input:object({})},async ctx=>ctx.user.accounts.sample.fields.secret.startsWith("__link_secret"))})});
""",
    )
    result = call("link.accounts.createConnectLink", app="setup", requirement="sample")
    link = result["execution"]["value"]["value"]["connectUrl"]
    page, reply = visit(link, {"label": "Bound", "f0": "synthetic-secret"})
    check(
        "50 setup masked and single-use",
        "type=password" in page
        and "example.test" in page
        and "connected" in reply
        and call("setup.test")["execution"]["value"]["value"],
    )
    pending = tool(
        "execute",
        {"code": 'return await tools.demo.write({target:"<unsafe>"})'},
        "/mcp?elicitation_mode=browser",
    )
    page, reply = visit(pending["approvalUrl"], {"action": "accept"})
    check(
        "50 escaped approval",
        "&lt;unsafe&gt;" in page and "<unsafe>" not in page and "&lt;tag&gt;" in page,
    )
    done = tool("resume", {"requestId": pending["requestId"]})
    check("50 completed program collected", done["execution"]["value"] == "<unsafe>")
    for scope in ["once", "session", "always"]:
        pause = call("demo.write", target="allow")
        cli("approvals", "decide", pause["requestId"], "accept", "--scope", scope)
        grants = cli("approvals", "grants")["grants"]
        if scope == "once":
            check("49 once no grant", not grants)
        else:
            check(
                "49 remembered " + scope,
                grants[0]["scope"] == scope
                and call("demo.write", target="again")["status"] == "completed",
            )
            if scope == "session":
                check("49 visible expiry", grants[0]["expiresAt"] > 0)
                time.sleep(1.1)
                check("49 session expiry", not cli("approvals", "grants")["grants"])
            cli("approvals", "grants", "clear-all")
    p = call("demo.write", target="model")
    tool(
        "resume",
        {
            "requestId": p["requestId"],
            "response": {"action": "accept", "scope": "always"},
        },
    )
    check("49 MCP cannot remember", not cli("approvals", "grants")["grants"])


def forwarding():
    setup = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {"elicitation": {"form": {}}},
        },
    }

    def invocation(op="write"):
        return {
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "call",
                "arguments": {
                    "calls": {
                        "path": "tools.demo." + op,
                        "input": {"target": "go"} if op == "write" else {},
                    }
                },
            },
        }

    with subprocess.Popen(
        [binary, "mcp", "--elicitation-mode", "native"],
        env=env,
        cwd=root,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as child:

        def send(v):
            child.stdin.write(json.dumps(v) + "\n")
            child.stdin.flush()
            return json.loads(child.stdout.readline())

        send(setup)
        check(
            "49 native resume hidden",
            all(
                t["name"] != "resume"
                for t in send({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})[
                    "result"
                ]["tools"]
            ),
        )
        for action, op in [
            ("accept", "write"),
            ("decline", "write"),
            ("cancel", "prompt"),
            ("accept", "prompt"),
        ]:
            q = send(invocation(op))
            check("49 stdio prompt " + action, q["method"] == "elicitation/create")
            done = send(
                {
                    "jsonrpc": "2.0",
                    "id": q["id"],
                    "result": {"action": action, "content": {"name": "fixture"}},
                }
            )
            check(
                "49 inline " + op + " " + action,
                done["id"] == 5
                and done["result"]["structuredContent"]["status"] == "completed",
            )
        child.stdin.close()
        child.wait(4)
    endpoint = base + "/mcp?elicitation_mode=native"
    headers = {
        "Content-Type": "application/json",
        "Authorization": "Bearer " + key,
        "Accept": "application/json, text/event-stream",
    }

    def post(body):
        return urlopen(Request(endpoint, json.dumps(body).encode(), headers), timeout=6)

    with post(setup) as response:
        headers["Mcp-Session-Id"] = response.headers["Mcp-Session-Id"]
    with post([{"jsonrpc": "2.0", "method": "ping", "id": 91}]) as response:
        check("native batch", json.load(response)[0]["id"] == 91)
    with post(invocation()) as events:

        def frame():
            while True:
                line = events.readline()
                if line.startswith(b"data:"):
                    return json.loads(line[5:])
                if not line:
                    raise RuntimeError("SSE closed")

        elicit = frame()
        with post(
            {"jsonrpc": "2.0", "id": elicit["id"], "result": {"action": "accept"}}
        ) as r:
            check("49 SSE answer", r.status == 202)
        check(
            "49 SSE original call resumed",
            frame()["result"]["structuredContent"]["execution"]["ok"],
        )


def extensions():
    import http.server
    import threading

    meta = rpc("server/discover")["result"]
    check("56 discover", meta["protocolVersion"] == "2026-07-28" and meta["ttlMs"] > 0)
    for name in ("Mcp-Protocol-Version", "Mcp-Method", "Mcp-Name"):
        rpc("tools/list", extra={name: "bogus"}, status=400, raw=True)
    check("56 reject mismatched headers", True)

    def task(code):
        return rpc(
            "tools/call",
            {"name": "execute", "arguments": {"code": code}, "task": {"ttl": 60000}},
        )["result"]["task"]["taskId"]

    running = task("for (;;) {}")
    check(
        "56 poll",
        rpc("tasks/get", {"taskId": running})["result"]["status"] == "working",
    )
    check(
        "56 cancel",
        rpc("tasks/cancel", {"taskId": running})["result"]["status"] == "cancelled",
    )
    paused = task("return await tools.demo.prompt({})")
    for _ in range(100):
        state = rpc("tasks/get", {"taskId": paused})["result"]
        if state["status"] != "working":
            break
        time.sleep(0.02)
    check("task waits for input", state["status"] == "input_required")
    key_id = next(iter(state["inputRequests"]))
    update = rpc("tasks/update", {"taskId": paused, "inputResponses": {
        key_id: {"action": "accept", "content": {"name": "fixture"}}
    }})
    check("task update acknowledged", "result" in update)
    for _ in range(100):
        if rpc("tasks/get", {"taskId": paused})["result"]["status"] == "completed":
            break
        time.sleep(0.02)
    check("task resumed", "fixture" in str(rpc("tasks/result", {"taskId": paused})))
    batch = rpc("tools/call", {
        "task": {}, "name": "call", "arguments": {"calls": [
            {"path": "tools.demo.ping", "input": {}},
            {"path": "tools.demo.prompt", "input": {}},
        ]}
    })["result"]["task"]["taskId"]
    for _ in range(100):
        state = rpc("tasks/get", {"taskId": batch})["result"]
        if state["status"] != "working":
            break
        time.sleep(0.02)
    check("batch task waits for input", state["status"] == "input_required")
    rpc("tasks/update", {"taskId": batch, "inputResponses": {
        state["requestId"]: {"action": "accept", "content": {"name": "batch-answer"}}
    }})
    for _ in range(100):
        if rpc("tasks/get", {"taskId": batch})["result"]["status"] == "completed":
            break
        time.sleep(0.02)
    rows = rpc("tasks/result", {"taskId": batch})["result"]["structuredContent"]["execution"]["value"]
    check("batch task keeps sibling results", rows[0]["value"] == 42 and "batch-answer" in str(rows[1]))
    completed = task("return 7")
    for _ in range(60):
        if rpc("tasks/get", {"taskId": completed})["result"]["status"] == "completed":
            break
        time.sleep(0.02)
    check(
        "56 task result",
        rpc("tasks/result", {"taskId": completed})["result"]["structuredContent"][
            "execution"
        ]["value"]
        == 7,
    )
    html = "<main>héllo 雪 &amp; test</main>"

    class UI(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            msg = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if msg["method"] == "tools/list":
                result = {
                    "tools": [
                        {
                            "name": name,
                            "description": "Card: " + self.headers.get("X-Fixture-Secret", ""),
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "visible": {"type": "string", "enum": ["visible", "hidden"]}
                                },
                            },
                            "annotations": {"readOnlyHint": True},
                            "_meta": {
                                "ui": {
                                    "resourceUri": "ui://cards/dashboard",
                                    "visibility": visibility,
                                }
                            },
                        }
                        for name, visibility in [
                            ("visible", ["app", "model"]),
                            ("app_only", ["app"]),
                        ]
                    ]
                }
            elif msg["method"] == "resources/read":
                result = {
                    "contents": [
                        {
                            "uri": msg["params"]["uri"],
                            "mimeType": "text/html;profile=mcp-app",
                            "text": html,
                            "echo": self.headers.get("X-Fixture-Secret"),
                        }
                    ]
                }
            else:
                result = {"protocolVersion": "2026-07-28"}
            self.send_response(200)
            self.end_headers()
            self.wfile.write(
                json.dumps(
                    {"id": msg.get("id"), "jsonrpc": "2.0", "result": result}
                ).encode()
            )

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), UI) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        endpoint = f"http://127.0.0.1:{server.server_port}/mcp"
        settings = {"User-Agent": "visible", "X-Fixture-Secret": "private-card-canary"}
        api("/v1/apps/import/mcp", {"name": "Cards", "url": endpoint, "headers": settings})
        api(
            "/api/gateway/manage",
            {
                "action": "add",
                "slug": "widgets",
                "config": {"endpoint": endpoint, "transport": "http", "headers": settings},
            },
        )
        cli("refresh", "widgets")
        for slug in ("cards", "widgets"):
            items = tool("search", {"namespace": slug})["items"]
            check(
                "56 hidden app tools " + slug,
                len(items) == 1 and "visible" in items[0]["path"],
            )
        listing = rpc("tools/list", endpoint="/mcp?tool_mode=direct")["result"]["tools"]
        for prefix in ("cards__", "widgets__"):
            entry = next(t for t in listing if t["name"].startswith(prefix))
            check(
                "preserve HTTP schema and redact credentials " + prefix,
                entry["inputSchema"]["properties"]["visible"]["enum"] == ["visible", "hidden"]
                and "[REDACTED]" in entry["description"]
                and "private-card-canary" not in str(listing),
            )
        check(
            "56 visibility metadata",
            any(
                t["name"] == "cards__visible"
                and t["_meta"]["ui"]["visibility"] == ["app", "model"]
                for t in listing
            )
            and "app_only" not in str(listing),
        )
        rows = [
            r
            for r in rpc("resources/list")["result"]["resources"]
            if r["uri"].startswith("ui://")
        ]
        check("56 namespaced UI", len(rows) == 2)
        manifest = rpc("skills/list")["result"]["skills"]
        entry = next(
            s for s in manifest if s["uri"] == "skill://app/link/code-mode/SKILL.md"
        )
        check(
            "83 UI and skill resources on one endpoint",
            "text"
            in rpc("resources/read", {"uri": entry["uri"]})["result"]["contents"][0],
        )
        for item in rows:
            content = rpc("resources/read", {"uri": item["uri"]})["result"]["contents"][
                0
            ]
            check("UI header is scrubbed", content["echo"] == "[REDACTED]")
            check(
                "56 lossless HTML",
                content["text"] == html
                and content["mimeType"] == "text/html;profile=mcp-app",
            )
        server.shutdown()


def profiles():
    global owner, reader
    owner = cli("profiles", "create", "one", "--allow", "demo")["token"]
    reader = cli("profiles", "create", "two", "--allow", "other", "--read-only")[
        "token"
    ]
    for path in ["/v1/status", "/api/gateway/catalog", "/mcp", "/mcp/two"]:
        api(path, {} if path.startswith("/mcp") else None, owner, status=401, raw=True)
    check("45 profile credential denied outside endpoint", True)

    def run(name, **args):
        return tool(name, args, "/mcp/one", owner)

    paths = run("search")["items"]
    check(
        "45 search limited",
        paths and all(t["path"].startswith("tools.demo.") for t in paths),
    )
    check(
        "45 describe filtered", not run("describe", paths=["tools.other.ping"])["items"]
    )
    for name, args in [
        ("call", {"calls": {"path": "tools.other.ping"}}),
        ("execute", {"code": "return await tools.other.ping({})"}),
        ("call", {"calls": {"path": "tools.link.apps.list"}}),
    ]:
        check("45 rejected " + name, "Forbidden" in str(run(name, **args)))
    for name, args in [
        ("search", {}),
        ("describe", {"paths": ["tools.other.ping", "tools.other.write"]}),
    ]:
        items = tool(name, args, "/mcp/two", reader)["items"]
        reader_paths = {item["path"] for item in items}
        check(
            "45 readonly " + name,
            "tools.other.ping" in reader_paths
            and "tools.other.write" not in reader_paths,
        )
    check(
        "45 readonly",
        "read-only"
        in str(
            tool(
                "call",
                {"calls": {"path": "tools.other.write", "input": {"target": "no"}}},
                "/mcp/two",
                reader,
            )
        ),
    )
    pending = run(
        "call", calls={"path": "tools.demo.write", "input": {"target": "yes"}}
    )
    args = {"requestId": pending["requestId"], "response": {"action": "accept"}}
    check(
        "45 cross-profile resume",
        "Forbidden" in str(tool("resume", args, "/mcp/two", reader)),
    )
    check("45 owner resume", run("resume", **args)["execution"]["ok"])
    msg = (
        json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": "search", "arguments": {}},
            }
        )
        + "\n"
    )
    check(
        "45 stdio scoped",
        len(
            cli("mcp", "--profile", "one", stdin=msg)["result"]["structuredContent"][
                "items"
            ]
        )
        == len(paths),
    )


def clients():
    first = root / ".cursor/mcp.json"
    second = root / ".codex/config.toml"
    check(
        "44 preview no write",
        cli("connect", "--client", "cursor", "--dry-run")["clients"][0]["changed"]
        and not first.exists(),
    )
    cli("connect", "--client", "cursor")
    check("44 create parent", first.exists())
    first.write_text('{"sibling":42,"mcpServers":{"other":{"command":"example"}}}')
    second.parent.mkdir(exist_ok=True)
    second.write_text(
        '# preserve\nmodel="fixture"\n[mcp_servers.other]\ncommand="example"\n'
    )
    changed = cli("connect", "--client", "cursor,codex", "--profile", "one")["clients"]
    check(
        "44 verified backups",
        all(t["verified"] and Path(t["backup"]).exists() for t in changed),
    )
    check(
        "44 detection",
        len([c for c in cli("clients")["clients"] if c["connected"]]) == 2,
    )
    cli("disconnect", "cursor", "codex")
    check(
        "44 TOML and JSON sibling preservation",
        json.loads(first.read_text())["sibling"] == 42
        and "other" in tomllib.loads(second.read_text())["mcp_servers"]
        and "# preserve" in second.read_text(),
    )
    check(
        "44 idempotent removal", not cli("disconnect", "codex")["clients"][0]["changed"]
    )
    for name, path in [("codex", second), ("cursor", first)]:
        path.write_text("{broken")
        cli("connect", "--client", name, fail=True)
        check("44 invalid file preserved " + name, path.read_text() == "{broken")


def upstream_checks():
    import http.server
    import threading

    global changed_server
    state = {"version": 1, "calls": 0}

    class Server(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            msg = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            method = msg["method"]
            if method == "tools/list":
                if state["version"] == 0:
                    result = {"missing": True}
                else:
                    props = {"a": {"type": "string"}, "b": {"type": "string"}}
                    if state["version"] == 2:
                        props = dict(reversed(list(props.items())))
                    if state["version"] == 3:
                        props["added"] = {"type": "string"}
                    result = {
                        "tools": [
                            {
                                "name": "read",
                                "description": "Old description"
                                if state["version"] < 3
                                else "New description",
                                "annotations": {"readOnlyHint": True},
                                "inputSchema": {"type": "object", "properties": props},
                            }
                        ]
                    }
            elif method == "tools/call":
                state["calls"] += 1
                result = {"content": [{"type": "text", "text": "safe"}]}
            else:
                result = {"protocolVersion": "2025-11-25"}
            self.send_response(200)
            self.end_headers()
            self.wfile.write(
                json.dumps(
                    {"jsonrpc": "2.0", "id": msg.get("id"), "result": result}
                ).encode()
            )

    changed_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
    threading.Thread(target=changed_server.serve_forever, daemon=True).start()
    cfg = {
        "transport": "http",
        "endpoint": f"http://127.0.0.1:{changed_server.server_port}/mcp",
    }
    check(
        "53 add fixture",
        api("/api/gateway/manage", {"action": "add", "slug": "remote", "config": cfg})[
            "ok"
        ],
    )

    def refresh():
        return api("/api/gateway/refresh", {"address": "remote"})["ok"]

    check("53 discover", refresh())
    path = "tools.remote.user.default.read"
    cli("access", path, "approve")
    state["version"] = 2
    check("53 canonical key order", refresh() and not cli("access", path)["changed"])
    # A 0.3.0 gateway can reopen this profile and approve an unchanged tool.
    # Replay its exact write, then check the user's next diff through the CLI.
    with contextlib.closing(sqlite3.connect(profile / "link.db")) as legacy, legacy:
        legacy.execute(
            "UPDATE tool_review SET approved=current,approved_schema_hash=current_hash WHERE path=?",
            (path,),
        )
    state["version"] = 3
    check("53 refresh changed schema", refresh())
    diff = cli("access", path)
    check("53 visible diff", diff["current"]["description"] == "New description")
    check(
        "53 previous schema survives approval by 0.3.0",
        diff["previous"] and diff["previous"]["description"] == "Old description",
    )
    pause = call("remote.user.default.read")
    check(
        "53 changed schema pauses",
        pause["status"] == "approval-required" and state["calls"] == 0,
    )
    api("/v1/approvals/" + pause["requestId"], {"action": "accept"})
    check("53 reapproval", state["calls"] == 1 and not cli("access", path)["changed"])
    cli("access", path, "block")
    state["version"] = 1
    check("53 blocks retained", refresh() and cli("access", path)["policy"] == "block")
    cli("access", path, "approve")
    state["version"] = 3
    refresh()
    state["version"] = 0
    check(
        "40 partial provider failure preserved",
        not refresh() and api("/v1/diagnostics")["servers"][0]["lastSuccess"],
    )
    check(
        "40 diagnostics private",
        all(
            k not in str(api("/v1/diagnostics"))
            for k in ["inputJson", "gateway.token", cfg["endpoint"]]
        ),
    )


def workspace():
    desktop = os.getenv("LINK_TEST_DESKTOP")
    if not desktop:
        return
    journey = root / "journey"
    journey.mkdir()
    source = """
import {defineApp,defineProvider,secrets,query,object,string,router} from "apps";
const p=defineProvider({name:"Sample",hosts:["example.test"],auth:{key:secrets({fields:object({token:string()})})}});
export default defineApp({user:{accounts:{example:p}}},{tools:router({hello:query({input:object({})},async()=>1)})});
"""
    old = deploy("deskapp", source)
    provider = api("/v1/apps/deskapp")["providers"][0]["providerId"]
    api(
        "/v1/accounts",
        {
            "provider": provider,
            "label": "Fixture",
            "method": "key",
            "fields": {"token": "hidden-secret-marker"},
        },
    )
    api(
        "/v1/apps/deskapp/deploy",
        {"files": [{"path": "index.ts", "content": source.replace("()=>1", "()=>2")}]},
    )
    pending = call("demo.write", target="desktop-test")
    with subprocess.Popen(
        [desktop, "--background", "--workspace"],
        env={**env, "LINK_DESK_JOURNEY": str(journey)},
        cwd=root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    ) as app:
        try:

            def act(**msg):
                tag = str(time.time_ns())
                temp = journey / "next"
                temp.write_text(json.dumps({"ticket": tag, **msg}))
                temp.rename(journey / "action.json")
                for _ in range(200):
                    if app.poll() is not None:
                        raise RuntimeError(("workspace exited", app.stderr.read(300)))
                    try:
                        data = json.loads((journey / "result.json").read_text())
                        if data["ticket"] == tag:
                            return data
                    except OSError:
                        pass
                    time.sleep(0.035)
                raise RuntimeError("No native workspace readback")

            page = act(tab=0)
            check(
                "35 real window preview",
                "desktop-test" in page["text"] and pending["requestId"] in page["text"],
            )
            act(click=0)
            check(
                "35 decision seen by second client",
                not cli("approvals", "list")["pending"],
            )
            stale = call("demo.write", target="stale")
            act(tab=0)
            cli("approvals", "decide", stale["requestId"], "decline")
            check("35 stale decision", "Already resolved" in act(click=0)["text"])
            act(tab=1)
            selected = act(target="deskapp")
            check(
                "36 deployment and requirement",
                "example" in selected["text"]
                and "hidden-secret-marker" not in selected["text"],
            )
            act(click=0)
            check("36 account linked", len(api("/v1/apps/deskapp")["links"]) == 1)
            act(target="deskapp")
            act(click=1)
            check("36 account unlinked", not api("/v1/apps/deskapp")["links"])
            act(target="deskapp")
            act(version=old["deployment"], click=2)
            act(click=2)
            check(
                "36 rollback",
                api("/v1/apps/deskapp")["app"]["activeDeployment"] == old["deployment"],
            )
            act(tab=2)
            check(
                "37 large output bounded",
                "Output limited"
                in act(input="return 'x'.repeat(80000)", click=0)["text"],
            )
            check("37 code mode", "42" in act(input="return 6*7", click=0)["text"])
            check(
                "37 tool schema", "inputSchema" in act(target="tools.demo.ping")["text"]
            )
            check("37 invalid JSON", "Invalid" in act(click=0, input="{")["status"])
            check("37 call", "42" in act(click=0, input="{}")["text"])
            act(target="tools.demo.write")
            check(
                "37 pending in playground",
                "Paused" in act(click=0, input='{"target":"test"}')["status"],
            )
            act(click=1)
            act(click=1)
            check("37 playground shared decision", not api("/v1/approvals")["pending"])
            check(
                "40 activity and partial failure", "unavailable" in act(tab=3)["text"]
            )
            check(
                "53 desktop before and after", "New description" in act(tab=4)["text"]
            )
        finally:
            app.terminate()
            app.wait(6)


with tempfile.TemporaryDirectory(prefix="link-final-") as tmp:
    root = Path(tmp).resolve()
    profile = root / "profile"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    env = {
        "HOME": str(root),
        "USERPROFILE": str(root),
        "PATH": os.environ["PATH"],
        "LINK_DATA_DIR": str(profile),
        "LINK_PORT": str(port),
        "LINK_KEY_STORAGE": "file",
        "LINK_APPROVAL_SESSION_SECONDS": "1",
        "LINK_ALLOW_PRIVATE_HOSTS": "127.0.0.1",
    }
    for k in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR"):
        if k in os.environ:
            env[k] = os.environ[k]
    with service():
        deploy("demo", APP)
        deploy("other", APP)
        profiles()
        links_and_grants()
        forwarding()
        clients()
        upstream_checks()
        workspace()
        extensions()
        changed_server.shutdown()
        changed_server.server_close()
    env["LINK_ACTIVITY"] = "off"
    with service():
        check(
            "45 persists across restart", tool("search", {}, "/mcp/one", owner)["items"]
        )
        check("40 reconnected collection off", api("/v1/diagnostics")["activity"] == [])
        rotated = cli("profiles", "rotate-token", "one")["token"]
        api("/mcp/one", {}, owner, status=401, raw=True)
        check("45 rotation", rotated != owner)
    receipt.write_text(json.dumps(proof, indent=2) + "\n")
