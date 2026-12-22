"""#90. Linux, a disposable Compose project, Caddy test CA and a real HTTP fixture.

Fail on public control routes, implicit bootstrap, wrong key, wrong grant, proxy
buffering, restart data loss, failed rollback, dual writers or logged secrets.
"""

import http.client
import json
import os
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEPLOY = ROOT / "deploy" / "compose"
APP = """
import {defineApp,defineProvider,router,query,mutation,string,secrets,object} from "apps";
const svc=defineProvider({name:"Fixture",hosts:["127.0.0.1"],auth:{token:secrets({fields:object({token:string()})})}});
export default defineApp({user:{accounts:{demo:svc}}},{skills:[{name:"manual",description:"Runbook",content:"verified-manual"}],tools:router({
 read:query({input:object({})},async c=>(await (await c.fetch("http://127.0.0.1:8090/who",
 {headers:{Authorization:"Bearer "+c.user.accounts.demo.fields.token}})).json()).identity),
 prompt:query({input:object({})},async c=>c.elicit({message:"Fixture input",requestedSchema:{type:"object",properties:{name:{type:"string"}}}})),
 confirm:mutation({input:object({}),approval:"Fixture request"},async()=>"done")
})})
"""
PROVIDER = r"""
import http.server,json
from pathlib import Path
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_GET(self):
        allowed = self.headers.get("Authorization")=="Bearer "+Path("/run/provider").read_text().strip()
        self.send_response(200 if allowed else 403)
        self.end_headers()
        self.wfile.write(json.dumps({"identity":"expected" if allowed else "denied"}).encode())
http.server.ThreadingHTTPServer(("127.0.0.1",8090),Handler).serve_forever()
"""
receipt = {}
project = "mlinktest" + secrets.token_hex(5)
image = project + ":candidate"
os.umask(0o077)
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
origin = "https://localhost:" + str(port)
canaries = [secrets.token_hex(32) for _ in range(3)]
owner, vault, provider = canaries


def test(name, ok):
    if not ok:
        raise AssertionError(name)
    receipt[name] = True
    print("PASS", name, flush=True)


def shell(args, input=None, bad=False, timeout=70):
    result = subprocess.run(
        args,
        env=env,
        check=False,
        capture_output=True,
        input=input,
        text=True,
        timeout=timeout,
        cwd=ROOT,
    )
    if bool(result.returncode) != bad:
        message = result.stderr[-650:]
        for value in canaries:
            message = message.replace(value, "[redacted]")
        raise RuntimeError(f"Command {args[1]} exited {result.returncode}. {message}")
    return result.stdout


def dc(*args, **options):
    return shell(
        [
            "docker",
            "compose",
            "--project-name",
            project,
            "-f",
            str(DEPLOY / "compose.yaml"),
            "-f",
            str(override),
            *args,
        ],
        **options,
    )


def operator(*args, payload=None):
    raw = dc(
        "exec",
        "-T",
        "gateway",
        "mlink",
        *args,
        input=json.dumps(payload) if payload is not None else None,
    )
    return json.loads(raw)


def once(*args, bad=False):
    value = dc("run", "--rm", "-T", "--no-deps", "gateway", *args, bad=bad, timeout=25)
    return None if bad else json.loads(value)


def https(path, body=None, token=None, status=200):
    client = http.client.HTTPSConnection("localhost", port, context=context, timeout=9)
    try:
        hdr = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
        if token:
            hdr["Authorization"] = "Bearer " + token
        client.request(
            "GET" if body is None else "POST",
            path,
            None if body is None else json.dumps(body),
            hdr,
        )
        res = client.getresponse()
        content = res.read()
        if res.status != status:
            raise AssertionError(
                f"Expected {status} on {path.split('?')[0]}, got {res.status}"
            )
        return json.loads(content) if status == 200 and content else None
    finally:
        client.close()


def rpc(method, params):
    return {"jsonrpc": "2.0", "id": 35, "method": method, "params": params}


def tool(name):
    return rpc(
        "tools/call",
        {
            "name": "call",
            "arguments": {"calls": {"path": "tools.demo." + name, "input": {}}},
        },
    )


def read(token):
    r = https("/mcp/worker", tool("read"), token)
    return (
        r.get("result", {})
        .get("structuredContent", {})
        .get("execution", {})
        .get("value", {})
        .get("value")
        == "expected"
    )


def pair():
    code = operator("workspace", "invite", "alex", "--profile", "worker")["invite"]
    canaries.append(code)
    device = https("/v1/pair", {"invite": code, "device": "test"})["token"]
    canaries.append(device)
    return device


