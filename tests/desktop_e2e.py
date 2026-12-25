"""Exercise the test build's real SwiftUI window with an isolated Link profile.

Fail on a hidden provider, stale cross-client edit, lost or repeated decision,
incorrect profile binding, unconfirmed write, unsafe clipboard or leaked window.
The native input and capture driver is only linked by the journey build.
"""

import argparse
import hashlib
import http.server
import json
import os
import plistlib
import secrets
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from shared_fixture import Hub

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("app", type=Path)
parser.add_argument("receipt", type=Path)
opts = parser.parse_args()
binary = opts.binary.resolve(strict=True)
app = opts.app.resolve(strict=True)
output = opts.receipt.resolve()
with (app.parents[1] / "Info.plist").open("rb") as plist:
    bundle = plistlib.load(plist)
journey_id = "io.github.novnski.link.journey"
if bundle.get("CFBundleIdentifier") != journey_id or not bundle.get("LSUIElement"):
    raise SystemExit(
        "Build the background test app with desktop/build-macos.sh --journey"
    )
captures = output.with_suffix(".screens")
os.umask(0o077)
captures.mkdir(parents=True, exist_ok=True)
signals = []
proof = {}
accessibility = {}
secrets_used = []
calls = []
auth = []


def require(name, valid):
    if not valid:
        raise AssertionError(name)
    signals.append(name)
    print("PASS", name, flush=True)


for executable in (app, app.parents[1] / "Helpers/mlink"):
    symbols = subprocess.check_output(["xcrun", "nm", "-gUj", executable])
    require(
        f"journey keeps {executable.name} symbols", b"_main" in symbols.splitlines()
    )


