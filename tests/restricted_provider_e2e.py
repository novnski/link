"""#93. Exercise the public path, a real isolated stdio provider and a second HTTP provider.

Fail for any unreviewed launch, privilege escalation via an edit, inherited block loss,
stale confirmation, leaked environment, unrestricted fallback, denied-path read, stray
descendant, cross-provider disruption, missing rollback review or incomplete teardown.
"""

import concurrent.futures
import contextlib
import hashlib
import http.server
import json
import os
import secrets
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from shared_fixture import Hub

os.umask(0o077)
repo = Path(__file__).resolve().parents[1]
prefix = "link-proof-" + secrets.token_hex(6)
addr = "tools.reports.user.default"
probe = addr + ".probe"
unused = addr + ".unused"


class Other(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        q = json.loads(self.rfile.read(int(self.headers["content-length"])))
        results = {
            "server/discover": {
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": "read",
                        "description": "Read",
                        "annotations": {"readOnlyHint": True},
                        "inputSchema": {"type": "object"},
                    }
                ]
            },
            "tools/call": {
                "content": [{"type": "text", "text": "separate-connection-ok"}]
            },
        }
        value = json.dumps(
            {
                "jsonrpc": "2.0",
                "id": q.get("id"),
                "result": results.get(q["method"], {}),
            }
        ).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(value)))
        self.end_headers()
        self.wfile.write(value)


def docker(*cmd):
    p = subprocess.run(
        ["docker", *cmd], check=False, timeout=240, capture_output=True, text=True
    )
    if p.returncode:
        raise RuntimeError(("Docker fixture failed", cmd[0], p.returncode))
    return p.stdout.strip()


def running():
    return docker(
        "ps", "-a", "-q", "--filter", "label=link.provider=" + prefix
    ).splitlines()


def wait_for(predicate, seconds=8):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if predicate():
            return True
        time.sleep(0.15)
    return False


def definition(version):
    return {
        "transport": "stdio",
        "processScope": {
            "mode": "container",
            "package": prefix,
            "version": str(version),
            "image": images[version],
            "source": "fixture/local-build",
            "readFile": str(approved),
            "readSha256": sha,
            "destinations": [],
            "scan": "passed",
        },
    }


def save(v):
    config.write_text(json.dumps(v))
    return str(config)


def operator(op, **kwargs):
    return h.admin("/api/gateway/manage", {"action": op, "slug": "reports", **kwargs})


def invoke(path=probe, mode="read", member=None):
    call = {"calls": {"path": path, "input": {"mode": mode}}}
    if member is None:
        return h.admin("/v1/tools/call", call)
    return h.rpc(
        member,
        "tools/call",
        {"name": "call", "arguments": call},
        endpoint="/mcp/worker",
    )


@contextlib.contextmanager
def companion(v):
    save(v)
    with subprocess.Popen(
        [
            sys.executable,
            "-I",
            str(repo / "deploy/providers/companion.py"),
            "--manifest",
            str(config),
            "--profile",
            str(h.data),
            "--socket",
            str(sock),
        ],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    ) as p:
        try:
            if (
                not wait_for(lambda: sock.is_socket() or p.poll() is not None)
                or p.poll() is not None
            ):
                raise AssertionError("companion startup")
            yield
        finally:
            p.terminate()
            _, err = p.communicate(timeout=16)
            h.clean(err.decode(errors="replace"))
            assert not sock.exists() and wait_for(lambda: not running())


def review():
    preview = h.cli("connection", "review", "reports")
    assert preview["state"] == "quarantined" and preview["scope"]["version"] in (
        "1",
        "2",
    )
    rev = preview["revision"]
    assert len(rev) == 64
    h.cli("connection", "review", "reports", "--confirm", "f" * 64, fail=True)
    check = h.cli("connection", "review", "reports", "--confirm", rev)
    assert check["state"] == "approved" and check["revision"] == rev
    return rev


def independent():
    return "separate-connection-ok" in str(invoke("tools.secondary.user.default.read"))


