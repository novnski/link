"""#99. Promote explicit source without mining history or storing fixture data.

Failure matrix: restricted or extra dependencies, invalid types, secret literals,
unbounded calls, wrong fixture output, changing destinations, confirmation races,
cancelled writes, stale permissions on resume, rollback and withdrawal.
"""

import http.server
import json
import os
import re
import secrets
import sqlite3
import sys
import tempfile
import threading
from collections import Counter
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from shared_fixture import Hub

os.umask(0o077)
items = {"orders": "paid", "billing": "59.90", "shipping": "London"}
counts = Counter()
schema_generation = 1
sample = secrets.token_hex(18)
private = secrets.token_hex(25)
identity = secrets.token_hex(20)
content = """
import {defineApp,defineProvider,router,mutation,query,object,string,secrets} from "apps";
const svc=defineProvider({name:"Demo",hosts:["127.0.0.1"],auth:{token:secrets({fields:object({token:string()})})}});
export default defineApp({user:{accounts:{source:svc}}},{tools:router({
 read:query({input:object({id:string()})},async (c,v)=>(await c.fetch("BASE/SLUG?id="+v.id,{headers:{Authorization:"Bearer "+c.user.accounts.source.fields.token}})).json()),
 update:mutation({input:object({id:string()}),approval:false},async(c,v)=>(await c.fetch("BASE/SLUG?id="+v.id,{method:"POST",headers:{Authorization:"Bearer "+c.user.accounts.source.fields.token}})).json())
})})
"""
code = """const order=await tools.orders.read({id:input.order});
const invoice=await tools.billing.read({id:input.order});
const parcel=await tools.shipping.read({id:input.order});
return {state:order.value,total:invoice.value,city:parcel.value,raw:parcel.private};"""
expected = {"state": "paid", "total": "59.90", "city": "London"}


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def run_call(self):
        ok = self.headers.get("Authorization") == "Bearer " + identity
        where = urlsplit(self.path)
        if where.path == "/mcp":
            req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if req["method"] == "tools/call":
                counts["mcp read"] += 1
                assert (
                    req["params"]["name"] == "lookup"
                    and req["params"]["arguments"]["id"] == "A20"
                )
            value = {
                "server/discover": {
                    "supportedVersions": ["2026-07-28"],
                    "capabilities": {"tools": {}},
                },
                "tools/list": {
                    "tools": [
                        {
                            "name": "lookup",
                            "description": "Look up tracking v"
                            + str(schema_generation),
                            "inputSchema": {
                                "type": "object",
                                "properties": {"id": {"type": "string"}},
                                "required": ["id"],
                            },
                            "annotations": {"readOnlyHint": True},
                        }
                    ]
                },
                "tools/call": {"content": [{"type": "text", "text": "in transit"}]},
            }.get(req["method"], {})
            body = json.dumps(
                {"jsonrpc": "2.0", "id": req.get("id"), "result": value}
            ).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        key = parse_qs(where.query)["id"][0]
        name = where.path[1:]
        valid = ok and key == "A20" and name in items
        counts[self.command + " " + name if valid else "unexpected"] += 1
        self.send_response(200 if valid else 403)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(
            json.dumps({"value": items.get(name), "private": private}).encode()
        )

    do_GET = do_POST = run_call


def package(action, *args, who="publisher", fail=False):
    return h.cli(
        "--remote", "work", "packages", action, *args, env=envs[who], fail=fail
    )


def approve(url, action="approve", expect=200):
    uri = urlsplit(url).path
    _, html = h.request(uri, remote=True, headers=browser, raw=True)
    h.clean(html.decode())
    nonce = re.search(rb'name=csrf value="([a-f0-9]+)"', html)[1].decode()
    h.request(
        uri,
        urlencode({"csrf": nonce, "action": action}).encode(),
        remote=True,
        headers=browser,
        status=expect,
        raw=True,
    )
    h.request(uri, remote=True, headers=browser, status=410, raw=True)


def spec(write=False):
    source = (
        code.replace("tools.shipping.read", "tools.shipping.update") if write else code
    )
    calls = [
        {
            "path": f"tools.{name}."
            + ("update" if write and name == "shipping" else "read"),
            "effect": "write" if write and name == "shipping" else "read",
            "accounts": ["source"],
            "destinations": ["127.0.0.1"],
        }
        for name in items
    ]
    return {
        "operation": {
            "source": source,
            "input": {"order": "string"},
            "output": dict.fromkeys(expected, "string"),
            "calls": calls,
            "maxBytes": 256,
        },
        "fixture": {
            "input": {"order": sample},
            "responses": [
                {"value": value, "private": sample} for value in items.values()
            ],
            "expected": expected,
        },
    }


