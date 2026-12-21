"""#91 failure matrix against one isolated, authenticated staging Worker.

No user data or cloud identifiers in the receipt. Only the fixture paths below
are used. Dry state, unknown outcomes, broken snapshots and duplicate writes must
never become usable gateways. Exercise real native Link calls over the Worker.
"""

import argparse
import concurrent.futures
import http.client
import json
import statistics
import time
from collections import Counter
from pathlib import Path
from urllib.parse import urlsplit

parser = argparse.ArgumentParser()
parser.add_argument("--url", required=True)
parser.add_argument("--keys", type=Path, required=True)
parser.add_argument("--out", type=Path, required=True)
parser.add_argument("--live", action="store_true")
args = parser.parse_args()
url = urlsplit(args.url)
if args.live:
    assert url.scheme == "https" and url.hostname.endswith(".workers.dev")
else:
    assert url.scheme == "http" and url.hostname in ("127.0.0.1", "localhost")
keys = json.loads(args.keys.read_text())
proof = {
    "platform": "Cloudflare Containers" if args.live else "local Worker plus Docker",
    "tests": {},
    "measurements": {},
}
clock = proof["measurements"]
start = time.monotonic()
latencies = []
cold = []
gaps = []
seqs = []
runtimes = []
requests = Counter()


def check(key, passed):
    assert passed, key
    proof["tests"][key] = "pass"
    print("PASS", key, flush=True)


def request(path, data=None, status=200, token=None, valid=True, timeout=115):
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }
    if valid:
        headers["X-Link-Lab"] = keys["LAB_KEY"]
    if token:
        headers["Authorization"] = "Bearer " + token
    connector = http.client.HTTPSConnection if args.live else http.client.HTTPConnection
    t = time.monotonic()
    with_connection = connector(url.hostname, url.port, timeout=timeout)
    try:
        with_connection.request(
            "GET" if data is None else "POST",
            path,
            json.dumps(data).encode() if data is not None else None,
            headers,
        )
        res = with_connection.getresponse()
        raw = res.read()
        requests[res.status] += 1
        label = (data or {}).get("op", "rpc")
        if res.status not in (status if isinstance(status, tuple) else (status,)):
            code = ""
            try:
                code = json.loads(raw).get("code", "")
            except (ValueError, AttributeError):
                pass
            assert isinstance(code, str)
            if len(code) > 80 or not code.replace("-", "").replace("_", "").isalnum():
                code = "unclassified"
            raise AssertionError((label, res.status, code))
        elapsed = round((time.monotonic() - t) * 1000)
        if res.getheader("X-Link-Sequence"):
            seqs.append(int(res.getheader("X-Link-Sequence")))
            gaps.append(int(res.getheader("X-Link-Checkpoint-Ms")))
            runtimes.append(int(res.getheader("X-Link-Memory-KiB")))
            if res.getheader("X-Link-Cold") == "yes":
                cold.append(elapsed)
            else:
                latencies.append(elapsed)
        if res.status in [401, 403, 404, 405]:
            return {}
        return json.loads(raw) if raw else {}
    finally:
        with_connection.close()


def control(op, status=200, **args):
    return request("/_lab", {"op": op, **args}, status)


def rpc(token, op, number=0, status=200):
    p = {
        "path": "tools.records." + op,
        "input": {"n": number} if op == "append" else {},
    }
    reply = request(
        "/mcp/worker",
        {
            "id": 8,
            "jsonrpc": "2.0",
            "method": "tools/call",
            "params": {"name": "call", "arguments": {"calls": p}},
        },
        status,
        token,
    )
    if status != 200:
        return reply
    item = reply["result"]["structuredContent"]["execution"]["value"]
    assert item["ok"] and "value" in item, op
    return item["value"]


def marks(device):
    state = rpc(device, "read")
    assert state["rows"][-1]["n"] == state["last"], (
        "inconsistent main and app databases"
    )
    return [r["n"] for r in state["rows"]]


check(
    "unknown caller sees no bootstrap",
    not request("/_lab", {"op": "status"}, 404, valid=False),
)
initial = control("status")
check(
    "initial state is closed", initial["phase"] == "empty" and initial["sequence"] == 0
)
control("actual", status=503)
with concurrent.futures.ThreadPoolExecutor(3) as pool:
    jobs = [pool.submit(control, "initialize", (200, 409)) for _ in range(3)]
    results = [j.result() for j in jobs]
first = [r for r in results if r.get("device")]
assert len(first) == 1
device = first[0]["device"]
check(
    "one successful enrollment under concurrent starts",
    len(first) == 1 and first[0]["uid"] == 10001,
)
assert request("/health") == {"status": "ready"}
request("/v1/status", status=404, token=device)
request(
    "/mcp/worker",
    {"id": 2, "jsonrpc": "2.0", "method": "subscriptions/listen", "params": {}},
    status=405,
    token=device,
)
check("private routes and stream restrictions", True)
assert rpc(device, "append", 1) == 1
for n in [2, 3, 4, 5]:
    assert rpc(device, "append", n) == n
