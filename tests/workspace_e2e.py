"""#69. Bootstrap, pair and revoke real isolated clients with a legacy profile."""

import concurrent.futures
import json
import os
import sqlite3
import sys
import tempfile
import time

from shared_fixture import Hub

os.umask(0o077)
with tempfile.TemporaryDirectory() as tmp, Hub(tmp, sys.argv[1]) as h:

    def me(client, status=200):
        return h.request("/v1/me", token=client["token"], remote=True, status=status)

    def save_device(client):
        location = h.root / client["deviceId"]
        location.mkdir()
        (location / "device.json").write_text(json.dumps(client))
        return json.loads((location / "device.json").read_text())

    with h.running():
        h.admin(
            "/v1/apps",
            {
                "name": "Example",
                "slug": "example",
                "files": [
                    {
                        "path": "index.ts",
                        "content": """
import {defineApp,router,query,object} from "apps";
export default defineApp({}, {tools:router({ping:query({input:object({})},async()=>42)})});
""",
                    }
                ],
            },
        )
        legacy = h.cli("profiles", "create", "worker", "--allow", "example")["token"]
        h.canaries.append(legacy)
        old = h.rpc(legacy, endpoint="/mcp/worker")["result"]
        h.check("personal mode", h.cli("workspace", "list")["enabled"] is False)
        with sqlite3.connect(h.data / "link.db") as c:
            c.execute("""CREATE TRIGGER stop_bootstrap BEFORE INSERT ON workspace_subjects
                BEGIN SELECT RAISE(ABORT,'interrupted'); END""")
        h.check("bootstrap interrupted", bool(h.cli("workspace", "init", fail=True)))
        with sqlite3.connect(h.data / "link.db") as c:
            c.execute("DROP TRIGGER stop_bootstrap")
        h.check(
            "no partial migration",
            not h.cli("workspace", "list")["enabled"]
            and h.rpc(legacy, endpoint="/mcp/worker")["result"] == old,
        )
        root = h.cli("workspace", "init")
        h.check("owner created", root["owner"] == "local")
        h.check("init once", bool(h.cli("workspace", "init", fail=True)))
        h.check(
            "owner protected", bool(h.cli("workspace", "disable", "local", fail=True))
        )
        inventory = h.cli("workspace", "list")
        h.check(
            "legacy labelled",
            inventory["legacyProfiles"] == ["worker"]
            and h.rpc(legacy, endpoint="/mcp/worker")["result"] == old,
        )
        h.rpc(legacy, status=401)
        h.cli("workspace", "add", "alex")
        h.cli("workspace", "add", "robot", "--role", "service")
        h.cli("workspace", "add", "sam", "--role", "admin")
        h.cli("workspace", "group", "support")
        h.cli("workspace", "join", "alex", "--group", "support")
        sam = save_device(h.enroll("sam", "work"))
        invitation = h.workspace("invite", member="alex", profile="worker", ttl=1)
        time.sleep(1.2)
        h.request(
            "/v1/pair",
            {"invite": invitation["invite"], "device": "expired"},
            remote=True,
            status=401,
        )
        h.check("expired invite refused", True)
        invitation = h.workspace("invite", member="alex", profile="worker")

        def pair():
            return h.request(
                "/v1/pair",
                {"invite": invitation["invite"], "device": "laptop"},
                remote=True,
            )

        a = save_device(pair())
        h.request(
            "/v1/pair",
            {"invite": invitation["invite"], "device": "copy"},
            remote=True,
            status=401,
        )
        h.check("one-time invite", True)
        b = save_device(h.enroll("alex", "desktop"))
        service = save_device(h.enroll("robot", "build"))
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            callers = list(pool.map(me, [a, b, service, sam]))
        h.check(
            "independent clients",
            len({v["credentialId"] for v in callers}) == 4
            and callers[0]["subject"] == callers[1]["subject"] != callers[2]["subject"],
        )
        h.check(
            "workspace scoped",
            all(
                v["workspace"] == root["workspace"] and v["profile"] == "worker"
                for v in callers
            ),
        )
        h.check("membership", callers[0]["groups"] == ["support"])
        h.check(
            "no implicit app share",
            not h.rpc(
                a["token"],
                "tools/call",
                {"name": "search", "arguments": {"query": "example"}},
            )["result"]["structuredContent"]["items"],
        )
        h.rpc(a["token"], endpoint="/mcp/another", status=401)
        h.request(
            "/v1/workspace",
            {"action": "init"},
            remote=True,
            token=a["token"],
            status=403,
        )
        h.request("/v1/workspace", {"action": "list"}, remote=True, token=sam["token"])
        h.request(
            "/v1/workspace",
            {"action": "add", "member": "new", "role": "admin"},
            remote=True,
            token=sam["token"],
            status=403,
        )
        h.request(
            "/v1/workspace",
            {"action": "list", "role": "owner"},
            remote=True,
            token=service["token"],
            status=403,
        )
        h.request(
            "/v1/approvals/unknown",
            {"action": "accept"},
            remote=True,
            token=service["token"],
            status=404,
        )
        h.check("service stays non-interactive", me(service)["role"] == "service")
        h.check(
            "last usage",
            any(
                d["lastUsed"] for d in h.cli("workspace", "inspect", "alex")["devices"]
            ),
        )
        h.cli("workspace", "revoke", a["deviceId"])
        me(a, 401)
        assert h.rpc(b["token"])["result"]["tools"]
        rotated = h.cli("workspace", "rotate", b["deviceId"])
        me(b, 401)
        h.check(
            "rotate only one client",
            me(rotated)["deviceId"] == b["deviceId"]
            and me(service)["role"] == "service",
        )
        short = h.enroll("alex", "guest", lifetime=1)
        time.sleep(1.2)
        me(short, 401)
        h.check("device expiry", True)
        h.cli("workspace", "disable", "alex")
        me(rotated, 401)
        h.check("sibling unaffected", me(sam)["role"] == "admin" and bool(me(service)))
        h.clean(json.dumps(h.cli("workspace", "list")))
    with h.running():
        for client in [a, b, rotated]:
            me(client, 401)
        h.check(
            "durable revocation",
            me(sam)["role"] == "admin" and me(service)["role"] == "service",
        )
        h.check(
            "legacy unaffected", h.rpc(legacy, endpoint="/mcp/worker")["result"] == old
        )
        with sqlite3.connect(h.data / "link.db") as c:
            c.execute("UPDATE workspace_subjects SET disabled=1 WHERE id='local'")
        h.check("local recovery", h.cli("workspace", "recover")["owner"] == "local")
        h.save(sys.argv[2])
