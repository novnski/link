"""Run the platform's existing E2E programs against one compiled mlink.

Fail on any failed program, missing or invalid receipt, or failed aggregate check.
Keep the saturation test separate so its timing assertions have a quiet machine.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Start the longest journeys first to avoid an idle pool near the end.
UNIX = (
    "events",
    "workflow",
    "final",
    "gateway",
    "local_health",
    "upgrade",
    "public_origin",
    "skill_registry",
    "workspace",
    "policy",
    "binding",
    "audit",
    "review",
    "mcp_versions",
    "remote_auth",
    "discovery",
    "proposal",
    "manifest",
    "author",
    "skill_stream",
    "remotes",
    "backup",
    "installation",
    "subscription",
    "watch",
    "clients",
    "combined",
    "upstream",
    "packages",
    "promote",
    "onboarding",
)
LINUX = (
    "restricted_provider",
    "hosted_oauth",
    "directory",
    "connection_first",
    "terminal_icons",
    "console",
)


def run_case(name, binary, receipts):
    started = time.monotonic()
    output = receipts / (name.replace("_", "-") + "-e2e.json")
    command = [sys.executable, ROOT / "tests" / f"{name}_e2e.py", binary]
    if name == "gateway":
        command.append("--output")
    command.append(output)
    if name == "shared_release":
        command.extend(["--companion-receipts", receipts])

    env = {
        k: v for k, v in os.environ.items() if not k.startswith(("LINK_", "EXECUTOR_"))
    }
    with tempfile.TemporaryDirectory(prefix="link-ci-") as home:
        env.update(HOME=home, USERPROFILE=home, LINK_KEY_STORAGE="file")
        result = subprocess.run(
            command, cwd=ROOT, env=env, capture_output=True, check=False
        )
    elapsed = round(time.monotonic() - started, 2)
    if result.returncode:
        print(
            result.stderr.decode(errors="replace")[-3000:], file=sys.stderr, flush=True
        )
        raise RuntimeError(f"exit {result.returncode}")
    if not json.loads(output.read_bytes()):
        raise ValueError("empty receipt")
    print(f"PASS {name} ({elapsed}s)", flush=True)
    return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--jobs", type=int, choices=range(1, 9), default=4)
    parser.add_argument("--output", type=Path, default=ROOT / "target" / "ci-e2e")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    parallel = ["sync"]
    serial = []
    if sys.platform != "win32":
        parallel.extend(UNIX)
        serial.append("limits")
    if sys.platform == "linux":
        parallel.extend(LINUX)
        serial.append("shared_release")

    started = time.monotonic()
    passed, failed = {}, []

    def record(name, future):
        try:
            passed[name] = future.result()
        except (OSError, ValueError, RuntimeError) as exc:
            print(f"FAIL {name}: {exc}", file=sys.stderr, flush=True)
            failed.append(name)

    # A separate result directory per invocation prevents a retry from consuming
    # a previous run's evidence, even on persistent runners.
    with tempfile.TemporaryDirectory(dir=out) as scratch:
        receipts = Path(scratch)
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            tasks = {
                pool.submit(run_case, name, binary, receipts): name for name in parallel
            }
            for future in as_completed(tasks):
                record(tasks[future], future)
            for name in serial:
                record(name, pool.submit(run_case, name, binary, receipts))
        for file in receipts.glob("*.json"):
            file.replace(out / file.name)
    report = {
        "platform": sys.platform,
        "jobs": args.jobs,
        "elapsedSeconds": round(time.monotonic() - started, 2),
        "passedSeconds": dict(sorted(passed.items())),
        "failed": sorted(failed),
    }
    (out / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"{len(passed)} passed, {len(failed)} failed in {report['elapsedSeconds']}s")
    return int(bool(failed))


if __name__ == "__main__":
    sys.exit(main())
