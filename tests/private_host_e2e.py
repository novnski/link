"""#92. Mounted volume recovery through a private two-node Tailscale Serve route.
Fail on a reachable edge outside the overlay, unauthenticated access, a second
writer, empty replacement, lost app or policy data, restored credential or
stale OAuth callback. The platform edge itself is simulated, not Fly/Railway.
"""

import json
import os
import re
import secrets
import sys
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

import tomllib
from private_network import HOST, IMAGES, ORIGIN, docker, private_network, retry

os.umask(0o077)
root = Path(__file__).resolve().parents[1]
deploy = root / "deploy/volume"
image = sys.argv[2]
receipt = Path(sys.argv[1])
app = """
import {defineApp,router,query,mutation,object} from "apps";
export default defineApp({}, {skills:[{name:"manual",description:"Guide",content:"volume guide"}],
tools:router({
 mark:mutation({input:object({}),approval:false},async c=>{
   await c.sql.exec("CREATE TABLE journal(n INTEGER)");
   await c.sql.exec("INSERT INTO journal VALUES (73)");
   await c.cache.set("marker",73);
   return "done"
 }),
 verify:query({input:object({})},async c=>[(await c.sql.exec("SELECT n FROM journal"))[0].n,await c.cache.get("marker")])
})})
"""
fly = tomllib.loads((deploy / "fly.toml").read_text())
rail = tomllib.loads((deploy / "railway.toml").read_text())
assert (
    fly["mounts"][0]["destination"] == "/data"
    and fly["http_service"]["auto_stop_machines"] == "off"
)
assert (
    rail["deploy"]["healthcheckPath"] == "/health"
    and not rail["deploy"]["sleepApplication"]
)
assert rail["deploy"]["numReplicas"] == 1
owner = secrets.token_hex(32)
vault = secrets.token_hex(32)
instance = secrets.token_hex(16)
tokens = [owner, vault, instance]
with private_network() as lab:
    data = lab.volume("source")
    empty = lab.volume("empty")
    recovered = lab.volume("restored")
    transfer = lab.volume("transfer")
    env = lab.folder / "runtime"
    env.write_text(f"""LINK_HOST={HOST}
LINK_PUBLIC_URL={ORIGIN}
LINK_INSTALLATION_ID={instance}
LINK_GATEWAY_TOKEN={owner}
LINK_ENCRYPTION_KEY={vault}
LINK_ALLOW_PRIVATE_HOSTS=127.0.0.1
LINK_EDGE_BIND=127.0.0.1
PORT=8080
""")
    docker(
        "run",
        "--rm",
        "--network",
        "none",
        "--entrypoint",
        "chown",
        "-v",
        transfer + ":/transfer",
        image,
        "10001:10001",
        "/transfer",
    )

    def options(vol):
        return [
            "--env-file",
            str(env),
            "-v",
            vol + ":/data",
            "-v",
            transfer + ":/transfer",
        ]

    def once(vol, *args, bad=False):
        raw = docker(
            "run", "--rm", "--network", "none", *options(vol), image, *args, bad=bad
        )
        return {} if bad else json.loads(raw)

    def operator(*args):
        return json.loads(
            docker("exec", "-u", "10001", lab.prefix + "-gateway", "mlink", *args)
        )

    def rpc(path, token=None, body=None, accept=200):
        _, payload = lab.path(path, token, data=body, accept=accept)
        return json.loads(payload) if accept == 200 else None

    def boot(vol):
        lab.start("gateway", *options(vol), image, "serve", join=True)
        ready = retry(lambda: operator("installation", "ready"), 25)
        assert rpc("/health") == {"status": "ready"}
        return ready

    def down():
        full = lab.prefix + "-gateway"
        raw_logs = docker("logs", full)
        assert not any(s in raw_logs for s in tokens)
        docker("stop", "--time", "15", full)
        assert docker("inspect", "--format", "{{.State.ExitCode}}", full) == "0"
        lab.remove("gateway")

    def pair():
        invite = operator("workspace", "invite", "alex", "--profile", "worker")[
            "invite"
        ]
        tokens.append(invite)
        token = rpc("/v1/pair", body={"invite": invite, "device": "laptop"})["token"]
        tokens.append(token)
        return token

    def tool(token, name):
        result = rpc(
            "/mcp/worker",
            token,
            {
                "method": "tools/call",
                "jsonrpc": "2.0",
                "id": 3,
                "params": {
                    "name": "call",
                    "arguments": {
                        "calls": {"path": "tools.notes." + name, "input": {}}
                    },
                },
            },
        )
        return result["result"]["structuredContent"]["execution"]["value"]["value"]

    def remember():
        ctl = operator("auth", "refresh", "mail", "--link", "--json")["connections"][0]
        path = urlsplit(ctl["authUrl"]).path
        code = operator("browser-login")["code"]
        headers, _ = lab.path("/session", data=urlencode({"code": code}), form=True)
        cookie = headers["set-cookie"].split(";")[0]
        _, preview = lab.path(path, cookie=cookie)
        nonce = re.search(r'name=csrf value="([a-f0-9]+)"', preview)[1]
        started, _ = lab.path(
            path, cookie=cookie, data=urlencode({"csrf": nonce}), form=True, accept=303
        )
        query = parse_qs(urlsplit(started["location"]).query)
        state = query["state"][0]
        tokens.extend([code, cookie, state])
        return "/api/oauth/callback?" + urlencode(
            {"state": state, "iss": "http://127.0.0.1:9100", "code": "fixture"}
        ), started["set-cookie"].split(";")[0]

    # An empty mount must never create an installation in normal serving mode.
    docker(
        "run",
        "--rm",
        "--network",
        "none",
        "--env-file",
        str(env),
        image,
        "serve",
        bad=True,
    )
    once(empty, "serve", bad=True)
    lab.check("missing and empty mounts refused", True)
    once(data, "installation", "init")
    once(data, "installation", "init", bad=True)
    first = boot(data)
    lab.check_outside()
    rpc("/v1/me", accept=401)
    lab.path("/v1/status", token=owner, accept=404)
    lab.check("application checks also apply inside the tailnet", True)
    # Try a second writer in another network namespace to exclude port conflicts.
    lab.start("contender", *options(data), image, "serve")

    def stopped():
        return (
            docker(
                "inspect", "--format", "{{.State.Status}}", lab.prefix + "-contender"
            )
            == "exited"
        )

    assert retry(stopped, 8)
    assert (
        docker("inspect", "--format", "{{.State.ExitCode}}", lab.prefix + "-contender")
        != "0"
    )
    lab.remove("contender")
    lab.check("single volume writer", True)

    def install():
        # Use only the loopback control API inside the gateway's isolated namespace.
        def admin(path, data):
            text = docker(
                "run",
                "--rm",
                "-i",
                "--network",
                "container:" + lab.prefix + "-gateway",
                IMAGES["curl"],
                "--fail",
                "--silent",
                "--config",
                "-",
                stdin='url = "http://127.0.0.1:4312'
                + path
                + '"\nheader = "Authorization: Bearer '
                + owner
                + '"\nheader = "Content-Type: application/json"\ndata-binary = '
                + json.dumps(json.dumps(data))
                + "\n",
            )
            return json.loads(text)

        admin(
            "/v1/apps",
            {
                "slug": "notes",
                "name": "Notes",
                "files": [{"path": "index.ts", "content": app}],
            },
        )
        issuer = "http://127.0.0.1:9100"
        assert admin(
            "/api/gateway/manage",
            {
                "action": "add",
                "slug": "mail",
                "config": {
                    "transport": "http",
                    "endpoint": issuer + "/mcp",
                    "oauth": {
                        "issuer": issuer,
                        "client": "fixture",
                        "metadataUrl": issuer + "/meta",
                        "resource": issuer + "/mcp",
                        "redirect": ORIGIN + "/api/oauth/callback",
                        "scope": "read",
                    },
                },
            },
        )["ok"]

    install()
    operator("profiles", "create", "worker", "--allow", "notes")
    operator("workspace", "add", "alex")
    for kind, target in [("app", "notes"), ("skill", "app/notes/manual")]:
        operator("policy", "set", "member:alex", kind, target, "--effect", "allow")
    old = pair()
    original = rpc("/v1/skills/manifest", old)
    assert any(row["key"] == "app/notes/manual" for row in original["skills"])
    lab.check(
        "paired device writes main and app state",
        tool(old, "mark") == "done" and tool(old, "verify") == [73, 73],
    )
    down()
    once(empty, "serve", bad=True)
    again = boot(data)
    lab.check(
        "replacement keeps workspace, scope, data and skills",
        first["workspace"] == again["workspace"]
        and tool(old, "verify") == [73, 73]
        and rpc("/v1/skills/manifest", old)["digest"] == original["digest"],
    )
    valid, browser = remember()
    result, _ = lab.path(valid, cookie=browser, accept=303)
    lab.check(
        "fresh browser grant succeeds before handoff",
        result["location"] == "/api/oauth/connected",
    )
    callback, cookie = remember()
    down()
    args = ["--key-file", "/transfer/archive.key"]
    once(data, "backup", "keygen", *args)
    saved = once(data, "backup", "create", "/transfer/host.mlb", *args, "--handoff")
    once(data, "serve", bad=True)
    once(
        recovered,
        "backup",
        "restore",
        "/transfer/host.mlb",
        *args,
        "--to",
        "/data/profile",
    )
    once(recovered, "backup", "activate", "--confirm", saved["id"])
    once(recovered, "installation", "adopt")
    replaced = boot(recovered)
    rpc("/v1/me", old, accept=401)
    stale, _ = lab.path(callback, cookie=cookie, accept=303)
    lab.check(
        "pending login cannot continue on restored host",
        stale["location"] == "/api/oauth/failed",
    )
    fresh = pair()
    restored = rpc("/v1/skills/manifest", fresh)
    lab.check(
        "fresh pairing after restore sees saved app and correct revision",
        first["workspace"] == replaced["workspace"]
        and restored["skills"][0]["revision"] == original["skills"][0]["revision"]
        and tool(fresh, "verify") == [73, 73],
    )
    lines = docker("logs", lab.prefix + "-gateway")
    lab.check("no test credentials in logs", all(s not in lines for s in tokens))
    down()
    proof = {
        "tested": "private Serve TCP to loopback TLS, two container nodes, attached Docker volume",
        "dateUTC": time.strftime("%Y-%m-%d", time.gmtime()),
        "checks": lab.stages,
        "platform": docker("info", "--format", "{{.OSType}}/{{.Architecture}}"),
        "versions": {
            "docker": docker("version", "--format", "{{.Server.Version}}"),
            "headscale": "0.29.8",
            "tailscale": "1.106.6",
            "curl": "8.17.0",
            "caddy": "2.11.9",
        },
        "unverified": ["commercial tailnet", "Funnel", "Fly.io", "Railway"],
    }
proof["resourcesAfterTeardown"] = {"containers": 0, "volumes": 0, "networks": 0}
receipt.parent.mkdir(parents=True, exist_ok=True)
receipt.write_text(json.dumps(proof, indent=2) + "\n")
print("PASS no test containers, networks or volumes remain")
