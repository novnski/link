"""#101. Synthetic verified intake and two field-scoped destinations.
Failure matrix: missing or stale signatures, wrong event or route, oversized
input, concurrent duplicates, changed duplicate, restart on both sides of
delivery, key rotation, workflow withdrawal, revocation before retry, refused
destinations, repeated manual redelivery and stale state after restore.
"""

import base64
import concurrent.futures
import contextlib
import hashlib
import hmac
import http.server
import json
import os
import secrets
import sqlite3
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path

from shared_fixture import Hub

os.umask(0o077)


def new_secret():
    return "whsec_" + base64.b64encode(secrets.token_bytes(32)).decode()


source, rotated = new_secret(), new_secret()
destinations = {
    k: new_secret() for k in ("support", "finance", "dead", "later", "loop")
}
seen = {k: [] for k in destinations}
received = Counter()
calls = Counter()
crash_seen = threading.Event()
release_receipt = threading.Event()
invalid_count = 0
lock = threading.Lock()
never = secrets.token_hex(24)
gate = threading.Event()
read_result = """import {defineApp,router,query,object,string} from "apps";
export default defineApp({},{tools:router({
 resolve:query({input:object({order:string()})},async(c,v)=>(await c.fetch("BASE/process/"+v.order)).json())
})})"""


def sign(key, ident, stamp, raw):
    payload = ident.encode() + b"." + str(stamp).encode() + b"." + raw
    return (
        "v1,"
        + base64.b64encode(
            hmac.new(base64.b64decode(key[6:]), payload, hashlib.sha256).digest()
        ).decode()
    )


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def reply(self, status, data):
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(body)

    def do_GET(self):
        value = self.path.split("/")[-1]
        calls[value] += 1
        if value == "transient" and calls[value] == 1:
            return self.reply(200, {"status": "retry"})
        if value == "bad":
            return self.reply(200, {"status": "permanent"})
        self.reply(200, {"status": "ok", "data": {"state": "accepted", "note": never}})

    def do_POST(self):
        name = self.path[1:]
        assert name in destinations
        assert not self.headers.get("Authorization") and not self.headers.get("Cookie")
        raw = self.rfile.read(int(self.headers["content-length"]))
        assert never.encode() not in raw
        ident, stamp = self.headers["webhook-id"], self.headers["webhook-timestamp"]
        assert abs(time.time() - int(stamp)) < 30
        assert hmac.compare_digest(
            sign(destinations[name], ident, stamp, raw),
            self.headers["webhook-signature"],
        )
        packet = json.loads(raw)
        assert packet["type"] == "resolved"
        fields = packet["data"]
        assert fields["state"] == "accepted"
        assert set(fields) == (
            {"order", "total", "state"} if name == "finance" else {"order", "state"}
        )
        with lock:
            seen[name].append((ident, fields["order"]))
            received[name, fields["order"]] += 1
            hits = received[name, fields["order"]]
        if name == "support" and fields["order"] == "first" and hits == 1:
            return self.reply(503, {})
        if name == "finance" and fields["order"] == "restart" and hits == 1:
            crash_seen.set()
            release_receipt.wait(10)
        if name == "later":
            gate.set()
            return self.reply(503, {})
        if name == "dead" and hits == 1:
            return self.reply(400, {})
        if name == "loop":
            self.send_response(307)
            self.send_header("Location", base + "/support")
            self.end_headers()
            return
        self.reply(200, {})


def cmd(action, **kwargs):
    return h.cli(
        "events", "--file", "-", stdin=json.dumps({"action": action, **kwargs})
    )


def deny(action, **kwargs):
    h.admin(
        "/v1/events", {"action": action, **kwargs}, status=(400, 403, 409), raw=True
    )


def send(
    order,
    key=None,
    ident=None,
    delta=0,
    event="order.paid",
    status=202,
    tamper=False,
    route="orders/incoming",
    total="18.75",
    extra=0,
):
    ident = ident or "evt_" + order
    ts = str(int(time.time()) + delta)
    raw = json.dumps(
        {
            "type": event,
            "data": {"order": order, "total": total, "other": never + "x" * extra},
            "untrusted": "discarded",
        }
    ).encode()
    headers = {"webhook-id": ident, "webhook-timestamp": ts}
    if key != "missing":
        headers["webhook-signature"] = sign(key or source, ident, ts, raw)
    if tamper:
        raw += b" "
    hdr, data = h.request(
        "/hooks/" + route, raw, remote=True, headers=headers, status=status, raw=True
    )
    h.clean(data.decode())
    if int(status) in (200, 202):
        assert hdr["Cache-Control"] == "no-store"
        return json.loads(data)
    return None


