"""Drive the compiled Link UI in tmux. All homes, agents and providers are disposable.

Reject accidental execution from paste, edits lost on resize, wrong-workspace
fallback, stale decisions, missing policies, premature config writes, hidden
data exposed to a paired client, failed rollback or terminal state leaks.
Only synthetic screen text and checked labels enter the receipt directory.
"""

import argparse
import hashlib
import http.server
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

import tomllib
from shared_fixture import Hub

APP = """
import {defineApp,query,mutation,object,string,router} from "apps";
export default defineApp({}, {tools:router({
prompt:query({input:object({})},async c=>c.elicit({message:"Choose a region",requestedSchema:{type:"object",properties:{region:{type:"string"}},required:["region"]}})),
lookup:query({description:"Find the current issue",input:object({})},async c=>(await c.cache.get("post"))??"empty"),
createIssue:mutation({approval:"Create an issue for the selected project",input:object({repository:string(),title:string(),body:string(),token:string()})},
async(c,a)=>{await c.cache.set("post",a.title);return "saved"})
}),skills:[{name:"release-notes",description:"Summarize the latest changes.",content:"Include the release date."}]});
"""

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("output", type=Path)
parser.add_argument(
    "--before", action="store_true", help="Capture the legacy UI for comparison"
)
opts = parser.parse_args()
binary = opts.binary.resolve(strict=True)
report = opts.output.resolve()
frames = report.with_suffix(".screens")
os.umask(0o077)
frames.mkdir(parents=True, exist_ok=True)
checks = []
shots = {}
methods = []
metrics = {}
canaries = [secrets.token_hex(22)]
grant_types = []
delayed = threading.Event()
release = threading.Event()


def check(name, value):
    if not value:
        raise AssertionError(name)
    checks.append(name)
    print("PASS", name, flush=True)


def safe(s):
    assert not any(v in s for v in canaries if v)
    assert not re.search(r"\x1b\]|\x1bP|Bearer [\w.-]{16,}", s)
    s = re.sub(
        r"(?:apr|elc|app|acc|dpl|rq|req|call|profile|dev|wrk|ws)_[\w-]{8,}", "<id>", s
    )
    s = re.sub(r"\b[a-f0-9]{20,}\b", "<digest>", s)
    return s.replace(str(tmp), "<temp>")


class GatewayFixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def send_document(self, document):
        payload = json.dumps(document).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        if self.path == "/metadata":
            self.send_document(
                {
                    "issuer": url,
                    "authorization_endpoint": url + "/authorize",
                    "token_endpoint": url + "/token",
                    "authorization_response_iss_parameter_supported": True,
                }
            )
        else:
            self.send_error(404)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/token":
            values = parse_qs(raw.decode())
            grant_types.append(values["grant_type"][0])
            token = secrets.token_urlsafe(24)
            canaries.append(token)
            self.send_document(
                {
                    "access_token": token,
                    "token_type": "Bearer",
                    "refresh_token": token + "r",
                    "expires_in": 600,
                }
            )
            return
        obj = json.loads(raw)
        m = obj["method"]
        methods.append(m)
        if self.path == "/delayed":
            delayed.set()
            release.wait(6)
        result = {
            "initialize": {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
            },
            "server/discover": {
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": "listTasks",
                        "description": "List project tasks",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": self.path != "/no-reads"},
                    }
                ]
            },
            "tools/call": {"content": [{"type": "text", "text": "connected-fixture"}]},
        }.get(m, {})
        if self.path == "/catalog" and m == "tools/list":
            result = {
                "tools": [
                    {
                        "name": f"inspectItem{i:04d}",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": True},
                    }
                    for i in range(1000)
                ]
            }
        data = json.dumps(
            {"jsonrpc": "2.0", "id": obj.get("id"), "result": result}
        ).encode()
        self.send_response(503 if self.path == "/offline" else 200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            if self.path != "/delayed":
                raise


def env(home):
    return {
        "PATH": os.environ["PATH"],
        "HOME": str(home),
        "CODEX_HOME": str(home / ".codex"),
        "USER": "Alex",
        "LC_ALL": "en_US.UTF-8",
        "LANG": "en_US.UTF-8",
        "LINK_DATA_DIR": str(home / "data"),
        "LINK_KEY_STORAGE": "file",
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
    }


class Screen:
    def __init__(self, home, *args, plain=False):
        self.plain = plain
        self.sock = "link-screen-" + secrets.token_hex(8)
        self.home = home
        self.cmd = [str(binary), *args, "tui"]
        self.size = (120, 30)

    def tm(self, *args, check=True):
        return subprocess.run(
            ["tmux", "-L", self.sock, "-f", "/dev/null", *args],
            env={**env(self.home), **({"NO_COLOR": "1"} if self.plain else {})},
            cwd=self.home,
            capture_output=True,
            text=True,
            timeout=5,
            check=check,
        ).stdout

    def __enter__(self):
        self.tm(
            "new-session",
            "-d",
            "-x",
            "120",
            "-y",
            "30",
            "-c",
            str(self.home),
            *self.cmd,
        )
        try:
            self.wait("LINK")
        except Exception:
            self.tm("kill-server", check=False)
            raise
        return self

    def __exit__(self, *_args):
        self.tm("kill-server", check=False)

    def keys(self, *keys):
        # A literal ESC followed without a gap is an Alt chord on a PTY.
        if "Escape" in keys and len(keys) > 1:
            for key in keys:
                self.tm("send-keys", key)
                if key == "Escape":
                    time.sleep(0.09)
        else:
            self.tm("send-keys", *keys)

    def send(self, text):
        self.tm("send-keys", "-l", "--", text)

    def mouse(self, label):
        lines = self.wait(label).splitlines()
        y = next(i for i, l in enumerate(lines) if label in l)
        x = lines[y].index(label) + 1
        self.send(f"\x1b[<0;{x};{y + 1}M\x1b[<0;{x};{y + 1}m")

    def paste(self, text):
        self.tm("set-buffer", "--", text)
        self.tm("paste-buffer", "-p", "-d")

    def capture(self, styled=False):
        return safe(self.tm("capture-pane", "-p", *(["-e"] if styled else [])))

    def wait(self, *words, absent=(), delay=9):
        until = time.monotonic() + delay
        while True:
            screen = self.capture()
            if all(x in screen for x in words) and not any(x in screen for x in absent):
                return screen
            if time.monotonic() > until:
                (frames / "unexpected.txt").write_text(screen)
                raise AssertionError(
                    "Terminal timed out waiting for "
                    + ", ".join(words)
                    + " (see unexpected.txt)"
                )
            time.sleep(0.06)

    def shot(self, name, *words, absent=()):
        self.wait(*words, absent=absent)
        text = self.capture(True)
        path = frames / (name + ".ansi")
        path.write_text(text)
        shots[name] = {
            "size": self.size,
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        }

    def resize(self, w, h):
        self.size = (w, h)
        self.tm("resize-window", "-x", str(w), "-y", str(h))
        time.sleep(0.14)

    def find(self, query):
        self.keys("/")
        self.wait("Find anything")
        self.send(query)

    def exit(self, key="q"):
        self.keys(key)
        for _ in range(60):
            if not self.tm("list-sessions", check=False):
                return
            time.sleep(0.06)
        raise AssertionError("Terminal failed to exit")


def create(h, slug, name):
    h.admin(
        "/v1/apps",
        {"slug": slug, "name": name, "files": [{"path": "index.ts", "content": APP}]},
    )


def call(h, name, **args):
    return h.admin(
        "/v1/tools/call", {"calls": {"path": "tools.issues." + name, "input": args}}
    )


def pending(h, title="Fix the sign-in loop on mobile"):
    return call(
        h,
        "createIssue",
        repository="studio/link",
        title=title,
        body="After signing in, the browser returns to the login screen.",
        token=canaries[0],
    )["requestId"]


def baseline(h):
    create(h, "issues", "Issues")
    pending(h)
    with Screen(h.root) as t:
        t.shot("old-home", "Connections", "Issues")
        t.keys("4")
        t.shot("old-review", "createIssue")
        t.resize(52, 16)
        t.shot("old-compact", "LINK")
        t.resize(120, 30)
        t.keys("6")
        t.shot("old-connections", "Connections", "Issues")
        t.exit()
    check("legacy review and catalog", len(h.cli("approvals", "list")["pending"]) == 1)


def rpc(entry, home, name, args):
    msg = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": name, "arguments": args},
    }
    r = subprocess.run(
        [entry["command"], *entry["args"]],
        cwd=home,
        env=env(home),
        input=json.dumps(msg) + "\n",
        text=True,
        capture_output=True,
        timeout=25,
        check=True,
    )
    safe(r.stdout + r.stderr)
    return json.loads(r.stdout)


