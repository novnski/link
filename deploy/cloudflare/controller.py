"""Private container adapter for the restricted recovery rehearsal.

A single serialized request may reach the loopback mlink server at a time.
Only a successful checkpoint confirms a transition. No graceful shutdown is
needed to recover acknowledged state. The synthetic provider has no WAN route.
"""

import base64
import contextlib
import fcntl
import hashlib
import hmac
import http.client
import http.server
import json
import os
import re
import secrets
import shutil
import sqlite3
import subprocess
import tempfile
import threading
import time
import zlib
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

os.umask(0o077)
PROFILE = Path("/tmp/link-stage")
ISSUER = "http://127.0.0.1:4555"
VERSION = os.environ["LINK_LAB_COLOR"]
HOP = os.environ["LINK_LAB_INTERNAL"]
if len(HOP) != 64 or VERSION not in ("blue", "green") or os.getuid() != 10001:
    raise RuntimeError("Invalid rehearsal environment")
lock = threading.Lock()
stall = threading.Event()
process = None
bound = None
record = {}
APP = """
import {defineApp,router,mutation,query,object,number} from "apps";
export default defineApp({},{tools:router({
 append:mutation({approval:false,input:object({n:number()})},async(c,v)=>{
  await c.sql.exec("CREATE TABLE IF NOT EXISTS journal(n INTEGER)");
  await c.sql.exec("INSERT INTO journal VALUES(?)",[v.n]);
  if(v.n===99)await c.fetch("http://127.0.0.1:4555/stall");
  await c.cache.set("latest",v.n);return v.n;
 }),
 read:query({input:object({})},async c=>({rows:await c.sql.exec("SELECT n FROM journal ORDER BY rowid"),last:await c.cache.get("latest")})),
 guarded:mutation({approval:"Confirm synthetic record",input:object({})},async c=>{
   await c.sql.exec("CREATE TABLE IF NOT EXISTS effects(v INTEGER)");
   await c.sql.exec("INSERT INTO effects VALUES(1)");return 1
 }),
 effects:query({input:object({})},async c=>(await c.sql.exec("SELECT COUNT(*) AS n FROM effects"))[0].n)
})});
"""


def b64(value):
    return base64.b64encode(value).decode()


def decode(value):
    return base64.b64decode(value, validate=True)


def digest(value):
    return hashlib.sha256(value).hexdigest()


def write_json(handler, value, status=200):
    data = json.dumps(value, separators=(",", ":")).encode()
    handler.send_response(status)
    handler.send_header("Content-Type", "application/json")
    handler.send_header("Content-Length", str(len(data)))
    handler.end_headers()
    with contextlib.suppress(BrokenPipeError, ConnectionResetError):
        handler.wfile.write(data)


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path == "/stall":
            stall.set()
            time.sleep(1)
            return write_json(self, {})
        return write_json(
            self,
            {
                "issuer": ISSUER,
                "authorization_endpoint": ISSUER + "/authorize",
                "token_endpoint": ISSUER + "/token",
                "authorization_response_iss_parameter_supported": True,
            },
        )

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path == "/token":
            form = {k: v[0] for k, v in parse_qs(data.decode()).items()}
            if form["grant_type"] == "authorization_code":
                challenge = (
                    base64.urlsafe_b64encode(
                        hashlib.sha256(form["code_verifier"].encode()).digest()
                    )
                    .decode()
                    .rstrip("=")
                )
                if (
                    challenge != record.pop("challenge", None)
                    or form["code"] != record["callback"]["code"]
                ):
                    return write_json(self, {"error": "invalid_grant"}, 400)
            elif form.get("refresh_token") != record.get("refresh"):
                return write_json(self, {"error": "invalid_grant"}, 400)
            record.update(access=secrets.token_hex(24), refresh=secrets.token_hex(24))
            return write_json(
                self,
                {
                    "access_token": record["access"],
                    "refresh_token": record["refresh"],
                    "expires_in": 3600,
                    "token_type": "Bearer",
                },
            )
        if self.headers.get("Authorization") != "Bearer " + record.get(
            "access", "refused"
        ):
            return write_json(self, {}, 401)
        request = json.loads(data)
        result = {
            "server/discover": {
                "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": "read",
                        "description": "Fixture",
                        "annotations": {"readOnlyHint": True},
                        "inputSchema": {"type": "object"},
                    }
                ]
            },
            "tools/call": {"content": [{"type": "text", "text": "grant-verified"}]},
        }.get(request["method"], {})
        write_json(self, {"id": request.get("id"), "jsonrpc": "2.0", "result": result})


