"""Exercise real Link processes and optional, temporary macOS user service.

The launchd test is explicit. It installs a unique disposable profile and
uninstalls it in finally. No existing service is stopped or reconfigured.
"""

import argparse
import json
import os
import socket
import subprocess
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("--launchd", action="store_true")
parser.add_argument("--output", type=Path)
opts = parser.parse_args()
binary = opts.binary.resolve()
evidence = {}
os.umask(0o077)


def check(name, value):
    if not value:
        raise RuntimeError(name)
    evidence[name] = True
    print("PASS", name, flush=True)


def call(*args, cwd=None, fail=False):
    p = subprocess.run(
        [binary, "--data-dir", cwd or profile, *args],
        env=env,
        capture_output=True,
        text=True,
        timeout=22,
        check=False,
    )
    if fail:
        return p.returncode != 0
    if p.returncode:
        raise RuntimeError(f"{args[0]} failed: {p.stderr[:200]}")
    return json.loads(p.stdout)


with tempfile.TemporaryDirectory(prefix="link-service-e2e-") as base:
    env = {k: os.environ[k] for k in ("HOME", "PATH")}
    env["LINK_KEY_STORAGE"] = "file"
    profile = Path(base, "gateway").resolve()
    sibling = Path(base, "other").resolve()
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = str(s.getsockname()[1])
    try:
        if opts.launchd:
            call("service", "install", "--port", port)
        else:
            env.update(LINK_PORT=port, LINK_APPROVALS="automatic")
            call("service", "start")
            check(
                "environment_approvals", call("status")["approvalMode"] == "automatic"
            )
        before = call("service", "status")
        check("correct_port", before["mcpUrl"] == f"http://127.0.0.1:{port}/mcp")
        call("service", "start")
        check(
            "start_idempotent",
            call("service", "status")["health"]["pid"] == before["health"]["pid"],
        )
        check(
            "isolated_profile",
            call("service", "status", cwd=sibling)["status"] == "stopped",
        )
        check("second_listener_rejected", call("serve", "--port", "0", fail=True))
        if opts.launchd:
            call("service", "restart")
        else:
            # Hold an authenticated request open across graceful shutdown to force
            # escalation. The replacement must be able to lock the same profile.
            with socket.create_connection(
                ("127.0.0.1", int(port)), timeout=5
            ) as pending:
                token = (profile / "gateway.token").read_text().strip()
                pending.sendall(
                    (
                        f"POST /v1/tools/execute HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
                        f"Authorization: Bearer {token}\r\nContent-Type: application/json\r\n"
                        "Content-Length: 100\r\nExpect: 100-continue\r\n\r\n"
                    ).encode()
                )
                check(
                    "request_in_flight", pending.recv(128).startswith(b"HTTP/1.1 100")
                )
                env["LINK_PORT"] = "0"  # restart prefers the previous port
                call("service", "restart")
            check("restart_environment", call("status")["approvalMode"] == "automatic")
        after = call("service", "status")
        check(
            "restarted_on_same_port",
            before["mcpUrl"] == after["mcpUrl"]
            and before["health"]["pid"] != after["health"]["pid"],
        )
        check(
            "new_client_reattaches",
            call("execute", "--code", "return 42")["execution"]["value"] == 42,
        )
        call("service", "stop")
        check("stopped", call("service", "status")["status"] == "stopped")
        if not opts.launchd:
            env["LINK_BIND"] = "invalid-address"
            call(
                "service",
                "start",
                "--bind",
                "127.0.0.1",
                "--port",
                port,
                "--approvals",
                "model",
            )
            check("explicit_flags_win", call("status")["approvalMode"] == "model")
        if opts.launchd:
            check("no_silent_local_fallback", call("apps", "list", fail=True))
            call("service", "start")
            check(
                "start_restores_port",
                call("service", "status")["mcpUrl"] == before["mcpUrl"],
            )
    finally:
        call("service", "uninstall" if opts.launchd else "stop")
    check("clean_shutdown", call("service", "status")["status"] == "stopped")
if opts.output:
    opts.output.write_text(json.dumps(evidence, indent=2) + "\n")
