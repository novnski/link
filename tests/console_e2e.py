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
APP = """
import {defineApp,router,query,mutation,object} from "apps";
export default defineApp({}, {tools:router({
 read:query({input:object({})},async()=>"active"),
 send:mutation({input:object({}),approval:"Send the weekly digest?"},async c=>(await c.fetch("BASE/sent",{method:"POST"})).status)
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
                        "description": "Read the inbox",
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
            "arguments": {"calls": {"path": "tools.notes.send", "input": {}}},
        },
        endpoint="/mcp?elicitation_mode=browser",
    )["result"]["structuredContent"]
    h.canaries.append(res["approvalUrl"])
    return urlsplit(res["approvalUrl"]).path


def session(who):
    auth = h.request("/v1/browser-login", {}, token=tokens[who], remote=True)["code"]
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
                tmux("send-keys", "-t", "gateway", "2", "Enter")
                for _ in range(80):
                    out = tmux("capture-pane", "-p")
                    if (
                        ("shared / worker" in out if not local else "LINK" in out)
                        and "Connections" in out
                        and ("notes" in out.lower() or "mail" in out.lower())
                    ):
                        break
                    time.sleep(0.1)
                assert "notes" in out.lower() or "mail" in out.lower()
                if not local:
                    assert (
                        "shared / worker" in out
                        and "Private billing" not in out
                        and "p access" not in out
                        and "Inbox" in out
                    )
                h.clean(out)
                views["local-terminal" if local else "remote-terminal"] = re.sub(
                    r"[a-f0-9]{16,}", "<id>", out
                )[:2400]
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
        web(r, "has", "Inbox")
        web(r, "absent", "Private billing")
        web(r, "snapshot", "mobile-connections")
        assert web(r, "forge", {"action": "home"}) == 403
        web(r, "link", "Requests")
        web(r, "has", "tools.notes.send")
        web(r, "snapshot", "mobile-requests")
        web(r, "link", "Review request 1")
        web(r, "click", "Approve once")
        web(r, "heading", "Decision recorded")
        web(r, "reload")
        web(r, "link", "Requests")
        web(r, "link", "Review request 1")
        web(r, "click", "Decline")
        web(r, "heading", "Decision recorded")
        h.check(
            "one independent approval, one rejection",
            len(approved) == 1 and first != second,
        )
        web(r, "reload")
        web(r, "click", "Inspect Inbox")
        web(r, "click", "Sign in again")
        web(r, "click", "Continue to provider")
        web(r, "has", "Connected")
        state = remote("--remote", "shared", "auth", "status", "mail", "--json")
        assert state["connections"][0]["state"] == "connected"
        web(r, "reload")
        web(r, "click", "Inspect Inbox")
        web(r, "click", "Refresh token")
        web(r, "has", "Account refreshed")
        web(r, "click", "Refresh tools")
        web(r, "has", "Tools refreshed")
        web(r, "has", "Always run")
        h.check("phone reauthorization seen by remote terminal", True)
        clients()
        session(p)
        web(p, "click", "Add connection")
        web(p, "fill", ["Short name", "reports"])
        web(p, "fill", ["MCP URL", base + "/public"])
        web(p, "click", "Submit for review")
        web(p, "has", "Awaiting independent review")
        web(r, "reload")
        web(r, "link", "Requests")
        web(r, "link", "Review request 1")
        web(r, "click", "Apply this change")
        web(r, "heading", "Change applied")
        assert "reports" in str(h.cli("connections"))
        h.check("URL change went through normal review", True)
        session("reader")
        web("reader", "absent", "Inbox")
        web("reader", "link", "Skills")
        web("reader", "click", "Open playbook")
        web("reader", "absent", "Submit for review")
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
        web(p, "link", "Skills")
        web(p, "click", "Open playbook")
        draft = card + "Never discard my changes.\n" + danger
        web(p, "fill", ["Skill instructions", draft])
        web(p, "resize", 360)
        web(p, "snapshot", "narrow-edit")
        web(p, "resize", 1200)
        web(p, "offline", True)
        web(p, "click", "Submit for review")
        web(p, "has", "Check your connection")
        web(p, "offline", False)
        assert web(p, "text", "Skill instructions") == draft
        (sk / "SKILL.md").write_text(card + "Concurrent edit")
        h.cli("skills", "push", sk, "--if-match", initial["etag"])
        web(p, "click", "Submit for review")
        web(p, "has", "Version changed")
        web(p, "has", "Concurrent edit")
        assert web(p, "text", "Skill instructions") == draft
        web(p, "snapshot", "desktop-conflict")
        web(p, "click", "Use latest version")
        web(p, "fill", ["Skill instructions", card + "Reviewed final\n" + danger])
        web(p, "click", "Submit for review")
        web(p, "has", "Awaiting independent review")
        web(r, "reload")
        web(r, "link", "Requests")
        web(r, "link", "Review request 1")
        web(r, "click", "Apply this change")
        web(r, "heading", "Change applied")
        final = h.cli("skills", "show", "playbook")
        assert final["version"] == 3 and any(
            i["path"] == "notes.txt" for i in final["files"]
        )
        current = next(i for i in final["files"] if i["path"] == "SKILL.md")
        assert "Reviewed final" in base64.b64decode(current["data"]).decode()
        h.check("concurrent edit, offline draft and preserved attachment", True)
        web(p, "reload")
        web(p, "link", "Skills")
        web(p, "click", "Open playbook")
        web(p, "click", "Compare versions")
        web(p, "has", "Concurrent edit")
        web(p, "snapshot", "desktop-comparison")
        web(p, "click", "Retire skill")
        web(p, "click", "Request retirement")
        web(p, "has", "Awaiting independent review")
        web(r, "reload")
        web(r, "link", "Requests")
        web(r, "link", "Review request 1")
        web(r, "click", "Apply this change")
        web(r, "heading", "Change applied")
        assert h.cli("skills", "history", "playbook")["versions"][0]["deleted"]
        web(p, "reload")
        h.cli("workspace", "revoke", devices["publisher"])
        assert web(p, "forge", {"csrf": True, "action": "home"}) == 401
        web("reader", "click", "Sign out")
        web("reader", "heading", "Signed out")
        h.check("retirement, revocation, and sign-out", True)
    issuer.shutdown()
    h.evidence["accessibility"] = views
    h.clean(json.dumps(h.evidence))
    h.save(receipt)