def check_text(text):
    assert not any(value in text for value in secrets_used if value)
    assert "Bearer " not in text and "authUrl" not in text


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, data):
        payload = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        if self.path == "/resource-protected":
            return self.respond(
                {"resource": base + "/protected", "authorization_servers": [base]}
            )
        if self.path == "/.well-known/oauth-authorization-server":
            return self.respond(
                {
                    "issuer": base,
                    "authorization_endpoint": base + "/authorize",
                    "token_endpoint": base + "/token",
                    "registration_endpoint": base + "/register",
                    "authorization_response_iss_parameter_supported": True,
                    "code_challenge_methods_supported": ["S256"],
                }
            )
        if self.path == "/meta":
            self.respond(
                {
                    "issuer": base,
                    "authorization_endpoint": base + "/authorize",
                    "token_endpoint": base + "/token",
                    "authorization_response_iss_parameter_supported": True,
                }
            )
        else:
            self.send_error(404)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/protected" and not self.headers.get("Authorization"):
            self.send_response(401)
            self.send_header(
                "WWW-Authenticate",
                'Bearer scope="read", resource_metadata="'
                + base
                + '/resource-protected"',
            )
            self.end_headers()
            return
        if self.path == "/register":
            calls.append("register")
            self.respond({"client_id": "fixture-registered"})
            return
        if self.path == "/token":
            kind = parse_qs(raw.decode())["grant_type"][0]
            auth.append(kind)
            token = secrets.token_urlsafe(24)
            secrets_used.append(token)
            self.respond(
                {
                    "access_token": token,
                    "token_type": "Bearer",
                    "refresh_token": token + "r",
                    "expires_in": 7200,
                }
            )
            return
        message = json.loads(raw)
        method = message["method"]
        calls.append(method)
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
                        "name": "findIssues",
                        "description": "Find issues by title",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": True},
                    },
                    {
                        "name": "createIssue",
                        "description": "Create an issue",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "title": {"type": "string"},
                                "repository": {"type": "string"},
                                "body": {"type": "string"},
                            },
                        },
                    },
                ]
            },
            "tools/call": {"content": [{"type": "text", "text": "stored"}]},
        }.get(method, {})
        data = json.dumps(
            {"jsonrpc": "2.0", "id": message.get("id"), "result": result}
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class App:
    background_checks = 0

    def __init__(self, home, *flags, remote=None):
        self.dir = home / "drive"
        self.dir.mkdir(exist_ok=True)
        env = {
            "PATH": os.environ["PATH"],
            "HOME": str(home),
            "CODEX_HOME": str(home / ".codex"),
            "LINK_KEY_STORAGE": "file",
            "LINK_DATA_DIR": str(home / "data"),
            "LINK_DESKTOP_CLI": str(binary),
            "LINK_DESK_JOURNEY": str(self.dir),
            "USER": "Alex",
        }
        if remote:
            env["LINK_DESKTOP_REMOTE"] = remote
        self.proc = subprocess.Popen(
            [app, "--background", *flags],
            cwd=home,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.proc.poll() is None:
            self.proc.terminate()
        self.proc.wait(10)

    def act(self, **msg):
        tag = secrets.token_hex(10)
        tmp = self.dir / "next"
        tmp.write_text(json.dumps({"ticket": tag, **msg}))
        tmp.replace(self.dir / "action.json")
        end = time.monotonic() + 18
        while time.monotonic() < end:
            if self.proc.poll() is not None:
                err = self.proc.stderr.read(650).decode(errors="replace")
                check_text(err)
                raise AssertionError(
                    f"Window terminated early {self.proc.returncode} {err[:350]}"
                )
            try:
                raw = (self.dir / "result.json").read_text()
                data = json.loads(raw)
                if data["ticket"] == tag:
                    check_text(raw)
                    if data.get("error"):
                        raise AssertionError(data["error"])
                    if data.get("background") is not True:
                        raise AssertionError("Link test window left background mode")
                    App.background_checks += 1
                    return data
            except FileNotFoundError:
                pass
            time.sleep(0.04)
        raise AssertionError("Timed out on " + ",".join(msg))

    def shot(self, name):
        data = self.act(capture=name)
        image = (self.dir / (name + ".png")).read_bytes()
        assert image.startswith(b"\x89PNG") and len(image) > 4000
        (captures / (name + ".png")).write_bytes(image)
        proof[name] = {
            "sha256": hashlib.sha256(image).hexdigest(),
            "width": data["width"],
            "height": data["height"],
        }

    def close(self):
        (self.dir / "action.json").write_text(
            json.dumps({"quit": True, "ticket": secrets.token_hex(8)})
        )
        self.proc.wait(8)
        require("clean close", self.proc.returncode == 0)


class Terminal:
    def __init__(self, home):
        self.name = "mlink-cross-" + secrets.token_hex(6)
        self.home = home

    def run(self, *args, check=True):
        return subprocess.run(
            ["tmux", "-L", self.name, "-f", "/dev/null", *args],
            text=True,
            capture_output=True,
            cwd=self.home,
            env={
                "HOME": str(self.home),
                "PATH": os.environ["PATH"],
                "TERM": "xterm-256color",
                "LINK_KEY_STORAGE": "file",
                "LINK_DATA_DIR": str(self.home / "data"),
                "CODEX_HOME": str(self.home / ".codex"),
                "LANG": "en_US.UTF-8",
            },
            check=check,
            timeout=6,
        ).stdout

    def __enter__(self):
        self.run("new-session", "-d", "-x", "120", "-y", "33", str(binary), "tui")
        return self

    def __exit__(self, *_):
        self.run("kill-server", check=False)

    def wait(self, *wanted):
        for _ in range(120):
            current = self.run("capture-pane", "-p")
            check_text(current)
            if all(w in current for w in wanted):
                return
            time.sleep(0.05)
        raise AssertionError(f"Missing terminal output {wanted}")


def load_tool(h):
    return next(
        t
        for s in h.admin("/v1/tui")["servers"]
        if s["label"] == "GitHub"
        for t in s["tools"]
        if t["name"] == "findIssues"
    )


def create_request(h, title):
    return h.admin(
        "/v1/tools/call",
        {
            "calls": {
                "path": "tools.github.user.default.createIssue",
                "input": {
                    "repository": "studio/link",
                    "title": title,
                    "body": "After signing in, the browser returns to the login screen.",
                },
            }
        },
    )["requestId"]


def browser_consent(h, view):
    def info():
        return h.cli("auth", "status", "slack", "--json")["connections"][0]

    def browser():
        location = h.root / "browser"
        for _ in range(120):
            if location.is_file() and location.stat().st_size > 0:
                q = parse_qs(urlsplit(location.read_text()).query)
                location.unlink()
                secrets_used.append(q["state"][0])
                assert q["code_challenge_method"] == ["S256"]
                return q["state"][0]
            time.sleep(0.03)
        raise AssertionError("No isolated browser invocation")

    def callback(state):
        reply = h.request(
            "/api/oauth/callback?"
            + urlencode({"state": state, "iss": base, "code": "fixture-only"}),
            status=303,
            raw=True,
        )
        return reply[0]["Location"]

    view.act(key="1")
    view.act(press="attention-tools.slack.user.default")
    view.act(press="reconnect")
    first = browser()
    require("browser opened only on request", bool(info()["pendingUntil"]))
    view.act(press="reconnect")
    require(
        "cancel stops late consent",
        callback(first).endswith("failed") and not info()["pendingUntil"],
    )
    view.act(press="reconnect")
    require(
        "provider accepts browser callback", callback(browser()).endswith("connected")
    )
    view.act(key="cmd-r")
    view.shot("resolved")
    view.act(auth="auto", address="tools.slack.user.default")
    require(
        "silent refresh observed by provider",
        auth == ["authorization_code", "refresh_token"]
        and info()["lastMethod"] == "refresh_token",
    )
    view.act(key="2")
    view.act(press="service-tools.slack.user.default")
    view.shot("reconnected-service")
    prior = calls.count("tools/list"), calls.count("tools/call")
    view.act(press="test-connection")
    view.shot("first-catalog")
    require(
        "first sign-in can test an uncached provider without changing its catalog",
        calls.count("tools/list") > prior[0]
        and calls.count("tools/call") == prior[1]
        and any(
            x["label"] == "Slack" and x["toolCount"] == 0
            for x in h.admin("/v1/tui")["servers"]
        ),
    )
    view.act(key="escape")
    view.act(press="refresh-tools")
    require(
        "native refresh discovered two tools",
        any(
            x["label"] == "Slack" and x["toolCount"] == 2
            for x in h.admin("/v1/tui")["servers"]
        ),
    )


def local(h, base):
    with App(h.root) as view:
        require(
            "fresh native Connections",
            view.act(waitFor="Connections")["services"] == [],
        )
        view.act(appearance="Light")
        view.shot("empty")
        view.act(appearance="Dark")
        view.act(press="start-setup")
        view.shot("setup")
        view.act(press="custom-server")
        view.act(serviceName="github", endpoint=base + "/mcp")
        view.act(press="discover")
        view.shot("save-review")
        path = h.root / ".codex/config.toml"
        assert not path.exists()
        view.act(press="save-connection")
        view.shot("saved")
        require(
            "standalone connection saved before client setup",
            not path.exists() and len(h.admin("/v1/tui")["servers"]) == 1,
        )
        before = calls.count("tools/list")
        view.act(press="test-saved")
        view.shot("probe")
        require(
            "built-in discovery goes to provider with no client",
            not path.exists()
            and calls.count("tools/list") > before
            and "tools/call" not in calls
            and not h.admin("/v1/tui")["library"]["seen"],
        )
        view.act(press="probe-done")
        view.act(key="3")
        view.act(press="new-skill")
        view.act(
            newSkill=["standup", "Daily notes", "Summarize the last update · 東京"]
        )
        view.act(press="save-skill")
        require(
            "macOS created skill without any client",
            h.cli("skills", "show", "standup")["version"] == 1 and not path.exists(),
        )
        view.act(key="4")
        view.shot("clients-empty")
        view.act(press="manual-setup")
        require(
            "private manual stdio entry",
            "local" in view.act(press="copy-stdio")["clipboard"],
        )
        require(
            "manual HTTP address matches selected gateway",
            view.act(press="copy-http")["clipboard"]
            == f"http://127.0.0.1:{h.port}/mcp",
        )
        view.shot("manual")
        view.act(key="2")
        view.act(press="service-tools.github.user.default")
        view.act(press="change-icon")
        view.act(iconQuery="GitHub")
        view.act(press="icon-github")
        require(
            "native icon selection saved",
            h.admin("/v1/tui")["servers"][0]["brand"] == "github",
        )
        view.act(key="4")
        view.act(press="setup-guides")
        view.act(press="guide-codex")
        view.act(press="existing-tools.github.user.default")
        view.act(waitFor="Connections")
        view.shot("test")
        path = h.root / ".codex/config.toml"
        require("preview left client untouched", not path.exists())
        view.act(press="test-connect")
        require(
            "actual gateway connection and verified bridge",
            path.is_file() and "tools/list" in calls and "tools/call" not in calls,
        )
        require(
            "configuration remains separate from activity",
            not h.admin("/v1/tui")["library"]["seen"],
        )
        h.admin(
            "/mcp",
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "Claude Code", "version": "1.1"},
                },
            },
            raw=True,
        )
        h.admin(
            "/mcp",
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {
                    "_meta": {
                        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                        "io.modelcontextprotocol/clientCapabilities": {},
                    }
                },
            },
            headers={"Mcp-Method": "tools/list", "MCP-Protocol-Version": "2026-07-28"},
            raw=True,
        )
        view.act(key="cmd-r")
        require(
            "real client activity follows optional setup",
            view.act(press="nav-clients")["observedCount"] == 2,
        )
        view.shot("recent-clients")
        require(
            "unknown client stays unnamed",
            not view.act(press="observed-0")["hasReportedName"],
        )
        view.act(key="escape")
        known = view.act(press="observed-1")
        require(
            "known client mark is display-only",
            known["hasReportedName"] and known["observedMark"] == "claudecode",
        )
        view.shot("client-info")
        view.close()
    h.admin(
        "/api/gateway/manage",
        {
            "action": "edit",
            "slug": "github",
            "config": {
                "transport": "http",
                "label": "GitHub",
                "endpoint": base + "/mcp",
            },
        },
    )
    h.cli("refresh", "github")
    assert h.admin(
        "/api/gateway/manage",
        {
            "action": "add",
            "slug": "slack",
            "config": {
                "label": "Slack",
                "transport": "http",
                "endpoint": base + "/inbox",
                "oauth": {
                    "issuer": base,
                    "metadataUrl": base + "/meta",
                    "resource": base + "/inbox",
                    "redirect": f"http://127.0.0.1:{h.port}/api/oauth/callback",
                    "client": "fixture",
                    "scope": "read",
                },
            },
        },
    )["ok"]
    assert h.admin(
        "/api/gateway/manage",
        {
            "action": "add",
            "slug": "linear",
            "config": {
                "label": "Linear",
                "transport": "http",
                "endpoint": base + "/tasks",
            },
        },
    )["ok"]
    h.cli("refresh", "linear")
    skill = h.root / "release-notes"
    skill.mkdir()
    (skill / "SKILL.md").write_text(
        "---\nname: release-notes\ndescription: Summarize GitHub pull requests.\n---\nReview the complete change list."
    )
    h.cli("skills", "import", skill)
    for slug in ("slack", "linear"):
        h.admin(
            "/v1/library",
            {
                "action": "icon",
                "address": "tools." + slug + ".user.default",
                "icon": slug,
            },
        )
    first = create_request(h, "Fix the sign-in loop on mobile")
    with App(h.root) as view, Terminal(h.root) as terminal:
        terminal.run("send-keys", "1")
        terminal.wait("Review", "GitHub")
        view.act(key="1")
        home = view.act(waitFor="Home", appearance="Dark")
        require("pending identity matches both clients", first in home["pending"])
        accessibility.update(view.act(accessibility=True)["accessibility"])
        require(
            "native accessibility exposes named controls, search and sidebar",
            all(
                accessibility.get(k, 0) > 0
                for k in (
                    "AXOutline",
                    "AXToolbar",
                    "AXWindow",
                    "AXHeading",
                    "AXButton",
                    "named",
                    "search",
                )
            ),
        )
        view.shot("home")
        view.act(appearance="Light")
        view.shot("light")
        view.act(appearance="Dark")
        require(
            "mouse opened the selected approval",
            view.act(press="review-first")["page"] == "Approvals",
        )
        view.shot("review")
        view.act(press="allow-once")
        require("native review modal did not dispatch", "tools/call" not in calls)
        cancelled = view.act(cancelDecision=True)
        require(
            "Cancel dismissed the visible modal and retained the pending request",
            not cancelled["confirming"]
            and first in cancelled["pending"]
            and "tools/call" not in calls,
        )
        view.act(press="allow-once")
        view.act(confirmDecision=True)
        terminal.run("send-keys", "5")
        terminal.wait("No pending approvals")
        require(
            "confirmed exactly one provider write seen in TUI",
            calls.count("tools/call") == 1 and not h.admin("/v1/approvals")["pending"],
        )
        require(
            "number shortcut opens Connections",
            view.act(key="2")["page"] == "Connections",
        )
        view.shot("connections")
        view.act(appearance="Light", size=[1046, 676])
        view.shot("personal")
        frames = view.act(
            layout=[
                "service-tools.github.user.default",
                "service-tools.slack.user.default",
                "test-connection",
                "nav-connections",
                "nav-skills",
                "nav-approvals",
                "nav-settings",
                "use-link",
                "refresh-tools",
                "change-icon",
                "inspect-tools.github.user.default.findIssues",
            ]
        )["layout"]
        buttons = [
            frames[k] for k in ("test-connection", "refresh-tools", "change-icon")
        ]
        centers = [y + h / 2 for _, y, _, h in buttons]
        require(
            "native control baseline and list alignment",
            max(centers) - min(centers) <= 1
            and abs(
                frames["service-tools.github.user.default"][0]
                - frames["service-tools.slack.user.default"][0]
            )
            <= 1,
        )
        require(
            "consistent native gutters, 58-point rows and stable navigation",
            all(
                abs(frames[k][0] - frames[previous][0] - frames[previous][2] - 8) <= 0.5
                for previous, k in zip(
                    ("test-connection", "use-link", "refresh-tools"),
                    ("use-link", "refresh-tools", "change-icon"),
                    strict=True,
                )
            )
            and abs(
                frames["service-tools.slack.user.default"][1]
                - frames["service-tools.github.user.default"][1]
                - 116
            )
            <= 1
            and all(
                abs(frames[k][0] - frames["nav-connections"][0]) < 1
                for k in ("nav-skills", "nav-approvals", "nav-settings")
            ),
        )
        accessibility["geometry"] = frames
        view.act(appearance="Dark")
        require(
            "attention filter selected only the blocked service",
            view.act(press="needs-attention")["visible"] == ["Slack"],
        )
        view.act(press="needs-attention")
        require(
            "click expanded service in place",
            view.act(press="expand-tools.github.user.default")["expanded"]
            == "tools.github.user.default",
        )
        before_copy = view.act()["clipboard"]
        require(
            "standard copy does not replace selected text with a path",
            view.act(key="cmd-c")["clipboard"] == before_copy,
        )
        require(
            "copy through a private pasteboard",
            view.act(key="cmd-shift-c")["clipboard"] == "tools.github.user.default",
        )
        view.act(press="expand-tools.github.user.default")
        view.act(press="service-tools.github.user.default")
        view.shot("tools")
        require(
            "keyboard selects tool",
            view.act(key="down")["selected"].endswith("createIssue"),
        )
        require("Return opens actual tool schema", view.act(key="return")["details"])
        require(
            "copy displayed schema",
            "inputSchema" in view.act(key="cmd-shift-c")["clipboard"],
        )
        require("Escape closes inspector", not view.act(key="escape")["details"])
        view.act(key="cmd-k")
        broad = view.act(search="git")["matches"]
        require("global search includes service and tools", broad >= 3)
        narrowed = view.act(search="git CREATE issue")
        require(
            "multiword search selects the matching tool",
            narrowed["matches"] == 1 and narrowed["selected"].endswith(".createIssue"),
        )
        require(
            "replacing a term finds a previously excluded tool",
            view.act(search="git find issue")["selected"].endswith(".findIssues"),
        )
        require(
            "unmatched terms clear selection",
            not view.act(search="git zzz")["selected"],
        )
        require(
            "deleting search terms restores hits",
            view.act(search="git")["matches"] == broad,
        )
        view.shot("search")
        require("clear search removes all hits", view.act(search="")["matches"] == 0)
        view.act(key="2")
        view.act(press="service-tools.github.user.default")
        target = load_tool(h)["path"]
        view.act(editPolicy=target)
        terminal.run(
            "send-keys",
            "2",
            "C-f",
            "f",
            "i",
            "n",
            "d",
            "I",
            "s",
            "s",
            "u",
            "e",
            "s",
            "Enter",
            "Right",
            "p",
            "3",
            "Enter",
        )
        terminal.wait("Access saved", "Blocked")
        view.act(choosePolicy="ask")
        stale = view.act(savePolicy=True)
        require(
            "stale desktop edit rejected",
            load_tool(h)["policy"] == "block" and "changed" in stale["status"].lower(),
        )
        view.act(key="escape")
        view.act(key="cmd-r")
        view.act(editPolicy=target)
        view.act(choosePolicy="inherit")
        view.act(savePolicy=True)
        terminal.run("send-keys", "r")
        terminal.wait("Always run")
        require(
            "desktop reset visible in terminal", load_tool(h)["policy"] == "approve"
        )
        browser_consent(h, view)
        view.act(key="3")
        view.shot("skills")
        view.act(press="toggle-skill-standalone/release-notes")
        view.act(confirmDecision=True)
        require(
            "Mac skill switch granted only the selected profile",
            any(
                "standalone/release-notes" in (p.get("allowSkills") or [])
                for p in h.cli("profiles", "list")["profiles"]
            ),
        )
        terminal.run(
            "send-keys", "3", "C-f", "r", "e", "l", "e", "a", "s", "e", "Enter"
        )
        terminal.wait("release-notes", "Enabled")
        view.act(press="toggle-skill-standalone/release-notes")
        view.act(confirmDecision=True)
        terminal.run("send-keys", "r")
        terminal.wait("release-notes", "Available")
        require(
            "desktop skill withdrawal reached terminal",
            not any(
                "standalone/release-notes" in (p.get("allowSkills") or [])
                for p in h.cli("profiles", "list")["profiles"]
            ),
        )
        view.act(press="skill-standalone/release-notes")
        require("skill detail reads the live instructions", view.act()["hasSkill"])
        view.act(key="4")
        view.shot("agents")
        view.act(key="6")
        view.shot("activity")
        view.act(key="7")
        view.shot("settings")
        require(
            "developer keyboard shortcut",
            view.act(key="cmd-j")["page"] == "Developer Tools",
        )
        view.shot("developer")
        view.act(key="2")
        for w, height in [(715, 501), (760, 540), (1360, 900), (1050, 704)]:
            data = view.act(size=[w, height])
            print("Measured window", data["width"], data["height"], flush=True)
            if w == 715:
                view.shot("compact")
            require(
                f"resize {w} × {height}",
                abs(data["width"] - w) < 5 and abs(data["height"] - height) < 5,
            )
        require(
            "no call replay on navigation, resize or reload",
            calls.count("tools/call") == 1,
        )
        view.close()


