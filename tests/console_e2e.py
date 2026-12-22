"""#94. Real Chrome mobile review, OAuth, publish, conflict and permission journeys.
No root key in URLs, no cross-origin mutation, no untrusted markup, no stale
forms or lost draft, no reviewer self-approval, no changes on a failed request.
Check API readback and the desktop/TUI projection against the same gateway.
"""

import base64
import contextlib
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

from shared_fixture import Hub

os.umask(0o077)
repo = Path(__file__).resolve().parents[1]
binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
folder = receipt.parent / "console"
folder.mkdir(parents=True, exist_ok=True)
views = {}
approved = []
login = {}
public_description = "Read the inbox"
APP = """
import {defineApp,router,query,mutation,object,string} from "apps";
export default defineApp({}, {tools:router({
 read:query({input:object({})},async()=>"active"),
 send:mutation({input:object({title:string(),body:string()}),approval:"Send the weekly digest?"},async c=>(await c.fetch("BASE/sent",{method:"POST"})).status)
})})
"""
card = "---\nname: playbook\ndescription: Review support handoffs\n---\n"
danger = '<img src=x onerror="window.__unsafe=1">'


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, data, status=200):
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/meta":
            return self.send(
                {
                    "issuer": base,
                    "authorization_endpoint": base + "/authorize",
                    "token_endpoint": base + "/token",
                    "authorization_response_iss_parameter_supported": True,
                }
            )
        if self.path.startswith("/authorize?"):
            query = parse_qs(urlsplit(self.path).query)
            assert query["redirect_uri"] == [h.origin + "/api/oauth/callback"]
            assert query["code_challenge_method"] == ["S256"]
            assert self.headers.get("referer", "") in ("", h.origin + "/")
            login.update(code=secrets.token_hex(12), proof=query["code_challenge"][0])
            self.send_response(303)
            self.send_header(
                "Location",
                query["redirect_uri"][0]
                + "?"
                + urlencode(
                    {"iss": base, "code": login["code"], "state": query["state"][0]}
                ),
            )
            self.end_headers()
            return
        return self.send({}, 404)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path == "/sent":
            approved.append(True)
            return self.send({})
        if self.path == "/token":
            form = parse_qs(raw.decode())
            if form["grant_type"] == ["authorization_code"]:
                assert form["code"] == [login["code"]]
                assert base64.urlsafe_b64encode(
                    hashlib.sha256(form["code_verifier"][0].encode()).digest()
                ).decode().rstrip("=") == login.pop("proof")
            else:
                assert form["refresh_token"] == [login["refresh_token"]]
            login.update(
                access_token=secrets.token_hex(28), refresh_token=secrets.token_hex(28)
            )
            h.canaries.extend(login[x] for x in ["access_token", "refresh_token"])
            return self.send(
                {
                    **{k: login[k] for k in ["access_token", "refresh_token"]},
                    "token_type": "Bearer",
                    "expires_in": 3600,
                }
            )
        if self.path == "/mcp" and self.headers.get(
            "Authorization"
        ) != "Bearer " + login.get("access_token", "never"):
            return self.send({}, 401)
        packet = json.loads(raw)
        response = {
            "server/discover": {
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": "read",
                        "description": public_description
                        if self.path == "/public"
                        else "Read the inbox",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": True},
                    }
                ]
            },
            "tools/call": {"content": [{"type": "text", "text": "inbox-ready"}]},
        }.get(packet["method"], {})
        self.send({"jsonrpc": "2.0", "id": packet["id"], "result": response})


def web(who, op, arg=None):
    cmd = json.dumps({"who": who, "op": op, "arg": arg})
    chrome.stdin.write(cmd + "\n")
    chrome.stdin.flush()
    line = chrome.stdout.readline()
    if not line:
        raise AssertionError(("browser exited", op))
    item = json.loads(line)
    assert item["ok"], (
        who,
        op,
        arg if op in ("click", "has", "heading", "link", "absent") else "",
        item.get("code"),
        item.get("line"),
    )
    if op == "snapshot":
        h.clean(item["result"])
        views[arg] = item["result"]
    return item["result"]