def draft(doc, label, bad=False, name="summary"):
    file = root / (label + ".request")
    file.write_text(json.dumps(doc))
    out = root / (label + ".json")
    result = package(
        "draft", name, "--group", "support", "--file", file, "--out", out, fail=bad
    )
    if bad:
        assert not out.exists()
        return
    assert result["state"] == "draft" and result["calls"] == len(
        doc["operation"]["calls"]
    )
    h.clean(out.read_text())
    h.clean(str(result))
    return out, result


def invoke(plan, args=None, token=None, nested=False):
    path = "tools." + plan["app"] + ".run"
    body = {
        "name": "call",
        "arguments": {
            "calls": {
                "path": path,
                "input": args if args is not None else {"order": "A20"},
            }
        },
    }
    if nested:
        body = {
            "name": "execute",
            "arguments": {
                "code": 'return await tools["' + plan["app"] + '"].run({order:"A20"})'
            },
        }
    value = h.rpc(
        token or consumer, "tools/call", body, endpoint="/mcp?elicitation_mode=browser"
    )
    h.clean(json.dumps(value))
    return value["result"]["structuredContent"]


def install(plan, action="install", name="summary"):
    rev = plan["revision"]
    h.cli("policy", "set", "group:support", "app", plan["app"], "--effect", "allow")
    package(action, name, "--revision", rev, "--accept", rev, who="consumer")


def submit(file, prior="*"):
    return package("publish", "--file", file, "--expected", prior)


def req(path):
    return h.rpc(
        consumer,
        "tools/call",
        {
            "name": "call",
            "arguments": {"calls": {"path": path, "input": {"id": "A20"}}},
        },
    )


