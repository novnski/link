"""#100 durable workflow failure matrix, real daemon processes and synthetic delivery.

Fail on replay of committed reads, loss of a deferred step, replay of a review,
automatic retries of uncertain writes, missing account attribution or surviving
authority after a policy, account, deployment or restore change. Control-plane
timelines must never contain provider bodies, credentials or delivery keys.
"""

import concurrent.futures
import contextlib
import http.server
import json
import os
import re
import secrets
import sqlite3
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from shared_fixture import Hub

os.umask(0o077)
secret = secrets.token_hex(24)
private = secrets.token_hex(24)
accepted = threading.Event()
release = threading.Event()
reads = Counter()
deliveries = Counter()
attempts = []
keys = {}
APP = """
import {defineApp,defineProvider,router,query,mutation,string,secrets,object,appInterval,appCron} from "apps";
const api=defineProvider({name:"Ship",hosts:["127.0.0.1"],auth:{token:secrets({fields:object({token:string()})})}});
export default defineApp({user:{accounts:{sender:api}}},{tools:router({
 lookup:query({input:object({mode:string()})},async(c,v)=>(await c.fetch("BASE/lookup?mode="+v.mode,{headers:{Authorization:"Bearer "+c.user.accounts.sender.fields.token}})).json()),
 ship:mutation({input:object({mode:string(),key:string()}),approval:false},async(c,v)=>(await c.fetch("BASE/delivery?mode="+v.mode,{method:"POST",headers:{Authorization:"Bearer "+c.user.accounts.sender.fields.token,"Idempotency-Key":v.key}})).json())
}),schedules:{daily:appCron("0 0 * * *",async()=>1),interval:appInterval(86400,async()=>1)}})
"""


