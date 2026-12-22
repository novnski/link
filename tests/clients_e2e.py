"""#88. Disposable client profiles and optional real client protocol probes.

Failure cases include second-file failure, stale or malformed configuration,
unmanaged entries, workspace shadowing, mixed profile and transport, overwritten
local skills, duplicate global copies, leaked secrets and changed defaults.
"""

import fcntl
import json
import os
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

import tomllib
from shared_fixture import Hub, Proxy

BIN = Path(sys.argv[1]).resolve()
os.umask(0o077)
traffic = Counter()
ALL = "codex,claude-code,claude-desktop,cursor,vscode,zed,windsurf,antigravity,gemini,opencode"


class Observer(Proxy):
    def observe(self, body):
        if self.path.startswith("/mcp") and body:
            msg = json.loads(body)
            if isinstance(msg, dict):
                traffic[msg.get("method", "other")] += 1
                if (
                    msg.get("method") == "initialize"
                    and traffic.get("fail-postcheck") == traffic["initialize"]
                ):
                    if traffic["replace-last"]:
                        # A concurrent edit makes this config unreadable during rollback.
                        paths["opencode"].unlink()
                        paths["opencode"].mkdir()
                    self.send_error(503, "Test postcheck interrupted")
                    return False
                if (
                    msg.get("method") == "tools/call"
                    and msg["params"]["name"] == "skills"
                ):
                    traffic["skill-call"] += 1


def operator(*args, error=False, stdin=None):
    p = subprocess.run(
        [BIN, *args],
        env=env,
        cwd=project,
        text=True,
        capture_output=True,
        check=False,
        input=stdin,
        timeout=45,
    )
    h.clean(p.stdout + p.stderr)
    assert bool(p.returncode) == error, (args[0], p.returncode, p.stderr[:140])
    return p.stderr if error else json.loads(p.stdout)


def pair(server, which):
    server.cli("workspace", "init")
    server.cli("profiles", "create", "worker", "--allow", "*")
    server.cli("workspace", "add", "alex")
    server.cli(
        "policy", "set", "member:alex", "source", "standalone", "--effect", "allow"
    )
    dest = server.root / "runbook"
    dest.mkdir()
    (dest / "SKILL.md").write_text(
        f"---\nname: runbook\ndescription: Link client fixture {which}\n---\nClient receipt {which}\n"
    )
    info = server.cli("skills", "import", dest)
    code = server.workspace("invite", member="alex", profile="worker")["invite"]
    h.canaries.append(code)
    operator(
        "remote",
        "add",
        which,
        server.origin,
        "--device",
        "laptop",
        "--ca-file",
        server.root / "tls.pem",
        stdin=code,
    )
    return info["revision"]


def readconfig(client):
    p = paths[client]
    if client == "codex":
        return tomllib.loads(p.read_text())["mcp_servers"]["link"]
    root = json.loads(p.read_text())[sections.get(client, "mcpServers")]
    item = root["servers"]["link"] if client == "opencode" else root["link"]
    if client == "opencode":
        assert (
            item["type"] == "local"
            and "enabled" not in item
            and not item.get("disabled")
        )
        return {"command": item["command"][0], "args": item["command"][1:]}
    if client == "vscode":
        assert item["type"] == "stdio"
    return item


