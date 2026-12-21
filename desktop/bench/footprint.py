#!/usr/bin/env python3
"""Launch a real Link window against a temporary, synthetic loopback gateway.

Run on macOS. The kernel lifetime high-water includes startup before the
observer can sample and is not reset between phases. Never opens a real profile.
"""

import argparse
import ctypes
import hmac
import json
import os
import platform
import secrets
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit


# struct rusage_info_v4 in the Darwin SDK, sys/resource.h. The versioned
# prefix is stable. Keep the ABI large enough for every field, even unused ones.
class Usage(ctypes.Structure):
    _fields_ = [
        ("uuid", ctypes.c_uint8 * 16),
        ("before_rss", ctypes.c_uint64 * 6),
        ("rss", ctypes.c_uint64),
        ("physical", ctypes.c_uint64),
        ("before_peak", ctypes.c_uint64 * 20),
        ("peak", ctypes.c_uint64),
        ("rest", ctypes.c_uint64 * 6),
    ]


def sampler():
    if platform.system() != "Darwin" or ctypes.sizeof(Usage) != 296:
        raise SystemExit("The footprint observer requires macOS rusage_info_v4.")
    read = ctypes.CDLL(None, use_errno=True).proc_pid_rusage
    read.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.POINTER(Usage)]
    read.restype = ctypes.c_int

    def sample(pid):
        used = Usage()
        if read(pid, 4, ctypes.byref(used)):
            return None
        return used

    return sample


SERVICES = [
    ("Atlas Design", "atlas_design", 26),
    ("Build Pipeline", "build_pipeline", 8),
    ("Cloud Storage", "cloud_storage", 42),
    ("Documents", "documents", 12),
    ("Event Calendar", "event_calendar", 9),
    ("Issue Tracker", "issue_tracker", 38),
    ("Metrics", "metrics", 16),
    ("Notes", "notes", 41),
    ("Project Files", "project_files", 14),
    ("Release Tools", "release_tools", 4),
    ("Search", "search", 3),
    ("Source Control", "source_control", 55),
    ("Team Chat", "team_chat", 32),
]
NAMES = [
    "list_projects",
    "search_items",
    "get_metadata",
    "create_item",
    "archive_item",
    "update_tags",
    "get_history",
    "list_members",
    "get_activity",
    "upload_file",
    "read_notes",
]


def fixture(count):
    result = []
    for i in range(count):
        name, slug, size = SERVICES[i % len(SERVICES)]
        if count == 1:
            size = 2
        if i >= len(SERVICES):
            name += f" · {i}"
            slug += f"_{i}"
        address = f"tools.{slug}.user.default"
        oauth = i % 4 != 1
        state = (
            "sign_in_required" if i == 2 else ("connected" if oauth else "unavailable")
        )
        auth = {
            "address": address,
            "state": state,
            "canRefresh": oauth,
            "canRefreshSilently": state == "connected",
            "lastRefreshedAt": f"2026-12-18T{8 + (i % 12):02d}:25:53Z"
            if oauth
            else None,
            "expiresAt": "2027-01-21T13:52:00Z" if oauth else None,
        }
        tools = []
        for n in range(size):
            tool = NAMES[n] if n < len(NAMES) else f"inspect_document_{n}"
            policy = "block" if n == 4 else ("ask" if n in (3, 5, 9) else "approve")
            path = address + "." + tool
            tools.append(
                {
                    "name": tool,
                    "kind": "query" if policy == "approve" else "mutation",
                    "address": path,
                    "path": path,
                    "policy": policy,
                    "inherited": policy,
                    "override": None,
                    "origin": policy,
                }
            )
        result.append(
            {
                "address": address,
                "label": name,
                "integration": slug,
                "capabilities": {"access": True, "refresh": True},
                "transport": "remote" if oauth else "stdio",
                "toolCount": len(tools),
                "auth": auth,
                "tools": tools,
                "override": None,
            }
        )
    return result


