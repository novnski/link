"""#103. Opt-in comparison. Never use a live profile, installed shim or hosted account.
Require a true upstream match for every reply including denied calls, no stray
providers after shutdown, distinct clients, complete intermediates and a clean restart.
Do not publish timing from an unmatched or partially successful experiment.
"""

import argparse
import contextlib
import gzip
import hashlib
import http.client
import importlib.util
import json
import os
import platform
import re
import secrets
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import zipfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from shared_fixture import Hub, free_port

os.umask(0o077)
here = Path(__file__).resolve().parent
ref_sha = "2d8fcf19174632ee2f1cf557a5dec175dd391ef822962a08798088011256996d"
spec = importlib.util.spec_from_file_location(
    "observer", here.parent / "desktop/bench/footprint.py"
)
observer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(observer)
memory = observer.sampler()
clock = time.perf_counter


def elapsed(t):
    return round((clock() - t) * 1000, 3)


def percentile(values, p):
    import math

    return sorted(values)[max(0, math.ceil(len(values) * p) - 1)]


def describe(values):
    return {
        "n": len(values),
        "median": round(statistics.median(values), 3),
        "p95": percentile(values, 0.95),
        "min": min(values),
        "max": max(values),
        "stdev": round(statistics.pstdev(values), 3),
    }


def check(cond, what):
    if not cond:
        raise AssertionError(what)


def run(args, home, env):
    ret = subprocess.run(
        args, cwd=home, env=env, capture_output=True, text=True, timeout=45, check=False
    )
    check(
        ret.returncode == 0 and "Starting daemon" not in ret.stderr,
        ("CLI", args[1], ret.returncode),
    )
    return ret.stdout


def digest(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


class Client:
    def __init__(self, server):
        self.session = None
        self.port = server.port
        self.token = server.token
        self.id = 0
        result, _ = self.rpc(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "local-comparison", "version": "1"},
            },
        )
        check(result["protocolVersion"] == "2025-11-25", "protocol")
        self.rpc("notifications/initialized", {})
        tools, _ = self.rpc("tools/list", {})
        check(any(t["name"] == "execute" for t in tools["tools"]), "missing execute")

    def rpc(self, method, args):
        self.id += 1
        packet = {"method": method, "jsonrpc": "2.0", "params": args}
        if not method.startswith("notifications/"):
            packet["id"] = self.id
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": "2025-11-25",
            "Authorization": "Bearer " + self.token,
        }
        if self.session:
            headers["Mcp-Session-Id"] = self.session
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=40)
        try:
            c.request("POST", "/mcp", json.dumps(packet), headers)
            reply = c.getresponse()
            self.session = reply.getheader("Mcp-Session-Id") or self.session
            raw = reply.read(4 * 1024 * 1024)
            check(reply.status in (200, 202), ("HTTP", method, reply.status))
            if "id" not in packet:
                return None, len(raw)
            frames = [
                line[5:].strip()
                for line in raw.splitlines()
                if line.startswith(b"data:")
            ] or [raw]
            for frame in frames:
                response = json.loads(frame)
                if response.get("id") == self.id:
                    check(
                        "result" in response,
                        ("rpc error", response.get("error", {}).get("code")),
                    )
                    return response["result"], len(raw)
            raise AssertionError("no matching response")
        finally:
            c.close()

    def evaluate(self, code):
        data, size = self.rpc(
            "tools/call", {"name": "execute", "arguments": {"code": code}}
        )
        content = data.get("content", [])
        measurement = sum(len(part.get("text", "").encode()) for part in content)
        x = data["structuredContent"]
        check(x["status"] == "completed", ("unexpected flow", x["status"]))
        if "execution" in x:
            x = x["execution"]
            if x["ok"]:
                value = x["value"]
            else:
                check(
                    x.get("error", {}).get("kind") == "UnknownTool",
                    "unexpected execution failure",
                )
                value = {"ok": False, "error": {"code": "unknown_tool"}}
        else:
            value = x["result"]
        return value, measurement, size


