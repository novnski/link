"""Compiled CLI and isolated loopback service. No existing accounts or client files."""

import contextlib
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import tomllib

binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
proof = []
os.umask(0o077)


def check(name, passed):
    if not passed:
        raise AssertionError(name)
    proof.append(name)
    print("PASS", name, flush=True)


def cli(*args, fail=False, stdin=None):
    out = subprocess.run(
        [binary, *args],
        input=stdin,
        cwd=root,
        env=env,
        timeout=12,
        text=True,
        capture_output=True,
        check=False,
    )
    if bool(out.returncode) != fail:
        raise RuntimeError((args[0], out.returncode, out.stderr[:160]))
    if fail:
        return out.stderr
    return json.loads(out.stdout)


def api(path, payload=None, bearer=None, status=200, extra=None, raw=False):
    h = {
        "Content-Type": "application/json",
        "Authorization": "Bearer " + (key if bearer is None else bearer),
        **(extra or {}),
    }
    data = (
        payload
        if isinstance(payload, bytes)
        else json.dumps(payload).encode()
        if payload is not None
        else None
    )
    try:
        r = urlopen(Request(base + path, data, headers=h), timeout=10)
    except HTTPError as e:
        r = e
    with r:
        body = r.read()
        if r.status != status:
            raise RuntimeError((path[:42], r.status, body[:140]))
        return body.decode() if raw or not body else json.loads(body)


def rpc(method, params=None, endpoint="/mcp", bearer=None, **kw):
    return api(
        endpoint,
        {"jsonrpc": "2.0", "id": 11, "method": method, "params": params or {}},
        bearer,
        **kw,
    )


def tool(name, args, endpoint="/mcp", bearer=None):
    result = rpc("tools/call", {"name": name, "arguments": args}, endpoint, bearer)[
        "result"
    ]
    return result.get("structuredContent", result)


def call(path, **args):
    return api("/v1/tools/call", {"calls": {"path": "tools." + path, "input": args}})


def deploy(slug, source):
    return api(
        "/v1/apps",
        {
            "name": slug,
            "slug": slug,
            "files": [{"path": "index.ts", "content": source}],
        },
    )


APP = """
import {defineApp,query,mutation,object,string,router} from "apps";
export default defineApp({}, {tools:router({
ping:query({input:object({})},async()=>42),
write:mutation({approval:"Review <tag> & change",input:object({target:string()})},async(c,a)=>a.target),
prompt:query({input:object({})},async(c)=>c.elicit({message:"Name?",requestedSchema:{type:"object",properties:{name:{type:"string"}}}}))
})});
"""


@contextlib.contextmanager
def service():
    global key
    with subprocess.Popen(
        [binary, "serve"],
        env=env,
        cwd=root,
        stderr=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
    ) as proc:
        try:
            for _ in range(250):
                if proc.poll() is not None:
                    raise RuntimeError(proc.stderr.read(180))
                try:
                    key = (profile / "gateway.token").read_text().strip()
                    if api("/health")["pid"] == proc.pid:
                        break
                except OSError:
                    pass
                time.sleep(0.02)
            else:
                raise RuntimeError("startup timeout")
            yield proc
        finally:
            proc.terminate()
            proc.wait(6)