def environment(origin):
    return {
        "HOME": "/data",
        "PATH": "/usr/local/bin:/usr/bin:/bin",
        "LINK_DATA_DIR": str(PROFILE),
        "LINK_GATEWAY_TOKEN": os.environ["LINK_LAB_OWNER"],
        "LINK_ENCRYPTION_KEY": os.environ["LINK_LAB_VAULT"],
        "LINK_PUBLIC_URL": origin,
        "LINK_TRUSTED_PROXIES": "127.0.0.1",
        "LINK_BIND": "127.0.0.1",
        "LINK_PORT": "4312",
        "LINK_ALLOW_PRIVATE_HOSTS": "127.0.0.1",
        "LINK_INSTALLATION_ID": os.environ["LINK_LAB_ID"],
    }


def cli(*args):
    p = subprocess.run(
        ["mlink", *args],
        capture_output=True,
        env=environment(record["origin"]),
        timeout=12,
        check=False,
    )
    if p.returncode:
        raise RuntimeError("native-command")
    return json.loads(p.stdout)


def request(path, body=None, device=None, browser=None):
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    }
    if device is not None or browser is not None:
        host = urlsplit(record["origin"]).netloc
        headers.update(
            {"Host": host, "X-Forwarded-Proto": "https", "X-Forwarded-Host": host}
        )
        if device is not None:
            headers["Authorization"] = "Bearer " + device
        if browser is not None:
            headers.update(browser)
    else:
        headers["Authorization"] = "Bearer " + os.environ["LINK_LAB_OWNER"]
    client = http.client.HTTPConnection("127.0.0.1", 4312, timeout=12)
    try:
        payload = (
            body
            if isinstance(body, bytes)
            else (json.dumps(body).encode() if body is not None else None)
        )
        client.request("POST" if payload is not None else "GET", path, payload, headers)
        response = client.getresponse()
        data = response.read(1024 * 1024 + 1)
        if len(data) > 1024 * 1024:
            raise RuntimeError("oversized-output")
        if browser is not None:
            return response.status, dict(response.headers.items()), data
        try:
            parsed = json.loads(data)
        except ValueError:
            parsed = {}
        return response.status, parsed
    finally:
        client.close()


def admin(path, body=None):
    code, data = request(path, body)
    if code != 200:
        raise RuntimeError("operator-" + path.split("/")[-1])
    return data


def call(path, params=None):
    return admin("/v1/tools/call", {"calls": {"path": path, "input": params or {}}})


def stop():
    global process, bound
    if process is not None and process.poll() is None:
        process.kill()
        process.wait(5)
    process = None
    bound = None
    if PROFILE.exists():
        shutil.rmtree(PROFILE)


