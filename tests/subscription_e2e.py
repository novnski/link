"""#86. Mixed HTTP generations, scoped notifications and multiplexed stdio.

Failure cases: missing or late acknowledgement, cross-session or hidden events,
wrong filters, stale grants, bogus tool changes, replay on reconnect, unbounded
queues, slow readers blocking RPCs, lost cancellation and lingering watchers.
"""

import contextlib
import http.client
import http.server
import json
import os
import queue
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from shared_fixture import Hub

MODERN = "2026-07-28"
LEGACY = "2025-11-25"
PREFIX = "io.modelcontextprotocol/"
ACK = "notifications/subscriptions/acknowledged"
LIST = "notifications/resources/list_changed"
UPDATE = "notifications/resources/updated"
TOOLS = "notifications/tools/list_changed"
FILE = "skill://standalone/guide/refs/a.md"
MAIN = "skill://standalone/guide/SKILL.md"
VERSION = {
    "_meta": {PREFIX + "protocolVersion": MODERN, PREFIX + "clientCapabilities": {}}
}
APP = 'import {defineApp,router,query,object} from "apps";export default defineApp({},{tools:router({NAME:query({input:object({})},async()=>true)})})'
events = []


def rpc(i, method, **params):
    return {"id": i, "jsonrpc": "2.0", "method": method, "params": params}


def listen(n, **kwargs):
    return rpc(n, "subscriptions/listen", **VERSION, notifications=kwargs)


class MCP(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path == "/fixture-edit":
            publish("guide", "edited-during-sdk-connection")
            self.send_response(200)
            self.end_headers()
            return
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if not data.get("id"):
            self.send_response(202)
            self.end_headers()
            return
        result = (
            {
                "tools": [
                    {
                        "name": "sample",
                        "description": "Read",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": True},
                    }
                ]
            }
            if data["method"] == "tools/list"
            else {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fixture", "version": "1"},
            }
        )
        body = json.dumps(
            {"id": data["id"], "jsonrpc": "2.0", "result": result}
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Reader:
    def __init__(self, src, sse):
        self.items = queue.Queue()
        self.auto = None
        self.worker = threading.Thread(target=self.work, args=(src, sse), daemon=True)
        self.worker.start()

    def work(self, src, sse):
        try:
            while line := src.readline():
                text = line.decode().strip()
                if sse:
                    if not text.startswith("data:"):
                        continue
                    text = text[5:].strip()
                if text:
                    self.items.put(json.loads(text))
        except (OSError, http.client.HTTPException, ValueError):
            pass
        finally:
            self.items.put(None)

    def expect(self, method=None, n=None, timeout=6):
        try:
            v = self.items.get(timeout=timeout)
        except queue.Empty:
            raise AssertionError(("missing", method, n)) from None
        if method == "end":
            assert v is None
            return
        assert v is not None, ("unexpected end", method, n)
        h.clean(json.dumps(v))
        assert v.get("method") == method and "error" not in v, (
            method,
            v.get("method"),
            v.get("error", {}).get("code"),
        )
        if method:
            value = v["params"].get("_meta", {}).get(PREFIX + "subscriptionId")
            assert value == n, (n, value)
        else:
            assert v["id"] == n and "result" in v
        events.append([method or "response", n])
        return v

    def quiet(self, seconds=0.38):
        try:
            msg = self.items.get(timeout=seconds)
        except queue.Empty:
            return True
        raise AssertionError(("unexpected event", msg and msg.get("method")))


@contextlib.contextmanager
def stream(token, packet=None, path="/mcp", session=None, slow=False):
    conn = http.client.HTTPConnection("127.0.0.1", h.port, timeout=55)
    hdr = {
        "Accept": "application/json, text/event-stream",
        "Authorization": "Bearer " + token,
        "Content-Type": "application/json",
    }
    if session:
        hdr.update({"Mcp-Session-Id": session, "Mcp-Protocol-Version": LEGACY})
    if packet:
        hdr.update(
            {"Mcp-Protocol-Version": MODERN, "Mcp-Method": "subscriptions/listen"}
        )
    reader = None
    conn.connect()
    if slow:
        conn.sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1024)
    try:
        conn.request(
            "POST" if packet else "GET",
            path,
            json.dumps(packet) if packet else None,
            hdr,
        )
        r = conn.getresponse()
        assert r.status == 200 and "text/event-stream" in r.headers["content-type"], (
            r.status
        )
        reader = None if slow else Reader(r, True)
        yield reader
    finally:
        if conn.sock:
            with contextlib.suppress(OSError):
                conn.sock.shutdown(socket.SHUT_RDWR)
        if reader is not None:
            reader.worker.join(2)
        conn.close()


def legacy(token, path):
    head, raw = h.request(
        path,
        rpc(3, "initialize", protocolVersion=LEGACY, capabilities={}),
        token=token,
        raw=True,
        headers={"Accept": "application/json, text/event-stream"},
    )
    assert json.loads(raw)["result"]["capabilities"]["resources"]["subscribe"]
    return head["mcp-session-id"]


def legacy_action(token, path, session, method):
    return h.request(
        path,
        rpc(7, method, uri=FILE),
        token=token,
        headers={"Mcp-Session-Id": session, "Mcp-Protocol-Version": LEGACY},
    )


def publish(name, value):
    root = h.root / name
    (root / "refs").mkdir(parents=True, exist_ok=True)
    (root / "SKILL.md").write_text(f"---\nname: {name}\ndescription: Test\n---\nStable")
    (root / "refs" / "a.md").write_text(value)
    before = tags.get(name)
    tags[name] = h.cli(
        "skills", "import", root, *(["--if-match", before] if before else [])
    )["etag"]


def stats():
    value = h.admin("/api/gateway/subscriptions")
    samples.append(value)
    return value


def rss(pid):
    return int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)], text=True))


