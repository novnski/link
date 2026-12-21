"""Run the real CLI against a private daemon and a loopback MCP fixture."""

import http.server
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlsplit

binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
checks = []
seen = []
odd = "a/../b?#&% 雪"


def check(label, ok):
    if not ok:
        raise AssertionError(label)
    checks.append(label)
    print("PASS", label, flush=True)


def run(*args, fail=False, stdin=None):
    out = subprocess.run(
        [binary, *args],
        cwd=root,
        env=env,
        timeout=8,
        capture_output=True,
        text=True,
        input=stdin,
        check=False,
    )
    if (out.returncode != 0) != fail:
        raise RuntimeError((args[0], out.returncode, out.stderr[:220]))
    if fail:
        return out.stderr
    if stdin is not None:
        return [json.loads(line) for line in out.stdout.splitlines()]
    return json.loads(out.stdout)


def rpc(i, method):
    return {"id": i, "jsonrpc": "2.0", "method": method, "params": {}}


def frames(messages):
    return "".join(json.dumps(m) + "\n" for m in messages)


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def handle_request(self):
        path = urlsplit(self.path)
        seen.append((path, self.headers))
        body = json.loads(
            self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}"
        )
        if path.path == "/health":
            data = {"name": "link", "status": "ready", "pid": os.getpid() + 100}
        elif path.path.endswith("/source"):
            self.send_error(403)
            return
        elif path.path == "/api/gateway/auth/status":
            data = {"revision": odd, "connections": [{"address": "tools.demo"}]}
        elif path.path == "/api/gateway/auth/refresh":
            data = {
                "ok": True,
                "data": {"address": "tools.demo", "pendingUntil": "pending"},
            }
        elif path.path == "/mcp":
            if self.command == "GET":
                self.send_error(405)
                return
            if body["method"] == "fail":
                self.send_error(502)
                return
            if "id" not in body:
                self.send_response(202)
                self.end_headers()
                return
            if body["method"] == "ping":
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                self.wfile.write(
                    b': comment\r\ndata: {"jsonrpc":"2.0","method":"notifications/progress"}\r\n\r\n'
                )
                self.wfile.write(
                    b'data: {"jsonrpc":"2.0",\r\ndata: "id":"x","result":{"alive":true}}\r\n\r\n'
                )
                return
            data = {
                "jsonrpc": "2.0",
                "id": body["id"],
                "result": {"protocolVersion": "2025-11-25"},
            }
        else:
            data = {"ok": True}
        self.send_response(200)
        if body.get("method") == "initialize":
            self.send_header("Mcp-Session-Id", "fixture-123")
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(data, indent=2).encode())

    do_GET = do_POST = do_DELETE = handle_request


def transport():
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        port = server.server_port
        url = f"http://127.0.0.1:{port}"
        remote = ("--server", url)
        record = {
            "host": "127.0.0.1",
            "port": port,
            "url": url,
            "version": "test",
            "pid": os.getpid(),
        }
        (root / "service.json").write_text(json.dumps(record))
        run(*remote, "status")
        check(
            "65 wrong PID never receives profile credential",
            seen[0][0].path == "/health"
            and all("Authorization" not in h for _, h in seen),
        )
        (root / "service.json").unlink()
        for entity, args in [
            ("apps", ("apps", "get", "--app", odd)),
            ("accounts", ("accounts", "delete", "--account", odd)),
            ("approvals", ("approvals", "decide", odd, "decline")),
        ]:
            run(*remote, *args)
            p = seen[-1][0]
            check(
                "66 single segment " + entity,
                not p.query
                and p.path.split("/")[:3] == ["", "v1", entity]
                and len(p.path.split("/")) == 4
                and unquote(p.path.split("/")[-1]) == odd,
            )
        count = len(seen)
        run(*remote, "apps", "delete", "--app", "..", fail=True)
        check("66 dot segment rejected before dispatch", len(seen) == count)
        for key, args in [
            ("app", ("schedules", "--app", odd)),
            ("provider", ("accounts", "list", "--provider", odd)),
            ("after", ("auth", "refresh", "demo", "--wait", "--json")),
        ]:
            run(*remote, *args)
            check("66 encoded " + key, parse_qs(seen[-1][0].query) == {key: [odd]})
        err = run(*remote, "apps", "source", "--app", odd, "--out", "export", fail=True)
        check(
            "24 source HTTP error prevents export",
            "403" in err and not (root / "export").exists(),
        )
        before = len(seen)
        replies = run(
            *remote,
            "mcp",
            stdin=frames(
                [
                    rpc(1, "initialize"),
                    {"jsonrpc": "2.0", "method": "notifications/initialized"},
                    rpc("x", "ping"),
                    rpc(3, "fail"),
                ]
            ),
        )
        check("No companion stream without advertised support", len(seen) == before + 4)
        check(
            "23 structured HTTP failure and SSE",
            len(replies) == 3
            and replies[1]["result"]["alive"]
            and replies[2]["id"] == 3
            and "502" in replies[2]["error"]["message"],
        )
        check(
            "23 negotiated session headers",
            all(
                h.get("Mcp-Session-Id") == "fixture-123"
                and h.get("Mcp-Protocol-Version") == "2025-11-25"
                and "text/event-stream" in h.get("Accept", "")
                for _, h in seen[-3:]
            ),
        )
        server.shutdown()


with tempfile.TemporaryDirectory(prefix="link-transport-") as tmp:
    root = Path(tmp)
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        listen_port = s.getsockname()[1]
    env = {
        "HOME": tmp,
        "PATH": os.environ["PATH"],
        "LINK_KEY_STORAGE": "file",
        "LINK_DATA_DIR": tmp,
        "LINK_PORT": str(listen_port),
        "LINK_HOST_BIND": "invalid-address",
        "LINK_APPROVAL_MODE": "automatic",
    }
    check("24 bind alias", "Invalid bind address" in run("serve", fail=True))
    with subprocess.Popen(
        [binary, "serve", "--bind", "127.0.0.1"],
        env=env,
        cwd=tmp,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    ) as daemon:
        try:
            for _ in range(150):
                if (root / "service.json").exists():
                    break
                time.sleep(0.02)
            status = run("--server", f"http://127.0.0.1:{listen_port}", "status")
            check(
                "24 explicit bind and approval alias",
                status["approvalMode"] == "automatic" and status["pid"] == daemon.pid,
            )
        finally:
            daemon.terminate()
            daemon.wait(5)
    check(
        "65 unregister on SIGTERM",
        not (root / "service.json").exists() and not (root / "link.pid").exists(),
    )
    info = run("--standalone", "mcp", stdin=frames([rpc(0, "initialize")]))[0]
    check(
        "23 honest capabilities",
        info["result"]["capabilities"] == {"tools": {}, "resources": {}},
    )
    transport()
    receipt.write_text(json.dumps(checks, indent=2) + "\n")