def onboarding(h, url):
    path = h.root / ".codex/config.toml"
    path.parent.mkdir(exist_ok=True)
    initial = '[mcp_servers.other]\ncommand = "untouched"\n'
    path.write_text(initial)
    with Screen(h.root) as t:
        t.shot("empty", "Connect your first app", "client later", "Personal")
        t.keys("Enter")
        t.shot(
            "setup", "Choose a service", "Custom server", "GitHub", "Linear", "Slack"
        )
        t.keys("Up", "Enter")
        t.wait("Custom server", "MCP address")
        t.send("projects")
        t.keys("Enter")
        t.send(url + "/offline")
        t.keys("Enter")
        t.wait("Discovery failed")
        check(
            "failed discovery left agent and server alone",
            path.read_text() == initial and not h.admin("/v1/tui")["servers"],
        )
        t.keys("C-u")
        t.send(url + "/projects")
        t.keys("Enter")
        t.shot("save-review", "Review connection", "Save connection", "Client setup")
        check(
            "review does not save or edit a client",
            path.read_text() == initial and not h.admin("/v1/tui")["servers"],
        )
        t.keys("Enter")
        t.shot("saved", "Connection saved", "Test connection")
        assert h.admin("/v1/tui")["servers"][0]["integration"] == "projects"
        t.keys("Enter")
        t.shot("probe", "Connection test", "No tool was executed", "listTasks")
        check(
            "zero-client save and built-in test",
            path.read_text() == initial
            and not h.admin("/v1/tui")["library"]["seen"]
            and "tools/call" not in methods,
        )
        t.keys("2")
        t.shot("table", "SERVICE", "SOURCE", "ACCOUNT", "TOOLS", "STATUS", "projects")
        t.keys("t")
        t.shot("table-dark", "projects", "Ready")
        t.keys("t")
        t.resize(48, 20)
        t.shot("table-compact", "projects", "Ready")
        t.resize(120, 30)
        t.keys("a")
        t.wait("Connection test")
        t.keys("4")
        t.shot(
            "clients-empty",
            "Any MCP client",
            "Setup guides",
            "No requests seen",
            "SOURCE",
            "STATUS",
        )

        def columns():
            row = next(
                line
                for line in t.capture().splitlines()
                if "SOURCE" in line and "STATUS" in line
            )
            return [row.index(k) for k in ("SOURCE", "STATUS")]

        positions = columns()
        t.keys("3")
        t.wait("SKILLS", "SOURCE", "STATUS")
        check("stable terminal table columns", positions == columns())
        t.keys("4")
        t.wait("Any MCP client")
        t.keys("Enter")
        t.shot("manual", "mcpServers", "local", "Streamable HTTP")
        t.keys("Escape", "Down", "Enter")
        t.wait("Setup guides", "Codex")
        t.keys("End")
        t.wait("OpenCode")
        t.keys("Escape", "3", "+")
        t.wait("New skill", "Short name")
        t.send("shift-summary")
        t.keys("Enter")
        t.send("Share a summary")
        t.keys("Enter")
        t.paste("Community notes · 東京 👩🏾‍💻")
        t.keys("Enter")
        t.wait("Review skill", "Save skill")
        t.keys("Enter")
        t.shot("skill-saved", "Skill saved", "Available on demand")
        check(
            "skill before client assignment",
            h.cli("skills", "show", "shift-summary")["version"] == 1
            and path.read_text() == initial,
        )
        t.keys("2", "Up", "Enter", "Enter")
        t.shot("pick", "Which client", "Codex", "Cursor")
        t.keys("Enter")
        t.shot("test", "Try a read-only request", "Test & connect", "Codex", "projects")
        check(
            "preview did not edit client or execute a tool",
            path.read_text() == initial
            and "tools/call" not in methods
            and len(h.admin("/v1/tui")["servers"]) == 1,
        )
        t.keys("Right", "Enter")
        t.wait("Which client")
        t.keys("Enter", "Enter")
        t.shot("ready", "Test passed", "Codex", "projects")
        check(
            "tested real catalog without calling provider tools",
            methods.count("tools/list") >= 2 and "tools/call" not in methods,
        )
        conf = tomllib.loads(path.read_text())["mcp_servers"]
        entry = conf["link"]
        check(
            "scoped config and sibling preserved",
            "--profile" in entry["args"] and conf["other"]["command"] == "untouched",
        )

        def visible():
            return "listTasks" in json.dumps(
                rpc(entry, h.root, "search", {"query": "listTasks"})
            )

        check("fresh MCP process sees the granted tool", visible())
        t.keys("Enter", "4")
        t.shot("clients", "Configured", "Codex", "RECENT CLIENT ACTIVITY")
        t.keys("Down", "Down", "Enter")
        t.shot("agent", "SERVICE ACCESS", "projects", "Remove access")
        t.keys("Enter")
        t.shot("remove", "Remove access?", "Cancel")
        t.keys("Enter")
        check("default selection cancels access removal", visible())
        t.keys("Enter", "Right", "Enter")
        t.wait("No access")
        check("fresh MCP process loses access", not visible())
        t.keys("Enter", "Right", "Enter")
        t.wait("Remove access")
        check("restored access has real effect", visible())
        t.exit()
    return entry


