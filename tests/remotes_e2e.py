"""#84. Two machine homes, two independent remote hubs and a local daemon."""

import concurrent.futures
import json
import os
import secrets
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from shared_fixture import Hub

os.umask(0o077)
APP = """
import {defineApp,router,object,mutation,query} from "apps";
export default defineApp({}, {tools:router({where:query({input:object({})},async()=>"TARGET"),
write:mutation({approval:false,input:object({})},async c=>{await c.cache.set("write",true);return "unexpected";}),
written:query({input:object({})},async c=>(await c.cache.get("write"))??false)})});
"""


def setup(hub, label):
    hub.admin(
        "/v1/apps",
        {
            "name": "Demo",
            "slug": "demo",
            "files": [{"path": "index.ts", "content": APP.replace("TARGET", label)}],
        },
    )
    hub.cli("workspace", "init")
    hub.cli("profiles", "create", "worker", "--allow", "demo")
    hub.cli("workspace", "add", "alex")
    hub.cli("policy", "set", "member:alex", "app", "demo", "--effect", "allow")


def run(home, *args, secret=None, bad=False, rpc=None, extra=None):
    env = {
        k: v for k, v in os.environ.items() if not k.startswith(("LINK_", "EXECUTOR_"))
    }
    env.update(
        HOME=str(home), LINK_DATA_DIR=str(home / "config"), LINK_KEY_STORAGE="file"
    )
    env.update(extra or {})
    cmd = [binary, *args]
    if rpc is not None:
        secret = json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "call",
                    "arguments": {"calls": {"path": "tools.demo." + rpc, "input": {}}},
                },
            }
        )
    proc = subprocess.run(
        cmd,
        check=False,
        timeout=20,
        capture_output=True,
        text=True,
        cwd=home,
        env=env,
        input=secret,
    )
    for t in canaries:
        assert t not in proc.stdout + proc.stderr
    if bad:
        assert proc.returncode or "error" in proc.stdout.lower()
        return True
    if proc.returncode:
        raise RuntimeError(proc.stderr[:220])
    return json.loads(proc.stdout)


def enroll(hub, home, name):
    code = hub.workspace("invite", member="alex", profile="worker")["invite"]
    canaries.append(code)
    return run(
        home,
        "remote",
        "add",
        name,
        hub.origin,
        "--device",
        home.name,
        "--ca-file",
        hub.root / "tls.pem",
        secret=code,
    )


def probe(home, name, expected):
    r = run(home, "mcp", "--remote", name, rpc="where")
    assert r["result"]["structuredContent"]["execution"]["value"]["value"] == expected
    return True


binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as folder:
    base = Path(folder)
    a, b, root, second, local = [
        base / name for name in ["a", "b", "hub", "second", "local"]
    ]
    for d in [a, b, root, second, local]:
        d.mkdir()
    with (
        Hub(root, binary) as h,
        Hub(second, binary) as other,
        Hub(local, binary) as own,
        other.running(),
        own.running(),
    ):
        canaries = [h.owner, other.owner, own.owner, secrets.token_hex(32)]
        setup(other, "second")
        setup(own, "private")
        with h.running():
            setup(h, "shared")
            left = enroll(h, a, "shared")
            right = enroll(h, b, "shared")
            enroll(other, a, "alternate")
            h.check("two distinct devices", left["deviceId"] != right["deviceId"])
            h.check(
                "two isolated homes",
                probe(a, "shared", "shared") and probe(b, "shared", "shared"),
            )
            h.check(
                "cli target",
                "shared"
                in str(run(a, "--remote", "shared", "call", "tools.demo.where")),
            )
            if "--tui" in sys.argv:
                sock = "mlink-remote-" + secrets.token_hex(8)

                def tmux(*cmd):
                    return subprocess.run(
                        ["tmux", "-L", sock, "-f", "/dev/null", *cmd],
                        capture_output=True,
                        check=True,
                        timeout=6,
                        text=True,
                    ).stdout

                try:
                    tmux(
                        "new-session",
                        "-d",
                        "-x",
                        "115",
                        "-y",
                        "28",
                        "-c",
                        str(a),
                        "env",
                        "LINK_KEY_STORAGE=file",
                        str(binary),
                        "--data-dir",
                        str(a / "config"),
                        "--remote",
                        "shared",
                        "tui",
                    )
                    tmux("send-keys", "8")
                    for _ in range(80):
                        output = tmux("capture-pane", "-p")
                        if "shared / worker" in output and "tools.demo.where" in output:
                            break
                        time.sleep(0.08)
                    h.check(
                        "terminal uses scoped remote",
                        "shared / worker" in output
                        and "tools.demo.where" in output
                        and "d delete" not in output,
                    )
                    h.clean(output)
                finally:
                    tmux("kill-server")
            run(a, "remote", "use", "alternate")
            h.check(
                "pin beats default",
                probe(a, "shared", "shared")
                and "second" in str(run(a, "mcp", rpc="where")),
            )
            h.check(
                "authority check",
                run(a, "remote", "test", "shared")["profile"] == "worker",
            )
            h.check(
                "standalone conflict",
                run(a, "--standalone", "--remote", "shared", "status", bad=True),
            )
            h.check(
                "server conflict",
                run(
                    a,
                    "--server",
                    other.origin,
                    "--remote",
                    "shared",
                    "status",
                    bad=True,
                ),
            )
            h.check(
                "profile mismatch",
                run(
                    a,
                    "mcp",
                    "--remote",
                    "shared",
                    "--profile",
                    "wrong",
                    rpc="write",
                    bad=True,
                ),
            )
            h.check(
                "no implicit admin",
                run(a, "--remote", "shared", "profiles", "list", bad=True),
            )
            h.check(
                "insecure server refused",
                run(
                    a,
                    "remote",
                    "add",
                    "bad",
                    "http://gateway.invalid",
                    "--device",
                    "a",
                    secret="invalid",
                    bad=True,
                ),
            )
            h.check(
                "ignores ambient token",
                run(
                    a,
                    "--remote",
                    "shared",
                    "whoami",
                    extra={"LINK_SERVER_TOKEN": canaries[-1]},
                )["subject"]
                == "alex",
            )
            h.check(
                "rotate one",
                run(a, "remote", "rotate", "shared")["rotated"]
                and probe(b, "shared", "shared"),
            )
            localinfo = run(a, "remote", "list")
            h.clean(str(localinfo))
            assert len(localinfo["remotes"]) == 2
            h.check("target switching", probe(a, "alternate", "second"))
            h.check("operator stays local", own.cli("status")["pid"] > 0)
            # A remote client may be polling over a buffering proxy during shutdown.
            revision = h.admin("/api/gateway/auth/status")["revision"]
            pool = concurrent.futures.ThreadPoolExecutor(max_workers=1)
            poll = pool.submit(h.admin, "/api/gateway/auth/status?after=" + revision)
            time.sleep(0.15)
            assert not poll.done()
        try:
            h.check(
                "shutdown drains waiting clients",
                poll.result(timeout=3)["revision"] == revision,
            )
        finally:
            pool.shutdown(wait=True)
        h.check(
            "offline refuses without rerouting",
            run(a, "mcp", "--remote", "shared", rpc="write", bad=True),
        )
        with h.running():
            h.check(
                "gateway restart",
                probe(a, "shared", "shared") and probe(b, "shared", "shared"),
            )
            before = run(a, "remote", "test", "shared")["deviceId"]
            h.cli("workspace", "revoke", before)
            h.check(
                "revoked denies write",
                run(a, "--remote", "shared", "call", "tools.demo.write", bad=True),
            )
            run(a, "remote", "remove", "shared")
            h.check(
                "remaining clients",
                probe(b, "shared", "shared") and probe(a, "alternate", "second"),
            )
            run(b, "remote", "remove", "shared", "--revoke")
            h.check(
                "server-side revoke",
                all(
                    d["revoked"]
                    for d in h.cli("workspace", "inspect", "alex")["devices"]
                ),
            )
            for hub in [other, own]:
                assert (
                    hub.admin(
                        "/v1/tools/call",
                        {"calls": {"path": "tools.demo.written", "input": {}}},
                    )["execution"]["value"]["value"]
                    is False
                )
            files = list((a / "config").rglob("*"))
            for file in files:
                if file.is_file():
                    raw = file.read_bytes()
                    assert all(c.encode() not in raw for c in canaries)
                    assert b"device_" not in raw and b"invite_" not in raw
                    if os.name != "nt":
                        assert not (file.stat().st_mode & 0o077)
            h.check("secret-free metadata and no fallback writes", True)
            h.save(sys.argv[2])
