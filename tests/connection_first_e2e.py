"""Real MCP requests with no agent installation, then scoped client and team journeys.

Failure cases: discovery invoking a tool, saving a config implicitly, treating an
installer handshake as activity, trusting clientInfo as a grant, leaking another
device's history, dirtying a catalog during a test, exposing private URLs, stale
policy writes, bypassing an approval or keeping access after membership removal.
"""

import http.server
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from urllib.parse import urlencode

from shared_fixture import Hub

os.umask(0o077)
binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
receipt.parent.mkdir(parents=True, exist_ok=True)
modern = "2026-07-28"
prefix = "io.modelcontextprotocol/"
methods = []
version = "v1"


def packet(method, ident=1, **opts):
    return {"jsonrpc": "2.0", "id": ident, "method": method, "params": opts}


def legacy(name):
    return packet(
        "initialize",
        protocolVersion="2025-11-25",
        capabilities={},
        clientInfo={"name": name, "version": "2.6"},
    )


def latest(name=None):
    meta = {prefix + "protocolVersion": modern, prefix + "clientCapabilities": {}}
    if name is not None:
        meta[prefix + "clientInfo"] = {"name": name, "version": "0.3.1"}
    return packet("tools/list", 3, _meta=meta)


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        m = req["method"]
        methods.append(m)
        if m == "notifications/initialized":
            self.send_response(202)
            self.end_headers()
            return
        data = {
            "server/discover": {
                "supportedVersions": [modern],
                "capabilities": {"tools": {}},
            },
            "initialize": {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": n,
                        "description": n + " " + version,
                        "inputSchema": {
                            "type": "object",
                            "properties": {"region": {"type": "string"}},
                        }
                        if version == "schema"
                        else {"type": "object"},
                        "annotations": {"readOnlyHint": version != "mutation"},
                    }
                    for n in ["find", "publish", "erase"]
                ]
            },
            "tools/call": {"content": [{"type": "text", "text": "readback"}]},
        }.get(m, {})
        if version == "offline" and m == "tools/list":
            self.send_error(503)
            return
        raw = json.dumps(
            {"jsonrpc": "2.0", "id": req.get("id"), "result": data}
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


def invoke(argv, packets, env):
    result = subprocess.run(
        [binary, *argv],
        input="".join(json.dumps(q) + "\n" for q in packets),
        text=True,
        capture_output=True,
        check=False,
        cwd=h.root,
        env=env,
        timeout=20,
    )
    h.clean(result.stdout + result.stderr)
    assert result.returncode == 0
    return [json.loads(line) for line in result.stdout.splitlines() if line.strip()]


def local(action, **params):
    return h.admin("/v1/library", {"action": action, **params})


def snap():
    return h.admin("/v1/tui")


def seen():
    return snap()["library"]["seen"]


def desktop(op, body=None, remote="local", folder=None, rejected=False):
    settings = {
        k: v for k, v in h.env.items() if not k.startswith(("LINK_", "EXECUTOR_"))
    }
    settings.update(LINK_KEY_STORAGE="file", CODEX_HOME=str(h.root / ".codex"))
    res = invoke(
        [
            "--data-dir",
            folder or h.root / "ui",
            "--remote",
            remote,
            "desktop",
            "--request",
        ],
        [{"operation": op, "body": body or {}}],
        settings,
    )
    assert len(res) == 1 and res[0]["ok"] != rejected, op
    if rejected:
        return None
    return res[0]["data"]


def share_journey(ui):
    """Two separate gateways. No source lookup by the public service.

    Reject a changed source, repointed pairing, unrelated group, ambient
    permissions, a second click and broad grants added during review.
    """
    root = h.root / "other"
    root.mkdir()
    draft = h.root / "copy-guide"
    draft.mkdir()
    (draft / "references").mkdir()
    (draft / "references" / "private.txt").write_text("private-reference")
    instructions = "---\nname: copy-guide\ndescription: Private notes\n---\n# Check release · 東京\n"
    (draft / "SKILL.md").write_text(instructions)
    h.cli("skills", "import", draft)
    head = h.cli("skills", "show", "copy-guide")
    assert len(head["files"]) == 2
    with Hub(root, binary) as team, team.running(LINK_WEB_CONSOLE="1"):
        workspace = team.cli("workspace", "init")["workspace"]
        team.cli(
            "profiles", "create", "worker", "--allow-skill", "standalone/copy-guide"
        )
        team.cli("workspace", "group", "writing")
        for person in ["alex", "sage", "outsider"]:
            team.cli("workspace", "add", person)
            if person != "outsider":
                team.cli("workspace", "join", person, "--group", "writing")
        code = team.workspace("invite", member="alex", profile="worker")["invite"]
        h.canaries.append(code)
        h.cli(
            "--data-dir",
            ui,
            "remote",
            "add",
            "studio",
            team.origin,
            "--device",
            "local",
            "--ca-file",
            root / "tls.pem",
            stdin=code,
        )
        link = {"remote": "studio"}
        desktop("share-target", link, rejected=True)
        team.cli(
            "policy", "set", "member:alex", "admin", "publish", "--effect", "allow"
        )
        target = desktop("share-target", link)
        assert target["workspace"] == workspace and target["groups"] == ["writing"]
        params = {
            **link,
            "key": "standalone/copy-guide",
            "team": "writing",
            "workspace": workspace,
            "revision": head["revision"],
            "pairing": target["pairing"],
        }
        for key in ("revision", "team", "workspace", "key", "pairing"):
            desktop("share", {**params, key: "changed"}, rejected=True)
        desktop("share", params, remote="studio", rejected=True)
        owner_code = team.admin("/v1/browser-login", {})["code"]
        hdr, _ = team.request(
            "/session",
            urlencode({"code": owner_code}).encode(),
            remote=True,
            raw=True,
            headers={"Origin": team.origin},
        )
        headers = {"Cookie": hdr["Set-Cookie"].split(";")[0], "Origin": team.origin}
        _, html = team.request("/console", remote=True, raw=True, headers=headers)
        headers["x-link-console"] = re.search(
            rb'name="link-csrf" content="([^"]+)"', html
        )[1].decode()

        def requests():
            return team.request(
                "/console/api", {"action": "home"}, remote=True, headers=headers
            )["requests"]

        assert not requests()

        def send():
            assert desktop("share", params)["pending"]
            items = requests()
            assert len(items) == 1
            path = items[0]["path"]
            preview = team.request(path, remote=True, headers=headers)
            assert preview["preview"]["teamCopy"] == "writing"
            assert list(preview["preview"]["files"]) == ["SKILL.md"]
            assert preview["preview"]["files"]["SKILL.md"]["reviewText"] == instructions
            assert "private-reference" not in str(preview)
            return path, urlencode(
                {"action": "approve", "csrf": preview["csrf"]}
            ).encode()

        path, form = send()
        h.check(
            "paired copy requires a current source, team, publisher and pinned destination",
            True,
        )
        team.cli(
            "policy",
            "set",
            "member:outsider",
            "source",
            "standalone",
            "--effect",
            "allow",
        )
        team.request(
            path, form, remote=True, headers=headers, status=(400, 409), raw=True
        )
        assert not team.admin("/v1/library", {"action": "admin"})["skills"]
        desktop("share", params, rejected=True)
        team.cli("policy", "remove", "member:outsider", "source", "standalone")
        path, form = send()
        team.request(path, form, remote=True, headers=headers)
        team.request(path, form, remote=True, headers=headers, status=410, raw=True)
        assert not requests()
        assert head == h.cli("skills", "show", "copy-guide")
        published = team.cli("skills", "show", "copy-guide")
        assert [item["path"] for item in published["files"]] == ["SKILL.md"]
        desktop("share", params, rejected=True)
        for subject in ["sage", "outsider"]:
            secret = team.enroll(subject, "laptop", profile="worker")["token"]
            read = team.rpc(secret, "tools/call", {"name": "skills", "arguments": {}})
            assert ("copy-guide" in str(read)) == (subject == "sage")
        h.check(
            "owner review publishes only instructions atomically for the selected team",
            True,
        )
        h.check(
            "broader access during review, repeat approval and overwrite are rejected",
            True,
        )


with (
    tempfile.TemporaryDirectory(prefix="mlink-first-") as tmp,
    Hub(tmp, binary) as h,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider,
):
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    endpoint = f"http://127.0.0.1:{provider.server_port}/private-endpoint"
    h.env.update(
        LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1", CODEX_HOME=str(h.root / ".codex")
    )
    with h.running(LINK_WEB_CONSOLE="1"):
        native = h.root / "ui"
        native.mkdir()
        native.joinpath("service.json").write_bytes(
            (h.data / "service.json").read_bytes()
        )
        native.joinpath("gateway.token").write_text(h.owner)
        assert not seen() and not snap()["library"]["admin"]
        setup = {"slug": "project", "endpoint": endpoint}
        preview = desktop("discover", setup)
        assert "tools/list" in methods and "tools/call" not in methods
        result = desktop("save", {**setup, "preview": preview})
        addr = "tools.project.user.default"
        assert result["address"] == addr
        assert not (h.root / ".codex/config.toml").exists() and not seen()
        assert not any(x["active"] for x in desktop("home")["agents"])
        h.check("discovery and save require no client and write no client config", True)
        data = snap()["servers"][0]
        assert data["brand"] == "generic" and "private-endpoint" not in str(data)
        assert data["addedBy"] == "local" and data["providerAccount"] is None
        assert data["toolCount"] == 3
        start = methods.count("tools/list")
        checked = desktop("library", {"action": "probe", "address": addr})
        assert checked["toolCount"] == 3 and methods.count("tools/list") > start
        assert not seen() and "tools/call" not in methods
        before = h.cli("connections")
        version = "offline"
        h.admin(
            "/v1/library", {"action": "probe", "address": addr}, status=400, raw=True
        )
        for version in ("different description", "schema", "mutation"):
            h.admin(
                "/v1/library",
                {"action": "probe", "address": addr},
                status=400,
                raw=True,
            )
            assert before == h.cli("connections")
        version = "v1"
        assert before == h.cli("connections")
        assert local("probe", address=addr)["toolCount"] == 3
        h.check("read-only live discovery, failure and recovery without dispatch", True)
        assert (
            local("recognize", url="https://WWW.GITHUB.COM./octocat")["brand"]
            == "github"
        )
        assert (
            local("recognize", url="https://github.com.example.invalid/mcp")["brand"]
            == "generic"
        )
        assert (
            local("recognize", url="https://github.com:8443/mcp")["brand"] == "generic"
        )
        assert (
            local("recognize", url="https://docs.google.com/spreadsheets/d/abc")[
                "brand"
            ]
            == "googlesheets"
        )
        expected = {"icon": data.get("icon"), "generation": data["generation"]}
        local("icon", address=addr, icon="github", expected=expected)
        h.admin(
            "/v1/library",
            {"action": "icon", "address": addr, "icon": "slack", "expected": expected},
            status=409,
            raw=True,
        )
        assert snap()["servers"][0]["brand"] == "github"
        h.check("stale icon choice cannot override a newer edit", True)
        local("icon", address=addr, icon="auto")
        assert snap()["servers"][0]["brand"] == "generic"
        h.check("offline recognition and override protect private endpoints", True)
        skill = desktop(
            "library",
            {
                "action": "write-skill",
                "name": "brief",
                "description": "Briefing",
                "text": "Summarize the project.",
            },
        )
        assert (
            skill["version"] == 1 and h.cli("skills", "show", "brief")["version"] == 1
        )
        assert not seen()
        h.check("standalone skill available without client assignment", True)
        assert desktop("home")["library"]["manual"]["args"][-3:] == [
            "--remote",
            "local",
            "mcp",
        ]
        messages = [
            legacy("Author Tool"),
            packet("tools/list", 2),
            latest("Codex"),
            latest(),
        ]
        replies = invoke(["--remote", "local", "mcp"], messages, h.env)
        assert len(replies) == 4
        shapes = [[t["name"] for t in r["result"]["tools"]] for r in replies[1:]]
        assert all(a == shapes[0] for a in shapes)
        entries = seen()
        assert (
            entries[0]["name"] == "Unknown client"
            and entries[0]["transport"] == "stdio"
        )
        assert entries[1]["name"] == "Codex" and entries[1]["brand"] == "codex"
        assert entries[2]["name"] == "Author Tool" and entries[2]["version"] == "2.6"
        h.check(
            "manual stdio legacy, named and unnamed modern clients have identical access",
            True,
        )
        headers, _ = h.admin("/mcp", legacy("Claude Code"), raw=True)
        h.admin(
            "/mcp",
            packet("tools/list"),
            headers={"Mcp-Session-Id": headers["mcp-session-id"]},
        )
        assert seen()[0]["brand"] == "claudecode" and seen()[0]["transport"] == "http"
        h.admin(
            "/mcp",
            latest(),
            headers={"Mcp-Method": "tools/list", "MCP-Protocol-Version": modern},
        )
        assert seen()[0]["name"] == "Unknown client"
        h.clean(json.dumps(seen()))
        h.check(
            "HTTP metadata follows the authenticated session or current request", True
        )
        rows = len(seen())
        ui_env = {
            k: v for k, v in h.env.items() if not k.startswith(("LINK_", "EXECUTOR_"))
        }
        ui_env.update(LINK_DATA_DIR=str(native), LINK_KEY_STORAGE="file")
        h.cli(
            "connect",
            "--remote",
            "local",
            "--client",
            "codex",
            "--on-demand",
            env=ui_env,
        )
        assert len(seen()) == rows
        assert any(x["active"] for x in desktop("home")["agents"])
        h.check("installer probes are excluded from observed activity", True)
        owner_code = h.admin("/v1/browser-login", {})["code"]
        headers, _ = h.request(
            "/session",
            urlencode({"code": owner_code}).encode(),
            remote=True,
            raw=True,
            headers={"Origin": h.origin},
        )
        cookie = headers["Set-Cookie"].split(";")[0]
        _, body = h.request(
            "/console", remote=True, raw=True, headers={"Cookie": cookie}
        )
        csrf = re.search(rb'name="link-csrf" content="([^"]+)"', body)[1].decode()
        h.canaries += [owner_code, cookie, csrf]

        def console(action, **data):
            return h.request(
                "/console/api",
                {"action": action, **data},
                remote=True,
                headers={"Origin": h.origin, "Cookie": cookie, "x-link-console": csrf},
            )

        current = console("home")
        assert not current["library"]["shared"] and not current["library"]["admin"]
        assert "private-endpoint" not in str(current)
        item = console("discover", slug="research", url=endpoint)
        added = console(
            "add", slug="research", url=endpoint, reviewed=item["reviewDigest"]
        )
        assert added["address"] == "tools.research.user.default"
        assert (
            console("library", input={"action": "probe", "address": added["address"]})[
                "toolCount"
            ]
            == 3
        )
        note = console(
            "library",
            input={
                "action": "write-skill",
                "name": "notes",
                "text": "Before",
                "description": "My notes",
            },
        )
        old = console("skill", name="notes")
        edited = console(
            "edit",
            name="notes",
            text=old["text"].replace("Before", "After"),
            expected=old["etag"],
        )
        assert (
            edited["version"] == 2 and "After" in console("skill", name="notes")["text"]
        )
        assert console("retire", name="notes", expected=edited["etag"])["deleted"]
        h.check(
            "opt-in HTTPS personal console works without a workspace or client installer",
            True,
        )
        share_journey(native)
        h.cli("workspace", "init")
        h.cli(
            "profiles",
            "create",
            "worker",
            "--allow",
            "project",
            "--allow-skill",
            "standalone/brief",
        )

        def preview(**change):
            return local("team", **change)

        def apply(**change):
            before = preview(**change)
            assert before["confirm"] and "preview" in before
            return local("team", confirm=before["confirm"], **change)

        for team in ("writing", "design"):
            apply(change="group", group=team)
        for member in ("alex", "riley"):
            apply(change="person", member=member)
            apply(change="join", member=member, group="writing")
        apply(change="join", member="alex", group="design")

        def rules(group, modes):
            return {
                "change": "rules",
                "group": group,
                "address": addr,
                "tools": {
                    addr + "." + n: m
                    for n, m in zip(("find", "publish", "erase"), modes, strict=True)
                },
            }

        write = rules("writing", ("allow", "ask", "deny"))
        design = rules("design", ("allow", "allow", "allow"))
        stale = preview(**write)
        apply(**design)
        assert h.admin(
            "/v1/library",
            {"action": "team", "confirm": stale["confirm"], **write},
            status=409,
            raw=True,
        )
        apply(**write)
        apply(change="skill", name="brief", group="writing", grant=True)
        people = local("admin")
        assert set(people["groups"]) == {"design", "writing"}
        h.check(
            "operator changes have a real preview and stale confirmation is refused",
            True,
        )
        peer = h.enroll("alex", "laptop")["token"]
        other = h.enroll("riley", "laptop")["token"]

        def read(token):
            return h.request("/client/v1/tui", token=token, remote=True)

        assert not read(peer)["library"]["seen"]
        assert h.request(
            "/client/v1/library",
            {"action": "admin", "role": "owner"},
            remote=True,
            token=peer,
            status=403,
            raw=True,
        )
        h.rpc(
            peer,
            "initialize",
            {
                "clientInfo": {"name": "Owner", "version": "1.2"},
                "protocolVersion": "2025-11-25",
                "capabilities": {},
            },
        )
        assert read(peer)["library"]["seen"][0]["subject"] == "alex"
        assert not read(other)["library"]["seen"]
        assert not any(item["name"] == "Owner" for item in seen())
        tools = read(peer)["servers"][0]["tools"]
        assert {t["name"]: t["policy"] for t in tools} == {
            "find": "approve",
            "publish": "ask",
        }

        def call(user, tool):
            return h.rpc(
                user,
                "tools/call",
                {
                    "name": "call",
                    "arguments": {"calls": {"path": addr + "." + tool, "input": {}}},
                },
            )

        prior = methods.count("tools/call")
        for version in ("schema", "mutation"):
            assert "readback" not in str(call(peer, "find"))
            assert methods.count("tools/call") == prior
        version = "v1"
        h.check(
            "changed definitions cannot pass discovery or dispatch with stale member access",
            True,
        )
        call(peer, "erase")
        assert methods.count("tools/call") == prior
        pending = call(peer, "publish")["result"]["structuredContent"]
        assert (
            pending["status"] == "approval-required"
            and methods.count("tools/call") == prior
        )
        assert (
            "readback" in str(call(peer, "find"))
            and methods.count("tools/call") == prior + 1
        )
        h.check("denial and mandatory approval override overlapping team allows", True)
        remove = {"change": "leave", "member": "alex", "group": "writing"}
        impact = preview(**remove)["impact"]
        assert (
            "brief" in impact["lostSkills"] and "project" in impact["retainedServices"]
        )
        apply(**remove)
        assert not read(peer)["pending"]
        assert "readback" in str(call(peer, "publish"))
        assert "brief" not in str(
            h.rpc(peer, "tools/call", {"name": "skills", "arguments": {}})
        )
        assert "brief" in str(
            h.rpc(other, "tools/call", {"name": "skills", "arguments": {}})
        )
        last = preview(change="leave", member="alex", group="design")
        assert "project" in last["impact"]["lostServices"]
        apply(change="leave", member="alex", group="design")
        assert not read(peer)["servers"]
        assert "readback" not in str(call(peer, "find"))
        h.check(
            "removing a member shows retained access and invalidates pending work", True
        )
        h.check("client identity, private history and grants are kept separate", True)
    standalone = ["--standalone", "mcp"]
    separate = Path(tmp) / "direct"
    direct = ["--data-dir", separate, *standalone]
    answers = invoke(direct, messages, h.env)
    assert len(answers) == 4
    assert all(
        [tool["name"] for tool in a["result"]["tools"]] == shapes[0]
        for a in answers[1:]
    )
    with h.running(LINK_DATA_DIR=str(separate)):
        assert [item["name"] for item in seen()][:3] == [
            "Unknown client",
            "Codex",
            "Author Tool",
        ]
    h.check(
        "standalone stdio persists client observations without configuring an installer",
        True,
    )
    provider.shutdown()
    h.save(receipt)