def sign_in(h):
    # The browser shim captures only the disposable redirect inside this home.
    # The terminal must open exactly one consent URL, cancel, reopen, react
    # to the real callback, support a silent renewal and refresh the catalog.
    location = h.root / "browser"

    def status():
        return h.cli("auth", "status", "inbox", "--json")["connections"][0]

    def handoff():
        for _ in range(100):
            if location.is_file() and location.stat().st_size:
                query = parse_qs(urlsplit(location.read_text()).query)
                location.unlink()
                canaries.append(query["state"][0])
                assert query["code_challenge_method"] == ["S256"]
                return query
            time.sleep(0.04)
        raise AssertionError("Browser handoff missing")

    def callback(q):
        return h.request(
            "/api/oauth/callback?"
            + urlencode({"state": q["state"][0], "iss": url, "code": "local-example"}),
            status=303,
            raw=True,
        )[0]["Location"]

    params = {
        "transport": "http",
        "label": "Inbox",
        "endpoint": url + "/inbox",
        "oauth": {
            "issuer": url,
            "metadataUrl": url + "/metadata",
            "resource": url + "/inbox",
            "redirect": f"http://127.0.0.1:{h.port}/api/oauth/callback",
            "client": "fixture",
            "scope": "read",
        },
    }
    assert h.admin(
        "/api/gateway/manage", {"action": "add", "slug": "inbox", "config": params}
    )["ok"]
    with Screen(h.root) as t:
        t.keys("1")
        t.wait("Reconnect Inbox")
        t.keys("Enter")
        t.shot("reauth", "Reconnect Inbox", "Sign in")
        t.keys("Enter")
        initial = handoff()
        t.wait("Cancel sign-in")
        t.keys("x")
        t.wait("Sign-in cancelled")
        check(
            "late callback after cancellation refused",
            callback(initial).endswith("failed") and not status()["pendingUntil"],
        )
        t.keys("b")
        second = handoff()
        check("browser callback accepted", callback(second).endswith("connected"))
        t.shot("reauth-ready", "Reconnected Inbox", "Everything is up to date.")
        t.keys("2")
        t.keys("C-f")
        t.send("Inbox")
        t.keys("Enter", "u")
        t.wait("Updated Inbox")
        check(
            "silent renewal checked against issuer",
            grant_types == ["authorization_code", "refresh_token"]
            and status()["lastMethod"] == "refresh_token",
        )
        t.keys("f")
        t.wait("Refreshed Inbox")
        check(
            "refreshed catalog",
            any(
                s["label"] == "Inbox" and s["toolCount"] == 1
                for s in h.admin("/v1/tui")["servers"]
            ),
        )
        t.exit()


def decisions(h):
    create(h, "issues", "Issues")

    def posted():
        return call(h, "lookup")["execution"]["value"]["value"]

    first = pending(h)
    with Screen(h.root) as t:
        t.keys("1")
        t.shot("home", "NEEDS ATTENTION", "Review", "Issues", "Settings", "Online")
        t.resize(80, 24)
        t.shot("home-80", "NEEDS ATTENTION", "Review", "Menu", absent=("WORKSPACE",))
        t.resize(48, 31)
        t.shot("home-48", "Review", "Menu")
        t.keys("m")
        t.shot("menu", "Go to a page", "Apps & Tools")
        t.keys("Escape", "Enter")
        t.shot("compact-review", "studio/link", "Allow once")
        t.resize(120, 30)
        t.shot("review", "Allow once", "Decline", "Fix the sign-in", "studio/link")
        t.keys("Right", "Right", "Enter")
        t.shot("details", "tools.issues.createIssue", "Hide details")
        t.keys("Left", "Left", "Enter")
        t.shot("confirm", "Final check", "Go back")
        t.keys("Enter")
        t.wait("Allow once")
        check(
            "confirmation defaults to cancel",
            posted() == "empty"
            and h.cli("approvals", "list")["pending"][0]["requestId"] == first,
        )
        t.keys("Enter", "Right", "Enter")
        t.shot("receipt", "Approved once", "Go home")
        check(
            "approval reached intended provider",
            posted() == "Fix the sign-in loop on mobile"
            and not h.cli("approvals", "list")["pending"],
        )
        t.keys("Enter")
        t.shot("resolved", "Everything is up to date.", "LATEST UPDATE")
        t.mouse("Connections")
        t.shot("connections", "SERVICE", "Issues", "Add")
        t.find("issue")
        t.shot("find", "Find anything", "Connection", "Tool", "Issues")
        t.keys("C-u")
        t.send("zzznoresult")
        t.wait("No matches")
        t.keys("Escape", "5")
        t.wait("No pending approvals")
        stale = pending(h, "Pending before refresh")
        t.wait("Pending before refresh")
        t.keys("a")
        t.wait("Final check")
        h.cli("approvals", "decide", stale, "decline")
        newer = pending(h, "Leave alone")
        t.keys("Right", "Enter")
        t.wait("no longer")
        check(
            "stale decision never retargets",
            h.cli("approvals", "list")["pending"][0]["requestId"] == newer,
        )
        t.keys("5", "x")
        t.wait("Decline this request?")
        t.keys("Right", "Enter")
        t.wait("Declined")
        check("decline did not dispatch", posted() == "Fix the sign-in loop on mobile")
        for key, scope in (("s", "session"), ("w", "always")):
            pending(h, "Remember " + scope)
            t.keys("5", "r")
            t.wait("Remember " + scope)
            t.keys(key)
            t.wait("Final check")
            t.keys("Right", "Enter")
            t.wait("Approved")
            check(
                "verified " + scope + " grant",
                any(
                    v["scope"] == scope for v in h.cli("approvals", "grants")["grants"]
                ),
            )
            if scope == "session":
                t.keys("5", "c")
                t.wait("Clear session")
                t.keys("Right", "Enter")
                t.wait("Session approvals cleared")
                check(
                    "session grants cleared", not h.cli("approvals", "grants")["grants"]
                )
            else:
                h.cli("approvals", "grants", "clear-all")
        t.keys("6", "Enter")
        t.wait("Approved for this deployment", "Remember always")
        t.keys("Escape", "End", "Enter")
        t.shot("activity", "Activity", "Duration")
        t.keys("7")
        t.shot("settings", "Show technical details", "Gateway", "SETTING", "STATUS")
        t.keys("Down", "Enter")
        t.wait("On")
        t.keys("?")
        t.shot("help", "Keyboard shortcuts", "Apps & Tools", "Execute", "Accounts")
        t.keys("Escape")
        t.exit()


