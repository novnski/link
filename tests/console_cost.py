"""Compare the release gateway before and after the console on the same Mac.
Use two binaries built with the same Rust toolchain. Record 5 fresh processes
per condition and include every reading, even if variation exceeds the delta.
"""

import argparse
import gzip
import hashlib
import importlib.util
import json
import os
import platform
import statistics
import tempfile
import time
from pathlib import Path

from shared_fixture import Hub

os.umask(0o077)
repo = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "observer", repo / "desktop/bench/footprint.py"
)
observer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(observer)
sample = observer.sampler()
parser = argparse.ArgumentParser(description=__doc__)
for field in ("before", "after", "output"):
    parser.add_argument(field, type=Path)
parser.add_argument("--baseline", help="Git revision used to build the before binary")
options = parser.parse_args()
before, after, output = (
    v.resolve() for v in (options.before, options.after, options.output)
)
cases = {"before": (before, "0"), "disabled": (after, "0"), "enabled": (after, "1")}
rows = {}
for key, (exe, enabled) in cases.items():
    rows[key] = {
        "bytes": exe.stat().st_size,
        "sha256": hashlib.sha256(exe.read_bytes()).hexdigest(),
        "gzipBytes": len(gzip.compress(exe.read_bytes(), mtime=0)),
        "idlePhysicalBytes": [],
    }
for trial in range(5):
    labels = list(rows)
    for key in labels[trial % 3 :] + labels[: trial % 3]:
        exe, enabled = cases[key]
        with (
            tempfile.TemporaryDirectory() as tmp,
            Hub(tmp, exe) as hub,
            hub.running(LINK_WEB_CONSOLE=enabled) as live,
        ):
            hub.cli("workspace", "init")
            hub.request(
                "/console", remote=True, raw=True, status=303 if enabled == "1" else 404
            )
            time.sleep(0.75)
            readings = []
            for _ in range(5):
                readings.append(sample(live.pid).physical)
                time.sleep(0.05)
            rows[key]["idlePhysicalBytes"].append(statistics.median(readings))
for row in rows.values():
    row["idleMedian"] = statistics.median(row["idlePhysicalBytes"])
result = {
    "system": platform.system(),
    "architecture": platform.machine(),
    "sourceBaseline": options.baseline,
    "runs": rows,
    "changeBytes": {
        k: rows["enabled"][k] - rows["before"][k]
        for k in ("bytes", "gzipBytes", "idleMedian")
    },
}
output.parent.mkdir(parents=True, exist_ok=True)
output.write_text(json.dumps(result, indent=2) + "\n")
print(result["changeBytes"])