def start():
    global process
    process = subprocess.Popen(
        ["mlink", "serve"],
        env=environment(record["origin"]),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    for _ in range(180):
        if process.poll() is not None:
            raise RuntimeError("native-start")
        try:
            if admin("/health")["pid"] == process.pid:
                return
        except OSError:
            pass
        time.sleep(0.045)
    raise RuntimeError("native-ready")


def check_name(name):
    return name in ["link.db", "installation.json", "gateway.external"] or re.fullmatch(
        r"app_dbs/app_[0-9a-f]{20}(\.[0-9a-f]{64})?\.db", name
    )


def capture(version):
    files = {}
    with (
        (PROFILE / "snapshot.lock").open("r+") as lease,
        tempfile.TemporaryDirectory() as td,
    ):
        fcntl.flock(lease, fcntl.LOCK_EX)
        for filename in [
            "link.db",
            "installation.json",
            "gateway.external",
            *(
                str(p.relative_to(PROFILE))
                for p in sorted((PROFILE / "app_dbs").glob("*.db"))
            ),
        ]:
            if not check_name(filename):
                raise RuntimeError("unknown-file")
            path = PROFILE / filename
            if path.is_symlink() or not path.is_file():
                raise RuntimeError("broken-file")
            if filename.endswith(".db"):
                scratch = Path(td) / path.name
                with (
                    contextlib.closing(sqlite3.connect(path)) as db,
                    contextlib.closing(sqlite3.connect(scratch)) as out,
                ):
                    db.backup(out)
                    if out.execute("PRAGMA integrity_check").fetchone() != ("ok",):
                        raise RuntimeError("bad-database")
                data = scratch.read_bytes()
            else:
                data = path.read_bytes()
            files[filename] = {"content": b64(data), "sha256": digest(data)}
    content = json.dumps(
        {
            "format": 1,
            "sequence": version,
            "profile": os.environ["LINK_LAB_ID"],
            "files": files,
            "issuer": record,
        },
        separators=(",", ":"),
    ).encode()
    if len(content) > 8 * 1024 * 1024:
        raise RuntimeError("profile-size")
    return b64(zlib.compress(content, 2))


def load(data, version, origin, reset):
    global record
    if not data:
        raise RuntimeError("missing-data")
    inflater = zlib.decompressobj()
    plain = inflater.decompress(decode(data), 8 * 1024 * 1024 + 1)
    if not inflater.eof or inflater.unused_data or len(plain) > 8 * 1024 * 1024:
        raise RuntimeError("incomplete")
    info = json.loads(plain)
    if (
        info["format"] != 1
        or info["sequence"] != version
        or info["profile"] != os.environ["LINK_LAB_ID"]
        or info["issuer"]["origin"] != origin
    ):
        raise RuntimeError("stale")
    stop()
    record = info["issuer"]
    files = info["files"]
    if not {"link.db", "installation.json", "gateway.external"}.issubset(files):
        raise RuntimeError("missing-file")
    (PROFILE / "app_dbs").mkdir(parents=True)
    for name, row in files.items():
        raw = decode(row["content"])
        if not check_name(name) or digest(raw) != row["sha256"]:
            raise RuntimeError("bad-digest")
        (PROFILE / name).write_bytes(raw)
    if reset:
        # An interrupted transition is never silently replayed. Reset every
        # transient principal and decision before the operator re-pairs.
        with contextlib.closing(sqlite3.connect(PROFILE / "link.db")) as db:
            db.executescript("""
            BEGIN IMMEDIATE;
            DELETE FROM web_answers; DELETE FROM web_sessions; DELETE FROM web_capabilities;
            DELETE FROM pending_decisions; DELETE FROM remembered; DELETE FROM oauth_handoffs;
            DELETE FROM workspace_invites; UPDATE workspace_devices SET revoked=1,digest=lower(hex(randomblob(32)));
            UPDATE profiles SET token_hash=lower(hex(randomblob(32)));
            UPDATE policy_versions SET revision=revision+1;
            UPDATE schedules SET enabled=0; DELETE FROM service_schedules;
            UPDATE skill_instance SET id=lower(hex(randomblob(24)));
            UPDATE gateway_connections SET generation=generation+1,public=json_set(public,'$.reauth',json('true'),'$.generation',generation+1);
            COMMIT;""")
        record.pop("access", None)
        record.pop("refresh", None)
        record.pop("challenge", None)
    start()


def device():
    invitation = admin(
        "/v1/workspace", {"action": "invite", "member": "tester", "profile": "worker"}
    )
    code, out = request(
        "/v1/pair", {"device": "fixture", "invite": invitation["invite"]}, device=""
    )
    if code != 200:
        raise RuntimeError("pair")
    record["tester"] = out["token"]
    return out["token"]


def seed(origin):
    global record
    if PROFILE.exists() or process:
        raise RuntimeError("already-initialized")
    record = {"origin": origin}
    cli("installation", "init")
    start()
    admin(
        "/v1/apps",
        {
            "slug": "records",
            "name": "Records",
            "files": [{"path": "index.ts", "content": APP}],
        },
    )
    if not admin(
        "/api/gateway/profiles",
        {"action": "create", "slug": "worker", "allow": ["records"]},
    )["ok"]:
        raise RuntimeError("profiles")
    admin("/v1/workspace", {"action": "add", "member": "tester"})
    admin(
        "/v1/policy",
        {
            "action": "set",
            "principal": "member:tester",
            "kind": "app",
            "target": "records",
            "effect": "allow",
        },
    )
    cfg = {
        "transport": "http",
        "endpoint": ISSUER + "/mcp",
        "oauth": {
            "issuer": ISSUER,
            "client": "public",
            "metadataUrl": ISSUER + "/meta",
            "redirect": origin + "/api/oauth/callback",
            "resource": ISSUER + "/mcp",
            "scope": "read",
        },
    }
    if not admin(
        "/api/gateway/manage", {"action": "add", "slug": "mail", "config": cfg}
    )["ok"]:
        raise RuntimeError("issuer-init")
    return {"device": device(), "uid": os.getuid()}


def append_as_tester(number):
    status, reply = request(
        "/mcp/worker",
        {
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "call",
                "arguments": {
                    "calls": {"path": "tools.records.append", "input": {"n": number}}
                },
            },
        },
        device=record["tester"],
    )
    if status != 200:
        raise RuntimeError("append")
    return reply["result"]["structuredContent"]