with (
    tempfile.TemporaryDirectory(prefix="operation-") as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as provider,
    Hub(tmp, sys.argv[1]) as h,
    h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"),
):
    root = Path(tmp)
    h.canaries.extend([sample, private, identity])
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    base = "http://127.0.0.1:" + str(provider.server_port)
    h.cli("workspace", "init")
    h.cli("profiles", "create", "worker", "--allow", "*")
    h.cli("workspace", "group", "support")
    envs = {}
    for user in ["publisher", "consumer", "other"]:
        h.cli("workspace", "add", user)
        if user != "other":
            h.cli("workspace", "join", user, "--group", "support")
        envs[user] = {
            k: v for k, v in h.env.items() if not k.startswith(("LINK_", "EXECUTOR_"))
        }
        envs[user].update(LINK_KEY_STORAGE="file", LINK_DATA_DIR=str(root / user))
        invite = h.workspace("invite", member=user, profile="worker")["invite"]
        h.cli(
            "remote",
            "add",
            "work",
            h.origin,
            "--device",
            "terminal",
            "--ca-file",
            h.root / "tls.pem",
            env=envs[user],
            stdin=invite,
        )
    h.cli("policy", "set", "member:publisher", "admin", "publish", "--effect", "allow")
    consumer_device = h.enroll("consumer", "agent")
    consumer = consumer_device["token"]
    stranger = h.enroll("other", "agent")["token"]
    head, _ = h.request(
        "/session",
        urlencode({"code": h.cli("browser-login")["code"]}).encode(),
        headers={"Origin": h.origin},
        remote=True,
        raw=True,
    )
    browser = {"Origin": h.origin, "Cookie": head["Set-Cookie"].split(";")[0]}
    for name in items:
        h.admin(
            "/v1/apps",
            {
                "name": name.title(),
                "slug": name,
                "files": [
                    {
                        "path": "index.ts",
                        "content": content.replace("BASE", base).replace("SLUG", name),
                    }
                ],
            },
        )
        h.cli("policy", "set", "group:support", "app", name, "--effect", "allow")
    provider_id = h.admin("/v1/apps/orders")["providers"][0]["providerId"]
    acct = h.admin(
        "/v1/accounts",
        {
            "provider": provider_id,
            "label": "member-only",
            "method": "token",
            "fields": {"token": identity},
        },
    )["id"]
    h.cli("policy", "set", "member:consumer", "account", acct, "--effect", "allow")
    for name in items:
        h.admin(
            "/v1/bindings",
            {
                "action": "set",
                "app": name,
                "subject": "consumer",
                "kind": "personal",
                "requirement": "source",
                "account": acct,
            },
        )
    original = h.rpc(
        consumer,
        "tools/call",
        {
            "name": "execute",
            "arguments": {"code": 'const input={order:"A20"};\n' + code},
        },
    )["result"]["structuredContent"]
    assert original["execution"]["value"]["state"] == "paid" and len(counts) == 3
    counts.clear()
    for label in [
        "injected",
        "unlisted",
        "mismatch",
        "shape",
        "overflow",
        "delegated",
        "destinations",
    ]:
        doc = spec()
        if label == "injected":
            doc["operation"]["source"] += "\n// Authorization: Bearer " + sample
        if label == "unlisted":
            doc["operation"]["source"] = code.replace("billing.read", "orders.update")
        if label == "mismatch":
            doc["fixture"]["expected"] = {}
        if label == "shape":
            doc["fixture"]["input"] = {"order": 45}
        if label == "overflow":
            doc["operation"]["calls"] *= 12
        if label == "delegated":
            doc["operation"]["runAs"] = "publisher"
        if label == "destinations":
            doc["operation"]["calls"][0]["destinations"] = ["*"]
        draft(doc, label, True)
    bad_fixture = spec()
    bad_fixture["operation"]["source"] += "\n// " + sample
    draft(bad_fixture, "leaked-example", True)
    source, first = draft(spec(), "one")
    h.check("synthetic previews isolated from live records", not counts)
    plan = package("preview", "--file", source)
    approved = plan["manifest"]["operation"]
    assert approved["source"] == code and approved["output"] == dict.fromkeys(
        expected, "string"
    )
    h.evidence["schemas"] = plan["manifest"]["toolSchemas"]["run"]
    assert all(
        t["deployment"] and t["accounts"] == ["source"] for t in approved["calls"]
    )
    release = submit(source)
    assert not package("list", who="consumer")["packages"]
    approve(release["reviewUrl"])
    run_target = first["app"] + ".run"
    h.cli("policy", "set", "group:support", "app", first["app"], "--effect", "allow")
    h.cli("policy", "set", "member:consumer", "tool", run_target, "--effect", "deny")
    assert package("plan", "summary", who="consumer")["missing"] == [
        "Request permission for " + run_target
    ]
    h.cli("policy", "remove", "group:support", "app", first["app"])
    h.cli("policy", "set", "member:consumer", "tool", run_target, "--effect", "allow")
    h.check(
        "run-only grant is sufficient",
        not package("plan", "summary", who="consumer")["missing"],
    )
    rev = first["revision"]
    package("install", "summary", "--revision", rev, "--accept", rev, who="consumer")
    assert "paid" not in str(invoke(first, token=stranger)) and not counts
    assert "paid" not in str(invoke(first, {"order": 5})) and not counts
    result = invoke(first)
    h.check(
        "three live providers, exactly projected output",
        result["execution"]["value"]["value"] == expected
        and sorted(counts.values()) == [1, 1, 1],
    )
    h.evidence["replyBytes"] = len(json.dumps(result).encode())
    assert invoke(first, nested=True)["execution"]["value"] == expected
    before = counts.copy()
    h.cli(
        "policy", "set", "member:consumer", "tool", "billing.read", "--effect", "deny"
    )
    assert package("plan", "summary", who="consumer")["missing"] == [
        "Request permission for billing.read"
    ]
    denied = invoke(first)
    assert "billing" in str(denied).lower() or "access" in str(denied).lower()
    assert "59.90" not in str(req("tools.billing.read"))
    h.check("revoked dependency stops entire run before dispatch", counts == before)
    h.cli("policy", "remove", "member:consumer", "tool", "billing.read")
    update, second = draft(spec(True), "two")
    waiting = submit(update, first["revision"])
    assert "update" in str(
        package("preview", "--file", update)["manifest"]["operation"]
    )
    approve(waiting["reviewUrl"], "decline")
    assert package("plan", "summary", who="consumer")["revision"] == first["revision"]
    approve(submit(update, first["revision"])["reviewUrl"])
    install(second, "update")
    decision = invoke(second)
    assert decision["status"] == "approval-required"
    approve(decision["approvalUrl"], "cancel")
    assert not counts["POST shipping"]
    decision = invoke(second)
    h.cli(
        "policy",
        "set",
        "member:consumer",
        "tool",
        "shipping.update",
        "--effect",
        "deny",
    )
    h.request(
        urlsplit(decision["approvalUrl"]).path,
        headers=browser,
        remote=True,
        status=410,
        raw=True,
    )
    h.check(
        "stale review cannot authorize a changed dependency",
        not counts["POST shipping"],
    )
    h.cli("policy", "remove", "member:consumer", "tool", "shipping.update")
    decision = invoke(second)
    at_review = counts.copy()
    approve(decision["approvalUrl"], "accept")
    assert counts["POST shipping"] == 1
    h.check(
        "mid-program approval resumes without redoing reads",
        counts["GET orders"] == at_review["GET orders"]
        and counts["GET billing"] == at_review["GET billing"],
    )
    install(first, "rollback")
    assert invoke(first)["execution"]["value"]["value"] == expected
    assert counts["POST shipping"] == 1
    withdraw = package("withdraw", "summary", "--expected", second["revision"])
    approve(withdraw["reviewUrl"])
    before = counts.copy()
    assert "paid" not in str(invoke(first)) and counts == before
    with sqlite3.connect(h.data / "link.db") as db:
        saved = db.execute("SELECT bundle FROM package_versions").fetchall()
        assert all(
            sample not in s and private not in s and identity not in s for (s,) in saved
        )
    h.check("reviewed rollback, withdrawn operation and no retained examples", True)
    assert h.admin(
        "/api/gateway/manage",
        {
            "action": "add",
            "slug": "tracking",
            "config": {"transport": "http", "endpoint": base + "/mcp"},
        },
    )["ok"]
    h.cli("refresh", "tracking")
    h.cli("access", "tools.tracking.user.default.lookup", "approve")
    h.cli("policy", "set", "group:support", "app", "tracking", "--effect", "allow")
    h.cli(
        "policy",
        "set",
        "group:support",
        "account",
        "saved/tools.tracking.user.default",
        "--effect",
        "allow",
    )
    tracked = {
        "operation": {
            "source": "const status=await tools.tracking.user.default.lookup({id:input.order});return {label:status.data.content[0].text}",
            "calls": [
                {
                    "path": "tools.tracking.user.default.lookup",
                    "effect": "read",
                    "accounts": ["remote"],
                    "destinations": ["127.0.0.1"],
                }
            ],
            "input": {"order": "string"},
            "output": {"label": "string"},
            "maxBytes": 100,
        },
        "fixture": {
            "input": {"order": sample},
            "responses": [
                {"ok": True, "data": {"content": [{"type": "text", "text": "example"}]}}
            ],
            "expected": {"label": "example"},
        },
    }
    release, live = draft(tracked, "saved", name="dispatch")
    approve(submit(release)["reviewUrl"])
    install(live, name="dispatch")
    assert invoke(live)["execution"]["value"]["value"] == {"label": "in transit"}
    schema_generation = 2
    h.cli("refresh", "tracking")
    stale = invoke(live)
    h.check(
        "saved MCP change invalidates prior approval before dispatch",
        counts["mcp read"] == 1
        and stale["status"] == "completed"
        and "changed" in str(stale).lower()
        and "in transit" not in str(stale),
    )
    # A separately reviewed read projection needs its own owner grant. It
    # cannot use a publisher credential, authorize a write or widen raw access.
    h.cli("access", "tools.tracking.user.default.lookup", "approve")
    h.cli(
        "policy",
        "set",
        "member:consumer",
        "tool",
        "tracking.user.default.lookup",
        "--effect",
        "deny",
    )
    h.cli("workspace", "add", "reporter", "--role", "service")
    bot = h.enroll("reporter", "worker")
    for kind, target in [
        ("app", "tracking"),
        ("account", "saved/tools.tracking.user.default"),
    ]:
        h.cli("policy", "set", "member:reporter", kind, target, "--effect", "allow")
    tracked["operation"]["serviceBacked"] = True
    projected, version = draft(tracked, "projection", name="narrow")
    approve(submit(projected)["reviewUrl"])
    install(version, name="narrow")
    denied = invoke(version)
    assert "grant" in str(denied).lower() and counts["mcp read"] == 1
    grant = {
        "action": "grant-operation",
        "revision": version["revision"],
        "device": consumer_device["deviceId"],
        "serviceDevice": bot["deviceId"],
        "lifetime": 600,
    }
    h.admin(
        "/v1/bindings",
        {**grant, "serviceDevice": consumer_device["deviceId"]},
        status=400,
    )
    h.admin("/v1/bindings", grant)
    assert invoke(version)["execution"]["value"]["value"] == {"label": "in transit"}
    other_device = h.enroll("consumer", "other")["token"]
    assert "in transit" not in str(invoke(version, token=other_device))
    assert "in transit" not in str(req("tools.tracking.user.default.lookup"))
    h.admin(
        "/v1/bindings",
        {
            "action": "revoke-operation",
            "revision": version["revision"],
            "device": consumer_device["deviceId"],
        },
    )
    assert "in transit" not in str(invoke(version))
    bad_service = spec(True)
    bad_service["operation"]["serviceBacked"] = True
    draft(bad_service, "service-write", True)
    evidence = str(h.cli("audit", "--limit", "500"))
    h.clean(evidence)
    print(
        "Bound calls",
        counts["mcp read"],
        "grant recorded",
        "operation.grant" in evidence,
        "revoke recorded",
        "operation.revoke" in evidence,
    )
    h.check(
        "explicit read-only service grant scoped to revision and caller",
        counts["mcp read"] == 2
        and "operation.grant" in evidence
        and "operation.revoke" in evidence,
    )
    statuses = package("versions", "summary")["versions"]
    states = {row["state"] for row in statuses}
    h.check(
        "failed, withdrawn and superseded revisions are distinct",
        {"failed", "withdrawn", "superseded"}.issubset(states),
    )
    h.evidence["providerCounts"] = dict(counts)
    h.save(sys.argv[2])