with (
    tempfile.TemporaryDirectory(prefix="link93-", dir="/tmp") as tmp,
    Hub(tmp, sys.argv[1]) as h,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Other) as other,
    contextlib.ExitStack() as cleanup,
):
    threading.Thread(target=other.serve_forever, daemon=True).start()
    cleanup.callback(other.shutdown)
    tmp = Path(tmp).resolve()
    root = tmp / "runner"
    root.mkdir(mode=0o700)
    sock = root / "reports.sock"
    config = tmp / "approved.json"
    approved = tmp / "report.txt"
    approved.write_text("only reviewed contents")
    (tmp / "other.txt").write_text("not part of the manifest")
    sha = hashlib.sha256(approved.read_bytes()).hexdigest()
    h.env.update(
        LINK_PROVIDER_DIR=str(root),
        LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1",
        LINK_MCP_TIMEOUT_MS="2400",
        PRIVATE_PARENT_ONLY=secrets.token_hex(24),
    )
    h.canaries.append(h.env["PRIVATE_PARENT_ONLY"])
    assert not running()
    images = {}
    with h.running():
        h.cli("workspace", "init")
        unscoped = {"transport": "stdio", "command": sys.executable}
        refused = operator("add", config=unscoped)
        h.check(
            "ordinary host command refused in public mode",
            not refused["ok"]
            and refused["error"]["code"] == "shared_stdio_requires_isolation",
        )
        native_error = h.cli(
            "apps",
            "import-mcp",
            "--name",
            "Unsafe",
            "--slug",
            "unsafe",
            "--command",
            sys.executable,
            fail=True,
        )
        assert "isolation" in native_error, "import must fail on the public launch gate"
        h.admin(
            "/v1/apps/import/mcp",
            {"name": "Unsafe", "command": sys.executable, "args": []},
            status=400,
        )
        for version in (1, 2):
            tag = prefix + ":" + str(version)
            docker(
                "build",
                "--build-arg",
                "VERSION=" + str(version),
                "-t",
                tag,
                str(repo / "tests/fixtures/restricted-provider"),
            )
            cleanup.callback(docker, "image", "rm", tag)
            images[version] = docker("image", "inspect", "--format", "{{.Id}}", tag)
        assert images[1] != images[2]
        v1, v2 = definition(1), definition(2)
        for field, value in [
            ("image", "latest"),
            ("scan", "pending"),
            ("destinations", ["example.invalid"]),
            ("mode", "off"),
            ("readFile", str(h.data / "link.db")),
        ]:
            bad = {**v1, "processScope": {**v1["processScope"], field: value}}
            assert not operator("add", config=bad)["ok"], field
        for extra in [
            {"env": {"KEY": "no"}},
            {"command": sys.executable},
            {"args": ["run"]},
            {"values": {"SECRET": "hidden"}},
        ]:
            assert not operator("add", config={**v1, **extra})["ok"]
        h.check(
            "reject mutable images, isolation overrides, unscanned artifacts and profile mounts",
            not running(),
        )
        h.cli("connection", "add", "reports", "--file", save(v1))
        h.cli("profiles", "create", "worker", "--allow", "reports")
        h.cli("workspace", "add", "reader")
        h.cli("policy", "set", "member:reader", "app", "reports", "--effect", "allow")
        member = h.enroll("reader", "machine")["token"]
        h.request(
            "/api/gateway/manage",
            {"action": "review", "slug": "reports"},
            token=member,
            remote=True,
            status=404,
            raw=True,
        )
        h.check(
            "quarantine does not start a process",
            "review" in h.cli("refresh", "reports", fail=True) and not running(),
        )
        first = review()
        h.check(
            "missing companion refuses launch",
            "unavailable" in h.cli("refresh", "reports", fail=True) and not running(),
        )
        h.admin(
            "/api/gateway/manage",
            {
                "action": "add",
                "slug": "secondary",
                "config": {
                    "transport": "http",
                    "endpoint": f"http://127.0.0.1:{other.server_port}/mcp",
                },
            },
        )
        h.cli("refresh", "secondary")
        h.cli("access", "tools.secondary.user.default.read", "approve")
        save(v1)
        alias = tmp / "alias"
        alias.symlink_to(root, target_is_directory=True)
        invalid = [Path("runner"), alias]
        for delimiter in (",", '"', "\r", "\n"):
            folder = tmp / ("mount" + delimiter)
            folder.mkdir(mode=0o700)
            invalid.append(folder)
        for folder in invalid:
            result = subprocess.run(
                [
                    sys.executable,
                    "-I",
                    repo / "deploy/providers/companion.py",
                    "--manifest",
                    config,
                    "--profile",
                    h.data,
                    "--socket",
                    folder / "reports.sock",
                ],
                cwd=tmp,
                check=False,
                capture_output=True,
                timeout=5,
            )
            assert result.returncode == 2 and not sock.exists()
        h.check("invalid Docker mount paths rejected before listening", True)
        with companion(v1):
            assert h.cli("refresh", "reports")["toolCount"] == 2
            h.cli("access", unused, "block")
            h.cli("access", probe, "approve")
            assert "verified-read" not in str(invoke(member=member))
            h.cli(
                "policy",
                "set",
                "member:reader",
                "account",
                "saved/" + addr,
                "--effect",
                "allow",
            )
            value = str(invoke(member=member))
            h.clean(value)
            h.check(
                "scoped member authorized through the real endpoint",
                all(
                    t in value
                    for t in (
                        "verified-read",
                        "file-denied",
                        "network-denied",
                        "private-env-absent",
                        "revision-1",
                    )
                ),
            )
            h.check(
                "previous actor session drained",
                wait_for(lambda: len(running()) == 1, 4),
            )
            inspect = json.loads(docker("inspect", running()[0]))[0]
            host = inspect["HostConfig"]
            assert (
                host["NetworkMode"] == "none"
                and host["ReadonlyRootfs"]
                and "ALL" in host["CapDrop"]
            )
            assert (
                0 < host["Memory"] <= 134217728
                and 0 < host["PidsLimit"] <= 32
                and 0 < host["NanoCpus"] <= 500000000
            )
            assert (
                inspect["Config"]["User"] == "65532:65532"
                and len(inspect["Mounts"]) == 1
            )
            assert (
                not inspect["Mounts"][0]["RW"]
                and inspect["Mounts"][0]["Destination"] == "/input/approved.txt"
            )
            h.check(
                "idle session and descendants exit", wait_for(lambda: not running(), 18)
            )
            approved.write_text("changed after review")
            h.check(
                "changed approved input cannot run",
                "verified-read" not in str(invoke()) and not running(),
            )
            approved.write_text("only reviewed contents")
            for fault in ["fail", "stall"]:
                with concurrent.futures.ThreadPoolExecutor(2) as pool:
                    result = pool.submit(invoke, probe, fault)
                    assert wait_for(lambda result=result: running() or result.done())
                    assert independent()
                    assert "verified-read" not in str(result.result(timeout=13))
                h.check(
                    fault + " cleans up the whole provider tree",
                    wait_for(lambda: not running()) and independent(),
                )
            h.cli("connection", "edit", "reports", "--file", save(v2))
            assert not operator("review", confirm=first)["ok"]
            assert "review" in h.cli("refresh", "reports", fail=True)
            h.check(
                "changed definition unavailable until reviewed",
                "verified-read" not in str(invoke()) and not running(),
            )
            second = review()
            assert first != second
            h.check(
                "mismatched runner definition rejected",
                "mismatch" in h.cli("refresh", "reports", fail=True) and not running(),
            )
        with companion(v2):
            h.cli("refresh", "reports")
            assert h.cli("access", unused)["override"] == "block"
            changed = h.cli("access", probe)
            h.check(
                "schema review retained when changing versions",
                changed["changed"] and "approval-required" in str(invoke()),
            )
            h.cli("access", probe, "approve")
            assert "revision-2" in str(invoke())
            h.cli("connection", "edit", "reports", "--file", save(v1))
            assert not operator("review", confirm=first)["ok"]
            h.check("rollback requires another review", review() not in (first, second))
    with h.running(), companion(v1):
        h.cli("refresh", "reports")
        h.cli("access", probe, "approve")
        assert (
            "revision-1" in str(invoke())
            and h.cli("access", unused)["override"] == "block"
        )
        h.cli("connection", "remove", "reports", "--confirm", addr)
        h.check(
            "removal drains sessions and HTTP still works",
            wait_for(lambda: not running()) and independent(),
        )
    h.evidence["isolation"] = {
        "platform": docker("info", "--format", "{{.OSType}}/{{.Architecture}}"),
        "mode": "offline-docker-companion",
        "reviewedVersions": [1, 2, 1],
        "rejectedConfigurations": 10,
        "deniedFileOperations": 3,
        "deniedNetworkOperations": 1,
        "remainingContainers": len(running()),
    }
    h.save(sys.argv[2])