def send(p, packet):
    p.stdin.write(json.dumps(packet).encode() + b"\n")
    p.stdin.flush()


def stdio(standalone):
    cmd = [h.binary, *for_mode(standalone), "mcp"]
    with subprocess.Popen(
        cmd,
        cwd=h.root,
        env=h.env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as p:
        reader = Reader(p.stdout, False)
        try:
            send(p, listen(41, resourcesListChanged=True))
            assert reader.expect(ACK, 41)["params"]["notifications"] == {
                "resourcesListChanged": True
            }
            send(p, listen(42, resourceSubscriptions=[FILE]))
            reader.expect(ACK, 42)
            send(p, rpc(56, "tools/list", **VERSION))
            assert reader.expect(None, 56)["result"]["tools"]
            publish("guide", "stdio" + str(standalone))
            got = [reader.items.get(timeout=6), reader.items.get(timeout=6)]
            assert {
                (r["method"], r["params"]["_meta"][PREFIX + "subscriptionId"])
                for r in got
            } == {(LIST, 41), (UPDATE, 42)}
            for i in [41, 42]:
                send(
                    p,
                    {
                        "jsonrpc": "2.0",
                        "method": "notifications/cancelled",
                        "params": {"requestId": i, "reason": "done"},
                    },
                )
            send(p, rpc(57, "tools/list", **VERSION))
            reader.expect(None, 57)
            publish("guide", "cancelled" + str(standalone))
            reader.quiet()
            send(p, rpc(61, "initialize", protocolVersion=LEGACY, capabilities={}))
            assert reader.expect(None, 61)["result"]["capabilities"]["resources"][
                "subscribe"
            ]
            send(p, rpc(62, "resources/subscribe", uri=FILE))
            reader.expect(None, 62)
            publish("guide", "legacy-stdio-" + str(standalone))
            reader.expect(LIST)
            assert reader.expect(UPDATE)["params"]["uri"] == FILE
            send(p, rpc(63, "resources/unsubscribe", uri=FILE))
            reader.expect(None, 63)
            publish("guide", "no-uri-" + str(standalone))
            reader.expect(LIST)
            reader.quiet(0.15)
        finally:
            p.stdin.close()
            try:
                p.wait(4)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
                raise
            h.clean(p.stderr.read().decode())
            assert p.returncode == 0


def for_mode(local):
    return (
        ["--standalone"] if local else ["--server", "http://127.0.0.1:" + str(h.port)]
    )


os.umask(0o077)
tags = {}
samples = []
with (
    tempfile.TemporaryDirectory() as td,
    Hub(td, sys.argv[1]) as h,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), MCP) as mock,
):
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    with h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1") as proc:
        h.cli("workspace", "init")
        h.cli("profiles", "create", "worker", "--allow", "*")
        for user in ["alex", "jo"]:
            h.cli("workspace", "add", user)
        h.cli(
            "policy", "set", "member:alex", "source", "standalone", "--effect", "allow"
        )
        one = h.enroll("alex", "one")
        a = one["token"]
        b = h.enroll("jo", "two")["token"]
        h.cli("workspace", "add", "observer")
        for app in ["widget", "catalog"]:
            h.cli("policy", "set", "member:observer", "app", app, "--effect", "allow")
        observer = h.enroll("observer", "watch")["token"]
        publish("guide", "initial")
        topic = {"resourcesListChanged": True, "resourceSubscriptions": [FILE, MAIN]}
        root = legacy(a, "/mcp")
        scope = "/mcp/worker"
        named = legacy(a, scope)
        for path in ["/mcp", scope]:
            h.request(
                path,
                method="GET",
                token=a,
                status=405,
                raw=True,
                headers={"Accept": "text/event-stream", "Mcp-Protocol-Version": MODERN},
            )
        h.request(
            scope,
            method="GET",
            token=b,
            status=404,
            raw=True,
            headers={
                "Accept": "text/event-stream",
                "Mcp-Session-Id": named,
                "Mcp-Protocol-Version": LEGACY,
            },
        )
        h.request(
            scope,
            method="GET",
            token=a,
            status=404,
            raw=True,
            headers={
                "Accept": "text/event-stream",
                "Mcp-Session-Id": root,
                "Mcp-Protocol-Version": LEGACY,
            },
        )
        with (
            stream(a, listen(1, **topic)) as modern,
            stream(b, listen("hidden", **topic)) as hidden,
            stream(a, path="/mcp", session=root) as old,
            stream(a, path=scope, session=named) as second,
            stream(
                observer, listen(2, toolsListChanged=True), "/mcp?tool_mode=direct"
            ) as direct,
            stream(h.owner, listen(4, toolsListChanged=True)) as fixed,
        ):
            assert modern.expect(ACK, 1)["params"]["notifications"] == topic
            assert hidden.expect(ACK, "hidden")["params"]["notifications"] == {
                "resourcesListChanged": True
            }
            direct.expect(ACK, 2)
            fixed.expect(ACK, 4)
            assert "result" in legacy_action(a, "/mcp", root, "resources/subscribe")
            publish("guide", "file-only")
            for listener, i in [(modern, 1), (old, None)]:
                listener.expect(LIST, i)
                assert listener.expect(UPDATE, i)["params"]["uri"] == FILE
                listener.quiet(0.08)
            second.expect(LIST)
            second.quiet(0.09)
            assert "result" in legacy_action(a, "/mcp", root, "resources/unsubscribe")
            publish("guide", "other")
            modern.expect(LIST, 1)
            modern.expect(UPDATE, 1)
            old.expect(LIST)
            second.expect(LIST)
            old.quiet(0.15)
            h.check("legacy and modern requested events only", True)
            publish("extra", "new")
            modern.expect(LIST, 1)
            old.expect(LIST)
            second.expect(LIST)
            h.cli("skills", "delete", "extra", "--if-match", tags["extra"])
            modern.expect(LIST, 1)
            old.expect(LIST)
            second.expect(LIST)
            deployed = h.admin(
                "/v1/apps",
                {
                    "name": "Widget",
                    "slug": "widget",
                    "files": [
                        {"path": "index.ts", "content": APP.replace("NAME", "first")}
                    ],
                },
            )
            direct.expect(TOOLS, 2)
            h.admin(
                "/v1/apps/widget/deploy",
                {
                    "files": [
                        {"path": "index.ts", "content": APP.replace("NAME", "second")}
                    ]
                },
            )
            direct.expect(TOOLS, 2)
            h.admin("/v1/apps/widget/rollback", {"deployment": deployed["deployment"]})
            direct.expect(TOOLS, 2)
            h.admin(
                "/api/gateway/manage",
                {
                    "action": "add",
                    "slug": "catalog",
                    "config": {
                        "label": "Source",
                        "transport": "http",
                        "endpoint": f"http://127.0.0.1:{mock.server_port}/mcp",
                    },
                },
            )
            h.cli("refresh", "catalog")
            direct.expect(TOOLS, 2)
            h.cli("access", "tools.catalog.user.default.sample", "block")
            direct.expect(TOOLS, 2)
            h.check(
                "visible deployments rollback and tool withdrawal",
                fixed.quiet(0.2) and hidden.quiet(0.3),
            )
            for path, id_ in [("/mcp", root), (scope, named)]:
                h.request(
                    path,
                    token=a,
                    method="DELETE",
                    headers={"Mcp-Session-Id": id_},
                    raw=True,
                    status=200,
                )
            old.expect("end")
            second.expect("end")
        native = scope + "?elicitation_mode=native"
        info, _ = h.request(
            native,
            rpc(
                10,
                "initialize",
                protocolVersion=LEGACY,
                capabilities={"elicitation": {"form": {}}},
            ),
            token=a,
            raw=True,
        )
        native_id = info["mcp-session-id"]
        with stream(a, path=native, session=native_id) as side:
            assert "result" in legacy_action(
                a, native, native_id, "resources/subscribe"
            )
            publish("guide", "native")
            side.expect(LIST)
            side.expect(UPDATE)
            h.request(
                native,
                token=a,
                method="DELETE",
                headers={"Mcp-Session-Id": native_id},
                raw=True,
            )
            side.expect("end")
        h.request(
            native,
            rpc(11, "tools/list"),
            headers={"Mcp-Session-Id": native_id},
            token=a,
            raw=True,
            status=401,
        )
        h.check("shared cleanup with native session", True)
        single = h.cli(
            "profiles", "create", "streamer", "--allow-skill", "standalone/guide"
        )["token"]
        with stream(single, listen(79, **topic), "/mcp/streamer") as rotated:
            rotated.expect(ACK, 79)
            h.cli("profiles", "rotate-token", "streamer")
            rotated.expect(None, 79)
            rotated.expect("end")
            h.check("rotated profile terminates open stream", True)
        h.request(
            "/mcp",
            listen(75, **topic),
            token=a,
            headers={
                "MCP-Protocol-Version": MODERN,
                "Mcp-Method": "subscriptions/listen",
                "Accept": "text/event-stream",
                "Last-Event-ID": "unrelated",
            },
            raw=True,
            status=400,
        )
        if "--sdk" in sys.argv:
            result = subprocess.run(
                [
                    "node",
                    Path(__file__).with_name("subscription_sdk_e2e.mjs").resolve(),
                    f"http://127.0.0.1:{h.port}/mcp",
                    f"http://127.0.0.1:{mock.server_port}/fixture-edit",
                ],
                env={**h.env, "FIXTURE_BEARER": a},
                cwd=h.root,
                text=True,
                capture_output=True,
                check=False,
                timeout=25,
            )
            h.clean(result.stdout + result.stderr)
            assert result.returncode == 0, result.stderr[:600]
            h.evidence["sdk"] = json.loads(result.stdout)
        publish("guide", "disconnected")
        fresh = h.request("/v1/skills/manifest", token=a)
        with stream(a, listen(88, **topic)) as later:
            later.expect(ACK, 88)
            assert fresh["skills"] and later.quiet(0.3)
            h.cli("policy", "remove", "member:alex", "source", "standalone")
            end = later.expect(None, 88)
            later.expect("end")
            h.check(
                "revocation terminates prior view",
                end["result"]["_meta"][PREFIX + "subscriptionId"] == 88
                and not h.request("/v1/skills/manifest", token=a)["skills"],
            )
        before = rss(proc.pid)
        with stream(h.owner, listen(100, resourcesListChanged=True), slow=True):
            for i in range(15):
                publish("guide", "stress" + str(i))
            assert h.rpc(b, "tools/list")["result"]["tools"]
            time.sleep(0.45)
            assert stats()["active"] >= 1
        for standalone in [False, True]:
            stdio(standalone)
        h.check("multiplexed local and proxy stdio with cancellation", True)
        for _ in range(50):
            if not stats()["active"]:
                break
            time.sleep(0.1)
        after = rss(proc.pid)
        count = stats()
        h.check(
            "bounded streams and cleanup",
            count["active"] == 0
            and 0 < count["highWater"] <= count["limit"]
            and after < before + 32768,
        )
        h.evidence.update(order=events, subscriptions=count, rssKiB=[before, after])
        h.save(sys.argv[2])
    mock.shutdown()
