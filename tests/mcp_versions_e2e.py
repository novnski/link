"""#74. Mixed protocol generations, real CLI bridge, provider calls and optional official client."""

import base64
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

from shared_fixture import Hub

VER = "2026-07-28"
prefix = "io.modelcontextprotocol/"
metadata = {
    prefix + "protocolVersion": VER,
    prefix + "clientInfo": {"name": "test", "version": "1"},
    prefix + "clientCapabilities": {"elicitation": {"form": {}}},
}
APP = """
import {defineApp,router,mutation,object} from "apps";
export default defineApp({},{skills:[{name:"guide",description:"Fixture",content:"Fixture guide"}],tools:router({
 ask:mutation({approval:false,input:object({})},async c=>{
 const ask=message=>c.elicit({message,requestedSchema:{type:"object",properties:{answer:{type:"string"},suffix:{type:"string",default:"!"}},required:["answer"]}});
 const a=await ask("First"); if(a.action!=="accept")return a.action;
 const b=await ask("Second"); if(b.action!=="accept")return b.action;
 await c.fetch("BASE/finish",{method:"POST"});
 return a.content.answer+"-"+b.content.answer+(b.content.suffix || "");
 })
})})
"""
writes = []
upstream = []


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path == "/finish":
            writes.append(1)
            self.send_response(200)
            self.end_headers()
            return
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        m = req["method"]
        upstream.append((self.path, m))
        if self.path == "/native" and m == "initialize":
            self.send_response(400)
            self.end_headers()
            return
        if self.path in ("/current", "/native"):
            assert (
                self.headers.get("Mcp-Method") == m
                and self.headers.get("MCP-Protocol-Version") == VER
            )
            assert req["params"]["_meta"][prefix + "protocolVersion"] == VER
            if m == "tools/call":
                assert self.headers.get("Mcp-Name") == "run"
        elif m == "server/discover":
            self.send_response(404)
            self.end_headers()
            return
        if m == "notifications/initialized":
            self.send_response(202)
            self.end_headers()
            return
        result = {
            "server/discover": {
                "supportedVersions": [VER],
                "capabilities": {"tools": {}},
                "ttlMs": 0,
                "cacheScope": "private",
            },
            "initialize": {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}},
            },
            "tools/list": {
                "tools": [
                    {
                        "name": "run",
                        "inputSchema": {"type": "object"},
                        "annotations": {"readOnlyHint": True},
                    }
                ]
            },
            "tools/call": {
                "content": [{"type": "text", "text": "fixture-response"}],
                "structuredContent": {"proof": 1},
            },
        }[m]
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(
            json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": result}).encode()
        )


def request(i, method, params=None, meta=metadata):
    return {
        "jsonrpc": "2.0",
        "id": i,
        "method": method,
        "params": {**(params or {}), "_meta": meta},
    }


def headers(pkt):
    m = pkt["method"]
    h = {
        "MCP-Protocol-Version": pkt["params"]["_meta"].get(
            prefix + "protocolVersion", VER
        ),
        "Mcp-Method": m,
    }
    if m in ("resources/read", "tools/call", "prompts/get"):
        v = pkt["params"].get("name") or pkt["params"]["uri"]
        h["Mcp-Name"] = (
            v
            if v.isascii()
            else "=?base64?" + base64.b64encode(v.encode()).decode() + "?="
        )
    return h


def reply(prev, idx, name, action="accept"):
    result = prev["result"]
    assert result["resultType"] == "input_required"
    key, item = next(iter(result["inputRequests"].items()))
    assert item["method"] == "elicitation/create" and item["params"]["message"] == name
    result = {
        "requestState": result["requestState"],
        "inputResponses": {key: {"action": action, "content": {"answer": name}}},
    }
    return request(idx, "tools/call", {**call, **result})


