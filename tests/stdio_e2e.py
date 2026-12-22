"""Run an isolated real stdio provider under the OS process scope."""

import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.request import Request, urlopen

binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
os.umask(0o077)
evidence = {}


def check(name, ok):
    if not ok:
        raise AssertionError(name)
    evidence[name] = True
    print("PASS", name, flush=True)


def cli(*args, fail=False):
    r = subprocess.run(
        [binary, *args], cwd=root, env=env, timeout=15, capture_output=True, check=False
    )
    if bool(r.returncode) != fail:
        raise RuntimeError((args[0], r.stderr[:150]))
    return r.stderr.decode() if fail else json.loads(r.stdout)


def get(path, payload=None):
    headers = {"Content-Type": "application/json"}
    if path != "/health":
        headers["Authorization"] = (
            "Bearer " + (profile / "gateway.token").read_text().strip()
        )
    req = Request(
        f"http://127.0.0.1:{port}" + path,
        headers=headers,
        data=None if payload is None else json.dumps(payload).encode(),
    )
    with urlopen(req, timeout=10) as response:
        return json.load(response)


def sample(i):
    t = time.perf_counter()
    r = get(
        "/v1/tools/call",
        {"calls": {"path": "tools.worker.user.default.probe", "input": {"id": i}}},
    )
    if "scope-ok" not in str(r):
        raise AssertionError(str(r)[:180])
    return (time.perf_counter() - t) * 1000


def resident():
    return int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(daemon.pid)]))


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def await_exit(pid):
    for _ in range(150):
        if not alive(pid):
            return True
        time.sleep(0.1)
    return False