def stream(token):
    h = http.client.HTTPSConnection("localhost", port, context=context, timeout=6)
    route = "/mcp?elicitation_mode=native"
    hdr = {
        "Authorization": "Bearer " + token,
        "Accept": "application/json, text/event-stream",
        "Content-Type": "application/json",
    }
    try:
        h.request(
            "POST",
            route,
            json.dumps(
                rpc(
                    "initialize",
                    {
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"elicitation": {"form": {}}},
                    },
                )
            ),
            hdr,
        )
        init = h.getresponse()
        hdr["Mcp-Session-Id"] = init.headers["mcp-session-id"]
        init.read()
        # Paired actors receive a review ID, never a form to self-approve.
        h.request("POST", route, json.dumps(tool("confirm")), hdr)
        approval = h.getresponse()
        assert approval.status == 200 and approval.readline().startswith(b"event:")
        frame = json.loads(approval.readline().removeprefix(b"data: "))
        pending = frame["result"]["structuredContent"]
        test("independent review required", pending["status"] == "approval-required"
             and pending["requestId"].startswith("apr_"))
        approval.read()
        h.request("POST", route, json.dumps(tool("prompt")), hdr)
        r = h.getresponse()
        assert (
            r.status == 200
            and r.readline().startswith(b"event:")
            and b"elicitation/create" in r.readline()
        )
        assert not r.readline().strip()
        test("form reached client before answering", True)
        r.close()
    finally:
        h.close()


def ready():
    until = time.monotonic() + 55
    global context
    while time.monotonic() < until:
        try:
            pem = dc(
                "exec",
                "-T",
                "proxy",
                "cat",
                "/data/caddy/pki/authorities/local/root.crt",
            )
            context = ssl.create_default_context(cadata=pem)
            if https("/health") == {"status": "ready"}:
                return operator("installation", "ready")
        except (RuntimeError, OSError, AssertionError, http.client.HTTPException):
            time.sleep(0.4)
    raise AssertionError("TLS or readiness unavailable")


def stop_gateway():
    # A namespace-sharing sidecar must not outlive its gateway container.
    dc("rm", "--stop", "--force", "fixture")
    dc("stop", "-t", "12", "gateway")


def start():
    dc("up", "-d", "--no-build", "--wait", "--wait-timeout", "70", timeout=100)
    return ready()