def request():
    res = h.rpc(
        tokens["writer"],
        "tools/call",
        {
            "name": "call",
            "arguments": {
                "calls": {
                    "path": "tools.notes.send",
                    "input": {
                        "title": "Weekly update",
                        "body": "Share the release summary with the team.",
                    },
                }
            },
        },
        endpoint="/mcp?elicitation_mode=browser",
    )["result"]["structuredContent"]
    h.canaries.append(res["approvalUrl"])
    return urlsplit(res["approvalUrl"]).path


def session(who):
    auth = (
        h.admin("/v1/browser-login", {})
        if who == "owner"
        else h.request("/v1/browser-login", {}, token=tokens[who], remote=True)
    )["code"]
    h.canaries.append(auth)
    web(who, "login", auth)


def remote(*args, body=None):
    p = subprocess.run(
        [binary, "--data-dir", paired, *args],
        env=env,
        timeout=25,
        check=False,
        capture_output=True,
        text=True,
        input=body,
    )
    h.clean(p.stdout + p.stderr)
    assert p.returncode == 0, ("remote request", args[0])
    return json.loads(p.stdout)


def clients():
    data = remote(
        "--remote",
        "shared",
        "desktop",
        "--request",
        body=json.dumps({"path": "/api/gateway/catalog"}),
    )
    assert (
        data["identity"]["subject"] == "reviewer"
        and data["identity"]["profile"] == "worker"
    )
    assert "notes" in str(data) and "Private billing" not in str(data)
    assert any(
        row["address"] == "tools.mail.user.default"
        and row["auth"]["state"] == "connected"
        for row in data["servers"]
    )
    h.check("desktop projection uses live paired permissions", True)
    if "--terminal" in sys.argv:
        sock = "link-console-" + secrets.token_hex(5)

        def tmux(*args):
            return subprocess.run(
                ["tmux", "-L", sock, "-f", "/dev/null", *args],
                env={
                    **env,
                    "HOME": str(native),
                    "CODEX_HOME": str(native / ".codex"),
                    "USER": "Review fixture",
                },
                text=True,
                capture_output=True,
                check=True,
                timeout=6,
            ).stdout

        def terminal(local):
            target = [] if local else ["--remote", "shared"]
            try:
                tmux(
                    "new-session",
                    "-d",
                    "-s",
                    "gateway",
                    "-x",
                    "130",
                    "-y",
                    "36",
                    "-c",
                    str(h.root),
                    "env",
                    "LINK_KEY_STORAGE=file",
                    str(binary),
                    "--data-dir",
                    str(native if local else paired),
                    *target,
                    "tui",
                )
                # The terminal opens Connections. Wait for that frame before
                # selecting the actual Inbox row. Row zero on the operator's
                # gateway is a different service from row zero on the pairing.
                for _ in range(80):
                    out = tmux("capture-pane", "-p")
                    lines = out.splitlines()
                    inbox = next(
                        (
                            (i, line)
                            for i, line in enumerate(lines)
                            if "Inbox" in line and "Ready" in line
                        ),
                        None,
                    )
                    if (
                        "Online" in out
                        and "SERVICE" in out
                        and "Team notes" in out
                        and inbox
                    ):
                        break
                    time.sleep(0.1)
                assert inbox and "Team notes" in out and "Connections" in out
                if local:
                    assert "Private billing" in out
                else:
                    assert (
                        "shared / worker" in out
                        and "Private billing" not in out
                        and "p Access" not in out
                    )
                h.clean(out)
                label = "local-terminal" if local else "remote-terminal"
                views[label] = re.sub(r"[a-f0-9]{16,}", "<id>", out)[:2400]
                y, line = inbox
                x = line.index("Inbox") + 1
                tmux(
                    "send-keys",
                    "-t",
                    "gateway",
                    "-l",
                    f"\x1b[<0;{x};{y + 1}M\x1b[<0;{x};{y + 1}m",
                )
                for _ in range(80):
                    detail = tmux("capture-pane", "-p")
                    if (
                        "AVAILABLE TOOLS" in detail
                        and "Inbox" in detail
                        and "Connected" in detail
                    ):
                        break
                    time.sleep(0.1)
                h.clean(detail)
                assert (
                    "AVAILABLE TOOLS" in detail
                    and "Inbox" in detail
                    and "Connected" in detail
                )
                if not local:
                    assert (
                        "Private billing" not in detail
                        and "Default access" not in detail
                    )
                views[label + "-detail"] = re.sub(r"[a-f0-9]{16,}", "<id>", detail)[
                    :2400
                ]
            finally:
                tmux("kill-server")

        for local in (True, False):
            terminal(local)
        h.check("live local and remote terminal", True)
    if "--desktop" in sys.argv:
        exe = Path(sys.argv[sys.argv.index("--desktop") + 1]).resolve()
        for local in (True, False):
            path = native if local else paired
            (path / "fixture").write_text("link-window-test")
            marker = path / "console-proof"
            desktop_env = {
                **env,
                "LINK_DATA_DIR": str(path),
                "LINK_CONSOLE_SNAPSHOT": str(marker),
            }
            if not local:
                desktop_env.update(
                    LINK_DESKTOP_REMOTE="shared", LINK_DESKTOP_CLI=str(binary)
                )
            with subprocess.Popen(
                [exe, "--background"],
                env=desktop_env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
            ) as p:
                try:
                    p.wait(25)
                finally:
                    if p.poll() is None:
                        p.terminate()
                    p.wait(4)
            assert p.returncode == 0 and marker.exists(), (
                "desktop exit",
                local,
                p.returncode,
            )
            output = marker.read_text()
            h.clean(output)
            assert "notes" in output.lower()
            if not local:
                assert "reviewer" in output and "Private billing" not in output
            views["local-desktop" if local else "remote-desktop"] = json.loads(output)
        h.check("native desktop and remote selected in background", True)


