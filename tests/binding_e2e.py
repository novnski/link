"""#71. Prove downstream identity, isolated storage and service attribution."""

import concurrent.futures
import http.server
import json
import os
import secrets
import sys
import tempfile
import threading
from collections import Counter

from shared_fixture import Hub

tokens = {
    user: secrets.token_hex(32)
    for user in ("owner", "alex", "sam", "bot", "alex2", "shared")
}
calls = Counter()
sessions = Counter()


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def subject(self):
        return next(
            (
                k
                for k, v in tokens.items()
                if self.headers.get("Authorization") == "Bearer " + v
            ),
            "anonymous",
        )

    def send(self, d):
        data = json.dumps(d).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        user = self.subject()
        calls[(self.path, user)] += 1
        self.send({"user": user})

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        method = req["method"]
        who = self.subject()
        if method == "initialize":
            sessions[who] += 1
            result = {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mock", "version": "1"},
            }
        elif method == "tools/list":
            result = {
                "tools": [
                    {
                        "name": "who",
                        "description": "Show actor " + who,
                        "inputSchema": {"type": "object", "properties": {}},
                        "annotations": {"readOnlyHint": True},
                    }
                ]
            }
        elif method == "tools/call":
            calls[("rpc", who)] += 1
            result = {"content": [{"type": "text", "text": "upstream-" + who}]}
        else:
            self.send_response(202)
            self.end_headers()
            return
        self.send({"jsonrpc": "2.0", "id": req["id"], "result": result})