check("five acknowledged cross-database writes", marks(device) == [1, 2, 3, 4, 5])
with concurrent.futures.ThreadPoolExecutor(4) as pool:
    writes = [
        pool.submit(control, "overlap", (200, 409), number=n) for n in [11, 12, 13, 14]
    ]
    responses = [v.result() for v in writes]
committed = [r["number"] for r in responses if "number" in r]
expected = marks(device)
check(
    "concurrent requests have a single writer",
    sorted(expected[5:]) == sorted(committed)
    and len(set(expected)) == len(expected)
    and 0 < len(committed) < len(writes)
    and all(r.get("code") == "writer-busy" for r in responses if "number" not in r),
)
control("sleep")
check("cold restore with no shutdown flush", marks(device) == expected)
approval = control("wait")
assert approval["pending"]
control("sleep")
approved = control("approve")
check("pending review survives a cold start", approved["accepted"])
control("sleep")
check(
    "consumed approval cannot replay",
    control("approve")["replayed"] is False and control("actual")["effects"] == 1,
)
begin = control("start-consent")
assert begin["waiting"]
control("sleep")
check("browser callback survives sleep", control("finish-consent")["granted"])
control("sleep")
check("old callback rejected", control("finish-consent")["granted"] is False)
check("provider grant rotated", control("rotate")["rotated"])
control("sleep")
check("rotated grant reads after restart", control("read-grant")["verified"])
new = control("revoke")
old = device
device = new["device"]
control("sleep")
request("/v1/me", status=401, token=old)
check("revocation survives replacement", marks(device) == expected)
control("roll")
rolled = control("actual")
check(
    "rollout changes image and retains rows",
    rolled["color"] == "green" and marks(device) == expected,
)
for fault in ["stale", "incomplete", "absent", "unavailable"]:
    result = control(fault, status=503)
    check(fault + " snapshot refused", result["code"] == "checkpoint-unavailable")
    assert marks(device) == expected
for fault in ["kill-write", "interrupt-commit"]:
    before = control("status")
    rejected = control(fault, status=503, number=99)
    assert rejected["code"] == (
        "unconfirmed-write" if fault == "kill-write" else "interrupted-checkpoint"
    )
    damaged = control("status")
    assert damaged["phase"] == "uncertain" and damaged["sequence"] == before["sequence"]
    rpc(device, "append", 100, status=503)
    control("initialize", status=409)
    assert (
        control("reconcile", status=409, confirm=before["sequence"] - 1)["code"]
        == "confirmation-mismatch"
    )
    fixed = control("reconcile", confirm=before["sequence"])
    request("/v1/me", status=401, token=device)
    request("/v1/me", status=401, token=old)
    device = fixed["device"]
    check(
        fault + " fenced without acknowledged loss",
        marks(device) == expected and control("actual")["effects"] == 1,
    )
    assert control("approve")["replayed"] is False
    assert not control("read-grant")["verified"]
assert rpc(device, "append", 200) == 200
check("new write after reconciliation", marks(device) == expected + [200])
final = control("status")
assert final["phase"] == "ready"
assert len(set(seqs)) == len(seqs) and min(seqs) > 0
check(
    "strictly advancing durable checkpoints",
    sorted(seqs) == list(range(1, final["sequence"] + 1)),
)
clock.update(
    coldMs=cold,
    warmCount=len(latencies),
    medianWarmMs=round(statistics.median(latencies)),
    p95WarmMs=sorted(latencies)[int(0.95 * (len(latencies) - 1))],
    maxCheckpointCommitMs=max(gaps),
    maxRssKiB=max(runtimes),
    acknowledgedRowsLost=0,
    unacknowledgedOutcomes=2,
    checkpoints=final["sequence"],
    storageChunkWrites=final["chunkWrites"],
    competingWrites=len(writes),
    acknowledgedCompetingWrites=len(committed),
    asyncBackups=0,
    archiveBytes=final["bytes"],
    totalMs=round((time.monotonic() - start) * 1000),
)
check("explicit shutdown", control("sleep")["stopped"])
clock["requests"] = dict(sorted(requests.items()))
raw = json.dumps(proof, indent=2, sort_keys=True)
assert not any(
    s in raw
    for s in [
        *keys.values(),
        args.url,
        "device_",
        "code_verifier",
        "https://",
        "Bearer ",
    ]
)
args.out.parent.mkdir(parents=True, exist_ok=True)
args.out.write_text(raw + "\n")
print("PASS", clock, flush=True)