def operation(req):
    op = req["op"]
    if op == "route":
        return request(req["path"], req.get("body"), device=req.get("device", ""))
    if op == "initialize":
        return 200, seed(req["origin"])
    if op == "actual":
        res = call("tools.records.effects")
        return 200, {"effects": res["execution"]["value"]["value"], "color": VERSION}
    if op == "overlap":
        time.sleep(0.25)
        n = int(req["number"])
        reply = append_as_tester(n)
        if reply["execution"]["value"]["value"] != n:
            raise RuntimeError("commit")
        return 200, {"number": n}
    if op == "kill-write":

        def work():
            with contextlib.suppress(Exception):
                append_as_tester(99)

        stall.clear()
        threading.Thread(target=work, daemon=True).start()
        if not stall.wait(5):
            raise RuntimeError("no-active-write")
        process.kill()
        process.wait(5)
        return 200, {"killed": True}
    if op == "interrupt-commit":
        value = append_as_tester(98)
        assert value["execution"]["value"]["value"] == 98
        return 200, {"interrupted": True}
    if op == "wait":
        pending = call("tools.records.guarded")
        record["pending"] = pending["requestId"]
        return 200, {"pending": pending["status"] == "approval-required"}
    if op == "approve":
        decision = admin(
            "/v1/tools/resume",
            {"requestId": record["pending"], "response": {"action": "accept"}},
        )
        return 200, {
            "accepted": decision["status"] == "completed",
            "replayed": decision["status"] != "unavailable",
        }
    if op == "start-consent":
        data = admin("/api/gateway/auth/refresh", {"address": "mail", "mode": "link"})[
            "data"
        ]
        path = urlsplit(data["authUrl"]).path
        headers = {"Origin": record["origin"], "User-Agent": "Link stage browser"}
        code = admin("/v1/browser-login", {})["code"]
        status, meta, _ = request(
            "/session",
            urlencode({"code": code}).encode(),
            browser={**headers, "Content-Type": "application/x-www-form-urlencoded"},
        )
        if status != 200:
            raise RuntimeError("owner-login")
        headers["Cookie"] = {k.lower(): v for k, v in meta.items()}["set-cookie"].split(
            ";"
        )[0]
        status, _, page = request(path, browser=headers)
        if status != 200:
            raise RuntimeError("consent-page")
        csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', page)[1].decode()
        status, meta, _ = request(
            path,
            urlencode({"csrf": csrf}).encode(),
            browser={**headers, "Content-Type": "application/x-www-form-urlencoded"},
        )
        if status != 303:
            raise RuntimeError("consent-start")
        headers = {k.lower(): v for k, v in meta.items()}
        query = parse_qs(urlsplit(headers["location"]).query)
        record["cookie"] = headers["set-cookie"].split(";")[0]
        record["callback"] = {
            "iss": ISSUER,
            "code": secrets.token_hex(16),
            "state": query["state"][0],
        }
        record["challenge"] = query["code_challenge"][0]
        return 200, {"waiting": True}
    if op == "finish-consent":
        _, head, _ = request(
            "/api/oauth/callback?" + urlencode(record["callback"]),
            browser={"Cookie": record["cookie"], "User-Agent": "Link stage browser"},
        )
        return 200, {
            "granted": {k.lower(): v for k, v in head.items()}.get("location")
            == "/api/oauth/connected"
        }
    if op == "rotate":
        old = record["refresh"]
        if not admin("/api/gateway/refresh", {"address": "mail"})["ok"]:
            raise RuntimeError("discovery")
        if not admin(
            "/api/gateway/auth/refresh", {"address": "mail", "mode": "silent"}
        )["ok"]:
            raise RuntimeError("rotate")
        return 200, {"rotated": record["refresh"] != old}
    if op == "read-grant":
        reply = call("tools.mail.user.default.read")
        return 200, {"verified": "grant-verified" in str(reply)}
    if op == "revoke":
        admin("/v1/workspace", {"action": "revoke-all", "member": "tester"})
        return 200, {"device": device()}
    if op == "reconcile":
        return 200, {"device": device()}
    raise RuntimeError("unknown-operation")