def profiles():
    global owner, reader
    owner = cli("profiles", "create", "one", "--allow", "demo")["token"]
    reader = cli("profiles", "create", "two", "--allow", "other", "--read-only")[
        "token"
    ]
    for path in ["/v1/status", "/api/gateway/catalog", "/mcp", "/mcp/two"]:
        api(path, {} if path.startswith("/mcp") else None, owner, status=401, raw=True)
    check("45 profile credential denied outside endpoint", True)

    def run(name, **args):
        return tool(name, args, "/mcp/one", owner)

    paths = run("search")["items"]
    check(
        "45 search limited",
        paths and all(t["path"].startswith("tools.demo.") for t in paths),
    )
    check(
        "45 describe filtered", not run("describe", paths=["tools.other.ping"])["items"]
    )
    for name, args in [
        ("call", {"calls": {"path": "tools.other.ping"}}),
        ("execute", {"code": "return await tools.other.ping({})"}),
        ("call", {"calls": {"path": "tools.link.apps.list"}}),
    ]:
        check("45 rejected " + name, "Forbidden" in str(run(name, **args)))
    check(
        "45 readonly",
        "read-only"
        in str(
            tool(
                "call",
                {"calls": {"path": "tools.other.write", "input": {"target": "no"}}},
                "/mcp/two",
                reader,
            )
        ),
    )
    pending = run(
        "call", calls={"path": "tools.demo.write", "input": {"target": "yes"}}
    )
    args = {"requestId": pending["requestId"], "response": {"action": "accept"}}
    check(
        "45 cross-profile resume",
        "Forbidden" in str(tool("resume", args, "/mcp/two", reader)),
    )
    check("45 owner resume", run("resume", **args)["execution"]["ok"])
    msg = (
        json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": "search", "arguments": {}},
            }
        )
        + "\n"
    )
    check(
        "45 stdio scoped",
        len(
            cli("mcp", "--profile", "one", stdin=msg)["result"]["structuredContent"][
                "items"
            ]
        )
        == len(paths),
    )


def clients():
    first = root / ".cursor/mcp.json"
    second = root / ".codex/config.toml"
    check(
        "44 preview no write",
        cli("connect", "--client", "cursor", "--dry-run")["clients"][0]["changed"]
        and not first.exists(),
    )
    cli("connect", "--client", "cursor")
    check("44 create parent", first.exists())
    first.write_text('{"sibling":42,"mcpServers":{"other":{"command":"example"}}}')
    second.parent.mkdir(exist_ok=True)
    second.write_text(
        '# preserve\nmodel="fixture"\n[mcp_servers.other]\ncommand="example"\n'
    )
    changed = cli("connect", "--client", "cursor,codex", "--profile", "one")["clients"]
    check(
        "44 verified backups",
        all(t["verified"] and Path(t["backup"]).exists() for t in changed),
    )
    check(
        "44 detection",
        len([c for c in cli("clients")["clients"] if c["connected"]]) == 2,
    )
    cli("disconnect", "cursor", "codex")
    check(
        "44 TOML and JSON sibling preservation",
        json.loads(first.read_text())["sibling"] == 42
        and "other" in tomllib.loads(second.read_text())["mcp_servers"]
        and "# preserve" in second.read_text(),
    )
    check(
        "44 idempotent removal", not cli("disconnect", "codex")["clients"][0]["changed"]
    )
    for name, path in [("codex", second), ("cursor", first)]:
        path.write_text("{broken")
        cli("connect", "--client", name, fail=True)
        check("44 invalid file preserved " + name, path.read_text() == "{broken")


with tempfile.TemporaryDirectory(prefix="link-final-") as tmp:
    root = Path(tmp).resolve()
    profile = root / "profile"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    env = {
        "HOME": str(root),
        "USERPROFILE": str(root),
        "PATH": os.environ["PATH"],
        "LINK_DATA_DIR": str(profile),
        "LINK_PORT": str(port),
        "LINK_KEY_STORAGE": "file",
        "LINK_ALLOW_PRIVATE_HOSTS": "127.0.0.1",
    }
    for k in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR"):
        if k in os.environ:
            env[k] = os.environ[k]
    with service():
        deploy("demo", APP)
        deploy("other", APP)
        profiles()
        clients()
    with service():
        check(
            "45 persists across restart", tool("search", {}, "/mcp/one", owner)["items"]
        )
        rotated = cli("profiles", "rotate-token", "one")["token"]
        api("/mcp/one", {}, owner, status=401, raw=True)
        check("45 rotation", rotated != owner)
    receipt.write_text(json.dumps(proof, indent=2) + "\n")