PROVIDER = r"""
import json,os,socket,sys,time
from pathlib import Path
read,write,other,private,port=sys.argv[1:]
read,write=Path(read),Path(write)
def record(name,line):
    with (write/name).open("a") as f:f.write(str(line)+"\n")
record("started",os.getpid())
if (read/"fail").exists():sys.exit(1)
def denied(path):
    try: Path(path).read_text()
    except PermissionError:return True
    return False
def protected():
    try:(read/"bad").write_text("no")
    except PermissionError:return True
    return False
def offline():
    try:socket.create_connection(("127.0.0.1",int(port)),timeout=1).close()
    except PermissionError:return True
    return False
checks=[(read/"good").read_text()=="yes",denied(other),denied(private),protected(),offline()]
record("result",json.dumps(checks))
for line in sys.stdin:
    req=json.loads(line)
    if "id" not in req:continue
    method=req["method"]
    if method=="initialize":
        if (read/"slow").exists():time.sleep(3.5)
        result={"capabilities":{},"protocolVersion":"2025-11-25"}
    elif method=="tools/list":result={"tools":[{"name":"probe","annotations":{"readOnlyHint":True},"inputSchema":{"type":"object"}}]}
    else:
        record("calls",req["params"]["arguments"]["id"])
        result={"content":[{"type":"text","text":"scope-ok" if all(checks) else "failed"}]}
    print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":result}),flush=True)
"""
with tempfile.TemporaryDirectory(prefix="link-scope-") as folder:
    root = Path(folder).resolve()
    profile = root / "profile"
    read = root / "workspace"
    write = root / "output"
    read.mkdir()
    write.mkdir()
    (read / "good").write_text("yes")
    (read / "fail").touch()
    (root / "outside").write_text("private")
    program = read / "provider.py"
    program.write_text(PROVIDER)
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    env = {
        "HOME": str(root),
        "LINK_KEY_STORAGE": "file",
        "LINK_DATA_DIR": str(profile),
        "LINK_PORT": str(port),
        "PATH": os.environ["PATH"],
    }
    cfg = {
        "transport": "stdio",
        "command": sys.executable,
        "args": [
            "-I",
            str(program),
            str(read),
            str(write),
            str(root / "outside"),
            str(profile / "gateway.token"),
            str(port),
        ],
        "processScope": {
            "allowedReadPaths": [str(read), sys.base_prefix, sys.prefix],
            "allowedWritePaths": [str(write)],
            "allowNetwork": False,
        },
    }
    path = root / "conn.json"
    path.write_text(json.dumps(cfg))
    with subprocess.Popen(
        [binary, "serve"],
        env=env,
        cwd=root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    ) as daemon:
        try:
            for _ in range(200):
                try:
                    if get("/health")["pid"] == daemon.pid:
                        break
                except OSError:
                    pass
                time.sleep(0.02)
            cli("connection", "add", "worker", "--file", path)
            check(
                "38 failed initialization isolated",
                bool(cli("refresh", "worker", fail=True)),
            )
            (read / "fail").unlink()
            check(
                "54 visible scope",
                cli("access", "tools.worker.user.default")["scope"] == "Offline",
            )
            # A stdio bridge may contact its remote provider before replying.
            (read / "slow").touch()
            check("38 clean retry", cli("refresh", "worker")["toolCount"] == 1)
            (read / "slow").unlink()
            check(
                "slow initialization needs no restart or tool call",
                len((write / "started").read_text().splitlines()) == 2
                and not (write / "calls").exists(),
            )
            check(
                "54 scope checks",
                all(json.loads((write / "result").read_text().splitlines()[-1])),
            )
            pid = int((write / "started").read_text().splitlines()[-1])
            memory = [resident()]
            samples = []
            with ThreadPoolExecutor(6) as pool:
                for i in range(0, 300, 30):
                    samples.extend(pool.map(sample, range(i, i + 30)))
                    memory.append(resident())
            check(
                "38 no duplicate or missing calls",
                sorted(map(int, (write / "calls").read_text().splitlines()))
                == list(range(300)),
            )
            check(
                "38 shared worker",
                len((write / "started").read_text().splitlines()) == 2,
            )
            cli("connection", "edit", "worker", "--file", path)
            check("38 generation evicts old worker", await_exit(pid))
            cli("refresh", "worker")
            second = int((write / "started").read_text().splitlines()[-1])
            cli("connection", "add", "billing", "--file", path)
            cli("refresh", "billing")
            sibling = int((write / "started").read_text().splitlines()[-1])
            for _ in range(3):
                for current in ("worker", "billing"):
                    assert cli("refresh", current)["toolCount"] == 1
            check(
                "103 two alternating providers stay warm",
                len((write / "started").read_text().splitlines()) == 4
                and alive(second)
                and alive(sibling),
            )
            cli("connection", "add", "third", "--file", path)
            cli("refresh", "third")
            third = int((write / "started").read_text().splitlines()[-1])
            check(
                "103 third provider evicts least recent",
                await_exit(second) and alive(sibling) and alive(third),
            )
            check(
                "38 idle worker exits",
                second != pid and await_exit(sibling) and await_exit(third),
            )
            memory.append(resident())
            evidence["load"] = {
                "calls": 300,
                "clients": 6,
                "peak_rss_kib": max(memory),
                "settled_rss_kib": memory[-1],
                "p50_ms": round(sorted(samples)[150], 3),
                "p95_ms": round(sorted(samples)[285], 3),
            }
            print(evidence["load"])
            native = cli(
                "apps",
                "import-mcp",
                "--name",
                "Scoped",
                "--command",
                sys.executable,
                *["--arg=" + v for v in cfg["args"]],
                "--allow-read",
                read,
                "--allow-read",
                sys.base_prefix,
                "--allow-read",
                sys.prefix,
                "--allow-write",
                write,
                "--no-network",
            )
            check(
                "54 native scoped import",
                native["toolsCount"] == 1
                and all(json.loads((write / "result").read_text().splitlines()[-1])),
            )
        finally:
            daemon.terminate()
            daemon.wait(5)
    receipt.write_text(json.dumps(evidence, indent=2) + "\n")
