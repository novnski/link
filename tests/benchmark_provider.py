"""Shared stdio fixture. Record only the synthetic operation, integer and timing.
Both products must produce exactly the same observations, including zero denied calls.
"""

import json
import os
import sys
import time
from pathlib import Path

service, journal, count = sys.argv[1:4]
assert service in ("orders", "billing")
ledger = Path(journal)


def log(**item):
    with ledger.open("a") as f:
        f.write(json.dumps({"service": service, "pid": os.getpid(), **item}) + "\n")


log(phase="start")
for line in sys.stdin:
    q = json.loads(line)
    if "id" not in q:
        continue
    method = q["method"]
    if method == "initialize":
        data = {
            "protocolVersion": "2025-11-25",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": service, "version": "1.0.0"},
        }
    elif method == "server/discover":
        data = {"supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}}}
    elif method == "tools/list":
        names = [
            "lookup",
            "slow",
            "large",
            "restricted",
            *["record_" + str(i).zfill(4) for i in range(int(count) - 4)],
        ]
        data = {
            "tools": [
                {
                    "name": n,
                    "description": "Read a synthetic " + service + " record by key.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {"key": {"type": "integer"}},
                        "required": ["key"],
                    },
                    "annotations": {"readOnlyHint": True},
                }
                for n in names
            ]
        }
        log(phase="catalog", tools=len(names))
    elif method == "tools/call":
        start = time.perf_counter()
        tool = q["params"]["name"]
        key = q["params"]["arguments"]["key"]
        assert isinstance(key, int)
        if tool == "slow":
            time.sleep(0.080)
        payload = service + "-" + str(key)
        if tool == "large":
            payload += "x" * (48 * 1024)
        log(
            phase="call",
            tool=tool,
            key=key,
            serviceMs=round((time.perf_counter() - start) * 1000, 4),
        )
        data = {"content": [{"type": "text", "text": payload}]}
    else:
        data = {}
    print(
        json.dumps(
            {"jsonrpc": "2.0", "id": q["id"], "result": data}, separators=(",", ":")
        ),
        flush=True,
    )