def protected_setup(h, base):
    # An OAuth provider may be saved for sign-in, but no client file can
    # appear until a successful callback and an explicit, verified test.
    client = h.root / ".cursor/mcp.json"
    assert not client.exists()
    with App(h.root) as view:
        view.act(key="2")
        view.act(press="add-connection")
        view.act(press="custom-server")
        view.act(serviceName="protected", endpoint=base + "/protected")
        view.act(press="discover")
        view.act(press="optional-client")
        view.act(press="pick-cursor")
        require(
            "OAuth preview has zero writes",
            "register" not in calls and not client.exists(),
        )
        view.act(press="test-connect")
        require(
            "registration once, no agent file before consent",
            calls.count("register") == 1 and not client.exists(),
        )
        view.shot("protected-ready")
        pending = view.act(press="reconnect")
        require(
            "protected provider proceeds to explicit browser consent",
            pending["status"] == "Continue in your browser." and not client.exists(),
        )
        file = h.root / "browser"
        for _ in range(100):
            if file.exists() and file.stat().st_size:
                break
            time.sleep(0.025)
        assert file.exists() and file.stat().st_size, (
            "No browser launched for the protected provider"
        )
        state = parse_qs(urlsplit(file.read_text()).query)["state"][0]
        secrets_used.append(state)
        file.unlink()
        result = h.request(
            "/api/oauth/callback?"
            + urlencode({"state": state, "iss": base, "code": "new-provider"}),
            status=303,
            raw=True,
        )[0]["Location"]
        require(
            "new provider callback requires explicit continuation",
            result.endswith("connected") and not client.exists(),
        )
        view.act(key="cmd-r")
        view.act(press="continue-setup")
        view.act(press="test-connect")
        require(
            "OAuth setup resumed for the intended agent",
            client.exists()
            and "--profile"
            in json.loads(client.read_text())["mcpServers"]["link"]["args"]
            and calls.count("register") == 1,
        )
        view.close()