def form_review(h):
    result = call(h, "prompt")
    check("provider requested input", result["status"] == "input-required")
    with Screen(h.root) as t:
        t.keys("5", "Enter")
        t.wait("Choose a region", "Provide input")
        t.keys("Enter")
        t.wait("JSON object")
        t.send("{}")
        t.keys("Enter")
        t.wait("Check the requested fields")
        check(
            "invalid input remains pending",
            any(
                v["requestId"] == result["requestId"]
                for v in h.admin("/v1/approvals")["pending"]
            ),
        )
        t.keys("C-u")
        t.send('{"region":"north"}')
        t.keys("Enter")
        t.wait("Final check", "north")
        t.keys("Right", "Enter")
        t.wait("Answer submitted")
        check("accepted valid answer once", not h.admin("/v1/approvals")["pending"])
        t.exit()


def tools_and_text(h):
    with Screen(h.root) as t:
        t.keys("7")
        t.wait("Show technical details", "On")
        t.keys("Down", "Enter", "8")
        t.shot("apps", "Apps & Tools", "tools.")
        t.keys("Down", "]", "[", "Enter")
        t.wait("Execute", "return await")
        t.keys("C-u")
        text = "東京 · Cafe\u0301 · مرحبا 42 · שלום · हिन्दी · 👩🏽\u200d💻"
        t.send('return "' + text)
        t.resize(52, 16)
        for g in [
            "e\u0301",
            "a\u0323\u0302",
            "界",
            "한",
            "🇷🇴",
            "👍🏾",
            "👩🏽\u200d💻",
            "👨\u200d👩\u200d👧\u200d👦",
            "✈\ufe0f",
            "1\ufe0f\u20e3",
            "क्‍ष",
            "שׁ",
        ]:
            t.send(g)
            t.keys("BSpace")
        t.send('".split("").map(c=>c.charCodeAt(0)).join("-")')
        t.resize(132, 38)
        t.keys("Enter")
        t.wait("Execution completed")
        expected = "-".join(
            str(int.from_bytes(text.encode("utf-16-le")[i : i + 2], "little"))
            for i in range(0, len(text.encode("utf-16-le")), 2)
        )
        t.shot("unicode", "Execution completed")
        # Execute spans the full window in the horizontal layout. Compare the actual result only.
        body = t.capture().partition("OUTPUT")[2]
        check(
            "UTF-16 result exactly matches mixed input after grapheme edits",
            expected in re.sub(r"\s+", "", body),
        )
        t.keys("C-u")
        t.paste('return "q/?123".length\n+ 73')
        time.sleep(0.22)
        check(
            "bracketed paste never runs or navigates",
            "Execute" in t.capture()
            and "q/?123" in t.capture()
            and '"value": 79' not in t.capture(),
        )
        t.keys("C-u")
        t.send('return "ready"')
        t.keys("C-r")
        t.shot("execute", '"ready"', "Execution completed")
        t.keys("Escape", "0")
        t.shot("accounts", "Accounts")
        t.resize(32, 8)
        t.wait("LINK")
        t.resize(120, 30)
        t.wait("Accounts")
        t.exit("C-c")
    check("interrupt closes terminal", True)


