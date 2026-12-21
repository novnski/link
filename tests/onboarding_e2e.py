"""Exercise the README from a clean home using the compiled CLI.

Fail if setup needs an earlier profile, the documented client cannot start,
the bridge misses tools or instructions, preview edits a real file, a saved
alias no longer works, help conflicts with the package, or the service leaks.
Only check names go into the receipt. No interactive login job is installed.
"""

import argparse
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import tomllib
from shared_fixture import free_port

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("receipt", type=Path)
args = parser.parse_args()
binary = args.binary.resolve(strict=True)
repo = Path(__file__).resolve().parents[1]
package = tomllib.loads((repo / "Cargo.toml").read_text())["package"]
readme = (repo / "README.md").read_text()
snippet = re.search(r"```json\n(.*?)\n```", readme, re.DOTALL)
client = json.loads(snippet[1])["mcpServers"]["link"]
checks = []


def check(name, ok):
    if not ok:
        raise AssertionError(name)
    print("PASS", name, flush=True)
    checks.append(name)


def run(*argv, stdin=None):
    p = subprocess.run(
        argv,
        input=stdin,
        cwd=home,
        env=env,
        text=True,
        capture_output=True,
        check=False,
        timeout=30,
    )
    if p.returncode:
        raise RuntimeError(f"Failed {argv[1]}")
    return p.stdout


def cli(*argv):
    return json.loads(run(binary, *argv))


def handshake():
    init = {
        "protocolVersion": "2025-11-25",
        "clientInfo": {"name": "onboarding", "version": "1"},
        "capabilities": {},
    }
    calls = [
        (1, "initialize", init),
        (None, "notifications/initialized", {}),
        (2, "tools/list", {}),
        (3, "tools/call", {"name": "skills", "arguments": {"name": "link"}}),
        (4, "tools/call", {"name": "skills", "arguments": {"name": "executor"}}),
    ]
    requests = []
    for i, method, params in calls:
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if i is not None:
            msg["id"] = i
        requests.append(json.dumps(msg) + "\n")
    output = run(client["command"], *client["args"], stdin="".join(requests))
    replies = {}
    for line in output.splitlines():
        reply = json.loads(line)
        if "id" in reply:
            replies[reply["id"]] = reply["result"]
    check("stdio initialize", replies[1]["serverInfo"]["name"] == "Link")
    names = {item["name"] for item in replies[2]["tools"]}
    check(
        "listed MCP tools",
        {"skills", "search", "describe", "call", "execute", "resume"} <= names,
    )
    guide = replies[3]["structuredContent"]["content"]
    check(
        "built-in Link instructions",
        "name: link\n" in guide and "\n# Link\n" in guide and "tools.link." in guide,
    )
    alias = replies[4]["structuredContent"]["content"]
    check(
        "saved skill alias",
        "name: executor\n" in alias
        and alias.partition("\n---\n")[2] == guide.partition("\n---\n")[2],
    )
    return guide


with tempfile.TemporaryDirectory(prefix="link first run ") as folder:
    home = Path(folder).resolve()
    profile = home / ".link"
    env = {
        "HOME": str(home),
        "PATH": str(binary.parent) + os.pathsep + os.environ["PATH"],
        "LINK_DATA_DIR": str(profile),
        "LINK_KEY_STORAGE": "file",
    }
    port = str(free_port())
    check(
        "README uses mlink mcp",
        client == {"command": "mlink", "args": ["mcp"]} and binary.name == "mlink",
    )
    help_text = run(binary, "--help")
    check("no existing profile needed", not profile.exists())
    check(
        "installed version",
        run(binary, "--version").strip() == "mlink " + package["version"],
    )
    check(
        "standalone result",
        cli("--standalone", "execute", "--code", "return 6 * 7")["execution"]["value"]
        == 42,
    )
    try:
        cli("service", "start", "--port", port)
        status = cli("service", "status")
        check("private endpoint", status["mcpUrl"] == f"http://127.0.0.1:{port}/mcp")
        run(binary, "connect", "--client", "codex,cursor", "--dry-run")
        check(
            "preview leaves clients untouched",
            not (home / ".codex/config.toml").exists()
            and not (home / ".cursor/mcp.json").exists(),
        )
        guide = handshake()
        check("fresh connection catalog", cli("connections") is not None)
        run(binary, "auth", "status")
        check(
            "no sign-in required", cli("auth", "status", "--json")["connections"] == []
        )
    finally:
        cli("service", "stop")
    check("clean shutdown", cli("service", "status")["status"] == "stopped")
    check("help matches Cargo description", package["description"] in help_text)
    check(
        "guide uses Link namespace and CLI",
        "tools.executor" not in guide and "`mlink`" in guide,
    )

args.receipt.write_text(json.dumps({"passed": checks}, indent=2) + "\n")
