"""#95. Saturation, costs across paths, timeout after commit and isolated recovery."""

import concurrent.futures
import contextlib
import http.client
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
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub

os.umask(0o077)
arrived = threading.Event()
release = threading.Event()
calls = Counter()
sensitive = secrets.token_hex(30)
APP = """
import {defineApp,router,query,mutation,string,object,appInterval} from "apps";
async function get(c,path){return (await c.fetch("BASE/"+path)).status}
export default defineApp({}, {tools:router({
 read:query({input:object({})},async c=>get(c,"read")),
 double:query({input:object({})},async c=>[await get(c,"double"),await get(c,"double")]),
 wait:query({input:object({})},async c=>get(c,"hold")),
 limited:query({input:object({})},async c=>get(c,"limited")),
 heavy:query({input:object({msg:string()})},async c=>get(c,"heavy")),
 review:mutation({input:object({}),approval:"Review"},async c=>get(c,"approved")),
 commit:mutation({input:object({}),approval:false},async c=>{
   await c.fetch("BASE/commit",{method:"POST"});
   return (await c.fetch("BASE/late",{method:"POST"})).status;
 })
}),schedules:{daily:appInterval(86400,async c=>get(c,"schedule"))}})
"""


class Backend(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        calls[self.path] += 1
        code = 200
        if self.path.endswith("/hold"):
            arrived.set()
            release.wait(9)
        if self.path.endswith("/limited") and calls[self.path] == 1:
            code = 429
        if self.path == "/degrade" and calls[self.path] <= 3:
            code = 503
        if self.path.endswith("/commit"):
            time.sleep(0.8)
        self.send_response(code)
        if code == 429:
            self.send_header("Retry-After", "1")
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(sensitive.encode())

    do_POST = do_GET


def cli(*cmd):
    return h.cli("limits", *cmd)


def call(token, slug="slow", method="read", data=None):
    return h.rpc(
        token,
        "tools/call",
        {
            "name": "call",
            "arguments": {
                "calls": {"path": "tools." + slug + "." + method, "input": data or {}}
            },
        },
    )["result"]


def read_ok(value):
    return (
        value.get("structuredContent", {})
        .get("execution", {})
        .get("value", {})
        .get("value")
        == 200
    )


def limited(v):
    return "retryAfterMs" in str(v) or "RateLimited" in str(v)


def test_mode(enabled):
    cli("traces", "on" if enabled else "off")
    durations = []
    for _ in range(24):
        t = time.perf_counter()
        assert read_ok(call(b, "fast"))
        durations.append((time.perf_counter() - t) * 1000)
    durations.sort()
    return {
        "count": len(durations),
        "p50Ms": round(durations[len(durations) // 2], 3),
        "p95Ms": round(durations[22], 3),
    }


def rss(proc):
    return int(
        subprocess.check_output(["ps", "-o", "rss=", "-p", str(proc.pid)], text=True)
    )


with (
    tempfile.TemporaryDirectory() as tmp,
    Hub(tmp, sys.argv[1]) as h,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Backend) as server,
):
    threading.Thread(target=server.serve_forever, daemon=True).start()
    h.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    h.canaries.append(sensitive)
    with h.running() as proc:
        h.cli("workspace", "init")
        h.cli("profiles", "create", "worker", "--allow", "*")
        for name in ["slow", "fast"]:
            h.admin(
                "/v1/apps",
                {
                    "name": name,
                    "slug": name,
                    "files": [
                        {
                            "path": "index.ts",
                            "content": APP.replace(
                                "BASE", f"http://127.0.0.1:{server.server_port}/{name}"
                            ),
                        }
                    ],
                },
            )
        h.admin(
            "/v1/apps/import/openapi",
            {
                "name": "Degraded",
                "slug": "edge",
                "spec": json.dumps(
                    {
                        "openapi": "3.0.3",
                        "servers": [{"url": f"http://127.0.0.1:{server.server_port}"}],
                        "paths": {"/degrade": {"get": {"operationId": "check"}}},
                    }
                ),
            },
        )
        for who in ["alex", "sam", "bot"]:
            h.cli(
                "workspace",
                "add",
                who,
                "--role",
                "service" if who == "bot" else "member",
            )
            for name in ["slow", "fast", "edge"]:
                h.cli(
                    "policy", "set", "member:" + who, "app", name, "--effect", "allow"
                )
        a = h.enroll("alex", "client")["token"]
        twin = h.enroll("alex", "second")["token"]
        b = h.enroll("sam", "client")["token"]
        service = h.enroll("bot", "batch")
        h.request(
            "/v1/limits",
            {"action": "clear", "target": "user:alex"},
            token=a,
            remote=True,
            status=403,
            raw=True,
        )
        cli("set", "user:alex", "--concurrency", "1")
        cli("set", "provider:slow", "--concurrency", "1")
        start = rss(proc)
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            first = pool.submit(call, a, "slow", "wait")
            try:
                assert arrived.wait(4)
                assert limited(call(twin, "fast")) and limited(call(b))
                h.check(
                    "unrelated user and provider still healthy",
                    read_ok(call(b, "fast")),
                )
                report = cli("status")
                h.check(
                    "bounded admission",
                    report["buckets"]["provider:slow"]["inFlight"] == 1
                    and report["queued"] == 0,
                )
            finally:
                release.set()
            assert read_ok(first.result())
        cli("clear", "provider:slow")
        cli("set", "user:alex", "--requests", "3", "--window-ms", "650")
        before = calls["/slow/read"]
        assert read_ok(call(a))
        batch = h.rpc(
            a,
            "tools/call",
            {
                "name": "call",
                "arguments": {"calls": [{"path": "tools.slow.read", "input": {}}] * 4},
            },
        )
        h.check(
            "direct and batch share budget",
            limited(batch) and calls["/slow/read"] == before + 3,
        )
        time.sleep(0.73)
        before = calls["/slow/read"]
        loop = h.rpc(
            twin,
            "tools/call",
            {
                "name": "execute",
                "arguments": {
                    "code": "const r=[]; for(let i=0;i<5;i++){r.push(await tools.slow.read({}))};return r"
                },
            },
        )
        h.check(
            "JS loop same per-call charge",
            limited(loop) and calls["/slow/read"] == before + 3,
        )
        cli("clear", "user:alex")
        cli("set", "tool:slow.double", "--requests", "1", "--window-ms", "5000")
        h.check(
            "nested fetches share work controls",
            limited(call(a, method="double")) and calls["/slow/double"] == 1,
        )
        cli("set", "tool:slow.heavy", "--work", "1", "--window-ms", "5000")
        h.check(
            "large input costs more",
            limited(call(a, method="heavy", data={"msg": sensitive * 90}))
            and calls["/slow/heavy"] == 0,
        )
        cli("suspend", "user:alex")
        h.check(
            "suspension applies across devices",
            "suspended" in str(call(twin)).lower() and read_ok(call(b)),
        )
        h.check(
            "suspension blocks bare code workers",
            h.rpc(
                a, "tools/call", {"name": "execute", "arguments": {"code": "return 42"}}
            )["result"]["isError"],
        )
        cli("resume", "user:alex")
        t = time.monotonic()
        first = call(a, method="limited")
        h.check(
            "published retry window",
            limited(first)
            and limited(call(twin, method="limited"))
            and calls["/slow/limited"] == 1
            and read_ok(call(b, "fast")),
        )
        time.sleep(max(0, 1.25 - (time.monotonic() - t)))
        assert read_ok(call(a, method="limited")) and calls["/slow/limited"] == 2
        for _ in range(3):
            call(a, "edge", "check")
        h.check(
            "persistent failure isolated",
            limited(call(b, "edge", "check"))
            and calls["/degrade"] == 3
            and read_ok(call(b, "fast")),
        )
        time.sleep(0.75)
        call(a, "edge", "check")
        h.check(
            "operator sees healthy recovery",
            calls["/degrade"] == 4
            and not cli("status")["buckets"]["provider:edge"]["degraded"],
        )
        plan = {"app": "slow", "schedule": "daily"}
        h.admin(
            "/v1/bindings",
            {**plan, "action": "schedule", "device": service["deviceId"]},
        )
        cli("set", "service:bot", "--requests", "1", "--window-ms", "5000")
        before = calls["/slow/schedule"]
        h.admin("/v1/bindings", {**plan, "action": "run"})
        h.admin("/v1/bindings", {**plan, "action": "run"}, status=400)
        h.check("scheduled service budget", calls["/slow/schedule"] == before + 1)
        cli("set", "user:alex", "--pending", "1", "--streams", "1")
        endpoint = "/mcp?elicitation_mode=browser"
        cli("traces", "on")
        cli("set", "tool:slow.review", "--requests", "1", "--window-ms", "30000")

        def review():
            return h.rpc(
                a,
                "tools/call",
                {
                    "name": "call",
                    "arguments": {"calls": {"path": "tools.slow.review", "input": {}}},
                },
                endpoint=endpoint,
            )["result"]["structuredContent"]

        ticket = review()
        assert "approvalUrl" in ticket
        login = h.cli("browser-login")["code"]
        headers, _ = h.request(
            "/session",
            urlencode({"code": login}).encode(),
            headers={"Origin": h.origin},
            remote=True,
            raw=True,
        )
        path = urlsplit(ticket["approvalUrl"]).path
        head = {"Origin": h.origin, "Cookie": headers["Set-Cookie"].split(";")[0]}
        _, form = h.request(path, headers=head, remote=True, raw=True)
        csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', form)[1].decode()
        h.request(
            path,
            urlencode({"action": "accept", "csrf": csrf}).encode(),
            headers=head,
            remote=True,
            raw=True,
        )
        h.check(
            "resume once without double charging",
            calls["/slow/approved"] == 1
            and limited(review())
            and cli("status")["buckets"]["tool:slow.review"]["charged"] == 1,
        )
        cli("clear", "tool:slow.review")
        ticket = review()
        h.check(
            "pending cap",
            "pending" in str(review()).lower() and calls["/slow/approved"] == 1,
        )
        listener = {
            "jsonrpc": "2.0",
            "id": 4,
            "method": "subscriptions/listen",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
                "notifications": {"toolsListChanged": True},
            },
        }
        hdr = {
            "Mcp-Protocol-Version": "2026-07-28",
            "Mcp-Method": "subscriptions/listen",
            "Content-Type": "application/json",
            "Accept": "text/event-stream",
        }
        conn = http.client.HTTPConnection("127.0.0.1", h.port, timeout=8)
        conn.request(
            "POST",
            "/mcp",
            json.dumps(listener),
            {**hdr, "Authorization": "Bearer " + a},
        )
        stream = conn.getresponse()
        assert "acknowledged" in stream.readline().decode() + stream.readline().decode()
        h.check(
            "per-person stream cap",
            bool(h.request("/mcp", listener, headers=hdr, token=twin)["error"]),
        )
        stream.close()
        conn.close()
        cli("set", "tool:slow.commit", "--timeout-ms", "180")
        failed = call(a, method="commit")
        time.sleep(0.91)
        h.check(
            "uncertain write never replayed",
            "unknown" in str(failed).lower()
            and calls["/slow/commit"] == 1
            and calls["/slow/late"] == 0,
        )
        status = cli("status")
        h.clean(json.dumps(status))
        view = h.request("/v1/limits", {"action": "status"}, token=b, remote=True)
        assert "alex" not in str(view) and "service:bot" not in str(view)
        trace_ids = {
            s["trace"]
            for s in status["spans"]
            if s["tool"] == "slow.review" and s["stage"] == "approval"
        }
        assert any(
            s["trace"] in trace_ids and s["stage"] == "dispatch"
            for s in status["spans"]
        )
        h.check(
            "correlated redacted spans",
            bool(trace_ids)
            and not any(
                k in json.dumps(status)
                for k in ["127.0.0.1", sensitive, "/approve/", "Bearer ", "{msg"]
            ),
        )
        timing = {"disabled": test_mode(False), "enabled": test_mode(True)}
        last = cli("status")
        h.check(
            "released capacity",
            not last["queued"]
            and all(not b["inFlight"] for b in last["buckets"].values()),
        )
        h.evidence.update(
            latency=timing,
            rssKiB=[start, rss(proc)],
            counts=dict(calls),
            automaticRetries=max(0, calls["/slow/commit"] - 1),
            queueDepth=last["queued"],
            throttles=last["throttled"],
        )
        cli("suspend", "user:alex")
    with h.running():
        h.check(
            "persistent suspension and fresh runtime windows",
            "suspended" in str(call(a)).lower() and read_ok(call(b)),
        )
        cli("resume", "user:alex")
        h.check("operator lifts limit without widening access", read_ok(call(a)))
        h.save(sys.argv[2])
    server.shutdown()