APP = """
import {defineApp,defineProvider,router,query,mutation,string,secrets,appInterval,object} from "apps";
const api=defineProvider({name:"Mock",hosts:["127.0.0.1"],auth:{token:secrets({fields:object({token:string()})})}});
async function who(c,path){
 const res=await c.fetch("BASE"+path,{headers:{Authorization:"Bearer "+c.user.accounts.demo.fields.token}});
 return (await res.json()).user;
}
export default defineApp({user:{accounts:{demo:api}}},{tools:router({
 who:query({input:object({})},async c=>who(c,"/who")),
 put:mutation({input:object({v:string()}),approval:false},async(c,x)=>{
    await c.sql.exec("CREATE TABLE IF NOT EXISTS demo(value TEXT)");
    await c.sql.exec("INSERT INTO demo VALUES(?)",[x.v]);await c.cache.set("v",x.v);return "ok";
 }),
 get:query({input:object({})},async c=>({sql:await c.sql.exec("SELECT * FROM demo"),cache:await c.cache.get("v")})),
 change:mutation({approval:"Review write",input:object({})},async c=>who(c,"/change"))
}),schedules:{summary:appInterval(86400,async c=>who(c,"/report"))}})
"""
os.umask(0o077)
with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as srv,
    Hub(tmp, sys.argv[1]) as h,
):
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    h.canaries += list(tokens.values())
    base = f"http://127.0.0.1:{srv.server_port}"
    with h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
        h.admin(
            "/v1/apps",
            {
                "name": "Fixture",
                "slug": "fixture",
                "files": [{"path": "index.ts", "content": APP.replace("BASE", base)}],
            },
        )
        h.admin(
            "/api/gateway/manage",
            {
                "action": "add",
                "slug": "remote",
                "config": {
                    "label": "Remote",
                    "transport": "http",
                    "endpoint": base + "/rpc",
                    "values": {"token": tokens["owner"]},
                    "placements": [
                        {
                            "variable": "token",
                            "carrier": "header",
                            "name": "Authorization",
                            "prefix": "Bearer ",
                        }
                    ],
                },
            },
        )
        h.cli("refresh", "remote")
        h.admin(
            "/v1/apps/import/openapi",
            {
                "name": "Rest",
                "slug": "rest",
                "spec": json.dumps(
                    {
                        "openapi": "3.0.3",
                        "servers": [{"url": base}],
                        "paths": {"/rest": {"get": {"operationId": "who"}}},
                    }
                ),
                "headers": {"Authorization": "Bearer " + tokens["owner"]},
            },
        )
        h.cli("profiles", "create", "worker", "--allow", "fixture,remote,rest")

        def enabled(slug):
            return h.admin("/v1/schedules?app=" + slug)["schedules"][0]["enabled"]

        assert enabled("fixture")
        h.cli("workspace", "init")
        h.check("personal schedules paused on sharing", not enabled("fixture"))
        h.admin(
            "/v1/apps",
            {
                "name": "Scheduled",
                "slug": "scheduled",
                "files": [{"path": "index.ts", "content": APP.replace("BASE", base)}],
            },
        )
        h.check("new shared schedules start disabled", not enabled("scheduled"))
        prov = h.admin("/v1/apps/fixture")["providers"][0]["providerId"]
        accounts = {
            n: h.admin(
                "/v1/accounts",
                {
                    "label": "private-label-" + n,
                    "provider": prov,
                    "method": "token",
                    "fields": {"token": v},
                },
            )["id"]
            for n, v in tokens.items()
        }
        h.admin(
            "/v1/accounts/link",
            {
                "app": "fixture",
                "scope": "user",
                "requirement": "demo",
                "account": accounts["owner"],
            },
        )
        clients = {}

        def allow(who, acc):
            h.cli(
                "policy",
                "set",
                "member:" + who,
                "account",
                accounts[acc],
                "--effect",
                "allow",
            )

        def bind(who, which, app="fixture", kind="personal", status=200):
            return h.admin(
                "/v1/bindings",
                {
                    "action": "set",
                    "app": app,
                    "subject": who,
                    "requirement": "demo" if app == "fixture" else "remote",
                    "account": accounts[which],
                    "kind": kind,
                },
                status=status,
            )

        def call(user, op, app="fixture", **payload):
            result = h.rpc(
                clients[user]["token"],
                "tools/call",
                {
                    "name": "call",
                    "arguments": {
                        "calls": {"path": f"tools.{app}.{op}", "input": payload}
                    },
                },
            )["result"]
            h.clean(json.dumps(result))
            assert "private-label" not in str(result)
            return result["structuredContent"]

        def val(user, op, **kw):
            return call(user, op, **kw)["execution"]["value"]["value"]

        for user in ("alex", "sam", "bot"):
            h.cli(
                "workspace",
                "add",
                user,
                "--role",
                "service" if user == "bot" else "member",
            )
            clients[user] = h.enroll(user, "device-" + user)
            for app in ["fixture", "remote", "rest"]:
                h.cli(
                    "policy", "set", "member:" + user, "app", app, "--effect", "allow"
                )
            assert "AccountRequired" in str(call(user, "who"))
            allow(user, user)
            kind = "service" if user == "bot" else "personal"
            bind(user, user, kind=kind)
            bind(user, user, app="remote", kind=kind)
            bind(user, user, app="rest", kind=kind)
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            h.check(
                "actual user identities",
                list(pool.map(lambda user: val(user, "who"), ["alex", "sam"]))
                == ["alex", "sam"],
            )
        for user in ("alex", "sam"):
            val(user, "put", v=user)
            h.check(
                "OpenAPI identity " + user,
                user in str(val(user, "who", app="rest"))
                and calls[("/rest", user)] == 1
                and not calls[("/rest", "owner")],
            )
            catalog = h.rpc(
                clients[user]["token"],
                "tools/call",
                {"name": "search", "arguments": {"namespace": "remote"}},
            )
            h.check(
                "scoped discovery " + user,
                "Show actor " + user in str(catalog)
                and "Show actor owner" not in str(catalog),
            )
            for _ in range(2):
                assert "upstream-" + user in str(
                    call(user, "user.default.who", "remote")
                )
        h.check("independent sessions", sessions["alex"] == sessions["sam"] == 1)
        for user in ("alex", "sam"):
            h.check(
                "private state " + user,
                val(user, "get") == {"sql": [{"value": user}], "cache": user},
            )
        old = call("alex", "change")
        h.check("safe approval indicator", "account-" in str(old))
        h.admin(
            "/v1/bindings",
            {
                "action": "rotate",
                "account": accounts["alex"],
                "fields": {"token": tokens["alex2"]},
            },
        )
        h.check(
            "only changed account rotated",
            val("alex", "who") == "alex2" and val("sam", "who") == "sam",
        )
        for user, expected in [("alex", "alex2"), ("sam", "sam")]:
            assert "upstream-" + expected in str(
                call(user, "user.default.who", "remote")
            )
        h.check("session rollover", sessions["alex2"] == 1 and sessions["sam"] == 1)
        h.check(
            "stale review rejected",
            h.rpc(
                clients["alex"]["token"],
                "tools/call",
                {
                    "name": "resume",
                    "arguments": {
                        "requestId": old["requestId"],
                        "response": {"action": "accept"},
                    },
                },
            )["result"]["isError"],
        )
        allow("sam", "alex")
        bind("sam", "alex", status=400)
        for user in ("alex", "sam"):
            h.admin(
                "/v1/bindings",
                {
                    "action": "collection",
                    "subject": user,
                    "app": "fixture",
                    "collection": "team",
                },
            )
        val("alex", "put", v="shared")
        h.check(
            "shared collection",
            val("sam", "get") == {"sql": [{"value": "shared"}], "cache": "shared"},
        )
        for user in ("alex", "sam"):
            allow(user, "shared")
            bind(user, "shared", kind="shared")
            h.check("explicit shared account " + user, val(user, "who") == "shared")
        h.admin(
            "/v1/bindings",
            {
                "action": "unset",
                "subject": "alex",
                "app": "fixture",
                "requirement": "demo",
            },
        )
        h.check(
            "no owner fallback",
            "AccountRequired" in str(call("alex", "who"))
            and not calls[("/who", "owner")],
        )
        h.check("shared data survives", val("sam", "get")["cache"] == "shared")
        plan = {"app": "fixture", "schedule": "summary"}
        h.admin("/v1/bindings", {**plan, "action": "run"}, status=400)
        h.admin(
            "/v1/bindings",
            {**plan, "action": "schedule", "device": clients["bot"]["deviceId"]},
        )
        run = h.admin("/v1/bindings", {**plan, "action": "run"})
        h.check(
            "service attribution",
            run["subject"] == "bot" and calls[("/report", "bot")] == 1,
        )
        h.cli("policy", "remove", "member:bot", "account", accounts["bot"])
        h.admin("/v1/bindings", {**plan, "action": "run"}, status=400)
        h.check(
            "revoked schedule paused",
            calls[("/report", "bot")] == 1 and not calls[("/report", "owner")],
        )
        h.evidence["sessions"] = dict(sessions)
        h.evidence["observed"] = {path + " " + u: n for (path, u), n in calls.items()}
        h.save(sys.argv[2])
    srv.shutdown()