def paired(h, team):
    team.cli("workspace", "init")
    for name in ("shared", "private"):
        team.admin(
            "/v1/apps",
            {
                "slug": name,
                "name": name.title() + " service",
                "files": [
                    {
                        "path": "index.ts",
                        "content": 'import {defineApp,query,router,object} from "apps"; export default defineApp({},{tools:router({read:query({input:object({})},async()=>"ok")})});',
                    }
                ],
            },
        )
    team.cli("profiles", "create", "worker", "--allow", "shared")
    team.cli("workspace", "add", "alex")
    team.cli("workspace", "group", "writers")
    team.cli("workspace", "join", "alex", "--group", "writers")
    team.cli("policy", "set", "member:alex", "admin", "publish", "--effect", "allow")
    team.cli("policy", "set", "member:alex", "app", "shared", "--effect", "allow")
    code = team.workspace("invite", member="alex", profile="worker")["invite"]
    secrets_used.append(code)
    with App(h.root) as view:
        view.act(waitFor="Connections")
        view.act(press="nav-settings")
        view.act(press="pair-workspace")
        view.act(press="pair-ca")
        view.shot("add-work-access")
        view.act(
            invitation=[
                "studio",
                team.origin,
                "desktop",
                str(team.root / "tls.pem"),
                code,
            ]
        )
        require(
            "native pairing leaves the personal session and default unchanged",
            view.act(press="accept-work")["workspace"] == "local"
            and h.cli("remote", "list")["active"] is None,
        )
        view.close()
    info = h.cli("remote", "test", "studio")
    require(
        "native invitation reached the correct workspace profile",
        info["profile"] == "worker",
    )
    local_skill = h.cli("skills", "show", "standup")
    with App(h.root) as view:
        view.act(waitFor="Connections")
        view.act(press="nav-settings")
        view.act(press="browse-studio")
        view.shot("together")
        items = view.act(
            layout=[
                "work-service-tools.shared",
                "work-service-tools.private",
                "personal-service-tools.github.user.default",
            ]
        )["layout"]
        require(
            "local and authorized work rows are available together",
            "work-service-tools.shared" in items
            and "work-service-tools.private" not in items
            and "personal-service-tools.github.user.default" in items,
        )
        opened = view.act(press="work-service-tools.shared")
        require(
            "opening a work row verifies its target before inspection",
            opened["workspace"] == "studio"
            and opened["selected"] == "tools.shared"
            and opened["services"] == ["Shared service"],
        )
        view.act(switchTo="local")
        view.act(press="nav-skills")
        view.act(press="skill-standalone/standup")
        view.act(press="share-skill")
        view.act(press="share-to-studio")
        view.shot("copy-team")
        require(
            "native share awaits final confirmation",
            view.act(press="review-copy")["confirming"],
        )
        view.act(cancelDecision=True)
        assert not team.admin("/v1/library", {"action": "admin"})["skills"]
        view.act(press="review-copy")
        saved = view.act(confirmDecision=True)
        require(
            "native share queued for review and kept the original",
            "submitted" in saved["status"]
            and h.cli("skills", "show", "standup") == local_skill
            and not team.admin("/v1/library", {"action": "admin"})["skills"],
        )
        view.close()
    with App(h.root, remote="studio") as view:
        data = view.act(waitFor="Connections")
        require(
            "remote identity and catalog scoped",
            data["subject"] == "alex" and data["services"] == ["Shared service"],
        )
        view.act(key="2")
        view.shot("paired")
        view.act(key="4")
        view.act(press="manual-setup")
        require(
            "paired setup uses saved alias",
            "studio" in view.act(press="copy-stdio")["clipboard"],
        )
        require(
            "paired HTTP uses scoped profile",
            view.act(press="copy-http")["clipboard"] == team.origin + "/mcp/worker",
        )
        view.act(key="2")
        view.act(press="add-connection")
        view.act(press="existing-tools.shared")
        view.act(press="pick-zed")
        view.shot("paired-install")
        connected = view.act(press="test-connect")
        if not (h.root / ".config/zed/settings.json").is_file():
            view.shot("install-error")
            raise AssertionError(
                ("Zed installation missing", connected["page"], connected["status"])
            )
        require(
            "paired client configured on the chosen profile",
            "studio" in (h.root / ".config/zed/settings.json").read_text(),
        )
        blocked = h.cli(
            "--remote",
            "studio",
            "desktop",
            "--request",
            stdin=json.dumps(
                {
                    "operation": "access",
                    "body": {
                        "target": "tools.shared",
                        "expected": None,
                        "action": "ask",
                    },
                }
            ),
        )
        require("paired edit refused by the gateway client", not blocked["ok"])
        require(
            "paired profile cannot edit global policy", not view.act()["canEditPolicy"]
        )
        view.act(switchTo="local")
        require("explicit local target", "GitHub" in view.act()["services"])
        view.act(switchTo="studio")
        team.cli("workspace", "revoke", info["deviceId"])
        state = view.act(key="cmd-r")
        require(
            "revocation clears data without local fallback",
            state["services"] == []
            and not state["online"]
            and state["workspace"] == "studio",
        )
        view.shot("revoked")
        view.close()
    owner = team.root / "local-ui"
    data = owner / "data"
    data.mkdir(parents=True)
    (data / "gateway.token").write_text(team.owner)
    (data / "service.json").write_bytes((team.data / "service.json").read_bytes())

    def memberships():
        return next(
            m["groups"]
            for m in team.workspace("list")["members"]
            if m["subject"] == "alex"
        )

    with App(owner) as view:
        view.act(waitFor="Connections")
        view.act(press="nav-settings")
        view.act(press="open-admin")
        view.shot("team-admin")
        assert view.act(press="membership-alex")["confirming"]
        view.act(cancelDecision=True)
        require("cancel preserves team membership", memberships() == ["writers"])
        view.act(press="membership-alex")
        view.act(confirmDecision=True)
        require(
            "native owner action removed only the selected team membership",
            memberships() == [],
        )
        view.close()


