"""#87. Sleep, a dropped subscription, stale validators, shared writers and review.

No-agent mode must never subscribe or install. Revocation while a transfer is in
flight must not activate the staged skill. A stale signal may trigger a fresh
check but can never supply the bytes, revision or destination to be installed.
"""

import contextlib
import hashlib
import json
import os
import queue
import secrets
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from shared_fixture import Hub, Proxy

os.umask(0o077)
BIN = Path(sys.argv[1]).resolve()
KEY = "io.github.novnski.link/skills"
calls = Counter()
disabled = False
hold = threading.Event()
release = threading.Event()
held = False
timing = {}
tags = {}
marker = secrets.token_hex(16)


class Network(Proxy):
    def do_POST(self):
        if self.headers.get("mcp-method") == "subscriptions/listen":
            calls["listen"] += 1
            if disabled:
                calls["stream-disabled"] += 1
                self.send_error(405)
                return
        if self.headers.get("x-link-skills-revision"):
            calls["client-validators"] += 1
        super().do_POST()

    def do_GET(self):
        url = urlsplit(self.path)
        if url.path == "/v1/skills/content":
            key = parse_qs(url.query)["key"][0]
            calls["download-" + key] += 1
        elif url.path == "/v1/skills/manifest":
            calls["checks"] += 1
            if self.headers.get("If-None-Match"):
                calls["conditional"] += 1
        super().do_GET()

    def send_header(self, key, val):
        if key.lower() == "content-length" and self.path.startswith(
            "/v1/skills/content?"
        ):
            calls["bundle-bytes"] += int(val)
        super().send_header(key, val)

    def end_headers(self):
        if held and "/v1/skills/content?" in self.path:
            hold.set()
            assert release.wait(12)
        super().end_headers()


def duration(start):
    return round((time.monotonic() - start) * 1000)


def wait(label, predicate, timeout=14):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if predicate():
            return
        time.sleep(0.03)
    raise AssertionError(label)


def tree(home):
    return {
        str(f.relative_to(home)): hashlib.sha256(f.read_bytes()).hexdigest()
        for f in home.rglob("*")
        if f.is_file()
    }


def env(home):
    cfg = {k: v for k, v in h.env.items() if not k.startswith("LINK_")}
    cfg.update(
        LINK_KEY_STORAGE="file", LINK_DATA_DIR=str(home / "data"), HOME=str(home)
    )
    return cfg


def cli(home, *cmd, stdin=None, fail=False):
    p = subprocess.run(
        [BIN, *cmd],
        input=stdin,
        cwd=home,
        env=env(home),
        text=True,
        capture_output=True,
        timeout=20,
        check=False,
    )
    h.clean(p.stdout + p.stderr)
    assert bool(p.returncode) == fail, (cmd[0], p.returncode, p.stderr[:180])
    return p.stderr if fail else json.loads(p.stdout)


def pair(home):
    home.mkdir()
    code = h.workspace("invite", member="alex", profile="worker")["invite"]
    h.canaries.append(code)
    return cli(
        home,
        "remote",
        "add",
        "work",
        h.origin,
        "--device",
        home.name,
        "--ca-file",
        h.root / "tls.pem",
        stdin=code,
    )


def sync(home, *opts):
    return cli(
        home,
        "--remote",
        "work",
        "skills",
        "sync",
        "--dir",
        home / "active",
        "--source",
        "standalone",
        *opts,
    )


def skill(name, version, script=False):
    dest = h.root / name
    dest.mkdir(exist_ok=True)
    (dest / "SKILL.md").write_text(
        f"---\nname: {name}\ndescription: Demo\n---\n{version}"
    )
    if script:
        (dest / "scripts").mkdir(exist_ok=True)
        (dest / "scripts" / "script.sh").write_text(f"touch {marker}")
    old = tags.get(name)
    tags[name] = h.cli("skills", "import", dest, *(["--if-match", old] if old else []))[
        "etag"
    ]


def packet(method, params=None, prior=None, modern=False):
    payload = dict(params or {})
    meta = {}
    if modern:
        meta.update(
            {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
            }
        )
    if prior is not None:
        meta[KEY] = prior
    if meta:
        payload["_meta"] = meta
    return {"jsonrpc": "2.0", "id": 11, "method": method, "params": payload}


def status(action="status", baseline=None):
    return packet(
        "tools/call",
        {
            "name": "skills",
            "arguments": {
                "action": action,
                **({"baseline": baseline} if baseline else {}),
            },
        },
    )


def rpc(home, p):
    return cli(home, "mcp", "--remote", "work", stdin=json.dumps(p) + "\n")["result"]


def path(home, name="guide"):
    return home / "active" / name / "SKILL.md"