def exchange(packet):
    global bound
    op = packet["op"]
    seq = packet["sequence"]
    target = seq + 1
    if not isinstance(seq, int) or seq < 0 or VERSION != packet["color"]:
        raise RuntimeError("identity")
    cold = process is None or process.poll() is not None
    if op == "initialize":
        if seq != 0 or not cold:
            raise RuntimeError("not-empty")
    elif cold or op == "reconcile":
        load(packet["checkpoint"], seq, packet["origin"], op == "reconcile")
    elif bound != seq or record["origin"] != packet["origin"]:
        raise RuntimeError("writer-fenced")
    bound = None
    status, value = operation(packet)
    if op == "kill-write":
        return {"killed": True}
    saved = capture(target)
    rss = int(
        re.search(r"VmRSS:\s+(\d+)", Path(f"/proc/{process.pid}/status").read_text())[1]
    )
    bound = target
    return {
        "sequence": target,
        "checkpoint": saved,
        "cold": cold,
        "rss": rss,
        "status": status,
        "value": value,
        "color": VERSION,
    }


class Service(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        write_json(self, {"color": VERSION, "ready": True})

    def do_POST(self):
        if not hmac.compare_digest(self.headers.get("X-Internal", ""), HOP):
            return write_json(self, {}, 404)
        size = int(self.headers.get("Content-Length", 0))
        if size < 2 or size > 4 * 1024 * 1024:
            return write_json(self, {}, 413)
        try:
            packet = json.loads(self.rfile.read(size))
            with lock:
                if packet["op"] == "sleep":
                    stop()
                    return write_json(self, {"stopped": True})
                return write_json(self, exchange(packet))
        except (
            ValueError,
            OSError,
            TimeoutError,
            sqlite3.Error,
            KeyError,
            AttributeError,
            TypeError,
            IndexError,
            RuntimeError,
            subprocess.SubprocessError,
            AssertionError,
            zlib.error,
            http.client.HTTPException,
        ) as exc:
            # Never return a traceback, a URL, native error text, cookies or a grant.
            code = (
                str(exc)
                if isinstance(exc, RuntimeError)
                and re.fullmatch("[a-z-]{1,32}", str(exc))
                else type(exc).__name__
            )
            write_json(self, {"code": "controller-" + code}, 500)


with http.server.ThreadingHTTPServer(("127.0.0.1", 4555), Fixture) as identity:
    threading.Thread(target=identity.serve_forever, daemon=True).start()
    http.server.ThreadingHTTPServer(("0.0.0.0", 8080), Service).serve_forever()
