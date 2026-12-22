"""#70. Verify policy at the destination rather than trusting the visible catalog."""

import http.client
import http.server
import json
import os
import sys
import tempfile
import threading
from collections import Counter

from shared_fixture import Hub

hits = Counter()
entered = threading.Event()
release = threading.Event()


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        hits[self.path] += 1
        if self.path == "/delay":
            entered.set()
            release.wait(6)
        self.send_response(200)
        self.end_headers()


APP = """
import {defineApp,router,query,mutation,object} from "apps";
export default defineApp({}, {skills:[{name:"billing",description:"manual",content:"instruction-712"},{name:"private",description:"hidden-913",content:"hidden-913"}],
tools:router({
 read:query({input:object({})},async c=>(await c.fetch("BASE/read")).status),
 prompt:query({input:object({})},async c=>c.elicit({message:"Enter a name",requestedSchema:{type:"object",properties:{name:{type:"string"}}}})),
 delay:query({input:object({})},async c=>(await c.fetch("BASE/delay")).status),
 write:mutation({input:object({}),approval:false},async c=>(await c.fetch("BASE/write")).status),
 approve:mutation({input:object({}),approval:"Approve external side effect"},async c=>(await c.fetch("BASE/approve")).status)
})})
"""


def invoke(name, /, **args):
    return {"name": name, "arguments": args}


def message(method, params):
    return {"id": 32, "method": method, "params": params, "jsonrpc": "2.0"}