def subscribe(name, bad=False, **changes):
    fields = ["order", "state"]
    if name == "finance":
        fields.append("total")
    registration = {
        "name": name,
        "app": "orders",
        "hook": "incoming",
        "revision": hook["revision"],
        "url": base + "/" + name,
        "device": devices.get(name, devices["support"])["deviceId"],
        "fields": fields,
        "secret": destinations.get(name, new_secret()),
        "maxAttempts": 2,
        "retryMs": 1400 if name == "later" else 250,
        "minIntervalMs": 80,
        **changes,
    }
    if bad:
        return deny("subscribe", **registration)
    return cmd("subscribe", **registration)


def stats(r):
    return h.admin("/v1/events", {"action": "status", "receipt": r["receipt"]})


def wait(r, state, targets=None):
    end = time.monotonic() + 16
    while time.monotonic() < end:
        report = stats(r)
        h.clean(json.dumps(report))
        if report["workflow"] == state and all(
            any(t["name"] == name and t["state"] == v for t in report["deliveries"])
            for name, v in (targets or {}).items()
        ):
            return report
        time.sleep(0.075)
    raise AssertionError(
        (
            "delivery not settled",
            state,
            report["workflow"],
            [(d["name"], d["state"]) for d in report["deliveries"]],
        )
    )