def text(home, value, name="guide"):
    try:
        return path(home, name).read_text().endswith(value)
    except OSError:
        return False


class Job:
    def __init__(self, home, *args):
        self.p = subprocess.Popen(
            [BIN, "--remote", "work", *args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env(home),
            text=True,
            cwd=home,
        )
        self.messages = queue.Queue()

        def collect():
            for line in self.p.stdout:
                h.clean(line)
                self.messages.put(json.loads(line))

        self.reader = threading.Thread(target=collect, daemon=True)
        self.reader.start()

    def rpc(self, data):
        self.p.stdin.write(json.dumps(data) + "\n")
        self.p.stdin.flush()
        return self.messages.get(timeout=10)["result"]

    def expect(self, key):
        end = time.monotonic() + 15
        while time.monotonic() < end:
            obj = self.messages.get(timeout=15)
            if key in str(obj):
                return obj
        raise AssertionError("missing watcher state " + key)

    def stop(self):
        if self.p.poll() is None:
            self.p.terminate()
            self.p.wait(6)
        self.reader.join(3)
        h.clean(self.p.stderr.read())
        self.p.stdin.close()
        self.p.stdout.close()
        self.p.stderr.close()


@contextlib.contextmanager
def job(*args):
    p = Job(*args)
    try:
        yield p
    finally:
        p.stop()


def digest(items):
    return hashlib.sha256(json.dumps(items, sort_keys=True).encode()).hexdigest()


with tempfile.TemporaryDirectory() as td:
    root = Path(td).resolve()
    server, live, sleepy, remote, waiting = (
        root / k for k in ["server", "live", "sleepy", "remote", "wait"]
    )
    server.mkdir()
    with Hub(server, BIN) as h:
        h.server.RequestHandlerClass = Network
        with h.running():
            h.cli("workspace", "init")
            h.cli("profiles", "create", "worker", "--allow", "*")
            h.cli("workspace", "add", "alex")
            h.cli(
                "policy",
                "set",
                "member:alex",
                "source",
                "standalone",
                "--effect",
                "allow",
            )
            clients = [pair(home) for home in [live, sleepy, remote, waiting]]
            skill("guide", "first")
            skill("remove", "initial")
            initial = tree(remote)
            prior = rpc(remote, status())["structuredContent"]
            plain = rpc(remote, packet("tools/list"))
            h.check(
                "no hints without negotiation",
                KEY not in plain.get("_meta", {})
                and calls["listen"] == 0
                and not (remote / "active").exists(),
            )
            for home in [live, sleepy, waiting]:
                sync(home, "--allow-updates")
            assert (
                "policy"
                in cli(
                    remote,
                    "--remote",
                    "work",
                    "skills",
                    "watch",
                    "--dir",
                    remote / "unmanaged",
                    fail=True,
                ).lower()
            )
            assert tree(remote) == initial
            count = calls["download-standalone/guide"]
            args_live = ["mcp", "--sync-skills", live / "active"]
            with job(live, *args_live) as one, job(live, *args_live) as two:
                for current in [one, two]:
                    assert current.rpc(packet("tools/list"))["tools"]
                wait(
                    "one subscription",
                    lambda: h.admin("/api/gateway/subscriptions")["active"] == 1,
                )
                t = time.monotonic()
                skill("guide", "second")
                wait("stream update", lambda: text(live, "second"))
                timing["stream"] = duration(t)
                h.check(
                    "one download for two agents",
                    calls["download-standalone/guide"] == count + 1
                    and calls["listen"] == 1,
                )
                skill("extra", "new")
                h.cli("skills", "delete", "remove", "--if-match", tags["remove"])
                skill("guide", "third")
                wait(
                    "latest files",
                    lambda: (
                        text(live, "third")
                        and text(live, "new", "extra")
                        and not path(live, "remove").exists()
                    ),
                )
                t = time.monotonic()
                hint = rpc(
                    remote,
                    packet(
                        "tools/list", prior={"digest": prior["digest"]}, modern=True
                    ),
                )
                timing["nextRequest"] = duration(t)
                current = rpc(remote, status())["structuredContent"]
                h.check(
                    "compact negotiated stale hint",
                    hint["_meta"][KEY]["status"] == "stale"
                    and hint["_meta"][KEY]["digest"] == current["digest"]
                    and hint["tools"] == plain["tools"]
                    and "known" not in hint["_meta"][KEY],
                )
                delta = rpc(remote, status("diff", prior))["structuredContent"]
                h.check(
                    "diff over missed changes",
                    delta["updated"] == ["standalone/guide"]
                    and delta["added"] == ["standalone/extra"]
                    and delta["removed"] == ["standalone/remove"],
                )
                expired = rpc(remote, status("diff", {**prior, "digest": "stale"}))[
                    "structuredContent"
                ]
                assert expired["fullRefresh"]
                wait("settled leader", lambda: text(live, "third"))
                assert two.rpc(packet("tools/list"))["tools"]
                h.check(
                    "named bridge carries validator", calls["client-validators"] > 0
                )
            before = calls["listen"]
            t = time.monotonic()
            skill("guide", "next-request")
            result = cli(
                live,
                "--remote",
                "work",
                "mcp",
                "--sync-skills",
                live / "active",
                "--sync-on-request",
                stdin=json.dumps(packet("tools/list")) + "\n",
            )
            timing["shortLived"] = duration(t)
            h.check(
                "short lived bridge revalidates before exit",
                result["result"]["tools"]
                and text(live, "next-request")
                and before == calls["listen"],
            )
            disabled = True
            t = time.monotonic()
            with job(
                sleepy,
                "skills",
                "watch",
                "--dir",
                sleepy / "active",
                "--interval-ms",
                "450",
            ) as watcher:
                res = watcher.expect("lastVerified")
                wait(
                    "resume converged",
                    lambda: (
                        text(sleepy, "next-request")
                        and text(sleepy, "new", "extra")
                        and not path(sleepy, "remove").exists()
                    ),
                )
                timing["wake"] = duration(t)
                h.check(
                    "missed edits recovered",
                    res["downloads"] == 2 and res["bytes"] > 0 and res["lastVerified"],
                )
                wait("SSE disabled", lambda: calls["stream-disabled"] > 0)
                t = time.monotonic()
                skill("guide", "fourth")
                wait("polling fallback", lambda: text(sleepy, "fourth"))
                timing["conditional"] = duration(t)
                assert calls["conditional"] > 0
                sync(live)
                prior_view = current
                tip = rpc(remote, status())["structuredContent"]
                for baseline in [prior, prior_view, prior]:
                    assert (
                        rpc(remote, packet("tools/list", prior=baseline))["_meta"][KEY][
                            "digest"
                        ]
                        == tip["digest"]
                    )
                stable = rpc(remote, packet("tools/list", prior=tip))
                assert KEY not in stable.get("_meta", {})
                latest = rpc(
                    remote,
                    packet(
                        "resources/read", {"uri": "skill://standalone/guide/SKILL.md"}
                    ),
                )
                assert "fourth" in latest["contents"][0]["text"]
                views = []
                for home in [live, sleepy]:
                    known = {
                        k: next(
                            s["revision"]
                            for s in sync(home, "--offline")["changes"]
                            if s["key"] == k
                        )
                        for k in tip["known"]
                    }
                    views.append(digest(known))
                views.append(digest(tip["known"]))
                h.check(
                    "three surfaces converge without downgrade",
                    len(set(views)) == 1 and tree(remote) == initial,
                )
                h.evidence["inventories"] = views
                path(sleepy).write_text("my edit")
                skill("guide", "fifth")
                skill("risky", "review", script=True)
                watcher.expect("conflict")
                report = watcher.expect("review")
                h.check(
                    "review and conflict remain pending",
                    not path(sleepy, "risky").exists()
                    and not (sleepy / marker).exists()
                    and text(sleepy, "my edit")
                    and report["lastVerified"],
                )
            with job(
                waiting,
                "skills",
                "watch",
                "--dir",
                waiting / "active",
                "--poll-only",
                "--interval-ms",
                "400",
            ) as w:
                w.expect("lastVerified")
                held = True
                skill("guide", "latest-not-authorized")
                try:
                    wait("transfer started", hold.is_set)
                    h.cli("workspace", "revoke", clients[-1]["deviceId"])
                finally:
                    held = False
                    release.set()
                w.expect("quarantine")
                wait("quarantine after revoke", lambda: not path(waiting).exists())
                saved = [
                    x.read_text() for x in waiting.glob(".link-sync-*/saved-*/SKILL.md")
                ]
                h.check(
                    "revocation before activation",
                    all("latest-not-authorized" not in s for s in saved)
                    and not path(waiting).exists(),
                )
        fallback = sync(sleepy, "--offline")
        h.check(
            "offline status after gateway sleep",
            fallback["lastVerified"] and fallback["offline"],
        )
        with job(
            sleepy,
            "skills",
            "watch",
            "--dir",
            sleepy / "active",
            "--poll-only",
            "--interval-ms",
            "400",
        ) as watch:
            watch.expect("offline")
            with h.running():
                t = time.monotonic()
                skill("wake", "fresh")
                wait("server reconnect", lambda: text(sleepy, "fresh", "wake"))
                timing["reconnect"] = duration(t)
        assert calls["bundle-bytes"] > 0
        h.evidence["latencyMs"] = timing
        h.evidence["traffic"] = dict(calls)
        h.save(sys.argv[2])