os.umask(0o077)
with (
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as upstream,
    tempfile.TemporaryDirectory() as home,
    Hub(home, sys.argv[1]) as h,
):
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    with h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
        h.admin(
            "/v1/apps",
            {
                "slug": "sample",
                "name": "Sample",
                "files": [
                    {
                        "path": "index.ts",
                        "content": APP.replace(
                            "BASE", f"http://127.0.0.1:{upstream.server_port}"
                        ),
                    }
                ],
            },
        )
        h.cli("profiles", "create", "worker", "--allow", "sample")
        h.cli("profiles", "create", "reader", "--allow", "sample", "--read-only")
        h.cli("workspace", "init")
        h.cli("workspace", "group", "support")
        for user in ["alex", "sam", "jo"]:
            h.cli("workspace", "add", user)
        h.cli("workspace", "join", "alex", "--group", "support")
        first = h.enroll("alex", "a")
        other = h.enroll("sam", "b")
        reader = h.enroll("jo", "c", "reader")

        def grant(subject, kind, target, effect="allow"):
            h.cli("policy", "set", subject, kind, target, "--effect", effect)

        grant("group:support", "app", "sample")
        grant("member:alex", "tool", "sample.write", "deny")
        grant("group:support", "skill", "app/sample/billing")
        grant("member:sam", "tool", "sample.read")
        grant("member:jo", "app", "sample")
        a, b, r = (d["token"] for d in (first, other, reader))

        def tool(token, name, /, **kw):
            return h.rpc(token, "tools/call", invoke(name, **kw))["result"]

        def paths(t):
            return [v["path"] for v in tool(t, "search")["structuredContent"]["items"]]

        h.check(
            "same endpoint independently scoped",
            set(paths(a))
            == {"tools.sample.read", "tools.sample.approve", "tools.sample.delay", "tools.sample.prompt"}
            and paths(b) == ["tools.sample.read"],
        )
        h.check("read-only hides write", "tools.sample.write" not in paths(r))
        h.check(
            "preview allow",
            h.cli("policy", "preview", first["deviceId"], "tool", "sample.read")[
                "allowed"
            ],
        )
        denied = h.cli("policy", "preview", first["deviceId"], "tool", "sample.write")
        h.check("deny wins", not denied["allowed"] and "deny" in denied["reason"])
        h.check(
            "skill grant",
            "instruction-712" in str(tool(a, "skills", app="sample", name="billing")),
        )
        for token in [a, b]:
            h.check(
                "private instruction hidden",
                "hidden-913" not in str(tool(token, "skills"))
                and "hidden-913"
                not in str(
                    h.rpc(token, "resources/read", {"uri": "skill://sample/private"})
                ),
            )
        h.check(
            "other group cannot read instructions",
            "instruction-712"
            not in str(h.rpc(b, "resources/read", {"uri": "skill://sample/billing"})),
        )
        h.check(
            "describe filtered",
            not tool(a, "describe", paths=["tools.sample.write"])["structuredContent"][
                "items"
            ],
        )
        initial = paths(b)
        grant("device:" + other["deviceId"], "tool", "sample.read", "deny")
        h.check("device restriction", not paths(b) and "tools.sample.read" in paths(a))
        h.cli("policy", "remove", "device:" + other["deviceId"], "tool", "sample.read")
        h.check("device restriction removed", paths(b) == initial)
        visible = tool(b, "skills")["structuredContent"]
        grant("member:alex", "skill", "app/sample/private")
        h.check(
            "other skill grant hidden",
            visible == tool(b, "skills")["structuredContent"],
        )
        h.check(
            "hidden search count unchanged",
            not tool(b, "search", query="hidden")["structuredContent"]["items"],
        )
        h.check(
            "filtered search works",
            bool(tool(b, "search", query="read")["structuredContent"]["items"]),
        )
        for mode in ("codemode", "per-app", "direct"):
            for transport in ("http", "stdio"):

                def run(t, which, mode=mode, transport=transport):
                    params = {
                        "codemode": invoke(
                            "call", calls={"path": "tools.sample." + which, "input": {}}
                        ),
                        "per-app": invoke("sample", tool=which, input={}),
                        "direct": invoke("sample__" + which),
                    }[mode]
                    if transport == "http":
                        return h.rpc(
                            t, "tools/call", params, endpoint="/mcp?tool_mode=" + mode
                        )
                    env = {
                        "PATH": os.environ["PATH"],
                        "HOME": str(h.root),
                        "LINK_DATA_DIR": str(h.root / "client"),
                        "LINK_SERVER_TOKEN": t,
                    }
                    return h.cli(
                        "--server",
                        f"http://127.0.0.1:{h.port}",
                        "mcp",
                        "--tool-mode",
                        mode,
                        env=env,
                        stdin=json.dumps(message("tools/call", params)) + "\n",
                    )

                start = hits["/read"]
                assert "200" in str(run(a, "read"))
                run(a, "write")
                run(r, "write")
                h.check(
                    mode + " " + transport,
                    hits["/read"] == start + 1 and hits["/write"] == 0,
                )
        tool(
            a,
            "call",
            calls=[
                {"path": "tools.sample.read", "input": {}},
                {"path": "tools.sample.write", "input": {}},
            ],
        )
        tool(a, "execute", code="return await tools.sample.write({})")
        h.check("nested checks", hits["/write"] == 0)
        pending = tool(a, "call", calls={"path": "tools.sample.approve", "input": {}})[
            "structuredContent"
        ]["requestId"]
        conn = http.client.HTTPConnection("127.0.0.1", h.port, timeout=6)
        endpoint = "/mcp?elicitation_mode=native"
        hdr = {
            "Authorization": "Bearer " + a,
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
        conn.request(
            "POST",
            endpoint,
            json.dumps(
                message(
                    "initialize",
                    {
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"elicitation": {"form": {}}},
                    },
                )
            ),
            hdr,
        )
        response = conn.getresponse()
        hdr["Mcp-Session-Id"] = response.headers["mcp-session-id"]
        response.read()
        conn.request(
            "POST",
            endpoint,
            json.dumps(
                message(
                    "tools/call",
                    invoke("call", calls={"path": "tools.sample.approve", "input": {}}),
                )
            ),
            hdr,
        )
        stream = conn.getresponse()
        assert stream.status == 200 and stream.readline().startswith(b"event:")
        packet = json.loads(stream.readline().removeprefix(b"data: "))
        pause = packet["result"]["structuredContent"]
        h.check("actor approval stays available for review",
                pause["status"] == "approval-required" and pause["requestId"].startswith("apr_"))
        stream.read()
        conn.request("POST", endpoint, json.dumps(message(
            "tools/call", invoke("call", calls={"path": "tools.sample.prompt", "input": {}})
        )), hdr)
        stream = conn.getresponse()
        assert stream.status == 200 and stream.readline().startswith(b"event:")
        assert b"elicitation/create" in stream.readline()
        assert not stream.readline().strip()
        job = h.rpc(
            a,
            "tools/call",
            {
                **invoke(
                    "execute",
                    code="await tools.sample.delay({});return await tools.sample.approve({})",
                ),
                "task": {"ttl": 60000},
            },
        )["result"]["task"]["taskId"]
        assert entered.wait(5)
        try:
            h.cli("workspace", "leave", "alex", "--group", "support")
        finally:
            release.set()
        h.check("old stream ends", not stream.read())
        conn.close()
        h.check(
            "old request denied",
            tool(a, "resume", requestId=pending, response={"action": "accept"}).get(
                "isError"
            )
            is True,
        )
        h.check("old task denied", "error" in h.rpc(a, "tasks/result", {"taskId": job}))
        h.check(
            "revocation only affects member",
            not paths(a) and paths(b) == ["tools.sample.read"],
        )
        assert hits["/write"] == hits["/approve"] == 0
        h.evidence["upstream"] = {
            k: hits["/" + k] for k in ["read", "delay", "write", "approve"]
        }
        h.save(sys.argv[2])
    upstream.shutdown()