class Gateway:
    def __init__(self, kind, exe, home, count):
        self.kind, self.exe, self.home, self.count = kind, exe, home, count
        self.port = free_port()
        self.base = "http://127.0.0.1:" + str(self.port)
        # Match the same 54 byte bearer size for both clients. A leading dash
        # is interpreted as a new flag by the reference CLI.
        self.token = "bench_" + secrets.token_hex(24)
        self.env = {
            "HOME": str(home),
            "PATH": "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin",
            "TMPDIR": str(home),
            "DO_NOT_TRACK": "1",
            "NO_COLOR": "1",
            "XDG_CONFIG_HOME": str(home / "config"),
        }
        if kind == "link":
            self.env.update(
                LINK_KEY_STORAGE="file",
                LINK_GATEWAY_TOKEN=self.token,
                LINK_DATA_DIR=str(home / "data"),
                LINK_PORT=str(self.port),
            )
            self.argv = [exe, "serve"]
            self.ns = "user"
        else:
            self.env.update(
                EXECUTOR_DATA_DIR=str(home / "data"),
                EXECUTOR_SCOPE_DIR=str(home),
                EXECUTOR_TELEMETRY_DISABLED="1",
                EXECUTOR_AUTH_TOKEN=self.token,
            )
            self.argv = [
                exe,
                "daemon",
                "run",
                "--foreground",
                "--hostname",
                "127.0.0.1",
                "--port",
                str(self.port),
                "--auth-token",
                self.token,
            ]
            self.ns = "org"
        self.ledger = home / "events.jsonl"
        self.ledger.touch()
        self.steps = []
        self.calls = Counter()
        self.stats = []
        self.next_key = 1000
        self.lock = threading.Lock()
        self.peaks = []

    def events(self):
        return [json.loads(x) for x in self.ledger.read_text().splitlines() if x]

    def footprint(self):
        rows = subprocess.check_output(["ps", "-axo", "pid=,ppid="], text=True)
        children = {}
        for row in rows.splitlines():
            pid, ppid = map(int, row.split())
            children.setdefault(ppid, []).append(pid)
        descendants = [self.p.pid]
        for parent in descendants:
            descendants.extend(children.get(parent, []))
        samples = [memory(n) for n in descendants]
        own = samples[0]
        check(own, "gateway exited")
        return {
            "gatewayPhysical": own.physical,
            "gatewayHighWater": own.peak,
            "treePhysical": sum(s.physical for s in samples if s),
            "treeRss": sum(s.rss for s in samples if s),
            "children": len(descendants) - 1,
        }

    def observe(self):
        while not self.stop.wait(0.12):
            try:
                self.samples.append(self.footprint())
            except (AssertionError, ProcessLookupError):
                return

    @contextlib.contextmanager
    def running(self):
        start = clock()
        self.p = p = subprocess.Popen(
            self.argv,
            cwd=self.home,
            env=self.env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        self.stop = threading.Event()
        self.samples = []
        monitor = threading.Thread(target=self.observe, daemon=True)
        monitor.start()
        try:
            for _ in range(600):
                check(
                    p.poll() is None,
                    (self.kind, "early exit before handshake", p.returncode),
                )
                try:
                    c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=0.5)
                    c.connect()
                    c.close()
                    break
                except OSError:
                    time.sleep(0.01)
            else:
                raise AssertionError("no gateway")
            first = Client(self)
            boot = elapsed(start)
            time.sleep(0.65)
            idle = self.footprint()
            self.samples.append(idle)
            yield first, boot, idle
        finally:
            self.stop.set()
            monitor.join(4)
            if self.samples:
                self.peaks.append(
                    {k: max(r[k] for r in self.samples) for k in self.samples[0]}
                )
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                try:
                    p.wait(6)
                except subprocess.TimeoutExpired:
                    os.killpg(p.pid, signal.SIGKILL)
                    p.wait()
            for _ in range(40):
                if not any(
                    memory(row["pid"])
                    for row in self.events()
                    if row["phase"] == "start"
                ):
                    break
                time.sleep(0.05)
            else:
                raise AssertionError("orphaned fixture provider")

    def control(self, name, payload):
        cmd = [
            self.exe,
            "call",
            "--base-url",
            self.base,
            "executor",
            *name.split("."),
            json.dumps(payload),
        ]
        result = run(cmd, self.home, self.env)
        self.steps.append(name)
        if "Execution paused:" in result:
            actual = json.loads(
                result.split("Arguments:", 1)[1].split("Ask the user", 1)[0]
            )
            check(
                actual == payload
                and name
                in {
                    "mcp.addServer",
                    "coreTools.policies.create",
                    "coreTools.integrations.remove",
                },
                "unexpected review",
            )
            paused = re.search(r"executionId: (\S+)", result)
            check(paused, "missing review")
            result = run(
                [
                    self.exe,
                    "resume",
                    "--base-url",
                    self.base,
                    "--execution-id",
                    paused[1],
                    "--action",
                    "accept",
                    "--content",
                    "{}",
                ],
                self.home,
                self.env,
            )
            self.steps.append("resume " + name)
        value = json.loads(result)
        check(
            value["ok"], ("reference admin", name, value.get("error", {}).get("code"))
        )
        return value["data"]

    def cli(self, *args):
        self.steps.append(" ".join(str(s) for s in args[:2]))
        return json.loads(run([self.exe, *args], self.home, self.env))

    def add(self, service):
        cfg = {
            "transport": "stdio",
            "command": str(Path(sys.executable).resolve()),
            "args": [
                "-I",
                str(here / "benchmark_provider.py"),
                service,
                str(self.ledger),
                str(self.count // 2),
            ],
            "cwd": str(self.home),
        }
        if self.kind == "link":
            f = self.home / (service + ".json")
            f.write_text(json.dumps(cfg))
            self.cli("connection", "add", service, "--file", f)
            result = self.cli("refresh", service)
            check(result["toolCount"] == self.count // 2, "discovery count")
        else:
            check(
                self.control(
                    "mcp.addServer", {**cfg, "name": service.title(), "slug": service}
                )["slug"]
                == service,
                "registration",
            )
            self.control(
                "coreTools.policies.create",
                {"owner": "user", "pattern": service + ".*", "action": "approve"},
            )

    def remove(self, service):
        if self.kind == "link":
            self.cli(
                "connection",
                "remove",
                service,
                "--confirm",
                "tools." + service + ".user.default",
            )
        else:
            self.control("coreTools.integrations.remove", {"slug": service})

    def restrict(self):
        if self.kind == "link":
            self.cli("access", "tools.billing.user.default.restricted", "block")
        else:
            self.control(
                "coreTools.policies.create",
                {
                    "owner": "org",
                    "pattern": "billing.org.default.restricted",
                    "action": "block",
                },
            )

    def measure(self, client, op):
        with self.lock:
            self.next_key += 1
            key = self.next_key

        def call(service, tool="lookup"):
            return f"tools.{service}.{self.ns}.default.{tool}({{key:{key}}})"

        if op == "search":
            term = "record_" + str(key % (self.count // 2 - 4)).zfill(4)
            code = (
                'return (await tools.search({query:"'
                + term
                + '",limit:2})).items.map(i=>i.path)'
            )
            expected = sorted(
                service + "." + self.ns + ".default." + term
                for service in ("orders", "billing")
            )
            events = []
        elif op == "multi":
            code = (
                "const rows=await Promise.all(["
                + call("orders")
                + ","
                + call("billing")
                + "]);return rows.map(v=>v.data.content[0].text)"
            )
            expected = ["orders-" + str(key), "billing-" + str(key)]
            events = [("orders", "lookup"), ("billing", "lookup")]
        elif op in ("blocked", "removed"):
            service, tool = (
                ("billing", "restricted") if op == "blocked" else ("orders", "lookup")
            )
            code = "return await " + call(service, tool)
            expected = False
            events = []
        else:
            service = "orders"
            tool = {"slow": "slow", "large": "large"}.get(op, "lookup")
            code = (
                "const r=await "
                + call(service, tool)
                + ";return r.data.content[0].text"
                + (".length" if op == "large" else "")
            )
            expected = (
                len("orders-" + str(key)) + 48 * 1024
                if op == "large"
                else "orders-" + str(key)
            )
            events = [(service, tool)]
        start = clock()
        value, visible, wire = client.evaluate(code)
        ms = elapsed(start)
        if op == "search" and isinstance(value, list):
            value = sorted(i.removeprefix("tools.") for i in value)
        reason = None
        if op in ("blocked", "removed"):
            check(
                isinstance(value, dict) and value.get("ok") is False,
                (op, "unexpected permission", type(value).__name__),
            )
            reason = value.get("error", {}).get("code")
            allowed = (
                (
                    "policy_denied",
                    "tool_not_found",
                    "policy_blocked",
                    "blocked_by_policy",
                    "tool_blocked",
                )
                if op == "blocked"
                else ("tool_not_found", "unknown_tool")
            )
            check(reason in allowed, (op, "unexpected denial code", reason))
        else:
            check(
                value == expected,
                (op, "incorrect output", type(value).__name__, str(value)[:115]),
            )
        with self.lock:
            for service, tool in events:
                self.calls[service, tool, key] += 1
            self.stats.append(
                {
                    "op": op,
                    "ms": ms,
                    "textBytes": visible,
                    "bodyBytes": wire,
                    "key": key,
                    "denial": reason,
                }
            )
        return ms

    def check_events(self):
        actual = Counter(
            (r["service"], r["tool"], r["key"])
            for r in self.events()
            if r["phase"] == "call"
        )
        check(actual == self.calls, ("provider counts", len(actual), len(self.calls)))
        catalogs = {
            (r["service"], r["tools"]) for r in self.events() if r["phase"] == "catalog"
        }
        check(
            catalogs == {("orders", self.count // 2), ("billing", self.count // 2)},
            "wrong upstream catalogs",
        )

    def test(self, n):
        with self.running() as (one, startup, empty):
            start = clock()
            for service in ("orders", "billing"):
                self.add(service)
            registered = elapsed(start)
            setup_steps = list(self.steps)
            self.measure(one, "first")
            self.check_events()
        with self.running() as (one, restart, loaded):
            self.measure(one, "cold")
            start = clock()
            clients = [one] + [Client(self) for _ in range(3)]
            attach = elapsed(start)
            for _ in range(n):
                self.measure(one, "warm")
            for _ in range(n):
                self.measure(one, "multi")
                self.measure(one, "mixed")
                self.measure(one, "search")
            with ThreadPoolExecutor(4) as pool:

                def workload(c):
                    for _ in range(n):
                        self.measure(c, "parallel")

                list(pool.map(workload, clients))
            for _ in range(max(3, n // 3)):
                self.measure(one, "large")
                self.measure(one, "slow")
            self.check_events()
            self.restrict()
            self.measure(one, "blocked")
            self.check_events()
            t = clock()
            self.remove("orders")
            removed = self.measure(one, "removed")
            removal_and_check = elapsed(t)
            self.check_events()
            self.samples.append(self.footprint())
        self.check_events()
        return {
            "startupMs": startup,
            "restartMs": restart,
            "registrationMs": registered,
            "threeAdditionalSessionsMs": attach,
            "removeAndConfirmMs": removal_and_check,
            "deniedAfterRemoveMs": removed,
            "steps": self.steps,
            "setupSteps": len(setup_steps),
            "emptyIdle": empty,
            "loadedIdle": loaded,
            "peaks": self.peaks,
            "events": [
                {k: v for k, v in e.items() if k != "pid"} for e in self.events()
            ],
            "samples": self.stats,
            "successful": len(self.stats),
            "unexpectedResults": 0,
            "forbiddenDispatches": 0,
        }


def event(stream, method):
    while line := stream.readline():
        if line.startswith(b"data:"):
            actual = json.loads(line[5:].strip())
            check(actual.get("method") == method, "wrong subscription event")
            return
    raise AssertionError("event missing")


def shared(link):
    # Two independent subjects and subscriptions. Keep this outside common
    # per-product numbers. The shared release suite also proves isolated homes.
    timing = {}
    with tempfile.TemporaryDirectory() as tmp, Hub(tmp, link) as h, h.running():
        h.cli("workspace", "init")
        h.cli(
            "profiles",
            "create",
            "worker",
            "--allow",
            "example",
            "--allow-skill",
            "standalone/guide",
        )

        def enroll(name):
            start = clock()
            h.cli("workspace", "add", name)
            for kind, obj in [("skill", "standalone/guide"), ("app", "example")]:
                h.cli("policy", "set", "member:" + name, kind, obj, "--effect", "allow")
            device = h.enroll(name, "machine")
            check(
                h.request("/v1/me", token=device["token"], remote=True)["subject"]
                == name,
                "user mismatch",
            )
            return device, elapsed(start)

        a, timing["firstMemberMs"] = enroll("one")
        b, timing["secondMemberMs"] = enroll("two")
        guide = Path(tmp) / "guide"
        guide.mkdir()

        def publish(content, prior=None):
            (guide / "SKILL.md").write_text(
                "---\nname: guide\ndescription: Shared task\n---\n" + content
            )
            flags = ["--if-match", prior] if prior else ["--create"]
            return h.cli("skills", "push", guide, *flags)

        published = publish("before")
        with contextlib.ExitStack() as stack:
            streams = []
            for dev in (a, b):
                c = http.client.HTTPConnection("127.0.0.1", h.port, timeout=9)
                stack.callback(c.close)
                body = {
                    "id": 15,
                    "jsonrpc": "2.0",
                    "method": "subscriptions/listen",
                    "params": {
                        "_meta": {
                            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                            "io.modelcontextprotocol/clientCapabilities": {},
                        },
                        "notifications": {"resourcesListChanged": True},
                    },
                }
                c.request(
                    "POST",
                    "/mcp",
                    json.dumps(body),
                    {
                        "Accept": "application/json, text/event-stream",
                        "Content-Type": "application/json",
                        "Authorization": "Bearer " + dev["token"],
                        "Mcp-Protocol-Version": "2026-07-28",
                        "Mcp-Method": "subscriptions/listen",
                    },
                )
                r = c.getresponse()
                stack.callback(r.close)
                check(
                    r.status == 200
                    and "text/event-stream" in r.getheader("content-type"),
                    "open SSE",
                )
                event(r, "notifications/subscriptions/acknowledged")
                streams.append(r)
            start = clock()
            update = publish("after", published["etag"])
            for stream in streams:
                event(stream, "notifications/resources/list_changed")
            timing["publicationToBothNotificationsMs"] = elapsed(start)
            for dev in (a, b):
                read = h.rpc(
                    dev["token"],
                    "resources/read",
                    {"uri": "skill://standalone/guide/SKILL.md"},
                )
                check(
                    read["result"]["contents"][0]["text"]
                    == (guide / "SKILL.md").read_text(),
                    "stale read",
                )
                catalog = h.request(
                    "/v1/skills/manifest", token=dev["token"], remote=True
                )
                check(
                    any(
                        r["key"] == "standalone/guide"
                        and r["revision"] == update["revision"]
                        for r in catalog["skills"]
                    ),
                    "stale manifest",
                )
        start = clock()
        h.cli("policy", "remove", "member:one", "skill", "standalone/guide")
        revised = h.request("/v1/skills/manifest", token=a["token"], remote=True)
        check(
            not any(r["key"] == "standalone/guide" for r in revised["skills"]),
            "withdrawal",
        )
        timing["permissionChangeMs"] = elapsed(start)
        start = clock()
        h.cli("workspace", "revoke", a["deviceId"])
        h.request("/v1/me", token=a["token"], remote=True, raw=True, status=401)
        timing["deviceRevocationMs"] = elapsed(start)
        check(
            h.request("/v1/me", token=b["token"], remote=True)["subject"] == "two",
            "peer unavailable",
        )
        start = clock()
        fresh = h.enroll("one", "recovered")
        check(
            h.request("/v1/me", token=fresh["token"], remote=True)["subject"] == "one",
            "recovery",
        )
        h.request("/v1/me", token=a["token"], remote=True, status=401, raw=True)
        timing["replacementDeviceMs"] = elapsed(start)
        return timing


def distribution(exe, archive=None):
    if archive:
        check(digest(archive) == ref_sha, "reference archive digest")
        with zipfile.ZipFile(archive) as z:
            files = [x for x in z.infolist() if not x.is_dir()]
            check(
                all(
                    Path(x.filename).is_relative_to(".")
                    and ".." not in Path(x.filename).parts
                    and (exe.parent / x.filename).read_bytes() == z.read(x)
                    for x in files
                ),
                "reference install must match archive",
            )
            size = sum(x.file_size for x in files)
            shipped = archive.stat().st_size
    else:
        files = None
        size = exe.stat().st_size
        shipped = None
    with tempfile.TemporaryFile() as buf:
        with zipfile.ZipFile(
            buf, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6
        ) as z:
            if files:
                for f in files:
                    z.write(exe.parent / f.filename, f.filename)
            else:
                z.write(exe, "mlink")
        compressed = buf.tell()
    return {
        "executableSha256": digest(exe),
        "installedBytes": size,
        "zip6Bytes": compressed,
        "officialArchiveBytes": shipped,
    }


def summary(raw):
    out = {}
    for kind, runs in raw["products"].items():
        out[kind] = {}
        for size, group in runs.items():
            samples = [s for run in group for s in run["samples"]]
            by_op = {}
            for op in sorted({s["op"] for s in samples}):
                rows = [s for s in samples if s["op"] == op]
                by_op[op] = {
                    **{
                        metric: describe([s[metric] for s in rows])
                        for metric in ("ms", "textBytes", "bodyBytes")
                    },
                    "successful": len(rows),
                    "failures": 0,
                }
            out[kind][size] = {
                "timing": {
                    key: describe([r[key] for r in group])
                    for key in (
                        "startupMs",
                        "restartMs",
                        "registrationMs",
                        "threeAdditionalSessionsMs",
                        "removeAndConfirmMs",
                        "setupSteps",
                    )
                },
                "idle": {
                    key: describe([r["loadedIdle"][key] for r in group])
                    for key in ("gatewayPhysical", "treePhysical", "treeRss")
                },
                "peaks": {
                    key: describe([max(p[key] for p in r["peaks"]) for r in group])
                    for key in (
                        "gatewayHighWater",
                        "treePhysical",
                        "treeRss",
                        "children",
                    )
                },
                "operations": by_op,
                "providerDelayMs": {
                    tool: describe(
                        [
                            item["serviceMs"]
                            for r in group
                            for item in r["events"]
                            if item.get("tool") == tool
                        ]
                    )
                    for tool in ("slow", "lookup", "large")
                },
                "providerStarts": describe(
                    [sum(e["phase"] == "start" for e in r["events"]) for r in group]
                ),
                "validatedResults": len(samples),
            }
    out["linkShared"] = {
        key: describe([s[key] for s in raw["shared"]]) for key in raw["shared"][0]
    }
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument(
        "--reference",
        type=Path,
        help="Directory containing the official Executor 1.6.11 Apple silicon zip and its contents",
    )
    p.add_argument(
        "--source",
        default="HEAD",
        help="Git revision used to build the measured Link binary",
    )
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--runs", type=int, default=6)
    p.add_argument("--samples", type=int, default=12)
    args = p.parse_args()
    check(args.runs > 0 and args.samples > 0, "positive sample counts")
    args.out.mkdir(parents=True, exist_ok=True)
    link = args.binary.resolve()
    products = {"link": link}
    raw = {
        "machine": {
            "os": platform.platform(),
            "arch": platform.machine(),
            "cpu": subprocess.check_output(
                ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
            ).strip(),
            "ramBytes": int(subprocess.check_output(["sysctl", "-n", "hw.memsize"])),
        },
        "source": subprocess.check_output(
            [
                "git",
                "rev-parse",
                "--verify",
                "--end-of-options",
                args.source + "^{commit}",
            ],
            cwd=here,
            text=True,
        ).strip(),
        "python": platform.python_version(),
        "rust": subprocess.check_output(
            ["rustc", "+stable", "--version"], text=True
        ).strip(),
        "account": "local operator with fresh private profile",
        "transport": "Streamable HTTP 2025-11-25 to separate native gateways, identical stdio servers",
        "samplesPerRound": args.samples,
        "rounds": args.runs,
        "products": {"link": {}},
        "distribution": {"link": distribution(link)},
        "shared": [],
    }
    if args.reference:
        exe = args.reference.resolve() / "executor"
        raw["distribution"]["executor"] = distribution(
            exe, exe.parent / "executor-darwin-arm64.zip"
        )
        raw["reference"] = {"version": "v1.6.11", "sha256": ref_sha}
        products["executor"] = exe
        raw["products"]["executor"] = {}
    for count in (300, 1000):
        for i in range(args.runs):
            round_stats = []
            for kind in list(products)[:: 1 if i % 2 == 0 else -1]:
                with tempfile.TemporaryDirectory(prefix="link-compare-") as home:
                    g = Gateway(kind, products[kind], Path(home), count)
                    row = g.test(args.samples)
                    round_stats.append(Counter(s["op"] for s in row["samples"]))
                    check(
                        row["unexpectedResults"] == 0
                        and row["forbiddenDispatches"] == 0,
                        "invalid experiment",
                    )
                    raw["products"][kind].setdefault(str(count), []).append(row)
                    print(
                        "PASS",
                        kind,
                        count,
                        "round",
                        i + 1,
                        row["successful"],
                        "results",
                        flush=True,
                    )
            check(all(t == round_stats[0] for t in round_stats), "different workloads")
    for _ in range(args.runs):
        raw["shared"].append(shared(link))
    text = json.dumps(raw, sort_keys=True)
    check(
        not any(
            k in text
            for k in (
                "Bearer ",
                "device_",
                "/Users/",
                "127.0.0.1",
                "/private/",
                "/tmp/",
            )
        ),
        "unredacted output",
    )
    with (
        (args.out / "raw.json.gz").open("wb") as buf,
        gzip.GzipFile(fileobj=buf, mode="wb", mtime=0) as z,
    ):
        z.write(text.encode())
    result = {
        "summary": summary(raw),
        "distribution": raw["distribution"],
        "machine": raw["machine"],
        "source": raw["source"],
        "scope": "local comparison and separate simulated shared Link trial; hosted and reference desktop untested",
    }
    (args.out / "summary.json").write_text(json.dumps(result, indent=2) + "\n")
    print("Verified local trials, shared notification and policy receipts", flush=True)


if __name__ == "__main__":
    main()