with (
    tempfile.TemporaryDirectory(prefix="link-events-") as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as upstream,
):
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    base = "http://127.0.0.1:" + str(upstream.server_port)
    root = Path(tmp)
    (root / "origin").mkdir()
    (root / "restored").mkdir()
    with Hub(root / "origin", sys.argv[1]) as h:
        h.env.update(
            LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1",
            LINK_EVENT_DESTINATIONS=base,
            LINK_ENCRYPTION_KEY=secrets.token_hex(32),
        )
        h.canaries.extend([source, rotated, *destinations.values(), never])
        with h.running() as proc:
            send("unused", status=404)
            h.cli("workspace", "init")
            h.admin(
                "/v1/apps",
                {
                    "slug": "orders",
                    "name": "Order events",
                    "files": [
                        {
                            "path": "index.ts",
                            "content": read_result.replace("BASE", base),
                        }
                    ],
                },
            )
            h.cli("profiles", "create", "worker", "--allow", "orders")
            devices = {}
            for name in ["runner", *destinations]:
                h.cli(
                    "workspace",
                    "add",
                    name,
                    "--role",
                    "service" if name == "runner" else "member",
                )
                h.cli(
                    "policy",
                    "set",
                    "member:" + name,
                    "app",
                    "orders",
                    "--effect",
                    "allow",
                )
                if name != "runner":
                    h.cli(
                        "policy",
                        "set",
                        "member:" + name,
                        "event",
                        "orders/resolved",
                        "--effect",
                        "allow",
                    )
                    for field in (
                        ["order", "state", "total"]
                        if name == "finance"
                        else ["order", "state"]
                    ):
                        h.cli(
                            "policy",
                            "set",
                            "member:" + name,
                            "event-field",
                            "orders/resolved/" + field,
                            "--effect",
                            "allow",
                        )
                devices[name] = h.enroll(name, "node")
            wf = h.admin(
                "/v1/workflows",
                {
                    "action": "define",
                    "expected": "*",
                    "definition": {
                        "version": 1,
                        "name": "paid",
                        "app": "orders",
                        "device": devices["runner"]["deviceId"],
                        "fields": ["order", "total"],
                        "destinations": ["127.0.0.1"],
                        "lifetimeMs": 60000,
                        "steps": [
                            {
                                "kind": "read",
                                "name": "verify",
                                "tool": "resolve",
                                "args": {"order": "input.order"},
                                "keep": ["state"],
                                "maxAttempts": 2,
                                "retryMs": 250,
                            }
                        ],
                    },
                },
            )
            config = {
                "app": "orders",
                "name": "incoming",
                "type": "order.paid",
                "workflow": "paid",
                "workflowRevision": wf["revision"],
                "secret": source,
                "publish": "resolved",
                "fields": {
                    "order": "input.order",
                    "total": "input.total",
                    "state": "verify.state",
                },
                "delayMs": 1800,
                "maxPending": 2,
            }
            deny("register", **{**config, "app": "other"})
            deny("register", **{**config, "workflowRevision": "wrong"})
            hook = cmd("register", **config)
            assert hook["route"] == "/hooks/orders/incoming"
            h.request(
                "/v1/events",
                {"action": "list"},
                token=devices["runner"]["token"],
                raw=True,
                status=404,
                remote=True,
            )
            h.request(hook["route"], remote=True, status=404, raw=True)
            for opts, expected in [
                ({"key": "missing"}, 401),
                ({"key": new_secret()}, 401),
                ({"delta": -350}, 401),
                ({"delta": 400}, 401),
                ({"ident": "invalid.id"}, 401),
                ({"event": "member.delete"}, 422),
                ({"tamper": True}, 401),
                ({"extra": 66000}, 413),
                ({"route": "orders/absent"}, 404),
                ({"route": "orders/incoming/extra"}, 404),
            ]:
                send("rejected", status=expected, **opts)
                invalid_count += 1
            h.check(
                "all rejected cases have zero workflow dispatches",
                not calls and not cmd("list")["receipts"],
            )
            subscribe("support", True, fields=["total"])
            subscribe("support", True, url=base + "/unapproved?token=forbidden")
            subscribe("support", True, url="https://unapproved.invalid/target")
            subscribe("support", True, device=devices["runner"]["deviceId"])
            for name in ("support", "finance", "dead", "loop"):
                subscribe(name)
            first = send("first")
            repeat = send("first", status=200)
            assert first["receipt"] == repeat["receipt"] and repeat["duplicate"]
            send("first", total="42", status=409)
            with concurrent.futures.ThreadPoolExecutor(5) as clients:

                def replay(_):
                    return send("first", status=200)["duplicate"]

                assert all(clients.map(replay, range(5)))
            proc.kill()
            proc.wait()
            assert not calls
        with h.running() as proc:
            result = wait(
                first,
                "completed",
                {
                    "support": "delivered",
                    "finance": "delivered",
                    "dead": "dead",
                    "loop": "dead",
                },
            )
            assert (
                calls["first"] == 1
                and received["support", "first"] == 2
                and received["finance", "first"] == 1
            )
            assert len({mid for mid, order in seen["support"] if order == "first"}) == 1
            assert received["loop", "first"] == 1
            h.check(
                "restart between intake and dispatch and retry same delivery ID", True
            )
            send("first", status=200)
            dead = next(t for t in result["deliveries"] if t["name"] == "dead")
            preview = cmd("redeliver", delivery=dead["id"])
            assert (
                preview["preview"]
                and preview["fields"] == ["order", "state"]
                and "18.75" not in str(preview)
            )
            deny("redeliver", delivery=dead["id"], confirm="stale")
            cmd("redeliver", delivery=dead["id"], confirm=preview["revision"])
            deny("redeliver", delivery=dead["id"], confirm=preview["revision"])
            wait(first, "completed", {"dead": "delivered"})
            h.check(
                "manual redelivery reuses original delivery ID without rerunning workflow",
                len(set(seen["dead"])) == 1
                and received["dead", "first"] == 2
                and calls["first"] == 1,
            )
            for name in ("dead", "loop"):
                cmd("unsubscribe", name=name)
            restart = send("restart")
            assert crash_seen.wait(9)
            proc.kill()
            proc.wait()
            release_receipt.set()
        with h.running():
            wait(restart, "completed", {"support": "delivered", "finance": "delivered"})
            restarted = [mid for mid, v in seen["finance"] if v == "restart"]
            h.check(
                "recovery after receiver accepted delivery",
                len(restarted) == 2
                and len(set(restarted)) == 1
                and calls["restart"] == 1,
            )
            intermediate = new_secret()
            h.canaries.append(intermediate)
            cmd(
                "rotate",
                app="orders",
                name="incoming",
                secret=intermediate,
                graceSeconds=60,
            )
            assert send("first", key=intermediate, status=200)["duplicate"]
            assert send("first", status=200)["duplicate"]
            subscribe("later")
            a = send("transient")
            b = send("second")
            send("saturated", status=429)
            assert gate.wait(10)
            h.cli("workspace", "revoke", devices["later"]["deviceId"])
            wait(
                a,
                "completed",
                {"later": "revoked", "finance": "delivered", "support": "delivered"},
            )
            wait(b, "completed", {"later": "revoked"})
            h.check(
                "transient workflow retried and delivery revocation enforced",
                calls["transient"] == 2
                and not calls["saturated"]
                and max([v for (k, _), v in received.items() if k == "later"]) == 1,
            )
            cmd("rotate", app="orders", name="incoming", secret=rotated, graceSeconds=0)
            send("old", status=401)
            h.cli(
                "policy",
                "set",
                "member:finance",
                "event-field",
                "orders/resolved/total",
                "--effect",
                "deny",
            )
            c = send("after", key=rotated)
            wait(c, "completed", {"support": "delivered"})
            h.check(
                "key rotation and per-field withdrawal",
                received["finance", "after"] == 0 and received["support", "after"] == 1,
            )
            failed = send("bad", key=rotated)
            wait(failed, "failed")
            assert not any(v for (k, order), v in received.items() if order == "bad")
            queued = send("cancelled", key=rotated)
            cmd("withdraw", app="orders", name="incoming")
            send("retired", key=rotated, status=404)
            wait(queued, "failed")
            h.check("retired route stops pending work", calls["cancelled"] == 0)
            config.update(name="archive", secret=new_secret())
            fresh = cmd("register", **config)
            backup = send("restore", key=config["secret"], route="orders/archive")
            path, key = root / "backup.mlb", root / "archive.key"
            h.cli("backup", "keygen", "--key-file", key)
            h.cli("backup", "create", path, "--key-file", key)
            assert fresh["revision"]
            audit = str(h.cli("audit", "--limit", "500"))
            assert "event." in audit
            h.clean(audit)
            stats_all = cmd("list")
            h.clean(json.dumps(stats_all))
            h.evidence["receiptCount"] = len(stats_all["receipts"])
            assert (
                stats_all["notifications"] == "signed-http-v1"
                and not stats_all["mcpEvents"]
            )
        with Hub(root / "restored", sys.argv[1]) as copy:
            copy.env.update(
                LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1",
                LINK_EVENT_DESTINATIONS=base,
                LINK_ENCRYPTION_KEY=h.env["LINK_ENCRYPTION_KEY"],
            )
            saved = copy.cli(
                "backup", "restore", path, "--key-file", key, "--to", copy.data
            )
            copy.cli("backup", "activate", "--confirm", saved["id"], "--source-offline")
            with copy.running():
                copy.request(
                    "/hooks/orders/archive", {}, remote=True, raw=True, status=404
                )
                state = copy.admin(
                    "/v1/events", {"action": "status", "receipt": backup["receipt"]}
                )
                h.check(
                    "restore freezes routes and cancels unsent deliveries",
                    state["workflow"] == "cancelled" and not calls["restore"],
                )
        with sqlite3.connect(h.data / "link.db") as db:
            assert not any(
                v.encode() in (h.data / "link.db").read_bytes()
                for v in [never, source, rotated, *destinations.values()]
            )
        h.evidence["providerCalls"] = dict(calls)
        h.evidence["deliveries"] = {name: len(values) for name, values in seen.items()}
        duplicates = sum(r["duplicates"] for r in stats_all["receipts"])
        assert duplicates == 9
        h.evidence["deduplicated"] = duplicates
        h.evidence["redeliveries"] = received["dead", "first"] - 1
        h.evidence["rejectedInputs"] = invalid_count
        h.evidence["projectedFields"] = {
            "finance": ["order", "total", "state"],
            "support": ["order", "state"],
        }
        h.evidence["workflowStarts"] = len(calls)
        h.evidence["workflowRetries"] = sum(calls.values()) - len(calls)
        h.save(sys.argv[2])
    upstream.shutdown()