def skills(h, entry):
    folder = h.root / "runbook"
    folder.mkdir()
    (folder / "SKILL.md").write_text(
        "---\nname: runbook\ndescription: Operations checklist.\n---\nConfirm deployment region."
    )
    h.cli("skills", "import", folder)

    def visible():
        return "runbook" in json.dumps(rpc(entry, h.root, "skills", {}))

    with Screen(h.root) as t:
        t.keys("3")
        t.shot("skills", "Available instructions".upper(), "runbook")
        t.find("runbook")
        t.wait("1 MATCH")
        t.keys("Enter")
        t.shot("skill", "Confirm deployment region.", "Enable skill")
        t.keys("Enter")
        t.wait("Codex")
        t.keys("Enter")
        t.wait("Enable skill?")
        t.keys("Right", "Enter")
        t.wait("Disable skill")
        check("fresh client can read newly enabled skill", visible())
        t.keys("Enter", "Enter")
        t.wait("Disable skill?")
        t.keys("Right", "Enter")
        t.wait("Enable skill")
        check("skill removed from real profile", not visible())
        t.exit()


def guardrails(h, entry):
    # A failed profile edit may not overwrite the newer policy. A client file
    # starting outside Link's ownership stays outside Link's ownership.
    untouched = h.root / ".claude.json"
    original = '{"mcpServers":{"link":{"command":"external","args":[]}}}'
    untouched.write_text(original)
    slug = entry["args"][entry["args"].index("--profile") + 1]
    current = next(
        p for p in h.cli("profiles", "list")["profiles"] if p["slug"] == slug
    )
    with Screen(h.root) as t:
        t.keys("4", "Down", "Down", "Enter")
        t.wait("SERVICE ACCESS", "Remove access")
        t.keys("Enter")
        t.wait("Remove access?")
        h.admin(
            "/api/gateway/profiles",
            {"action": "edit", "slug": slug, "maxResultBytes": 65535},
        )
        t.keys("Right", "Enter")
        t.wait("Agent access changed")
        actual = next(
            p for p in h.cli("profiles", "list")["profiles"] if p["slug"] == slug
        )
        check(
            "concurrent edit retained",
            actual["allow"] == current["allow"] and actual["maxResultBytes"] == 65535,
        )
        t.keys("2", "Up", "Enter", "Enter")
        t.wait("Which client")
        t.keys("Down", "Enter")
        t.wait("Existing client preserved")
        check(
            "unmanaged client collision left file unchanged",
            untouched.read_text() == original,
        )
        t.keys("2", "Up", "Enter", "Up", "Enter")
        t.wait("Custom server", "MCP address")
        t.send("readonly")
        t.keys("Enter")
        t.send(url + "/no-reads")
        t.keys("Enter")
        t.wait("Save connection")
        t.keys("Right", "Enter")
        t.wait("Which client")
        t.keys("Down", "Down", "Enter")
        t.wait("Test & connect", "Cursor")
        t.keys("Enter")
        t.wait("No readable tools")
        check(
            "failed test left no agent entry or saved provider",
            not (h.root / ".cursor/mcp.json").exists()
            and all(
                x["integration"] != "readonly" for x in h.admin("/v1/tui")["servers"]
            ),
        )
        t.keys("2", "Up", "Enter", "Up", "Enter")
        t.wait("MCP address")
        t.send("delayed")
        t.keys("Enter")
        t.send(url + "/delayed")
        t.keys("Enter")
        assert delayed.wait(3)
        t.wait("Esc to cancel")
        t.resize(52, 16)
        t.keys("Escape")
        t.wait("Custom server", delay=1.5)
        release.set()
        check(
            "discovery cancelled without changing saved providers",
            not any(
                s["integration"] == "delayed" for s in h.admin("/v1/tui")["servers"]
            ),
        )
        t.resize(120, 30)
        t.exit("C-c")


def maintenance(h):
    # Use disposable objects, never a live service, client configuration or credential.
    h.admin(
        "/v1/accounts",
        {
            "provider": "fixture",
            "label": "Temporary login",
            "method": "key",
            "fields": {"token": canaries[0]},
        },
    )
    create(h, "scratch", "Remove me")
    with Screen(h.root) as t:
        t.keys("0")
        t.wait("Temporary login")
        t.keys("d")
        t.wait("Delete this account?")
        t.keys("n")
        t.wait("Delete cancelled")
        check("cancel retains account", len(h.admin("/v1/tui")["accounts"]) == 1)
        t.keys("d", "y")
        t.wait("No saved accounts")
        check("deleted only disposable account", not h.admin("/v1/tui")["accounts"])
        t.keys("8")
        t.wait("Apps & Tools")
        for _ in range(10):
            if "tools.scratch." in t.capture():
                break
            t.keys("Down")
            time.sleep(0.11)
        t.wait("tools.scratch.")
        t.keys("C-f")
        t.send("lookup")
        t.keys("Enter")
        t.wait("tools.scratch.lookup", absent=("tools.scratch.createIssue",))
        t.keys("d")
        t.wait("Delete this app?")
        t.keys("Right", "Left", "Tab", "BTab", "Enter")
        t.wait("Delete cancelled")
        check(
            "cancel retains only targeted app",
            any(a["slug"] == "scratch" for a in h.admin("/v1/tui")["apps"]),
        )
        t.keys("d")
        t.wait("Delete this app?")
        t.keys("Tab", "Enter")
        t.wait("Deleted scratch")
        ids = [a["slug"] for a in h.admin("/v1/tui")["apps"]]
        check(
            "removed selected app only",
            "scratch" not in ids and "issues" in ids and "link" in ids,
        )
        t.exit()


