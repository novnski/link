"""TLS proxy acceptance for #68 using a disposable profile and two listeners."""

import json
import os
import re
import secrets
import sys
import tempfile
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub

APP = """
import {defineApp,defineProvider,router,query,mutation,object,string,secrets} from "apps";
const svc=defineProvider({name:"Sample",hosts:["example.test"],
 auth:{token:secrets({fields:object({secret:string()})})}});
export default defineApp({user:{accounts:{sample:svc}}},{tools:router({
 write:mutation({approval:"Review",input:object({})},async()=>42),
 test:query({input:object({})},async ctx=>ctx.user.accounts.sample.fields.secret.startsWith("__link_secret"))
})});
"""
rpc = {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}
os.umask(0o077)
with tempfile.TemporaryDirectory() as tmp, Hub(tmp, sys.argv[1]) as h:
    for i, bad in enumerate(
        (
            "http://public.test",
            "https://a.test/x",
            "https://a.test?x",
            "https://x@a.test",
            "https://a.test/#f",
            "https://a.test/../",
            "",
        )
    ):
        h.refuses_start("reject invalid origin " + str(i), LINK_PUBLIC_URL=bad)
    h.refuses_start("unbounded trust denied", LINK_TRUSTED_PROXIES="*")
    h.refuses_start("empty secret denied", LINK_GATEWAY_TOKEN="")
    h.refuses_start(
        "conflicting secret sources denied",
        LINK_GATEWAY_TOKEN_FILE=str(h.root / "control"),
    )
    authority = urlsplit(h.origin).netloc

    def route(name, path, expected, token=None, body=None, headers=None, remote=True):
        meta, data = h.request(
            path,
            body,
            token=token,
            remote=remote,
            status=expected,
            headers=headers,
            raw=True,
        )
        h.clean(data.decode())
        h.evidence[name] = expected
        return meta, data

    h.refuses_start("mapped wildcard denied", LINK_TRUSTED_PROXIES="::ffff:0.0.0.0")
    with h.running(LINK_TRUSTED_PROXIES="::ffff:127.0.0.1"):
        h.check("no injected token persisted", not (h.data / "gateway.token").exists())
        h.check(
            "internal service address",
            json.loads((h.data / "service.json").read_text())["url"]
            == f"http://127.0.0.1:{h.port}",
        )
        h.admin(
            "/v1/apps",
            {
                "name": "setup",
                "slug": "setup",
                "files": [{"path": "index.ts", "content": APP}],
            },
        )
        scoped = h.cli("profiles", "create", "worker", "--allow", "setup")["token"]
        h.canaries.append(scoped)
        for p in ("/api/service", "/api/gateway/catalog", "/v1/status", "/mcp/whoami"):
            route("private " + p, p, 404, h.owner)
        _, data = route("proxy health", "/health", 200)
        h.check("minimal health", json.loads(data) == {"status": "ready"})
        route("no owner bearer at edge", "/mcp", 401, h.owner, rpc)
        route("profile authentication", "/mcp/worker", 401, None, rpc)
        route("non-browser MCP", "/mcp/worker", 200, scoped, rpc)
        route(
            "wrong authority", "/mcp/worker", 403, scoped, rpc, {"Host": "foreign.test"}
        )
        route(
            "cross-origin denied",
            "/mcp/worker",
            403,
            scoped,
            rpc,
            {"Origin": "https://foreign.test"},
        )
        route(
            "invalid forwarding",
            "/mcp/worker",
            403,
            scoped,
            rpc,
            {"Host": authority, "X-Forwarded-Proto": "http"},
            False,
        )
        route(
            "no admin over forwarding",
            "/v1/status",
            403,
            h.owner,
            None,
            {"X-Forwarded-Host": "foreign.test"},
            False,
        )
        result = h.admin(
            "/v1/tools/call",
            {
                "calls": {
                    "path": "tools.link.accounts.createConnectLink",
                    "input": {"app": "setup", "requirement": "sample"},
                }
            },
        )
        url = result["execution"]["value"]["value"]["connectUrl"]
        h.check("link points to TLS listener", url.startswith(h.origin + "/connect/"))
        path = urlsplit(url).path
        meta, page = route("preview", path, 200)
        h.check(
            "private form",
            meta["Cache-Control"] == "no-store"
            and meta["Referrer-Policy"] == "strict-origin",
        )
        csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', page)[1].decode()
        fake = secrets.token_hex(32)
        h.canaries.append(fake)
        form = urlencode({"csrf": csrf, "label": "Demo", "f0": fake}).encode()
        hdr = {"Content-Type": "application/x-www-form-urlencoded"}
        route("browser missing origin", path, 403, None, form, hdr)
        route(
            "browser foreign origin",
            path,
            403,
            None,
            form,
            {**hdr, "Origin": "https://foreign.test"},
        )
        route(
            "missing credential allows retry",
            path,
            400,
            None,
            urlencode({"csrf": csrf, "f0": ""}).encode(),
            {**hdr, "Origin": h.origin},
        )
        route("same-origin form", path, 200, None, form, {**hdr, "Origin": h.origin})
        route("one use", path, 410)
        request = {
            **rpc,
            "method": "tools/call",
            "params": {
                "name": "execute",
                "arguments": {"code": "return await tools.setup.write({})"},
            },
        }
        review = h.request(
            "/mcp/worker?elicitation_mode=browser", request, token=scoped, remote=True
        )["result"]["structuredContent"]
        h.check(
            "approval uses external origin",
            review["approvalUrl"].startswith(h.origin + "/approve/"),
        )
        path = urlsplit(review["approvalUrl"]).path
        _, page = route("approval preview", path, 200)
        csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', page)[1].decode()
        route(
            "invalid JSON allows retry",
            path,
            400,
            None,
            urlencode({"csrf": csrf, "action": "accept", "content": "{"}).encode(),
            {**hdr, "Origin": h.origin},
        )
        route(
            "approval decline",
            path,
            200,
            None,
            urlencode({"csrf": csrf, "action": "decline"}).encode(),
            {**hdr, "Origin": h.origin},
        )
    with h.running(LINK_TRUSTED_PROXIES="192.0.2.9"):
        route("untrusted peer", "/mcp/worker", 403, scoped, rpc)
    with h.running():
        route("same secret after restart", "/v1/status", 200, h.owner, remote=False)
    previous = h.owner
    h.owner = secrets.token_hex(32)
    h.canaries.append(h.owner)
    mount = h.root / "mounted-control"
    mount.write_text(h.owner + "\n")
    del h.env["LINK_GATEWAY_TOKEN"]
    h.refuses_start("missing injected secret")
    h.env["LINK_GATEWAY_TOKEN_FILE"] = str(mount)
    with h.running():
        route("retired secret", "/v1/status", 401, previous, remote=False)
        route("mounted replacement", "/v1/status", 200, h.owner, remote=False)
        route("unaffected client", "/mcp/worker", 200, scoped, rpc)
        result = h.admin(
            "/v1/tools/call", {"calls": {"path": "tools.setup.test", "input": {}}}
        )
        h.check("vault still readable", result["execution"]["value"]["value"] is True)
        app_id = h.admin("/v1/apps/setup")["app"]["id"]
        db_dir = h.data / "app_dbs"
        owned = [
            db_dir / (app_id + scope + suffix)
            for scope in ("", "." + "a" * 64, "." + "b" * 64)
            for suffix in (".db", ".db-wal", ".db-shm")
        ]
        unrelated = [db_dir / (app_id + ".notes.db"), db_dir / (app_id + "2.db")]
        for file in owned + unrelated:
            file.touch()
        h.admin("/v1/apps/setup", method="DELETE")
        h.check(
            "delete removes only app databases and sidecars",
            not any(f.exists() for f in owned) and all(f.exists() for f in unrelated),
        )
    h.save(sys.argv[2])
