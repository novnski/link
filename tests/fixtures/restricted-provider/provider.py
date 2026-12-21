"""Synthetic stdio provider. All operations are local to the test container."""

import errno
import json
import os
import socket
import subprocess
import sys
import time
from pathlib import Path


def checks():
    data = Path("/input/approved.txt")
    assert data.read_text() == "only reviewed contents"
    assert not any(
        k.startswith(("LINK_", "EXECUTOR_", "AWS_", "GITHUB_", "DOCKER_", "PRIVATE_"))
        for k in os.environ
    )
    assert os.getuid() == 65532
    assert not Path("/var/run/docker.sock").exists()
    assert not Path("/input/other.txt").exists()
    assert not Path("/data/link.db").exists()
    assert not Path("/data/gateway.token").exists()
    for target in [data, Path("/tmp/forbidden")]:
        try:
            target.write_text("should be denied")
        except OSError as e:
            assert e.errno in (errno.EROFS, errno.EACCES)
        else:
            raise AssertionError("Writable filesystem")
    # Docker Desktop's kernel can expose additional down tunnel interfaces.
    assert [
        n
        for _, n in socket.if_nameindex()
        if int(Path("/sys/class/net", n, "flags").read_text(), 16) & 1
    ] == ["lo"]
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        assert s.connect_ex(("192.0.2.1", 9)) in (errno.ENETUNREACH, errno.EHOSTUNREACH)
    return (
        "verified-read file-denied network-denied private-env-absent revision-"
        + os.environ["TEST_VERSION"]
    )


for line in sys.stdin:
    req = json.loads(line)
    if "id" not in req:
        continue
    if req["method"] == "initialize":
        value = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}}}
    elif req["method"] == "tools/list":
        value = {
            "tools": [
                {
                    "name": name,
                    "description": "Fixture " + os.environ["TEST_VERSION"],
                    "inputSchema": {"type": "object"},
                    "annotations": {"readOnlyHint": True},
                }
                for name in ["probe", "unused"]
            ]
        }
    elif req["method"] == "tools/call":
        assert req["params"]["name"] == "probe"
        mode = req["params"]["arguments"].get("mode")
        if mode in ("fail", "stall"):
            subprocess.Popen([sys.executable, "-c", "import time; time.sleep(80)"])
            if mode == "stall":
                time.sleep(80)
            sys.exit(1)
        value = {"content": [{"type": "text", "text": checks()}]}
    else:
        value = {}
    print(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": value}), flush=True)