with (
    tempfile.TemporaryDirectory(prefix="link-console-") as tmp,
    Hub(tmp, binary) as h,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as issuer,
):
    threading.Thread(target=issuer.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{issuer.server_port}"
    h.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    h.env["LINK_KEY_STORAGE"] = "file"
    paired = h.root / "paired"
    native = h.root / "native"
    native.mkdir()
    env = {
        k: v for k, v in os.environ.items() if not k.startswith(("LINK_", "EXECUTOR_"))
    }
    env.update(LINK_KEY_STORAGE="file")
    tokens = {}
    devices = {}
    with h.running():
        h.cli("workspace", "init")
        h.request("/console", remote=True, status=404, raw=True)
        h.request("/console/api", {}, remote=True, status=404, raw=True)
        h.check("console absent by default", True)
        h.cli(
            "profiles",
            "create",
            "worker",
            "--allow",
            "notes,mail",
            "--allow-skill",
            "standalone/playbook",
        )
        h.admin(
            "/v1/apps",
            {
                "slug": "notes",
                "name": "Team notes",
                "files": [{"path": "index.ts", "content": APP.replace("BASE", base)}],
            },
        )
        for who, grants in {
            "writer": [],
            "reviewer": ["review", "connections", "publish"],
            "publisher": ["publish", "connections"],
            "reader": [],
        }.items():
            h.cli("workspace", "add", who)
            for kind, target in [
                ("app", "notes"),
                ("skill", "standalone/playbook"),
                *[("admin", v) for v in grants],
            ]:
                h.cli(
                    "policy", "set", "member:" + who, kind, target, "--effect", "allow"
                )
            user = h.enroll(who, "browser")
            tokens[who] = user["token"]
            devices[who] = user["deviceId"]
        h.cli("workspace", "group", "editors")
        h.cli("workspace", "join", "publisher", "--group", "editors")
        h.cli("policy", "set", "member:reviewer", "app", "mail", "--effect", "allow")
        h.cli(
            "policy",
            "set",
            "member:reviewer",
            "account",
            "saved/tools.mail.user.default",
            "--effect",
            "allow",
        )
        for slug, label in [("mail", "Inbox"), ("billing", "Private billing")]:
            cfg = {
                "label": label,
                "transport": "http",
                "endpoint": base + "/mcp",
                "accountOwner": "reviewer" if slug == "mail" else "local",
                "oauth": {
                    "issuer": base,
                    "metadataUrl": base + "/meta",
                    "resource": base + "/mcp",
                    "redirect": h.origin + "/api/oauth/callback",
                    "client": "fixture",
                    "scope": "read",
                },
            }
            assert h.admin(
                "/api/gateway/manage", {"action": "add", "slug": slug, "config": cfg}
            )["ok"]
        sk = h.root / "playbook"
        sk.mkdir()
        (sk / "SKILL.md").write_text(card + "Original instructions")
        (sk / "notes.txt").write_text("preserved attachment")
        initial = h.cli("skills", "push", sk, "--create")
        invite = h.workspace("invite", member="reviewer", profile="worker")["invite"]
        h.canaries.append(invite)
        remote(
            "remote",
            "add",
            "shared",
            h.origin,
            "--device",
            "desktop",
            "--ca-file",
            str(h.root / "tls.pem"),
            body=invite,
        )
    with (
        h.running(LINK_WEB_CONSOLE="1"),
        subprocess.Popen(
            [
                "node",
                str(repo / "tests/browser/console.mjs"),
                h.origin,
                base,
                str(folder),
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        ) as chrome,
        contextlib.closing(chrome.stdin),
    ):
        native.joinpath("service.json").write_bytes(
            (h.data / "service.json").read_bytes()
        )
        native.joinpath("gateway.token").write_text(h.owner)
        h.request(
            "/console/api",
            {"action": "home"},
            remote=True,
            headers={"Origin": h.origin},
            status=401,
            raw=True,
        )
        first = request()
        second = request()
        r = "reviewer"
        p = "publisher"
        session(r)
        web(r, "keyboard")
        h.rpc(
            tokens[r],
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "Codex", "version": "1.1"},
            },
        )
        h.rpc(tokens[r], "tools/list")
        web(r, "navigate", "Clients")
        web(r, "has", "Unknown client")
        web(r, "has", "Codex")
        web(r, "snapshot", "observed-390")
        web(r, "tap", "Setup guides")
        web(r, "tap", "Cursor")
        web(r, "has", "--client cursor")
        web(r, "tap", "Close")
        web(r, "navigate", "Connections")
        assert web(r, "forge", {"csrf": True, "action": "activity"}) == 403
        assert (
            web(
                r,
                "forge",
                {
                    "csrf": True,
                    "action": "refresh",
                    "address": "tools.mail.user.default",
                    "generation": -1,
                },
            )
            == 409
        )
        session("owner")
        web("owner", "resize", 1240)
        web("owner", "navigate", "Clients")
        web("owner", "has", "publisher")
        web("owner", "snapshot", "clients-1240")
        web("owner", "navigate", "Activity")
        web("owner", "has", "workspace.")
        web("owner", "absent", "credentialId")
        web("owner", "snapshot", "activity-1240")
        web("owner", "navigate", "Approvals")
        web("owner", "click", "Review request 1")
        web("owner", "click", "Allow once")
        web("owner", "private")
        assert not approved
        h.check(
            "workspace roster and audit screens respect live role and generation", True
        )
        web(r, "absent", "Private billing")
        web(r, "resize", 390)
        web(r, "snapshot", "light-390")
        geometry = web(r, "geometry")
        web(r, "tap", "Switch appearance")
        geometry += web(r, "geometry")
        receipt.with_suffix(".geometry.json").write_text(
            json.dumps(geometry, indent=2) + "\n"
        )
        h.check(
            "layout alignment, borders, keyboard focus, stable tabs and large text",
            len(geometry) == 30,
        )
        for width in [360, 390, 768, 1024, 1240]:
            web(r, "resize", width)
            web(r, "snapshot", f"home-{width}")
        web(r, "click", "Switch appearance")
        web(r, "snapshot", "light-1240")
        web(r, "click", "Switch appearance")
        for hotkey in ["Control+k", "Meta+k", "/"]:
            web(r, "key", hotkey)
            web(r, "dialog")
            web(r, "fill", ["Search", "team notes"])
            web(r, "has", "Team notes")
            web(r, "absent", "Private billing")
            if hotkey == "/":
                web(r, "snapshot", "search-1240")
            web(r, "key", "Escape")
        web(r, "resize", 390)
        web(r, "tap", "Find anything")
        web(r, "dialog")
        web(r, "fill", ["Search", "Inbox"])
        web(r, "snapshot", "search-390")
        web(r, "key", "Enter")
        web(r, "has", "Sign in again")
        web(r, "tap", "Back")
        web(r, "navigate", "Connections")
        web(r, "tap", "More")
        web(r, "snapshot", "more-390")
        web(r, "tap", "Paired devices")
        web(r, "has", "browser")
        web(r, "tap", "Back")
        web(r, "tap", "Activity")
        web(r, "tap", "Back")
        web(r, "tap", "Settings")
        web(r, "tap", "Show technical details")
        web(r, "tap", "Back")
        web(r, "tap", "Gateway & session")
        web(r, "has", "reviewer")
        web(r, "snapshot", "session-390")
        web(r, "tap", "Switch workspace")
        web(r, "fill", ["Workspace address", base])
        web(r, "tap", "Check address")
        web(r, "has", "HTTPS address")
        with (
            tempfile.TemporaryDirectory(prefix="second-console-") as tmp2,
            Hub(tmp2, binary) as other,
        ):
            other.origin = f"https://localhost:{other.public_port}"
            other.env["LINK_PUBLIC_URL"] = other.origin
            with other.running(
                LINK_WEB_CONSOLE="1", LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"
            ):
                code = other.admin("/v1/browser-login", {})["code"]
                h.canaries.append(code)
                other.canaries.append(code)
                web(r, "fill", ["Workspace address", other.origin])
                web(r, "tap", "Check address")
                web(r, "snapshot", "switch-390")
                web(r, "workspace", {"host": other.origin, "code": code})
                assert "personal" in str(other.cli("connections"))
                assert other.cli("skills", "show", "field-notes")["version"] == 1
                assert other.admin("/v1/tui")["servers"][0]["brand"] == "github"
                assert other.admin("/v1/tui")["library"]["seen"] == []
                h.check(
                    "unassigned personal service and skill saved and tested on a separate gateway",
                    True,
                )
        web(r, "tap", "Back")
        web(r, "click", "Check access")
        web(r, "has", "Access checked")
        web(r, "has", "reviewer")
        h.check(
            "workspace handoff opens an independent session and preserves the original",
            True,
        )
        web(r, "tap", "Back")
        web(r, "heading", "More")
        web(r, "tap", "Close")
        web(r, "navigate", "Connections")
        web(r, "has", "Inbox")
        web(r, "absent", "Private billing")
        web(r, "layout", "top")
        web(r, "snapshot", "connections-390")
        web(r, "fill", ["Filter connections and tools", "inbox"])
        web(r, "tap", "Inspect Inbox")
        web(r, "layout", "detail")
        web(r, "snapshot", "connection-detail-390")
        web(r, "browserBack")
        assert web(r, "text", "Filter connections and tools") == "inbox"
        web(r, "tap", "Inspect Inbox")
        web(r, "tap", "Back")
        web(r, "key", "Escape")
        assert web(r, "forge", {"action": "home"}) == 403
        web(r, "navigate", "Approvals")
        web(r, "has", "tools.notes.send")
        web(r, "snapshot", "mobile-requests")
        web(r, "tap", "Switch appearance")
        for width in [390, 1240]:
            web(r, "resize", width)
            web(r, "snapshot", f"queue-{width}")
        web(r, "resize", 390)
        web(r, "tap", "Switch appearance")
        web(r, "private")
        web(r, "tap", "Review request 1")
        web(r, "has", "Weekly update")
        for width in (390, 768, 1240):
            web(r, "resize", width)
            web(r, "snapshot", f"approval-{width}")
        web(r, "resize", 390)
        web(r, "tap", "Tool details")
        web(r, "has", "Allow for session")
        web(r, "tap", "Allow for session")
        web(r, "heading", "Allow for this session?")
        web(r, "tap", "Go back")
        web(r, "tap", "Tool details")
        web(r, "tap", "Cancel request")
        web(r, "heading", "Cancel this request?")
        web(r, "tap", "Go back")
        assert not approved
        web(r, "tap", "Allow once")
        web(r, "heading", "Allow this request once?")
        web(r, "snapshot", "confirm-390")
        web(r, "tap", "Go back")
        assert not approved
        web(r, "tap", "Allow once")
        web(r, "tap", "Confirm once")
        web(r, "heading", "Decision recorded")
        web("owner", "click", "Confirm once")
        web("owner", "has", "no longer available")
        assert len(approved) == 1
        web(r, "click", "View approvals")
        web(r, "tap", "Review request 1")
        web(r, "tap", "Decline")
        web(r, "tap", "Decline request")
        web(r, "heading", "Decision recorded")
        h.check(
            "one independent approval, one rejection",
            len(approved) == 1 and first != second,
        )
        web(r, "reload")
        web(r, "navigate", "Connections")
        web(r, "tap", "Inspect Inbox")
        web(r, "tap", "Sign in again")
        web(r, "has", "Continue to provider")
        web(r, "reload")
        web(r, "navigate", "Connections")
        web(r, "tap", "Inspect Inbox")
        web(r, "tap", "Cancel sign-in")
        web(r, "has", "Sign-in canceled")
        assert "access_token" not in login
        web(r, "tap", "Sign in again")
        web(r, "click", "Continue to provider")
        web(r, "has", "Connected")
        state = remote("--remote", "shared", "auth", "status", "mail", "--json")
        assert state["connections"][0]["state"] == "connected"
        web(r, "reload")
        web(r, "navigate", "Connections")
        web(r, "click", "Inspect Inbox")
        web(r, "click", "Manage sign-in")
        first_token = login["access_token"]
        web(r, "click", "Refresh token")
        web(r, "has", "Account refreshed")
        assert login["access_token"] != first_token
        web(r, "click", "Back")
        web(r, "click", "Refresh tools")
        web(r, "has", "Tools refreshed")
        web(r, "has", "Allowed")
        web(r, "tap", "Inspect read")
        web(r, "has", "tools.mail.user.default.read")
        web(r, "absent", "Change access")
        web(r, "tap", "Back")
        web(r, "tap", "Back")
        web(r, "resize", 1240)
        web(r, "snapshot", "connections-1240")
        web(r, "click", "Filter")
        web(r, "click", "Needs attention")
        web(r, "has", "All clear")
        web(r, "click", "Clear filters")
        web(r, "key", "1")
        web(r, "has", "Everything is up to date.")
        web(r, "snapshot", "resolved-1240")
        web(r, "resize", 390)
        web(r, "snapshot", "resolved-390")
        h.check("phone reauthorization seen by remote terminal", True)
        clients()
        session(p)
        web(p, "click", "Switch appearance")
        web(p, "resize", 1240)
        web(p, "navigate", "Connections")
        web(p, "click", "Add connection")
        web(p, "snapshot", "setup-1240")
        web(p, "resize", 390)
        web(p, "layout", "mobile-setup")
        web(p, "snapshot", "setup-390")
        web(p, "tap", "GitHub")
        web(p, "has", "https://api.githubcopilot.com/mcp/")
        web(p, "tap", "Back")
        web(p, "resize", 1240)
        web(p, "click", "Custom server")
        web(p, "fill", ["Short name", "reports"])
        web(p, "fill", ["MCP URL", base + "/public"])
        web(p, "click", "Continue")
        web(p, "has", "Read-only test")
        web(p, "click", "Test connection")
        web(p, "has", "Tool catalog")
        assert "reports" not in str(h.cli("connections"))
        web(p, "snapshot", "setup-test")
        public_description = "Changed before submission"
        web(p, "click", "Submit for review")
        web(p, "has", "This item changed")
        assert "reports" not in str(h.cli("connections"))
        web(p, "click", "Go back")
        web(p, "click", "Continue")
        web(p, "click", "Test connection")
        web(p, "click", "Submit for review")
        web(p, "has", "Awaiting independent review")
        assert "reports" not in str(h.cli("connections"))

        def approve_change():
            web(r, "reload")
            web(r, "navigate", "Approvals")
            web(r, "click", "Review request 1")
            web(r, "click", "Apply this change")
            web(r, "click", "Confirm change")
            web(r, "heading", "Change applied")

        approve_change()
        assert "reports" in str(h.cli("connections"))
        assert (
            next(
                s
                for s in h.admin("/v1/tui")["servers"]
                if s["integration"] == "reports"
            )["addedBy"]
            == "publisher"
        )
        h.check("URL change went through normal review and preserved attribution", True)
        session("reader")
        web("reader", "absent", "Inbox")
        web("reader", "absent", "Add connection")
        web("reader", "navigate", "Skills")
        web("reader", "click", "Open playbook")
        web("reader", "absent", "Edit instructions")
        web("reader", "absent", "Request retirement")
        assert (
            web(
                "reader",
                "forge",
                {
                    "csrf": True,
                    "action": "edit",
                    "name": "playbook",
                    "text": "stale",
                    "expected": "bad",
                },
            )
            == 403
        )
        web("reader", "snapshot", "reader-dark")
        web(p, "navigate", "Skills")
        web(p, "click", "Open playbook")
        web(p, "click", "Edit instructions")
        draft = card + "Never discard my changes.\n" + danger
        web(p, "fill", ["Skill instructions", draft])
        web(p, "resize", 360)
        web(p, "snapshot", "narrow-edit")
        web(p, "browserBack")
        web(p, "click", "Edit instructions")
        assert web(p, "text", "Skill instructions") == draft
        web(p, "resize", 1200)
        web(p, "click", "Review changes")
        web(p, "offline", True)
        web(p, "click", "Submit for review")
        web(p, "has", "Check your connection")
        web(p, "offline", False)
        web(p, "click", "Go back")
        assert web(p, "text", "Skill instructions") == draft
        (sk / "SKILL.md").write_text(card + "Concurrent edit")
        h.cli("skills", "push", sk, "--if-match", initial["etag"])
        web(p, "click", "Review changes")
        web(p, "click", "Submit for review")
        web(p, "has", "Version changed")
        web(p, "has", "Concurrent edit")
        assert web(p, "text", "Skill instructions") == draft
        web(p, "private")
        web(p, "snapshot", "desktop-conflict")
        web(p, "click", "Use latest version")
        web(p, "fill", ["Skill instructions", card + "Reviewed final\n" + danger])
        web(p, "click", "Review changes")
        web(p, "click", "Submit for review")
        web(p, "has", "Awaiting independent review")
        approve_change()
        final = h.cli("skills", "show", "playbook")
        assert final["version"] == 3 and any(
            i["path"] == "notes.txt" for i in final["files"]
        )
        current = next(i for i in final["files"] if i["path"] == "SKILL.md")
        attached = next(i for i in final["files"] if i["path"] == "notes.txt")
        assert "Reviewed final" in base64.b64decode(current["data"]).decode()
        assert base64.b64decode(attached["data"]) == b"preserved attachment"
        h.check("concurrent edit, offline draft and preserved attachment", True)
        web(p, "reload")
        web(p, "navigate", "Skills")
        web(p, "click", "Open playbook")
        web(p, "has", "Compare versions")
        web(p, "has", "Concurrent edit")
        web(p, "has", "Reference files unchanged")
        for width in [1240, 1024, 768, 390, 360]:
            web(p, "resize", width)
            web(p, "snapshot", f"skills-{width}")
        web(p, "resize", 1240)
        web(p, "snapshot", "desktop-comparison")
        owner = "owner"
        web(owner, "reload")
        web(owner, "click", "Your profile")
        web(owner, "click", "Team administration")
        web(owner, "click", "New team")
        web(owner, "fill", ["Team name", "sales"])
        web(owner, "click", "Review changes")
        h.cli("workspace", "group", "support")
        web(owner, "click", "Save changes")
        web(owner, "has", "This item changed")
        web(owner, "click", "Reload")
        web(owner, "has", "support")
        web(owner, "click", "New team")
        web(owner, "fill", ["Team name", "sales"])
        web(owner, "click", "Review changes")
        web(owner, "click", "Save changes")
        web(owner, "has", "Changes saved")
        assert "sales" in h.workspace("list")["groups"]
        web(owner, "navigate", "People")
        web(owner, "click", "Add person")
        web(owner, "fill", ["Member name", "remy"])
        web(owner, "click", "Review changes")
        web(owner, "click", "Save changes")
        web(owner, "click", "Open remy")
        web(owner, "click", "Join sales")
        web(owner, "click", "Save changes")
        web(owner, "navigate", "Teams")
        web(owner, "click", "Open team sales")
        web(owner, "click", "Permissions · reports")
        web(owner, "select", ["read", "ask"])
        web(owner, "click", "Review changes")
        web(owner, "snapshot", "admin-permissions")
        web(owner, "click", "Save changes")
        web(owner, "click", "Open team sales")
        web(owner, "click", "Share with playbook")
        web(owner, "click", "Save changes")
        web(owner, "navigate", "People")
        web(owner, "click", "Open remy")
        web(owner, "click", "Preview access")
        web(owner, "has", "playbook")
        web(owner, "has", "reports")
        web(owner, "snapshot", "admin-effective")
        web(owner, "click", "Back")
        web(owner, "click", "Invite")
        web(owner, "select", ["Profile", "worker"])
        web(owner, "click", "Create invitation")
        web(owner, "invite-session")
        web("invited", "absent", "Team administration")
        web("invited", "navigate", "Skills")
        web("invited", "click", "Open playbook")
        web("invited", "has", "Reviewed final")
        web("invited", "absent", "Edit instructions")
        web("invited", "snapshot", "invited-390")
        invite_device = next(
            d for d in h.workspace("list")["devices"] if d["subject"] == "remy"
        )
        assert invite_device["expiresAt"] <= int(time.time()) + 900
        h.cli("workspace", "rotate", invite_device["id"], fail=True)
        web(owner, "navigate", "People")
        web(owner, "click", "Open remy")
        web(owner, "click", "Leave sales")
        web(owner, "has", "Loses skills")
        web(owner, "snapshot", "admin-impact")
        web(owner, "click", "Save changes")
        web(owner, "has", "Changes saved")
        roster = h.workspace("list")
        assert (
            next(m for m in roster["members"] if m["subject"] == "remy")["groups"] == []
        )
        assert web("invited", "forge", {"csrf": True, "action": "home"}) == 401
        h.check(
            "one-time browser invitation follows its profile and expires on membership loss",
            True,
        )
        web(owner, "click", "Exit admin")
        web(owner, "has", "Connections")
        h.check(
            "real owner roster, group permissions, shared skill and removal preview",
            True,
        )
        web(p, "click", "Request retirement")
        web(p, "click", "Submit retirement")
        web(p, "has", "Awaiting independent review")
        approve_change()
        assert h.cli("skills", "history", "playbook")["versions"][0]["deleted"]
        web(p, "reload")
        web(p, "navigate", "Skills")
        web(p, "click", "Import a copy")
        web(p, "fill", ["Short name", "field-notes"])
        web(p, "paste-instructions")
        web(p, "select", ["Share with", "editors"])
        web(p, "click", "Review copy")
        web(p, "snapshot", "team-copy")
        web(p, "has", "Résumé du projet 🌐")
        web(p, "click", "Submit for review")
        web(p, "has", "Awaiting independent review")
        web(r, "reload")
        web(r, "navigate", "Approvals")
        web(r, "absent", "field-notes")
        web(owner, "reload")
        web(owner, "navigate", "Approvals")
        web(owner, "click", "Review request 1")
        web(owner, "has", "Grant access to editors")
        web(owner, "snapshot", "team-copy-approval")
        web(owner, "click", "Apply this change")
        web(owner, "click", "Confirm change")
        web(owner, "heading", "Change applied")
        assert h.cli("skills", "show", "field-notes")["version"] == 1
        h.check(
            "browser transfers only deliberately pasted instructions and requires owner review",
            True,
        )
        assert web(p, "forge", {"csrf": True, "action": "home"}) == 401
        session(p)
        web(p, "reload")
        h.cli("workspace", "revoke", devices["publisher"])
        assert web(p, "forge", {"csrf": True, "action": "home"}) == 401
        web(p, "key", "1")
        web(p, "heading", "Session ended")
        web("reader", "tap", "Back")
        web("reader", "tap", "More")
        web("reader", "tap", "Sign out")
        web("reader", "click", "Confirm sign out")
        web("reader", "heading", "Signed out")
        web(r, "expired")
        h.check("retirement, revocation, timed expiry and sign-out", True)
        web("owner", "validate")
        h.check("touch, keyboard, both themes and five viewport sizes", True)
        h.check(
            "competing reviewer, canceled sign-in, changed catalog and storage isolation",
            len(approved) == 1,
        )
    issuer.shutdown()
    h.evidence["accessibility"] = views
    h.clean(json.dumps(h.evidence))
    h.save(receipt)