with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider,
):
    root = Path(tmp).resolve()
    a = root / "personal"
    b = root / "team"
    a.mkdir()
    b.mkdir()
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    with Hub(a, binary, public=False) as h, Hub(b, binary) as team:
        h.env.pop("LINK_GATEWAY_TOKEN")
        base = f"http://127.0.0.1:{provider.server_port}"
        opener = a / "open-browser"
        opener.write_text('#!/bin/sh\numask 077\nprintf "%s" "$1" >"$HOME/browser"\n')
        opener.chmod(0o700)
        h.env["LINK_BROWSER"] = str(opener)
        h.env.update(CODEX_HOME=str(a / ".codex"), LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1")
        with h.running(), team.running():
            h.owner = (h.data / "gateway.token").read_text().strip()
            secrets_used.extend((h.owner, team.owner))
            local(h, f"http://127.0.0.1:{provider.server_port}")
            protected_setup(h, base)
            paired(h, team)
            require(
                "gateway survives closing app",
                h.admin("/api/service")["status"] == "ready",
            )
        with App(a) as view:
            offline = view.act()
            require("gateway stop is visible", not offline["online"])
            with h.running():
                require(
                    "reconnected to registered gateway after restart",
                    view.act(key="cmd-r")["online"],
                )
                require(
                    "reconnect did not replay a submission",
                    calls.count("tools/call") == 1,
                )
                view.close()
    provider.shutdown()
require(
    "test windows stayed in the background through launch, interaction and close",
    App.background_checks > 0,
)
output.write_text(
    json.dumps(
        {
            "passed": signals,
            "backgroundChecks": App.background_checks,
            "accessibility": accessibility,
            "captures": proof,
            "providerWrites": calls.count("tools/call"),
        },
        indent=2,
    )
    + "\n"
)