def volume(h):
    # The final item must still be reachable, and discovery must not dispatch it.
    h.cli("connection", "add", "catalog", "--url", url + "/catalog")
    begin = time.monotonic()
    with Screen(h.root, plain=True) as t:
        t.wait("Connections")
        metrics["firstFrameMs"] = round((time.monotonic() - begin) * 1000)
        check(
            "monochrome selection survives",
            "›" in t.capture() and "38;2;" not in t.capture(True),
        )
        begin = time.monotonic()
        t.find("inspectItem0999")
        t.wait("1 MATCH", "0999")
        metrics["thousandToolSearchMs"] = round((time.monotonic() - begin) * 1000)
        t.keys("Enter")
        t.wait("inspectItem0999", "Tool details")
        t.keys("Escape")
        t.wait("Find anything", "inspectItem0999")
        t.keys("Escape", "2", "C-f")
        t.send("catalog")
        t.keys("Enter", "Right", "End", "Up", "Up")
        t.shot("catalog-last", "inspectItem0999")
        t.keys("Home")
        t.wait("inspectItem0000")
        check(
            "last and first of 1000 real tools accessible, no invocation",
            "tools/call" not in methods,
        )
        t.exit()


def command_setup(h):
    # A trusted absolute command and argument vector go through the normal
    # stdio policy. No shell quoting, substitution or command-line credentials.
    script = h.root / "read local.py"
    script.write_text("""import json,sys
for line in sys.stdin:
 r=json.loads(line)
 if "id" not in r:continue
 result={"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"local","version":"1"}}
 if r["method"]=="tools/list":result={"tools":[{"name":"listLocal","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":True}}]}
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
""")
    with Screen(h.root) as t:
        t.keys("2", "Up", "Enter", "Up", "Enter")
        t.wait("MCP address")
        t.send("desk")
        t.keys("Enter")
        t.paste(json.dumps([sys.executable, str(script)]))
        t.keys("Enter")
        t.wait("Save connection")
        t.keys("Right", "Enter")
        t.wait("Which client")
        t.keys("Down", "Down", "Enter")
        t.wait("trust", "Test & connect")
        check(
            "no local process installed before confirmation",
            not any(x["integration"] == "desk" for x in h.admin("/v1/tui")["servers"]),
        )
        t.keys("Enter")
        t.wait("Test passed", "listLocal")
        t.keys("4")
        t.wait("Cursor")
        t.keys("Down", "Down", "Down", "Enter")
        t.wait("SERVICE ACCESS", "Cursor")
        t.keys("End", "Enter")
        t.wait("Disconnect this agent?")
        t.keys("Right", "Enter")
        t.wait("Agent disconnected")
        check(
            "unrelated client preserved after managed disconnect",
            (h.root / ".codex/config.toml").exists()
            and not (h.root / ".cursor/mcp.json").exists(),
        )
        t.exit()


