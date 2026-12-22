"""#72. Correlate real batch/JS approval and dispatch without exposing data."""

import json
import os
import secrets
import sqlite3
import sys
import tempfile

from shared_fixture import Hub

os.umask(0o077)
with tempfile.TemporaryDirectory() as tmp, Hub(tmp, sys.argv[1]) as h:
    canary = "private-" + secrets.token_hex(10)
    h.canaries.append(canary)
    app = """
import {defineApp,defineProvider,router,query,mutation,object,string,secrets} from "apps";
const svc=defineProvider({name:"Mock",hosts:["example.test"],auth:{token:secrets({fields:object({key:string()})})}});
export default defineApp({user:{accounts:{demo:svc}}},{tools:router({
 read:query({input:object({})},async()=>1),
 hidden:mutation({approval:false,input:object({})},async()=>0),
 edit:mutation({approval:"Review",input:object({text:string()})},async(c,x)=>x.text),
 gated:mutation({input:object({}),approval:async c=>{
   const first=await c.elicit({message:"First"});
   const second=await c.elicit({message:"Second"});
   return "Review "+first.action+" and "+second.action;
 }},async c=>(await c.elicit({message:"After approval"})).content.answer)
})});
"""

    def page(token=None, **kw):
        path = "/v1/audit?" + "&".join(k + "=" + str(v) for k, v in kw.items())
        return h.request(path, remote=bool(token), token=token or h.owner)

    with h.running(LINK_ACTIVITY="off"):
        h.check("personal logging unchanged", not h.cli("audit")["enabled"])
        h.cli("workspace", "init")
        h.admin(
            "/v1/apps",
            {
                "name": "Example",
                "slug": "example",
                "files": [{"path": "index.ts", "content": app}],
            },
        )
        prov = h.admin("/v1/apps/example")["providers"][0]["providerId"]
        acc = h.admin(
            "/v1/accounts",
            {
                "provider": prov,
                "method": "token",
                "label": canary,
                "fields": {"key": canary},
            },
        )["id"]
        h.cli("profiles", "create", "worker", "--allow", "example")
        h.cli("workspace", "add", "alex")
        h.cli("workspace", "add", "lead")
        a = h.enroll("alex", "laptop")
        lead = h.enroll("lead", "review")

        def grant(who, kind, target):
            h.cli("policy", "set", "member:" + who, kind, target, "--effect", "allow")

        grant("alex", "account", acc)
        grant("alex", "tool", "example.edit")
        grant("alex", "tool", "example.gated")
        grant("alex", "tool", "example.read")
        grant("lead", "admin", "audit")
        h.admin(
            "/v1/bindings",
            {
                "action": "set",
                "subject": "alex",
                "kind": "personal",
                "app": "example",
                "requirement": "demo",
                "account": acc,
            },
        )
        h.request("/v1/audit", remote=True, token=a["token"], status=403)

        def invoke(op, args):
            return h.rpc(a["token"], "tools/call", {"name": op, "arguments": args})[
                "result"
            ]["structuredContent"]

        invoke("call", {"calls": {"path": "tools.example.hidden", "input": {}}})
        batch = invoke(
            "call",
            {
                "calls": [
                    {"path": "tools.example.read", "input": {}},
                    {"path": "tools.example.edit", "input": {"text": canary}},
                ]
            },
        )
        js = invoke(
            "execute",
            {
                "code": 'await tools.example.read({}); return await tools.example.edit({text:"'
                + canary
                + '"})'
            },
        )
        ids = [batch["execution"]["value"][1]["requestId"], js["requestId"]]
        for i in ids:
            r = h.admin("/v1/approvals/" + i, {"action": "accept"})
            assert r["execution"]["ok"]
        rows = []
        cursor = 0
        while True:
            part = page(lead["token"], limit=4, after=cursor)
            assert len(part["events"]) <= 4
            rows.extend(part["events"])
            if not part["next"]:
                break
            assert part["next"] > cursor
            cursor = part["next"]
        h.clean(json.dumps(rows))
        h.check(
            "pages stable", len(rows) > 8 and len({r["id"] for r in rows}) == len(rows)
        )
        h.check("local activity off", h.admin("/v1/activity")["calls"] == [])
        h.clean(json.dumps(h.admin("/v1/diagnostics")))
        denied = [r for r in rows if r["operation"] == "tools.example.hidden"]
        h.check(
            "denied never dispatched",
            any(r["outcome"] == "denied" for r in denied)
            and not any(r["outcome"] == "dispatched" for r in denied),
        )
        for i in ids:
            approval = next(
                r for r in rows if r["decision"] == i and r["outcome"] == "approved"
            )
            timeline = [r for r in rows if r["trace"] == approval["trace"]]
            h.check(
                "who reviewed " + str(ids.index(i)),
                approval["reviewer"] == "local" and approval["subject"] == "alex",
            )
            assert any(
                r["operation"] == "tools.example.read" and r["outcome"] == "completed"
                for r in timeline
            )
            assert any(
                r["operation"] == "tools.example.edit"
                and r["outcome"] == "completed"
                and r["reviewer"] == "local"
                and r["accounts"][0].startswith("account-")
                for r in timeline
            )
            h.evidence["timeline " + str(ids.index(i))] = [
                (r["operation"], r["outcome"]) for r in timeline
            ]

        def resume(pause, action, **content):
            return invoke(
                "resume",
                {
                    "requestId": pause["requestId"],
                    "response": {"action": action, "content": content},
                },
            )

        for mode, args in [
            ("execute", {"code": "return await tools.example.gated({})"}),
            ("call", {"calls": {"path": "tools.example.gated", "input": {}}}),
        ]:
            for action in ("accept", "decline", "cancel"):
                one = invoke(mode, args)
                assert one["elicitation"]["message"] == "First"
                two = resume(one, action)
                assert two["elicitation"]["message"] == "Second"
                gate = resume(two, "accept", answer="before")
                assert gate["status"] == "approval-required"
                assert gate["elicitation"]["message"] == f"Review {action} and accept"
                assert h.rpc(
                    a["token"],
                    "tools/call",
                    {
                        "name": "resume",
                        "arguments": {
                            "requestId": gate["requestId"],
                            "response": {"action": "accept"},
                        },
                    },
                )["result"]["isError"]
                after = h.admin(
                    "/v1/approvals/" + gate["requestId"], {"action": "accept"}
                )
                assert after["elicitation"]["message"] == "After approval"
                done = resume(after, "accept", answer="after")["execution"]
                assert done["ok"] and "after" in str(done["value"])
            h.check(
                mode + " form answers never grant approval or leak into the handler",
                True,
            )

        stale = invoke(
            "execute", {"code": 'return await tools.example.edit({text:"old"})'}
        )
        h.admin(
            "/v1/apps/example/deploy",
            {
                "files": [
                    {"path": "index.ts", "content": app.replace("Review", "New review")}
                ]
            },
        )
        result = h.admin("/v1/approvals/" + stale["requestId"], {"action": "accept"})
        h.check(
            "redeployment invalidates a code approval",
            result["status"] == "unavailable",
        )
        h.cli("policy", "remove", "member:lead", "admin", "audit")
        h.request("/v1/audit", remote=True, token=lead["token"], status=403)
        h.check("revoked auditor denied", True)
        with sqlite3.connect(h.data / "link.db") as c:
            c.execute("UPDATE workspace_audit SET created=1 WHERE id=1")
            c.execute(
                "CREATE TRIGGER no_audit BEFORE INSERT ON workspace_audit BEGIN SELECT RAISE(ABORT,'offline'); END"
            )
        h.check("failed audit reported", not h.cli("audit", "--health")["healthy"])
        assert h.cli("workspace", "add", "must-not-exist", fail=True)
        with sqlite3.connect(h.data / "link.db") as c:
            c.execute("DROP TRIGGER no_audit")
        h.check(
            "audit required", "must-not-exist" not in str(h.cli("workspace", "list"))
        )
        h.cli("workspace", "add", "safe")
    with h.running(LINK_ACTIVITY="off"):
        again = h.cli("audit", "--limit", "500")
        h.clean(json.dumps(again))
        h.check(
            "retained on restart",
            any(v["outcome"] == "approved" for v in again["events"]),
        )
        h.check("expiry enforced", all(v["id"] > 1 for v in again["events"]))
        h.save(sys.argv[2])