with tempfile.TemporaryDirectory(prefix="mlink-compose-") as td:
    tmp = Path(td)
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("LINK_", "COMPOSE_", "EXECUTOR_"))
    }
    env.update(
        LINK_HOST="localhost",
        LINK_PUBLIC_URL=origin,
        LINK_HTTPS_BIND="127.0.0.1:" + str(port),
        LINK_TLS_POLICY="internal",
        LINK_SECRETS=str(tmp),
        LINK_IMAGE=image,
        LINK_INSTALLATION_ID=secrets.token_hex(16),
        LINK_VOLUME=project + "-data",
    )
    override = tmp / "test.yaml"
    override.write_text("""services:
  gateway:
    environment:
      LINK_ALLOW_PRIVATE_HOSTS: 127.0.0.1
    volumes:
      - type: bind
        source: $LINK_SECRETS/transfer
        target: /transfer
  fixture:
    image: python:3.12-alpine
    user: "10001:10001"
    command: ["python", "-B", "/run/provider.py"]
    volumes:
      - $LINK_SECRETS/provider:/run/provider:ro
      - $LINK_SECRETS/provider.py:/run/provider.py:ro
    # Credential-bearing HTTP is allowed only over real loopback.
    network_mode: service:gateway
    healthcheck:
      test: ["CMD", "python", "-c", "import socket; socket.create_connection(('127.0.0.1', 8090), 1).close()"]
      interval: 1s
      timeout: 3s
      retries: 10
""")
    (tmp / "transfer").mkdir()
    (tmp / "provider.py").write_text(PROVIDER)
    for name, data in [
        ("owner.token", owner),
        ("vault.key", vault),
        ("provider", provider),
    ]:
        (tmp / name).write_text(data)
    env["LINK_SUBNET"] = "172.29." + str(100 + secrets.randbelow(140))

    # This directory only contains disposable fixture files. Never use a live volume.
    def adjust(cmd):
        shell(
            [
                "docker",
                "run",
                "--rm",
                "--network",
                "none",
                "--user",
                "0:0",
                "-v",
                str(tmp) + ":/fixture",
                "--entrypoint",
                "/bin/sh",
                image,
                "-ec",
                cmd,
            ]
        )

    try:
        if len(sys.argv) > 2:
            shell(["docker", "tag", sys.argv[2], image])
        else:
            shell(["docker", "build", "--tag", image, "."], timeout=1100)
        adjust(
            "cd /fixture; chown 10001:10001 owner.token vault.key provider provider.py transfer; chmod 0600 owner.token vault.key provider provider.py"
        )
        conf = json.loads(dc("config", "--format", "json"))
        services = conf["services"]
        test(
            "private control and proxy admin",
            not services["gateway"].get("ports")
            and len(services["proxy"]["ports"]) == 1
            and all("docker.sock" not in str(s) for s in services.values()),
        )
        initial = once("installation", "init")
        first = start()
        test(
            "private bootstrap and TLS readiness",
            first["workspace"] == initial["workspace"]
            and first["ready"]
            and https("/health") == {"status": "ready"},
        )
        test(
            "external origin",
            https("/.well-known/oauth-client.json")["redirect_uris"]
            == [origin + "/api/oauth/callback"],
        )
        assert dc("exec", "-T", "gateway", "id", "-u").strip() == "10001"
        for path in [
            "/v1/status",
            "/v1/accounts",
            "/api/gateway/catalog",
            "/api/service",
            "/v1/apps",
            "/config/",
        ]:
            https(path, token=owner, status=404)
        test("owner token cannot expose public administration", True)
        dc(
            "exec",
            "-T",
            "gateway",
            "sh",
            "-ec",
            "cat > /tmp/demo.json",
            input=json.dumps([{"path": "index.ts", "content": APP}]),
        )
        operator(
            "apps",
            "create",
            "--name",
            "Demo",
            "--slug",
            "demo",
            "--files",
            "/tmp/demo.json",
        )
        prov = operator("apps", "get", "--app", "demo")["providers"][0]["providerId"]
        acct = operator(
            "accounts",
            "add",
            "--provider",
            prov,
            "--method",
            "token",
            "--label",
            "test",
            "--fields-file",
            "-",
            payload={"token": provider},
        )["id"]
        operator("profiles", "create", "worker", "--allow", "demo")
        operator("workspace", "add", "alex")
        for kind, subject in [
            ("app", "demo"),
            ("account", acct),
            ("skill", "app/demo/manual"),
        ]:
            operator("policy", "set", "member:alex", kind, subject, "--effect", "allow")
        operator(
            "binding",
            "--file",
            "-",
            payload={
                "action": "set",
                "app": "demo",
                "subject": "alex",
                "requirement": "demo",
                "account": acct,
                "kind": "personal",
            },
        )
        device = pair()
        start_time = time.monotonic()
        test("scoped HTTP provider call", read(device))
        receipt["firstCallMs"] = round((time.monotonic() - start_time) * 1000)
        manifest = https("/v1/skills/manifest", token=device)
        assert any(item["key"] == "app/demo/manual" for item in manifest["skills"])
        stream(device)
        cid = dc("ps", "-q", "gateway").strip()
        stop_gateway()
        test(
            "graceful shutdown",
            shell(["docker", "inspect", "-f", "{{.State.ExitCode}}", cid]).strip()
            == "0",
        )
        original = env["LINK_VOLUME"]
        env["LINK_VOLUME"] = project + "-empty"
        once("installation", "ready", bad=True)
        once("serve", bad=True)
        env["LINK_VOLUME"] = original
        adjust("cd /fixture; cp -p vault.key good; cp owner.token vault.key")
        once("serve", bad=True)
        adjust("mv /fixture/good /fixture/vault.key")
        test("missing volume and wrong secret rejected", True)
        dc("up", "-d", "--force-recreate", "--no-deps", "--wait", "gateway")
        dc("up", "-d", "--wait", "fixture")
        again = ready()
        test(
            "recreated process preserved identity grants and skills",
            again["workspace"] == first["workspace"]
            and read(device)
            and https("/v1/skills/manifest", token=device)["digest"]
            == manifest["digest"],
        )
        # A failed candidate must not alter persistent state.
        stop_gateway()
        env["LINK_INSTALLATION_ID"] = secrets.token_hex(16)
        once("serve", bad=True)
        env["LINK_INSTALLATION_ID"] = first["installationId"]
        test(
            "rollback on original volume",
            start()["workspace"] == first["workspace"] and read(device),
        )
        stop_gateway()
        args = ["--key-file", "/transfer/backup.key"]
        once("backup", "keygen", *args)
        saved = once("backup", "create", "/transfer/full.mlb", *args, "--handoff")
        once("serve", bad=True)
        env["LINK_VOLUME"] = project + "-recovery"
        once("backup", "restore", "/transfer/full.mlb", *args, "--to", "/data/profile")
        once("backup", "activate", "--confirm", saved["id"])
        once("installation", "adopt")
        recovered = start()
        https("/v1/me", token=device, status=401)
        test(
            "fresh volume restore requires fresh pairing",
            recovered["workspace"] == first["workspace"] and read(pair()),
        )
        logs = dc("logs", "--no-color")
        test(
            "redacted logs",
            not any(c in logs for c in canaries)
            and "Bearer " not in logs
            and "invite_" not in logs,
        )
        receipt["tls"] = "local CA with hostname verification"
        Path(sys.argv[1]).write_text(
            json.dumps(receipt, sort_keys=True, indent=2) + "\n"
        )
    finally:
        try:
            dc("down", "--remove-orphans", "-v", timeout=60)
            adjust(
                "chown -R "
                + str(os.getuid())
                + ":"
                + str(os.getgid())
                + " /fixture/transfer"
            )
        finally:
            for kind in ["data", "empty", "recovery"]:
                subprocess.run(
                    ["docker", "volume", "rm", project + "-" + kind],
                    capture_output=True,
                    check=False,
                    timeout=20,
                )
            subprocess.run(
                ["docker", "image", "rm", image],
                capture_output=True,
                check=False,
                timeout=30,
            )
