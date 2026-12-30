"""Drive the real desktop helper and macOS managed CLI against a disposable gateway."""

import hashlib
import http.server
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import threading
import time


class Gateway(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        assert self.path == "/health" and not self.headers.get("Authorization")
        state["probes"] += 1
        mode = state["mode"]
        health = dict(name="link", status="ready", pid=os.getpid())
        if mode == "changed":
            registration.write_text(json.dumps(dict(record, pid=1)))
        if mode == "wrong":
            health["pid"] += 1
        if mode == "slow":
            # Both connections encounter the same 3.27-second stall.
            until = state.setdefault("ready_at", time.monotonic() + 3.27)
            time.sleep(max(0, until - time.monotonic()))
        if mode == "outage":
            time.sleep(6)
        self.reply(b"{" if mode == "invalid" else json.dumps(health).encode())

    def do_POST(self):
        state["calls"] += 1
        assert self.path == "/v1/tools/call"
        assert self.headers.get("Authorization") == "Bearer " + token
        self.rfile.read(int(self.headers["Content-Length"]))
        if state["mode"] != "lost_reply":
            self.reply(b'{"ok":true}')

    def reply(self, data):
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass


def check(mode, probes, calls, message="", desktop=True):
    state.clear()
    state.update(mode=mode, probes=0, calls=0)
    registration.write_text(json.dumps(dict(record, pid=1) if mode == "dead" else record))
    args = ["desktop", "--request"] if desktop else ["call", "tools.fixture.write", "--input", "{}"]
    start = time.monotonic()
    result = subprocess.run(
        [binary, "--remote", "local", *args], env=env, timeout=8,
        input='{"operation":"call","body":{"calls":{"path":"tools.fixture.write","input":{}}}}',
        capture_output=True, text=True,
    )
    elapsed = time.monotonic() - start
    assert (state["probes"], state["calls"]) == (probes, calls), (state, result.stderr)
    if desktop:
        reply = json.loads(result.stdout)
        assert reply["ok"] == (mode in ("slow", "ready")), reply
        assert bool(reply.get("transient")) == (mode == "outage"), reply
        assert message in reply.get("message", ""), reply
    else:
        assert (result.returncode == 0) == (mode in ("slow", "ready")), result.stderr
        assert message in result.stderr, result.stderr
    if mode == "slow":
        assert elapsed >= 3.27
        del state["ready_at"]
    if mode == "outage":
        assert 3.8 < elapsed < 5.5, elapsed
    results.append(dict(entry=args[0], seconds=round(elapsed, 3), **state))


binary = Path(sys.argv[1]).resolve()
results, state = [], {}
with tempfile.TemporaryDirectory() as home, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Gateway) as server:
    root = Path(home).resolve()
    env = {k: v for k, v in os.environ.items() if not k.startswith("LINK_")}
    env.update(HOME=home, LINK_DATA_DIR=str(root), LINK_KEY_STORAGE="file")
    token = secrets.token_hex(32)
    (root / "gateway.token").touch(mode=0o600)
    (root / "gateway.token").write_text(token)
    registration = root / "service.json"
    port = server.server_port
    record = dict(pid=os.getpid(), host="127.0.0.1", port=port, version="test",
                  url=f"http://127.0.0.1:{port}")
    threading.Thread(target=server.serve_forever, daemon=True).start()
    check("slow", 2, 1)
    check("outage", 2, 0, "timed out")
    check("ready", 1, 1)
    check("dead", 0, 0, "no longer running")
    check("invalid", 1, 0, "Invalid")
    check("wrong", 1, 0, "identity mismatch")
    check("changed", 1, 0, "changed")
    check("lost_reply", 1, 1)
    if sys.platform == "darwin":
        # Only the existence of a profile-specific plist marks a managed CLI.
        # Never load a job or touch the real login agent.
        label = hashlib.sha256(os.fsencode(root)).hexdigest()[:16]
        agents = root / "Library/LaunchAgents"
        agents.mkdir(parents=True)
        (agents / f"io.github.novnski.link.{label}.plist").touch()
        check("slow", 2, 1, desktop=False)
        check("wrong", 1, 0, "identity mismatch", desktop=False)
        check("lost_reply", 1, 1, desktop=False)
    server.shutdown()
Path(sys.argv[2]).write_text(json.dumps(results, indent=2) + "\n")