def switch(h, server):
    create(server, "issues", "Shared issues")
    create(server, "hidden", "Private billing")
    server.cli("workspace", "init")
    server.cli("profiles", "create", "worker", "--allow", "issues")
    server.cli("workspace", "add", "alex")
    server.cli("workspace", "group", "operations")
    server.cli("workspace", "join", "alex", "--group", "operations")
    server.cli("policy", "set", "member:alex", "admin", "publish", "--effect", "allow")
    server.cli("policy", "set", "member:alex", "app", "issues", "--effect", "allow")
    invite = server.workspace("invite", member="alex", profile="worker")["invite"]
    canaries.append(invite)
    with Screen(h.root) as t:
        t.keys("g")
        t.wait("Add work access")
        t.keys("End", "Enter")
        t.wait("Pairing name")
        t.send("studio")
        t.keys("Enter")
        t.wait("Gateway HTTPS origin")
        t.send(server.origin)
        t.keys("C-t", "Enter")
        t.wait("CA certificate file")
        t.send(str(server.root / "tls.pem"))
        t.keys("Enter")
        t.wait("Device name")
        t.send("laptop")
        t.keys("Enter")
        t.wait("Single-use invitation")
        t.shot("pair", "Accept invitation")
        subprocess.run(
            ["tmux", "-L", t.sock, "load-buffer", "-"],
            input=invite,
            env=env(h.root),
            cwd=h.root,
            text=True,
            check=True,
            capture_output=True,
            timeout=4,
        )
        t.tm("paste-buffer", "-p", "-d")
        t.wait("•••", absent=(invite,))
        t.keys("Enter")
        t.wait("Work access added", "studio", "Personal")
        t.exit()
    info = h.cli("remote", "test", "studio", env=env(h.root))
    check(
        "terminal invitation created a verified pairing with a scoped CA",
        info["profile"] == "worker",
    )
    with Screen(h.root) as t:
        t.keys("3")
        t.find("runbook")
        t.wait("1 MATCH")
        t.keys("Enter")
        t.wait("Share a copy", "Enable skill")
        t.keys("Right", "Enter")
        t.wait("Choose a workspace", "studio")
        t.keys("Enter")
        t.wait("Choose a team", "operations")
        t.keys("Enter")
        t.shot(
            "share-review", "Review copy", "Confirm deployment region.", "operations"
        )
        t.keys("Escape")
        t.wait("Choose a team")
        t.keys("Enter", "Right", "Enter")
        t.shot("share-pending", "Awaiting independent review")
        check(
            "TUI review creates no unapproved skill",
            not server.admin("/v1/library", {"action": "admin"})["skills"],
        )
        t.keys("7", "Enter")
        t.shot("workspaces", "Switch workspace", "studio", "Personal")
        t.keys("Down", "Down", "Enter")
        t.shot(
            "together",
            "Personal + studio",
            "projects",
            "Shared issues",
            absent=("Private billing",),
        )
        t.keys("Enter")
        t.wait(
            "studio / worker", "Shared issues", absent=("Private billing", "projects")
        )
        check("selecting a shared row opens only its verified workspace", True)
        t.keys("g", "Enter")
        t.wait("Personal", "Online")
        t.keys("g")
        t.wait("Switch workspace")
        t.keys("Down", "Enter")
        t.wait("studio / worker", "Online")
        t.keys("2")
        t.shot(
            "paired",
            "Shared issues",
            absent=("Private billing", "projects", "p access"),
        )
        t.keys("p")
        t.wait("read only")
        t.keys("8")
        t.wait("tools.issues.lookup", absent=("Private billing",))
        t.find("Private billing")
        t.wait("No matches")
        t.keys("Escape", "1")
        server.workspace("revoke", member=info["deviceId"])
        t.keys("r")
        t.wait("Offline", absent=("Shared issues", "projects"))
        check(
            "revocation clears the active remote and does not fall back",
            "studio" in t.capture(),
        )
        t.keys("7", "Enter")
        t.wait("Switch workspace")
        t.keys("Enter")
        t.wait("Personal", "Online")
        t.keys("2")
        t.wait("projects", absent=("Shared issues",))
        t.exit()
    check(
        "switch did not change saved default",
        h.cli("remote", "list", env=env(h.root))["active"] is None,
    )


with tempfile.TemporaryDirectory() as root:
    tmp = Path(root).resolve()
    personal = tmp / "personal"
    team = tmp / "team"
    personal.mkdir()
    team.mkdir()
    with (
        Hub(personal, binary, public=False) as local,
        Hub(team, binary) as shared,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), GatewayFixture) as provider,
    ):
        local.env.pop("LINK_GATEWAY_TOKEN")
        opener = personal / "open-browser"
        opener.write_text('#!/bin/sh\numask 077\nprintf "%s" "$1" >"$HOME/browser"\n')
        opener.chmod(0o700)
        local.env["LINK_BROWSER"] = str(opener)
        url = f"http://127.0.0.1:{provider.server_port}"
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        with local.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
            local.owner = (local.data / "gateway.token").read_text().strip()
            canaries.extend((local.owner, shared.owner))
            if opts.before:
                baseline(local)
            else:
                saved = onboarding(local, url)
                guardrails(local, saved)
                decisions(local)
                form_review(local)
                skills(local, saved)
                tools_and_text(local)
                maintenance(local)
                sign_in(local)
                with shared.running():
                    switch(local, shared)
                command_setup(local)
                volume(local)
        if not opts.before:
            with local.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
                terminal = Screen(local.root)
                terminal.__enter__()
            try:
                terminal.keys("r")
                terminal.wait("Offline")
                with local.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
                    terminal.keys("r")
                    terminal.wait("Online")
                    terminal.exit()
                    check(
                        "local service recovered after restart",
                        not local.cli("approvals", "list")["pending"],
                    )
            finally:
                terminal.__exit__(None, None, None)
        provider.shutdown()
    if not opts.before:
        with Screen(tmp, "--standalone") as screen:
            screen.wait("Connect your first app", "Local")
            screen.exit()
        check("standalone offline home and clean exit", True)
report.write_text(
    json.dumps(
        {
            "checks": checks,
            "timings": metrics,
            "captures": shots,
            "providerCalls": methods.count("tools/call"),
        },
        indent=2,
    )
    + "\n"
)