def handshake(client):
    entry = readconfig(client)
    h.clean(json.dumps(entry))
    argv = [entry["command"], *entry["args"]]
    assert (
        "--remote" in argv
        and "work" in argv
        and "--profile" in argv
        and "worker" in argv
    )
    assert "https:" not in str(argv) and all(
        "token" not in str(x).lower() for x in argv
    )
    rpc = [
        {"jsonrpc": "2.0", "id": i, "method": m, "params": p}
        for i, (m, p) in enumerate(
            [
                ("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}}),
                ("tools/list", {}),
                ("resources/read", {"uri": "skill://standalone/runbook/SKILL.md"}),
                ("skills/list", {}),
            ],
            1,
        )
    ]
    result = subprocess.run(
        argv,
        cwd=project,
        env=isolated,
        text=True,
        input="".join(json.dumps(v) + "\n" for v in rpc),
        capture_output=True,
        check=False,
        timeout=20,
    )
    h.clean(result.stdout + result.stderr)
    assert result.returncode == 0, (client, result.stderr[:170])
    replies = [json.loads(line)["result"] for line in result.stdout.splitlines()]
    assert replies[0]["serverInfo"]["name"] == "Link" and any(
        t["name"] == "skills" for t in replies[1]["tools"]
    )
    assert (
        "Client receipt work" in replies[2]["contents"][0]["text"]
        and revision in str(replies[3])
        and alternate not in str(replies)
    )
    return len(replies[1]["tools"])


with tempfile.TemporaryDirectory() as temp:
    root = Path(temp).resolve()
    home, project, server, other = [
        root / n for n in ("machine b", "project", "shared", "other")
    ]
    for p in [home, project, server, other]:
        p.mkdir()
    config = (
        home / "Library/Application Support"
        if sys.platform == "darwin"
        else home / ".config"
    )
    sections = {"vscode": "servers", "zed": "context_servers", "opencode": "mcp"}
    paths = {
        "codex": home / ".codex/config.toml",
        "claude-code": home / ".claude.json",
        "claude-desktop": config / "Claude/claude_desktop_config.json",
        "cursor": home / ".cursor/mcp.json",
        "vscode": config / "Code/User/mcp.json",
        "windsurf": home / ".codeium/windsurf/mcp_config.json",
        "zed": home / ".config/zed/settings.json",
        "antigravity": home / ".gemini/config/mcp_config.json",
        "gemini": home / ".gemini/settings.json",
        "opencode": home / ".config/opencode/opencode.json",
    }
    isolated = {
        "HOME": str(home),
        "PATH": os.environ["PATH"],
        "LANG": "en_US.UTF-8",
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_DATA_HOME": str(home / ".local/share"),
        "XDG_STATE_HOME": str(home / ".local/state"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "CODEX_HOME": str(home / ".codex"),
        "GEMINI_CLI_HOME": str(home),
        "GEMINI_TELEMETRY_ENABLED": "false",
        "NO_COLOR": "1",
    }
    env = {**isolated, "LINK_DATA_DIR": str(home / "data"), "LINK_KEY_STORAGE": "file"}
    with Hub(server, BIN) as h, Hub(other, BIN) as alt, h.running(), alt.running():
        h.server.RequestHandlerClass = Observer
        revision = pair(h, "work")
        alternate = pair(alt, "other")
        legacy = home / ".gemini/antigravity/mcp_config.json"
        legacy.parent.mkdir(parents=True)
        legacy.write_text('{"mcpServers":{"old":{"command":"other"}}}')
        workspace = project / ".agents/mcp_config.json"
        workspace.parent.mkdir()
        workspace.write_text('{"mcpServers":{"documented":{"command":"other"}}}')
        plan = operator("clients", "--remote", "work")
        agy = next(x for x in plan["clients"] if x["client"] == "antigravity")
        h.check(
            "workspace and legacy discovery",
            str(workspace) in str(agy)
            and str(legacy) in str(agy)
            and not paths["antigravity"].exists(),
        )
        original = {
            paths["codex"]: b'# keep\nmodel = "test"\n',
            paths[
                "cursor"
            ]: b'{  "sibling": 41, "mcpServers":{"other":{"command":"other"}} }\n',
        }
        for p, value in original.items():
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(value)
        cancelled = operator(
            "connect", "--remote", "work", "--guided", stdin="codex\n\nno\n"
        )
        assert cancelled["cancelled"] and all(
            p.read_bytes() == v for p, v in original.items()
        )
        wizard = operator(
            "connect", "--remote", "work", "--guided", stdin="codex\n\nyes\n"
        )
        h.check(
            "guided on-demand setup",
            wizard["clients"][0]["verified"] and not (home / ".agents/skills").exists(),
        )
        operator("disconnect", "codex")
        shared = home / ".agents/skills"
        keep = shared / "mine"
        keep.mkdir(parents=True)
        (keep / "SKILL.md").write_text("personal")
        command = [
            "connect",
            "--remote",
            "work",
            "--client",
            ALL,
            "--sync-skills",
            shared,
            "--skill",
            "standalone/runbook",
        ]
        preview = operator(*command, "--dry-run")
        h.evidence["plannedChanges"] = [
            {
                "client": c["client"],
                "operation": c["change"]["operation"],
                "key": c["change"]["path"],
            }
            for c in preview["clients"]
        ]
        assert len(preview["clients"]) == 10 and all(
            item["changed"] for item in preview["clients"]
        )
        h.check(
            "redacted preview without mutation",
            not (shared / "runbook").exists()
            and all(p.read_bytes() == v for p, v in original.items())
            and not paths["antigravity"].exists()
            and "Client receipt" not in str(preview),
        )
        operator("connect", "--remote", "work", "--client", "unknown", error=True)
        operator(
            "connect",
            "--remote",
            "work",
            "--client",
            "codex",
            "--profile",
            "other",
            error=True,
        )
        operator(
            "connect",
            "--remote",
            "work",
            "--client",
            "codex",
            "--transport",
            "http",
            error=True,
        )
        paths["zed"].parent.mkdir(parents=True)
        paths["zed"].write_text("{broken")
        operator(*command, error=True)
        h.check(
            "batch rejects malformed later file",
            paths["zed"].read_text() == "{broken"
            and all(p.read_bytes() == v for p, v in original.items()),
        )
        paths["zed"].unlink()
        paths["claude-code"].write_text(
            '{"mcpServers":{"link":{"command":"unmanaged"}}}'
        )
        operator(*command, error=True)
        operator("disconnect", "claude-code")
        h.check(
            "unowned name preserved", "unmanaged" in paths["claude-code"].read_text()
        )
        paths["claude-code"].unlink()
        workspace.write_text('{"mcpServers":{"link":{"command":"override"}}}')
        operator(*command, error=True)
        workspace.write_text('{"mcpServers":{}}')
        shadow = home / ".gemini/config/skills/runbook"
        shadow.mkdir(parents=True)
        (shadow / "SKILL.md").write_text("custom")
        operator(*command, error=True)
        assert (shadow / "SKILL.md").read_text() == "custom"
        shadow.rename(shadow.parent / "manual")
        # A later client path cannot be written. The entire batch stays unchanged.
        fault = paths["windsurf"].parent
        fault.parent.mkdir(parents=True, exist_ok=True)
        fault.write_text("busy")
        operator(*command, error=True)
        assert fault.read_text() == "busy" and not (shared / "runbook").exists()
        assert all(p.read_bytes() == v for p, v in original.items())
        fault.unlink()
        h.check("rollback preserves original sibling bytes", True)
        traffic["fail-postcheck"] = traffic["initialize"] + 2
        operator(*command, error=True)
        h.check(
            "late handshake failure restored all configurations",
            not (shared / "runbook").exists()
            and all(p.read_bytes() == v for p, v in original.items())
            and not paths["antigravity"].exists()
            and not (home / ".claude/skills/runbook").exists(),
        )
        traffic["fail-postcheck"] = traffic["initialize"] + 2
        traffic["replace-last"] = 1
        operator(*command, error=True)
        h.check(
            "rollback continues past an unreadable client and preserves the edit",
            paths["opencode"].is_dir()
            and all(p.read_bytes() == v for p, v in original.items())
            and not paths["antigravity"].exists(),
        )
        paths["opencode"].rmdir()
        traffic["replace-last"] = 0
        actual = operator(*command)
        h.check(
            "all ten clients report the configured profile",
            all(c["profile"] == "worker" for c in operator("clients")["clients"]),
        )
        assert all(x["verified"] for x in actual["clients"])
        assert all(
            Path(x["backup"]).is_file()
            for x in actual["clients"]
            if Path(x["path"]) in original
        )
        snapshot = {client: file.read_bytes() for client, file in paths.items()}
        repeat = operator(*command)
        h.check(
            "repeat setup is inert",
            all(not c["changed"] for c in repeat["clients"])
            and all(
                file.read_bytes() == snapshot[client] for client, file in paths.items()
            ),
        )
        operator("remote", "use", "other")
        sizes = {client: handshake(client) for client in paths}
        h.evidence["configHandshakes"] = sizes
        h.check(
            "pinned after changing global default",
            len(set(sizes.values())) == 1 and len(sizes) == 10,
        )
        claude = home / ".claude/skills/runbook"
        installed = shared / "runbook" / "SKILL.md"
        h.check(
            "shared directory avoids duplicate installation",
            installed.is_file()
            and claude.resolve() == installed.parent.resolve()
            and not (home / ".cursor/skills/runbook").exists()
            and not shadow.exists(),
        )
        h.evidence["revision"] = revision
        if "--real" in sys.argv:
            from native_client_probes import verify

            h.evidence["actualClients"] = verify(
                isolated, project, home, revision, traffic
            )
        before = json.loads(paths["cursor"].read_text())
        before["sibling"] = 42
        paths["cursor"].write_text(json.dumps(before))
        changed = json.loads(paths["zed"].read_text())
        old = json.loads(json.dumps(changed))
        changed["context_servers"]["link"]["args"].append("--manual")
        paths["zed"].write_text(json.dumps(changed))
        operator("disconnect", "zed", error=True)
        assert json.loads(paths["zed"].read_text()) == changed
        paths["zed"].write_text(json.dumps(old))
        operator("disconnect", *[n for n in paths if n != "codex"])
        assert (
            installed.is_file()
            and (keep / "SKILL.md").read_text() == "personal"
            and not claude.exists()
        )
        ownership = home / "data/client/managed.json"
        saved = ownership.read_bytes()
        with next(shared.parent.glob(".link-sync-*/sync.lock")).open("r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            operator("disconnect", "codex", error=True)
            h.check(
                "busy skill root keeps ownership and config for disconnect retry",
                ownership.read_bytes() == saved
                and paths["codex"].read_bytes() == snapshot["codex"]
                and installed.is_file(),
            )
        operator("disconnect", "codex")
        h.check(
            "disconnect only managed data",
            not installed.exists()
            and paths["codex"].read_bytes() == original[paths["codex"]]
            and json.loads(paths["cursor"].read_text())["sibling"] == 42
            and not paths["antigravity"].exists()
            and "old" in legacy.read_text(),
        )
        for style in ("link", "copy"):
            root = home / f"custom-{style}"
            for client in ("cursor", "codex"):
                operator("connect", "--remote", "work", "--client", client,
                         "--sync-skills", root, "--placement", style)
            if style == "copy":
                source = h.root / "runbook"
                with (source / "SKILL.md").open("a") as doc:
                    doc.write("Second revision\n")
                etag = h.cli("skills", "show", "runbook")["etag"]
                revision = h.cli("skills", "import", source, "--if-match", etag)["revision"]
                operator("connect", "--remote", "work", "--client", "cursor",
                         "--sync-skills", root, "--placement", style)
                assert "Second revision" in installed.read_text()
            operator("disconnect", "cursor")
            assert installed.read_bytes() == (root / "runbook/SKILL.md").read_bytes()
            operator("disconnect", "codex")
            h.check("last owner retires shared " + style, not installed.parent.exists())
        operator(
            "connect",
            "--remote",
            "work",
            "--client",
            "claude-code",
            "--sync-skills",
            shared,
            "--placement",
            "copy",
        )
        assert (
            claude.is_dir()
            and not claude.is_symlink()
            and (claude / "SKILL.md").read_bytes() == installed.read_bytes()
        )
        (claude / "SKILL.md").write_text("edited")
        operator("disconnect", "claude-code")
        h.check(
            "modified fallback copy preserved",
            (claude / "SKILL.md").read_text() == "edited" and not installed.exists(),
        )
        on_demand = operator(
            "connect", "--remote", "work", "--client", "codex", "--on-demand"
        )
        assert (
            "runbook" not in str(on_demand)
            and handshake("codex")
            and not installed.exists()
        )
        operator("disconnect", "codex")
        operator(
            "connect",
            "--remote",
            "work",
            "--client",
            "opencode",
            "--opencode-format",
            "v1",
        )
        classic = json.loads(paths["opencode"].read_text())["mcp"]["link"]
        assert classic["type"] == "local" and "--remote" in classic["command"]
        assert (
            next(
                c for c in operator("clients")["clients"] if c["client"] == "opencode"
            )["profile"]
            == "worker"
        )
        if "--real" in sys.argv:
            from native_client_probes import verify_classic

            h.evidence["actualClients"]["openCodeClassic"] = verify_classic(
                isolated, project, traffic
            )
        classic_after = json.loads(paths["opencode"].read_text())
        classic_after["mcp"].pop("link")
        operator("disconnect", "opencode")
        # Some versions add their own schema metadata when first opened.
        preserved = (
            json.loads(paths["opencode"].read_text())
            if paths["opencode"].exists()
            else {"mcp": {}}
        )
        h.check("classic OpenCode layout removed", preserved == classic_after)
        profile = h.cli(
            "profiles", "create", "native", "--allow-skill", "standalone/runbook"
        )["token"]
        h.canaries.append(profile)
        env.update(LINK_SERVER_TOKEN=profile, LINK_PORT=str(h.port))
        native = operator(
            "connect", "--client", "codex", "--transport", "http", "--profile", "native"
        )
        http_cfg = readconfig("codex")
        assert (
            http_cfg["url"] == f"http://127.0.0.1:{h.port}/mcp/native"
            and http_cfg["bearer_token_env_var"] == "LINK_SERVER_TOKEN"
        )
        h.clean(paths["codex"].read_text())
        codex = next(
            c for c in operator("clients")["clients"] if c["client"] == "codex"
        )
        h.check(
            "local HTTP profile configuration",
            native["clients"][0]["verified"] and codex["profile"] == "native",
        )
        if "--real" in sys.argv:
            from native_client_probes import verify_http

            h.evidence["actualClients"]["nativeHttpCodex"] = verify_http(env, project)
        operator("disconnect", "codex")
        h.clean(json.dumps(h.evidence))
        h.save(sys.argv[2])