call = {
    "name": "call",
    "arguments": {"calls": {"path": "tools.example.ask", "input": {}}},
}
os.umask(0o077)
with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as srv,
    Hub(tmp, sys.argv[1], public=False) as h,
):
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    local = f"http://127.0.0.1:{h.port}"
    base = f"http://127.0.0.1:{srv.server_port}"
    with h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
        h.admin(
            "/v1/apps",
            {
                "name": "Example",
                "slug": "example",
                "files": [{"path": "index.ts", "content": APP.replace("BASE", base)}],
            },
        )

        def rpc(pkt, override=None, status=200, token=None, route="/mcp"):
            meta, data = h.request(
                route,
                pkt,
                token=token or h.owner,
                headers=headers(pkt) if override is None else override,
                status=status,
                raw=True,
            )
            assert "Mcp-Session-Id" not in meta
            r = json.loads(data)
            assert r["id"] == pkt["id"]
            return r

        discover = request(1, "server/discover")
        ping = {"jsonrpc": "2.0", "id": 201, "method": "ping"}
        mixed = [ping, discover]
        rejected = h.request("/mcp", mixed, token=h.owner, status=400)
        h.check(
            "modern HTTP batch rejected as a whole", rejected["error"]["code"] == -32600
        )
        result = rpc(discover)["result"]
        h.check(
            "modern discovery",
            VER in result["supportedVersions"] and result["cacheScope"] == "private",
        )
        h.check(
            "list caches scoped", rpc(request(2, "tools/list"))["result"]["ttlMs"] >= 0
        )
        h.check(
            "uri routing",
            rpc(request(3, "resources/read", {"uri": "skill://example/guide"}))[
                "result"
            ]["contents"][0]["text"]
            == "Fixture guide",
        )
        assert (
            rpc(request(4, "resources/read", {"uri": "skill://example/雪"}))["error"][
                "code"
            ]
            == -32002
        )
        h.check("header mismatch", rpc(discover, {}, 400)["error"]["code"] == -32020)
        h.check(
            "bad route",
            rpc(discover, {**headers(discover), "Mcp-Method": "tools/call"}, 400)[
                "error"
            ]["code"]
            == -32020,
        )
        h.check(
            "unsupported revision",
            rpc(
                request(
                    5,
                    "tools/list",
                    meta={**metadata, prefix + "protocolVersion": "2099-01-01"},
                ),
                status=400,
            )["error"]["code"]
            == -32022,
        )
        h.check(
            "missing metadata",
            rpc(
                request(6, "tools/list", meta={prefix + "protocolVersion": VER}),
                status=400,
            )["error"]["code"]
            == -32602,
        )
        h.check(
            "method error",
            rpc(request(7, "fictional"), status=404)["error"]["code"] == -32601,
        )
        init = h.admin(
            "/mcp",
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": "2025-11-25", "capabilities": {}},
            },
        )
        h.check("legacy unaffected", init["result"]["protocolVersion"] == "2025-11-25")

        def legacy(prompt):
            return h.admin(
                "/mcp",
                {"id": 77, "jsonrpc": "2.0", "method": "tools/call", "params": prompt},
            )["result"]["structuredContent"]

        held = legacy(call)
        first = rpc(request(10, "tools/call", call))
        second = reply(first, 11, "First")
        wrong = json.loads(json.dumps(second))
        wrong["params"]["arguments"]["calls"]["path"] = "tools.example.elsewhere"
        assert rpc(wrong)["error"]["code"] == -32602
        token = h.cli("profiles", "create", "reader", "--allow", "example")["token"]
        assert rpc(second, token=token, route="/mcp/reader")["error"]["code"] == -32602
        nxt = rpc(second)
        stale = rpc(second)
        assert stale["error"]["code"] == -32602
        last = reply(nxt, 12, "Second")
        finished = rpc(last)
        assert (
            finished["result"]["structuredContent"]["execution"]["value"]["value"]
            == "First-Second!"
        )
        assert rpc(last)["error"]["code"] == -32602
        h.check("two rounds, no replay", len(writes) == 1)
        cancel = reply(rpc(request(18, "tools/call", call)), 19, "First", "cancel")
        h.check(
            "cancel",
            rpc(cancel)["result"]["resultType"] == "complete" and len(writes) == 1,
        )
        with subprocess.Popen(
            [h.binary, "mcp"],
            cwd=h.root,
            env=h.env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        ) as proc:

            def stdio(msg):
                proc.stdin.write(json.dumps(msg) + "\n")
                proc.stdin.flush()
                return json.loads(proc.stdout.readline())

            assert stdio(mixed)["error"]["code"] == -32600
            malformed = request(200, "ping", meta={prefix + "clientCapabilities": {}})
            assert stdio(malformed)["error"]["code"] == -32602
            missing_method = request(202, "ping")
            del missing_method["method"]
            assert stdio(missing_method)["error"]["code"] == -32600
            assert stdio(request(203, "invalid\nmethod"))["error"]["code"] == -32602
            notification = {"jsonrpc": "2.0", "method": "notifications/initialized"}
            proc.stdin.write(json.dumps([notification]) + "\n")
            packets = stdio([ping, notification, {**ping, "id": "second"}])
            h.check(
                "stdio proxy recovers and returns each legacy batch request once",
                [p["id"] for p in packets] == [201, "second"]
                and all("result" in p for p in packets),
            )
            assert stdio(discover)["result"]["supportedVersions"][0] == VER
            first = stdio(request(23, "tools/call", call))
            nxt = stdio(reply(first, 24, "First"))
            h.check(
                "modern stdio bridge",
                stdio(reply(nxt, 25, "Second"))["result"]["structuredContent"][
                    "execution"
                ]["value"]["value"]
                == "First-Second!"
                and len(writes) == 2,
            )
            proc.stdin.close()
            proc.wait(6)
        for slug in ("current", "legacy"):
            r = h.admin(
                "/api/gateway/manage",
                {
                    "action": "add",
                    "slug": slug,
                    "config": {"transport": "http", "endpoint": base + "/" + slug},
                },
            )
            assert r["ok"]
            h.cli("refresh", slug)
            r = h.admin(
                "/v1/tools/call",
                {"calls": {"path": f"tools.{slug}.user.default.run", "input": {}}},
            )
            assert (
                "fixture-response" in str(r)
                and upstream.count(("/" + slug, "tools/call")) == 1
            )
        h.check(
            "bounded negotiation",
            ("/current", "initialize") not in upstream
            and ("/legacy", "initialize") in upstream,
        )
        for label in ["First", "Second"]:
            assert held["elicitation"]["message"] == label
            held = legacy(
                {
                    "name": "resume",
                    "arguments": {
                        "requestId": held["requestId"],
                        "response": {"action": "accept", "content": {"answer": label}},
                    },
                }
            )
        h.check(
            "legacy interleaved two rounds",
            held["execution"]["value"]["value"] == "First-Second" and len(writes) == 3,
        )
        h.admin("/v1/apps/import/mcp", {"name": "Native", "url": base + "/native"})
        ran = h.admin(
            "/v1/tools/call", {"calls": {"path": "tools.native.run", "input": {}}}
        )
        h.check(
            "native adapter modern only",
            upstream.count(("/native", "tools/call")) == 1
            and "fixture-response" in str(ran),
        )
        mock = h.root / "modern.py"
        mock.write_text("""
import sys,json
for line in sys.stdin:
    req=json.loads(line)
    method=req["method"]
    response={"jsonrpc":"2.0","id":req["id"]}
    if method=="initialize":
        response["error"]={"code":-32601,"message":"modern"}
    else:
        assert req["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"]=="2026-07-28"
        response["result"]={"server/discover":{"supportedVersions":["2026-07-28"]},
        "tools/list":{"tools":[{"name":"run","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":True}}]},
        "tools/call":{"content":[{"type":"text","text":"stdio-result"}]}}[method]
    print(json.dumps(response),flush=True)
""")
        h.admin(
            "/v1/apps/import/mcp",
            {"name": "Child", "command": sys.executable, "args": [str(mock)]},
        )
        child = h.admin(
            "/v1/tools/call", {"calls": {"path": "tools.child.run", "input": {}}}
        )
        h.check("stdio provider negotiation", "stdio-result" in str(child))
        h.evidence["upstreamMethods"] = upstream
        if "--sdk" in sys.argv:
            sdk = Path(__file__).with_name("mcp_sdk_e2e.mjs").resolve()
            out = subprocess.run(
                ["node", sdk, local + "/mcp"],
                env={**h.env, "FIXTURE_BEARER": h.owner},
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
            )
            if out.returncode:
                h.clean(out.stderr)
                raise AssertionError(out.stderr[:700])
            h.evidence["independent"] = json.loads(out.stdout)
            h.check("SDK side effect", len(writes) == 4)
        h.evidence["writes"] = len(writes)
        h.save(sys.argv[2])
    srv.shutdown()