class Endpoint(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, value):
        assert self.headers["Authorization"] == "Bearer " + secret
        payload = json.dumps({**value, "private": private}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        with contextlib.suppress(ConnectionResetError, BrokenPipeError):
            self.wfile.write(payload)

    def do_GET(self):
        mode = parse_qs(urlsplit(self.path).query)["mode"][0]
        reads[mode] += 1
        if mode == "transient" and reads[mode] == 1:
            return self.send({"status": "retry"})
        if mode == "permanent":
            return self.send({"status": "permanent"})
        if mode == "exhaust":
            return self.send({"status": "retry"})
        return self.send({"status": "ok", "data": {"mode": mode, "sensitive": private}})

    def do_POST(self):
        mode = parse_qs(urlsplit(self.path).query)["mode"][0]
        key = self.headers["Idempotency-Key"]
        assert re.fullmatch("[a-f0-9]{64}", key)
        attempts.append(mode)
        assert keys.setdefault(mode, key) == key
        if mode == "safe-retry" and attempts.count(mode) == 1:
            return self.send({"status": "not_delivered"})
        if mode == "unknown" and attempts.count(mode) == 1:
            return self.send({"status": "unknown"})
        deliveries[mode] += 1
        if mode == "crash":
            accepted.set()
            release.wait(12)
        self.send({"status": "ok", "data": {"receipt": private}})


def command(op, **data):
    return h.admin("/v1/workflows", {"action": op, **data})


def refuse(op, **data):
    h.admin("/v1/workflows", {"action": op, **data}, status=(400, 403, 409), raw=True)


def define(name, steps, **opts):
    doc = {
        "version": 1,
        "name": name,
        "app": "orders",
        "device": bot["deviceId"],
        "fields": ["mode"],
        "destinations": ["127.0.0.1"],
        "steps": steps,
        "lifetimeMs": 60000,
        **opts,
    }
    value = h.cli(
        "workflow",
        "--file",
        "-",
        stdin=json.dumps({"action": "define", "definition": doc, "expected": "*"}),
    )
    assert value["name"] == name and len(value["revision"]) == 64
    revisions[name] = value["revision"]
    return value


def start(name, mode, **fields):
    return command(
        "start", name=name, revision=revisions[name], input={"mode": mode}, **fields
    )["id"]


def lookup(run):
    value = command("status", run=run)
    h.clean(json.dumps(value))
    return value


def wait(run, expected, timeout=12):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = lookup(run)
        if value["state"] == expected:
            return value
        if value["state"] in (
            "completed",
            "failed",
            "cancelled",
            "expired",
            "skipped",
            "uncertain",
        ):
            raise AssertionError((expected, value["state"], value.get("reason")))
        time.sleep(0.055)
    raise AssertionError(("waiting", expected, value["state"], value.get("reason")))


def record(label, run, state):
    item = wait(run, state)
    history = command("history", run=run)["history"]
    assert history[-1]["state"] == state
    assert all(
        r["actor"] == "worker" and r["accounts"] == item["accounts"] for r in history
    )
    proof[label] = {
        "states": [r["state"] for r in history],
        "attempts": [r["attempt"] for r in history],
        "checkpointCount": item["checkpoint"],
        "reason": item.get("reason"),
        "events": len(history),
    }
    return item


def decision(row, op="accept", fail=False):
    return (refuse if fail else command)(
        "review", run=row["id"], step=row["step"], decision=op, review=row["review"]
    )


def read():
    return {
        "name": "lookup",
        "kind": "read",
        "tool": "lookup",
        "args": {"mode": "input.mode"},
        "keep": ["mode"],
        "maxAttempts": 3,
        "retryMs": 300,
    }


def write(review=0, previous=True):
    return {
        "name": "dispatch",
        "kind": "write",
        "tool": "ship",
        "args": {"mode": "lookup.mode" if previous else "input.mode"},
        "idempotencyField": "key",
        "reviewMs": review,
        "keep": ["receipt"],
        "maxAttempts": 2,
        "retryMs": 250,
    }


def pause(ms):
    return {"name": "pause", "kind": "wait", "delayMs": ms}


with (
    tempfile.TemporaryDirectory(prefix="link-workflows-") as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as fixture,
):
    root = Path(tmp)
    for n in ["hub", "restore"]:
        (root / n).mkdir()
    base = "http://127.0.0.1:" + str(fixture.server_port)
    threading.Thread(target=fixture.serve_forever, daemon=True).start()
    proof = {}
    revisions = {}
    with Hub(root / "hub", sys.argv[1]) as h:
        h.canaries.extend([secret, private])
        h.env.update(
            LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1",
            LINK_ENCRYPTION_KEY=secrets.token_hex(32),
        )
        source = APP.replace("BASE", base)
        with h.running() as p:
            h.cli("workspace", "init")
            h.cli("workspace", "add", "worker", "--role", "service")
            h.admin(
                "/v1/apps",
                {
                    "slug": "orders",
                    "name": "Orders",
                    "files": [{"path": "index.ts", "content": source}],
                },
            )
            h.cli("profiles", "create", "worker", "--allow", "orders")
            provider = h.admin("/v1/apps/orders")["providers"][0]["providerId"]
            account = h.admin(
                "/v1/accounts",
                {
                    "provider": provider,
                    "method": "token",
                    "fields": {"token": secret},
                    "label": "Dispatch",
                },
            )["id"]
            for kind, target in [("account", account), ("app", "orders")]:
                h.cli(
                    "policy", "set", "member:worker", kind, target, "--effect", "allow"
                )
            h.admin(
                "/v1/bindings",
                {
                    "action": "set",
                    "subject": "worker",
                    "app": "orders",
                    "requirement": "sender",
                    "kind": "service",
                    "account": account,
                },
            )
            bot = h.enroll("worker", "scheduler")
            h.request(
                "/v1/workflows",
                {"action": "list"},
                remote=True,
                token=bot["token"],
                raw=True,
                status=404,
            )
            define("manual", [read(), pause(850), write(10000)])
            define("automatic", [read(), write()])
            define("expires", [write(370, False)])
            define("defer", [pause(4000), write(0, False)])
            define("checks", [read()])
            define(
                "interval-tick",
                [read()],
                schedule={
                    "kind": "interval",
                    "spec": "10",
                    "input": {"mode": "interval"},
                },
            )
            define(
                "timer",
                [read()],
                schedule={
                    "kind": "cron",
                    "spec": "*/10 * * * * *",
                    "input": {"mode": "cron"},
                },
            )
            assert command("list")["workflows"]
            with sqlite3.connect(h.data / "link.db") as db:
                db.execute("INSERT INTO workflows(name,revision,active,definition,next) VALUES('broken','old',1,x'00',1)")
            refuse("start", name="automatic", revision="wrong", input={"mode": "stale"})
            run = start("manual", "manual")
            waiting = wait(run, "waiting")
            h.check(
                "first checkpoint durable",
                waiting["checkpoint"] == 1
                and waiting["nextAt"] > 0
                and reads["manual"] == 1,
            )
            p.kill()
            p.wait()
        with h.running():
            review = wait(run, "review")
            with sqlite3.connect(h.data / "link.db") as db:
                assert db.execute("SELECT active,next FROM workflows WHERE name='broken'").fetchone() == (0, None)
                db.execute("DELETE FROM workflows WHERE name='broken'")
            assert "workflow.schedule-paused" in str(h.cli("audit", "--limit", "500"))
            assert (
                review["step"] == "dispatch"
                and review["checkpoint"] == 2
                and reads["manual"] == 1
            )
            refuse(
                "review",
                run=run,
                step="lookup",
                review=review["review"],
                decision="accept",
            )
        with h.running():
            decision(review)
            decision(review, fail=True)
            first = record("reviewed", run, "completed")
            assert (
                first["checkpoint"] == 3
                and reads["manual"] == deliveries["manual"] == 1
            )
            h.check(
                "restart between steps and during review without replay",
                bool(first["accounts"]),
            )
            task = start("automatic", "transient")
            retrying = wait(task, "retry")
            assert retrying["attempt"] == 1 and retrying["nextAt"] > 0
            record("retry read", task, "completed")
            assert reads["transient"] == 2 and deliveries["transient"] == 1
            record(
                "definite non-delivery", start("automatic", "safe-retry"), "completed"
            )
            assert attempts.count("safe-retry") == 2 and deliveries["safe-retry"] == 1
            record("permanent", start("automatic", "permanent"), "failed")
            record("exhausted", start("checks", "exhaust"), "failed")
            assert reads["exhaust"] == 3 and deliveries["permanent"] == 0
            record("expired review", start("expires", "expired"), "expired")
            assert not deliveries["expired"]
            cancel = start("defer", "cancel")
            wait(cancel, "waiting")
            command("cancel", run=cancel)
            record("user cancellation", cancel, "cancelled")
            assert not deliveries["cancel"]
            uncertain = start("automatic", "unknown")
            held = wait(uncertain, "uncertain")
            refuse("reconcile", run=uncertain, receipt="wrong", outcome="not_delivered")
            command(
                "reconcile",
                run=uncertain,
                receipt=held["receipt"],
                outcome="not_delivered",
            )
            record("explicit retry", uncertain, "completed")
            assert attempts.count("unknown") == 2 and deliveries["unknown"] == 1
        with h.running() as p:
            crash = start("automatic", "crash")
            assert accepted.wait(8)
            p.kill()
            p.wait()
            release.set()
        with h.running():
            held = wait(crash, "uncertain")
            assert held["checkpoint"] == 1 and attempts.count("crash") == 1

            def recover(_):
                return h.admin(
                    "/v1/workflows",
                    {
                        "action": "reconcile",
                        "run": crash,
                        "receipt": held["receipt"],
                        "outcome": "delivered",
                        "fields": {"receipt": "verified"},
                    },
                    raw=True,
                    status=(200, 400, 409),
                )[1]

            with concurrent.futures.ThreadPoolExecutor(3) as pool:
                outcomes = list(pool.map(recover, range(3)))
            assert sum(b'"error"' not in o for o in outcomes) == 1
            record("delivery interrupted", crash, "completed")
            h.check(
                "one exclusive reconciliation after kill",
                attempts.count("crash") == deliveries["crash"] == 1
                and reads["crash"] == 1,
            )
            skipped = start("automatic", "late", delayMs=300, maxLatenessMs=80)
            catchup = start("automatic", "catchup", delayMs=300, maxLatenessMs=5000)
        time.sleep(0.62)
        with h.running():
            record("late", skipped, "skipped")
            record("catch-up once", catchup, "completed")
            assert reads["late"] == 0 and reads["catchup"] == 1
            run = start("manual", "review-page")
            wait(run, "review")
            code = h.cli("browser-login")["code"]
            header, _ = h.request(
                "/session",
                urlencode({"code": code}).encode(),
                remote=True,
                headers={"Origin": h.origin},
                raw=True,
            )
            hdr = {"Cookie": header["Set-Cookie"].split(";")[0], "Origin": h.origin}
            url = urlsplit(command("review-link", run=run)["reviewUrl"]).path
            _, html = h.request(url, remote=True, headers=hdr, raw=True)
            nonce = re.search(rb'name=csrf value="([a-f0-9]+)"', html)[1].decode()
            assert b"dispatch" in html
            body = urlencode({"csrf": nonce, "action": "accept"}).encode()
            h.request(url, body, headers=hdr, remote=True, raw=True)
            h.request(url, body, headers=hdr, remote=True, raw=True, status=410)
            record("browser decision", run, "completed")
            assert deliveries["review-page"] == 1
            end = time.monotonic() + 14
            while (
                not reads["cron"] or not reads["interval"]
            ) and time.monotonic() < end:
                time.sleep(0.14)
            h.check(
                "actual cron and interval workflows fired",
                reads["cron"] > 0 and reads["interval"] > 0,
            )
            schedules = h.admin("/v1/schedules")
            assert "daily" in str(schedules) and "interval" in str(schedules)
            withdrawal = start("manual", "retired")
            wait(withdrawal, "review")
            command("withdraw", name="manual", revision=revisions["manual"])
            refuse(
                "start",
                name="manual",
                revision=revisions["manual"],
                input={"mode": "new"},
            )
            refuse("review-link", run=withdrawal)
            command("cancel", run=withdrawal)
            assert not deliveries["retired"]
            define("authorization", [read(), pause(400), write(7000)])
            revoke = start("authorization", "denied")
            before = wait(revoke, "review")
            h.cli(
                "policy",
                "set",
                "member:worker",
                "tool",
                "orders.ship",
                "--effect",
                "deny",
            )
            decision(before, fail=True)
            record("policy revoked", revoke, "failed")
            assert not deliveries["denied"]
            h.cli("policy", "remove", "member:worker", "tool", "orders.ship")
            define("rotation", [pause(500), write(0, False)])
            rotating = start("rotation", "rotate")
            wait(rotating, "waiting")
            h.admin(
                "/v1/bindings",
                {
                    "action": "rotate",
                    "account": account,
                    "fields": {"token": secrets.token_hex(20)},
                },
            )
            record("account rotated", rotating, "failed")
            assert not deliveries["rotate"]
            h.admin(
                "/v1/bindings",
                {"action": "rotate", "account": account, "fields": {"token": secret}},
            )
            define("app-version", [pause(500), write(0, False)])
            outdated = start("app-version", "changed")
            wait(outdated, "waiting")
            h.admin(
                "/v1/apps/orders/deploy",
                {
                    "files": [
                        {"path": "index.ts", "content": source + "\n// revision 2"}
                    ]
                },
            )
            record("deployment changed", outdated, "failed")
            assert not deliveries["changed"]
            define("restore", [pause(25000), write(0, False)])
            planned = start("restore", "restore")
            wait(planned, "waiting")
            archive, key = root / "stored.mlb", root / "archive.key"
            h.cli("backup", "keygen", "--key-file", key)
            h.cli("backup", "create", archive, "--key-file", key)
            check = h.cli("audit", "--limit", "500")
            assert "workflow." in str(check) and "worker" in str(check)
            h.clean(json.dumps(check))
        with sqlite3.connect(h.data / "link.db") as db:
            assert private.encode() not in b"".join(
                x.read_bytes()
                for x in [h.data / "link.db", *h.data.glob("link.db-wal")]
            )
        with Hub(root / "restore", sys.argv[1]) as copy:
            copy.env.update(
                LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1",
                LINK_ENCRYPTION_KEY=h.env["LINK_ENCRYPTION_KEY"],
            )
            saved = copy.cli(
                "backup", "restore", archive, "--key-file", key, "--to", copy.data
            )
            copy.cli("backup", "activate", "--confirm", saved["id"], "--source-offline")
            with copy.running():
                row = copy.admin("/v1/workflows", {"action": "status", "run": planned})
                h.check(
                    "restored run cannot deliver without fresh authorization",
                    row["state"] == "cancelled" and not deliveries["restore"],
                )
        h.evidence["timeline"] = proof
        h.evidence["provider"] = {
            "attempts": dict(Counter(attempts)),
            "deliveries": dict(deliveries),
            "reads": dict(reads),
            "consistentIdempotency": True,
        }
        h.clean(json.dumps(h.evidence))
        h.save(sys.argv[2])
