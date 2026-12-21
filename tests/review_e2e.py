"""#73. TLS browser redemption across restarts with separate request and review actors."""

import concurrent.futures
import http.server
import json
import os
import re
import secrets
import sqlite3
import sys
import tempfile
import threading
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub

writes = []


class Sink(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        writes.append(True)
        self.send_response(200)
        self.end_headers()


APP = """
import {defineApp,router,mutation,string,object} from "apps";
export default defineApp({}, {tools:router({
 send:mutation({approval:"Review this change",input:object({secret:string()})},async c=>(await c.fetch("BASE/send",{method:"POST"})).status)
})})
"""
SETUP = """
import {defineApp,defineProvider,router,query,object,string,secrets} from "apps";
const svc=defineProvider({name:"Demo",hosts:["example.test"],auth:{token:secrets({fields:object({secret:string()})})}});
export default defineApp({user:{accounts:{sample:svc}}},{tools:router({test:query({input:object({})},async ctx=>ctx.user.accounts.sample.fields.secret.startsWith("__link_secret"))})});
"""
os.umask(0o077)
with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Sink) as sink,
    Hub(tmp, sys.argv[1]) as h,
):
    threading.Thread(target=sink.serve_forever, daemon=True).start()
    h.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    private = secrets.token_hex(26)
    h.canaries.append(private)

    def view(path, cookie="", fields=None, status=200, origin=None):
        headers = {
            "Cookie": cookie,
            "Content-Type": "application/x-www-form-urlencoded",
            "Origin": origin or h.origin,
        }
        meta, page = h.request(
            path,
            urlencode(fields).encode() if fields is not None else None,
            remote=True,
            headers=headers,
            raw=True,
            status=status,
        )
        h.clean(page.decode())
        return meta, page.decode()

    def login(token=None):
        if token:
            secret = h.request("/v1/browser-login", {}, token=token, remote=True)[
                "code"
            ]
        else:
            secret = h.cli("browser-login")["code"]
        h.canaries.append(secret)
        meta, _ = view("/session", fields={"code": secret})
        cookie = meta["Set-Cookie"]
        assert all(
            k in cookie
            for k in ["__Host-", "HttpOnly", "Secure", "Path=/", "SameSite=Strict"]
        )
        view("/session", fields={"code": secret}, status=401)
        return cookie.split(";")[0]

    def csrf(path, cookie):
        return re.search(r'name=csrf value="([a-f0-9]+)"', view(path, cookie)[1])[1]

    def create(js=False):
        args = (
            {
                "name": "execute",
                "arguments": {
                    "code": 'return await tools.demo.send({secret:"' + private + '"})'
                },
            }
            if js
            else {
                "name": "call",
                "arguments": {
                    "calls": {"path": "tools.demo.send", "input": {"secret": private}}
                },
            }
        )
        r = h.rpc(
            requester, "tools/call", args, endpoint="/mcp?elicitation_mode=browser"
        )["result"]["structuredContent"]
        h.canaries.append(r["approvalUrl"])
        return urlsplit(r["approvalUrl"]).path, r["requestId"]

    with h.running():
        for name, source in [
            ("demo", APP.replace("BASE", f"http://127.0.0.1:{sink.server_port}")),
            ("connect", SETUP),
        ]:
            h.admin(
                "/v1/apps",
                {
                    "name": name,
                    "slug": name,
                    "files": [{"path": "index.ts", "content": source}],
                },
            )
        h.cli("profiles", "create", "worker", "--allow", "demo")
        h.cli("workspace", "init")
        for name in ("alex", "riley", "stranger"):
            h.cli("workspace", "add", name)
        h.cli("policy", "set", "member:alex", "tool", "demo.send", "--effect", "allow")
        h.cli("policy", "set", "member:riley", "admin", "review", "--effect", "allow")
        requester = h.enroll("alex", "agent")["token"]
        riley = h.enroll("riley", "phone")
        reviewer = login(riley["token"])
        wrong = login(h.enroll("stranger", "phone")["token"])
        owner = login()
        path, request = create()
        code_path, _ = create(True)
        view(path, status=401)
        view(path, wrong, status=403)
        form = {"csrf": csrf(path, reviewer), "action": "accept"}
        h.check("preview is inert", csrf(path, reviewer) == form["csrf"] and not writes)
        view(path, reviewer, form, status=403, origin="https://foreign.test")
        view(path, reviewer, {"action": "accept", "csrf": "bad"}, status=403)
        h.check(
            "requester cannot self-approve",
            h.rpc(
                requester,
                "tools/call",
                {
                    "name": "resume",
                    "arguments": {
                        "requestId": request,
                        "response": {"action": "accept"},
                    },
                },
            )["result"]["isError"],
        )
        setup = h.admin(
            "/v1/tools/call",
            {
                "calls": {
                    "path": "tools.link.accounts.createConnectLink",
                    "input": {"app": "connect", "requirement": "sample"},
                }
            },
        )["execution"]["value"]["value"]["connectUrl"]
        connect = urlsplit(setup).path
        view(connect, reviewer, status=403)
        with sqlite3.connect(h.data / "link.db") as c:
            h.clean(str(c.execute("SELECT * FROM web_capabilities").fetchall()))
    with h.running():
        view(code_path, reviewer, status=410)
        view(
            connect,
            owner,
            {"csrf": csrf(connect, owner), "f0": private, "label": "fixture"},
        )
        ok = h.admin(
            "/v1/tools/call", {"calls": {"path": "tools.connect.test", "input": {}}}
        )
        h.check(
            "account setup from different browser",
            ok["execution"]["value"]["value"] is True,
        )

        def redeem(_):
            return h.request(
                path,
                urlencode(form).encode(),
                headers={
                    "Content-Type": "application/x-www-form-urlencoded",
                    "Origin": h.origin,
                    "Cookie": reviewer,
                },
                remote=True,
                status=(200, 410),
                raw=True,
            )[1]

        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            answers = list(pool.map(redeem, [1, 2]))
        h.check(
            "single claim",
            sum(b"Decision recorded" in ans for ans in answers) == 1
            and len(writes) == 1,
        )
        view(path, reviewer, status=410)
    with h.running():
        collect = {"name": "resume", "arguments": {"requestId": request}}
        h.check(
            "receipt survives restart",
            h.rpc(requester, "tools/call", collect)["result"]["structuredContent"][
                "execution"
            ]["ok"],
        )
        assert h.rpc(requester, "tools/call", collect)["result"].get("isError")
        p, _ = create()
        view(p, reviewer, {"csrf": csrf(p, reviewer), "action": "decline"})
        p, _ = create()
        with sqlite3.connect(h.data / "link.db") as c:
            c.execute("UPDATE web_capabilities SET expires=0")
        view(p, reviewer, status=410)
        p, _ = create()
        before = {"csrf": csrf(p, reviewer), "action": "accept"}
        changed = APP.replace("BASE", f"http://127.0.0.1:{sink.server_port}").replace(
            "Review this change", "Check the new version"
        )
        h.admin(
            "/v1/apps/demo/deploy",
            {"files": [{"path": "index.ts", "content": changed}]},
        )
        view(p, reviewer, before, status=410)
        h.check("changed deployment rejected", len(writes) == 1)
        p, _ = create()
        stale = {"csrf": csrf(p, reviewer), "action": "accept"}
        h.cli("policy", "remove", "member:riley", "admin", "review")
        view(p, reviewer, stale, status=403)
        h.cli("policy", "remove", "member:alex", "tool", "demo.send")
        view(p, owner, status=410)
        h.check("decline, expiry and revocation stop writes", len(writes) == 1)
        data = h.cli("audit", "--limit", "500")
        h.clean(json.dumps(data))
        approved = [
            r
            for r in data["events"]
            if r["outcome"] == "approved" and r["decision"] == request
        ]
        h.check(
            "named independent reviewer",
            len(approved) == 1
            and approved[0]["reviewer"] == "riley"
            and approved[0]["subject"] == "alex",
        )
        h.evidence["actualWrites"] = len(writes)
        h.save(sys.argv[2])
    sink.shutdown()
