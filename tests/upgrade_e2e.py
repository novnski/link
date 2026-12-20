"""Exercise a versioned Homebrew upgrade without touching a real installation."""

import argparse
import json
import os
import shutil
import socket
import subprocess
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("receipt", type=Path)
parser.add_argument(
    "--previous", type=Path, help="Seed the profile with a prior Link binary"
)
parser.add_argument(
    "--launchd", action="store_true", help="Use a temporary macOS login job"
)
opts = parser.parse_args()
checks = []


def check(name, passed):
    if not passed:
        raise AssertionError(name)
    checks.append(name)
    print("PASS", name, flush=True)


def cli(*args):
    return json.loads(subprocess.check_output([entry, *args], env=env, timeout=30))


with tempfile.TemporaryDirectory(prefix="Link upgrade ") as directory:
    root = Path(directory).resolve()
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(root),
        "LINK_DATA_DIR": str(root / "profile"),
        "LINK_KEY_STORAGE": "file",
    }
    keg = root / "Cellar/link"
    stable = root / "opt/link"
    entry = root / "bin/mlink"
    stable.parent.mkdir()
    entry.parent.mkdir()
    for version in ("old", "new"):
        (keg / version / "bin").mkdir(parents=True)
        shutil.copy2(opts.binary, keg / version / "bin/mlink")
    stable.symlink_to(keg / "old")
    entry.symlink_to(keg / "old/bin/mlink")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = str(sock.getsockname()[1])
    action = "install" if opts.launchd else "start"
    credentials = root / "fixture.json"
    credentials.write_text('{"token":"synthetic-upgrade-fixture"}')
    subprocess.run(
        [
            opts.previous or entry,
            "--standalone",
            "accounts",
            "add",
            "--provider",
            "upgrade",
            "--label",
            "Upgrade fixture",
            "--fields-file",
            credentials,
            "--host",
            "example.invalid",
        ],
        env=env,
        timeout=15,
        check=True,
        stdout=subprocess.DEVNULL,
    )
    credentials.unlink()
    if opts.previous:
        check(
            "previous CLI profile opens",
            "Upgrade fixture"
            in json.dumps(
                cli("--standalone", "accounts", "list", "--provider", "upgrade")
            ),
        )
    cli("service", action, "--port", port)
    try:
        cli("connect", "--client", "cursor")
        config = root / ".cursor/mcp.json"
        saved = json.loads(config.read_text())["mcpServers"]["link"]
        check("stable client path", Path(saved["command"]) == stable / "bin/mlink")
        before = cli("service", "status")["health"]["pid"]
        token = (root / "profile/gateway.token").read_bytes()
        cli("service", "stop")
        for path in (entry, stable):
            path.unlink()
        stable.symlink_to(keg / "new")
        entry.symlink_to(keg / "new/bin/mlink")
        shutil.rmtree(keg / "old")
        cli("service", "start", "--port", port)
        after = cli("service", "status")
        check(
            "new process on same port",
            after["health"]["pid"] != before
            and after["mcpUrl"] == f"http://127.0.0.1:{port}/mcp",
        )
        check(
            "preserved profile token",
            (root / "profile/gateway.token").read_bytes() == token,
        )
        check(
            "preserved saved account",
            "Upgrade fixture"
            in json.dumps(cli("accounts", "list", "--provider", "upgrade")),
        )
        hello = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "upgrade", "version": "1"},
            },
        }
        result = subprocess.check_output(
            [saved["command"], *saved["args"]],
            input=json.dumps(hello) + "\n",
            text=True,
            env=env,
            timeout=10,
        )
        check(
            "original MCP config works",
            json.loads(result)["result"]["serverInfo"]["name"] == "Link",
        )
    finally:
        cli("service", "uninstall" if opts.launchd else "stop")
    # An opt link to another installation must never be picked up.
    stable.unlink()
    other = root / "unrelated/bin/mlink"
    other.parent.mkdir(parents=True)
    other.write_text("different installation")
    stable.symlink_to(root / "unrelated")
    preview = cli("connect", "--client", "cursor", "--dry-run")
    command = preview["clients"][0]["change"]["value"]["command"]
    check(
        "ignores unrelated opt path",
        Path(command).resolve(strict=True) == entry.resolve(),
    )
opts.receipt.write_text(
    json.dumps({"launchd": opts.launchd, "passed": checks}, indent=2) + "\n"
)