class Fixture(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, directory, count):
        super().__init__(("127.0.0.1", 0), Handler)
        self.token = secrets.token_hex(32)
        self.servers = fixture(count)
        self.change = threading.Condition()
        self.rev = 1
        self.loaded = threading.Event()
        self.operations = []
        self.done = False
        port = self.server_port
        self.identity = {
            "name": "link",
            "host": "127.0.0.1",
            "status": "ready",
            "port": port,
            "pid": os.getpid(),
            "version": "0.2.0",
            "url": f"http://127.0.0.1:{port}",
        }
        (directory / "service.json").write_text(json.dumps(self.identity))
        (directory / "gateway.token").write_text(self.token)
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def notify(self):
        self.rev += 1
        self.change.notify_all()

    def close(self):
        with self.change:
            self.done = True
            self.notify()
        self.shutdown()
        self.server_close()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, body, status=200):
        payload = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        try:
            self.wfile.write(payload)
        except (ConnectionError, BrokenPipeError):
            pass

    def authorized(self):
        return hmac.compare_digest(
            self.headers.get("Authorization", ""), "Bearer " + self.server.token
        )

    def do_GET(self):
        s = self.server
        url = urlsplit(self.path)
        if url.path in ("/api/service", "/health"):
            return self.respond(s.identity)
        if not self.authorized():
            return self.respond({}, 401)
        with s.change:
            if url.path == "/v1/tui":
                self.respond(
                    {
                        "apps": [],
                        "accounts": [],
                        "pending": [],
                        "activity": [],
                        "servers": s.servers,
                        "memory": 0,
                        "revision": str(s.rev),
                    }
                )
                s.loaded.set()
                return
            if url.path == "/api/gateway/catalog":
                self.respond(
                    {"version": "0.2.0", "servers": s.servers, "revision": str(s.rev)}
                )
                s.loaded.set()
            elif url.path == "/api/gateway/auth/status":
                rev = parse_qs(url.query).get("after", [""])[0]
                s.change.wait_for(lambda: s.done or rev != str(s.rev), timeout=18)
                self.respond(
                    {
                        "revision": str(s.rev),
                        "connections": [c["auth"] for c in s.servers],
                    }
                )
            else:
                self.respond({}, 404)

    def do_POST(self):
        if not self.authorized():
            return self.respond({}, 401)
        s = self.server
        args = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        op = self.path.split("/")[-1]
        if op == "skills":
            return self.respond({"skills": []})
        if op == "profiles":
            return self.respond({"ok": True, "data": {"profiles": []}})
        with s.change:
            if op == "describe":
                path = args["paths"][0]
                s.operations.append(["inspect", path])
                return self.respond(
                    {
                        "items": [
                            {
                                "path": path,
                                "description": "Find matching projects in this workspace. Return each project's title, owner and most recent revision.",
                                "signature": f"{path}(input: {{ query: string; limit?: number }}): Promise<Project[]>",
                            }
                        ]
                    }
                )
            target = args.get("target", args.get("address"))
            for c in s.servers:
                if target not in [c["address"]] + [t["path"] for t in c["tools"]]:
                    continue
                if op == "access":
                    row = next((t for t in c["tools"] if t["path"] == target), c)
                    if "expected" in args and args["expected"] != row["override"]:
                        return self.respond(
                            {"ok": False, "error": {"message": "access_changed_reload"}}
                        )
                    row["override"] = (
                        None if args["action"] == "inherit" else args["action"]
                    )
                    for t in c["tools"]:
                        t["inherited"] = c["override"] or t["origin"]
                        t["policy"] = t["override"] or t["inherited"]
                elif op == "cancel":
                    c["auth"].update(
                        state="connected", pendingUntil=None, lastFailure="cancelled"
                    )
                elif op == "refresh" and "/auth/" in self.path:
                    if (
                        args.get("mode") == "browser"
                        or not c["auth"]["canRefreshSilently"]
                    ):
                        c["auth"].update(
                            state="waiting_for_browser",
                            pendingUntil="2027-01-01T00:00:00Z",
                        )
                    else:
                        c["auth"].update(
                            state="connected", lastRefreshedAt="2026-12-20T18:51:59Z"
                        )
                elif op != "refresh":
                    return self.respond({}, 404)
                s.operations.append(
                    [self.path, target, args.get("action") or args.get("mode")]
                )
                s.notify()
                return self.respond(
                    {"ok": True, "data": c["auth"] if "/auth/" in self.path else c}
                )
            return self.respond({}, 404)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--servers", type=int, default=len(SERVICES))
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=5)
    parser.add_argument(
        "--budget",
        type=int,
        default=20_000_000,
        help="Physical footprint limit in bytes. Zero for a baseline.",
    )
    parser.add_argument(
        "--baseline-window",
        action="store_true",
        help="Allow a minimal window with no gateway",
    )
    parser.add_argument(
        "--wait-close",
        action="store_true",
        help="Wait up to --seconds for a clean user close",
    )
    parser.add_argument(
        "--journey",
        action="store_true",
        help="Drive a build with --features window-bench through the complete fixture workflow",
    )
    parser.add_argument(
        "--stress-frames",
        type=int,
        default=0,
        help="Additional scroll, filter and modal transitions before closing",
    )
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if (
        args.stress_frames < 0
        or args.stress_frames > 10000
        or args.stress_frames
        and not args.journey
    ):
        parser.error("--stress-frames needs --journey and accepts 0 to 10000")
    if args.journey:
        if args.servers < len(SERVICES):
            parser.error("The full journey needs at least the standard fixture")
        args.wait_close = True
        args.seconds = max(args.seconds, 25 + args.stress_frames * 0.09)
    os.umask(0o077)
    sample = sampler()
    results = []
    for iteration in range(args.runs):
        with tempfile.TemporaryDirectory(prefix="link-window-") as tmp:
            directory = Path(tmp)
            fixture = Fixture(directory, args.servers)
            try:
                env = {
                    **{
                        k: v
                        for k, v in os.environ.items()
                        if not k.startswith(("LINK_", "EXECUTOR_"))
                    },
                    "LINK_DATA_DIR": str(directory),
                    "HOME": str(directory),
                    "CODEX_HOME": str(directory / ".codex"),
                    "LINK_KEY_STORAGE": "file",
                }
                if args.journey:
                    (directory / "fixture").write_text("link-window-test")
                    env["LINK_BENCH_FRAMES"] = str(args.stress_frames)
                    env["LINK_WINDOW_JOURNEY"] = str(directory / "journey")
                proc = subprocess.Popen(
                    [args.binary.resolve(), "--background"], cwd=directory, env=env
                )
                start = time.monotonic()
                print(f"Started {proc.pid}", flush=True)
                try:
                    peak = 0
                    rss_peak = 0
                    samples = []
                    loaded_ms = None
                    while (
                        proc.poll() is None and time.monotonic() - start < args.seconds
                    ):
                        now = time.monotonic() - start
                        if loaded_ms is None and fixture.loaded.is_set():
                            loaded_ms = round(now * 1000)
                        m = sample(proc.pid)
                        if m and m.physical:
                            peak = max(peak, m.peak, m.physical)
                            rss_peak = max(rss_peak, m.rss)
                            samples.append((now, m.physical, m.rss))
                        time.sleep(0.004 if now < 1.5 else 0.025)
                    exited = proc.poll() is not None
                    if not samples or not peak:
                        raise RuntimeError("No kernel memory data")
                    if not args.baseline_window and loaded_ms is None:
                        raise RuntimeError("Window did not load its isolated profile")
                    if exited and (
                        proc.returncode or not (args.wait_close or args.baseline_window)
                    ):
                        raise RuntimeError(f"Unexpected early exit: {proc.returncode}")
                    if not exited and args.wait_close:
                        raise RuntimeError("Window did not close in time")
                    if (
                        args.journey
                        and (directory / "journey").read_text() != "completed"
                    ):
                        raise RuntimeError("Journey did not finish")
                    steady = samples[-1]
                    row = {
                        "run": iteration + 1,
                        "servers": args.servers,
                        "tools": sum(
                            len(server["tools"]) for server in fixture.servers
                        ),
                        "catalog_ms": loaded_ms,
                        "peak_physical": peak,
                        "timeline": [(round(t, 2), b) for t, b, _ in samples[::8]],
                        "journey": args.journey,
                        "stress_frames": args.stress_frames,
                        "final_physical": steady[1],
                        "sampled_rss_peak": rss_peak,
                        "final_rss": steady[2],
                        "duration_s": round(steady[0], 2),
                        "closed_normally": exited,
                        "operations": fixture.operations,
                        "within_budget": peak <= args.budget if args.budget else None,
                    }
                    results.append(row)
                    print(json.dumps(row)[:520], flush=True)
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                        proc.wait(timeout=5)
            finally:
                fixture.close()
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(
            json.dumps(
                {"os": platform.platform(), "limit": args.budget, "runs": results},
                indent=2,
            )
            + "\n"
        )
    if not results or (args.budget and not all(x["within_budget"] for x in results)):
        raise SystemExit("Desktop exceeded physical memory limit")


if __name__ == "__main__":
    main()
