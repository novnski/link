"""#89. Back up two SQL apps during a write, restore in isolation, rehearse cutover.

Failures include a lost writer, unexpected app file, mixed snapshot, wrong keys,
truncation or modification, unsupported version, existing destination, interruption,
live or stale authorization, stale schedules and a second writable host.
"""

import concurrent.futures
import http.server
import json
import os
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from shared_fixture import Hub

os.umask(0o077)
entered = threading.Event()
resume = threading.Event()
secret = secrets.token_hex(32)
calls = []


class Upstream(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        good = self.headers.get("Authorization") == "Bearer " + secret
        calls.append((self.path, good))
        if self.path == "/hold":
            entered.set()
            assert resume.wait(14)
        self.send_response(200 if good else 401)
        self.end_headers()
        self.wfile.write(b'{"state":"verified"}' if good else b"{}")


APP = """
import {defineApp,defineProvider,router,query,mutation,string,secrets,object,appInterval} from "apps";
const provider=defineProvider({name:"Source",hosts:["127.0.0.1"],auth:{token:secrets({fields:object({token:string()})})}});
async function read(c,path){
 const r=await c.fetch("BASE"+path,{headers:{Authorization:"Bearer "+c.user.accounts.demo.fields.token}});
 return (await r.json()).state;
}
export default defineApp({user:{accounts:{demo:provider}}},{tools:router({
 write:mutation({input:object({v:string()}),approval:false},async(c,x)=>{
    await c.sql.exec("CREATE TABLE IF NOT EXISTS marks(value TEXT)");
    await c.sql.exec("INSERT INTO marks VALUES(?)",[x.v]);
    if(x.v==="beta"){
        await c.sql.exec("CREATE TABLE pad(data BLOB)");
        await c.sql.exec("INSERT INTO pad VALUES(zeroblob(1200000))");
    }
    if(x.v==="third")await read(c,"/hold");
    await c.cache.set("latest",x.v);return "ok";
 }),
 protected:mutation({input:object({}),approval:"Review"},async c=>read(c,"/write")),
 provider:query({input:object({})},async c=>read(c,"/who")),
 status:query({input:object({})},async c=>({rows:await c.sql.exec("SELECT * FROM marks ORDER BY rowid"),last:await c.cache.get("latest")}))
}),schedules:{later:appInterval(86400,async c=>{})}})
"""


def call(server, name, operation, **params):
    return server.admin(
        "/v1/tools/call",
        {"calls": {"path": f"tools.{name}.{operation}", "input": params}},
    )


def value(server, name, operation, **params):
    result = call(server, name, operation, **params)
    assert result["execution"]["ok"], (name, operation)
    return result["execution"]["value"]["value"]


def backup(hub, *command, fail=False, archive_key=None, **kwargs):
    return hub.cli(
        "backup", *command, "--key-file", archive_key or key, fail=fail, **kwargs
    )


def counts(path):
    with sqlite3.connect(path / "link.db") as db:
        return {
            name: db.execute(sql).fetchone()[0]
            for name, sql in {
                "pending": "SELECT count(*) FROM pending_decisions",
                "enabled": "SELECT count(*) FROM schedules WHERE enabled",
                "live": "SELECT count(*) FROM workspace_devices WHERE NOT revoked",
                "roles": "SELECT count(*) FROM workspace_subjects",
                "policies": "SELECT count(*) FROM workspace_rules",
                "invites": "SELECT count(*) FROM workspace_invites",
                "links": "SELECT count(*) FROM app_account_links",
                "integrity": "PRAGMA integrity_check",
            }.items()
        }


def rejected_restore(which, directory, **options):
    backup(
        src,
        "restore",
        which,
        "--to",
        directory,
        "--vault-key-file",
        vault,
        fail=True,
        **options,
    )


with (
    tempfile.TemporaryDirectory() as folder,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream) as provider,
):
    root = Path(folder).resolve()
    for name in ["source", "dest", "standby"]:
        (root / name).mkdir()
    with (
        Hub(root / "source", sys.argv[1]) as src,
        Hub(root / "dest", sys.argv[1]) as dst,
        Hub(root / "standby", sys.argv[1]) as standby,
    ):
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        for h in (src, dst, standby):
            h.canaries.extend([secret, src.owner])
            h.env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
        key = root / "archive.key"
        wrong = root / "wrong.key"
        live = root / "live.link"
        final = root / "cutover.link"
        vault = src.data / "keys.json"
        code = APP.replace("BASE", f"http://127.0.0.1:{provider.server_port}")
        with src.running():
            src.cli("workspace", "init")
            legacy = src.cli("profiles", "create", "worker", "--allow", "*")["token"]
            src.cli("workspace", "add", "alex")
            src.cli(
                "policy",
                "set",
                "member:alex",
                "source",
                "standalone",
                "--effect",
                "allow",
            )
            device = src.enroll("alex", "laptop")
            invite = src.workspace("invite", member="alex", profile="worker")["invite"]
            src.canaries.extend([legacy, invite])
            library = root / "manual"
            library.mkdir()
            (library / "SKILL.md").write_text(
                "---\nname: manual\ndescription: Test\n---\nInstructions"
            )
            revision = src.cli("skills", "import", library)["revision"]
            for name in ["alpha", "beta"]:
                src.admin(
                    "/v1/apps",
                    {
                        "name": name,
                        "slug": name,
                        "files": [{"path": "index.ts", "content": code}],
                    },
                )
                prov = src.admin("/v1/apps/" + name)["providers"][0]["providerId"]
                account = src.admin(
                    "/v1/accounts",
                    {
                        "label": "synthetic-" + name,
                        "provider": prov,
                        "method": "token",
                        "fields": {"token": secret},
                    },
                )["id"]
                src.admin(
                    "/v1/accounts/link",
                    {
                        "app": name,
                        "scope": "user",
                        "requirement": "demo",
                        "account": account,
                    },
                )
                assert value(src, name, "write", v=name) == "ok"
            # Exercise restore with a genuinely enabled, service-bound schedule.
            src.cli("workspace", "add", "scheduler", "--role", "service")
            src.cli(
                "policy", "set", "member:scheduler", "app", "alpha", "--effect", "allow"
            )
            scheduler = src.enroll("scheduler", "reports")
            src.admin(
                "/v1/bindings",
                {
                    "action": "schedule",
                    "app": "alpha",
                    "schedule": "later",
                    "device": scheduler["deviceId"],
                },
            )
            assert call(src, "alpha", "protected")["status"] == "approval-required"
            old = counts(src.data)
            assert old["pending"] and old["enabled"] and old["invites"]
            (src.data / "profile.json").write_text(
                '{"tool_mode":"direct","max_result_bytes":51200}'
            )
            (src.data / "client").mkdir(exist_ok=True)
            (src.data / "client" / "do-not-export").write_text(secret)
            backup(src, "keygen")
            backup(src, "keygen", archive_key=wrong)
            backup(src, "keygen", fail=True)
            src.canaries.extend(
                [
                    key.read_text().strip(),
                    json.loads(vault.read_text())["encryptionKey"],
                ]
            )
            backup(src, "create", final, "--handoff", fail=True)
            stray = src.data / "app_dbs" / "untrusted.db"
            stray.write_text("unrecognized")
            backup(src, "create", live, fail=True)
            assert not live.exists()
            stray.unlink()
            with concurrent.futures.ThreadPoolExecutor(2) as pool:
                worker = pool.submit(value, src, "alpha", "write", v="third")
                assert entered.wait(6)
                try:
                    cancelled = root / "cancelled.link"
                    interrupted = subprocess.Popen(
                        [src.binary, "backup", "create", cancelled, "--key-file", key],
                        env=src.env,
                        cwd=src.root,
                        stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE,
                    )
                    time.sleep(0.20)
                    assert interrupted.poll() is None
                    interrupted.kill()
                    interrupted.communicate(timeout=4)
                    src.check(
                        "cancelled snapshot did not publish", not cancelled.exists()
                    )
                    shot = pool.submit(backup, src, "create", live)
                    time.sleep(0.35)
                    src.check(
                        "snapshot waits for cross-database write",
                        not shot.done() and not live.exists(),
                    )
                finally:
                    resume.set()
                assert worker.result() == "ok"
                saved = shot.result()
            src.check(
                "complete inventory",
                saved["appDatabases"] == 2
                and saved["integrity"] == "ok"
                and saved["credentials"] >= 2,
            )
            src.evidence["elapsedMs"] = saved["elapsedMs"]
            src.cli("workspace", "revoke", device["caller"]["deviceId"])
            data = live.read_bytes()
            assert len(data) > 1024 * 1024 and all(
                v.encode() not in data for v in src.canaries
            )
            assert b"SQLite format" not in data and b"Instructions" not in data
            backup(src, "create", live, fail=True)
            info = backup(src, "inspect", live)
            assert info["id"] == saved["id"] and info["version"] == 1
            proof = backup(src, "verify", live, "--vault-key-file", vault)
            src.check(
                "authenticated archive and all SQLite integrity checks",
                proof["integrity"] == "ok" and proof["credentials"] >= 2,
            )
            backup(src, "verify", live, "--vault-key-file", wrong, fail=True)
            failed = root / "unchanged"
            failed.mkdir()
            sentinel = failed / "precious"
            sentinel.write_text("original")
            rejected_restore(live, failed)
            rejected_restore(live, root / "badkey", archive_key=wrong)
            for name, broken in [
                ("truncated", data[: len(data) // 2]),
                ("tampered", data[:-1] + bytes([data[-1] ^ 1])),
                ("unsupported", b"MLINKBK" + bytes([99]) + data[8:]),
            ]:
                f = root / (name + ".link")
                f.write_bytes(broken)
                rejected_restore(f, root / name)
                assert not (root / name).exists()
            src.check(
                "failed restores leave previous data intact",
                sentinel.read_text() == "original" and not (root / "badkey").exists(),
            )
            backup(src, "restore", live, "--to", dst.data, "--vault-key-file", vault)
            dst.cli("--standalone", "status", fail=True)
            src.check(
                "interrupted restore cannot serve",
                not (dst.data / "client").exists()
                and not (dst.data / "gateway.token").exists()
                and not (dst.data / "service.json").exists()
                and json.loads((dst.data / "profile.json").read_text())["tool_mode"]
                == "direct",
            )
            dst.cli(
                "backup",
                "activate",
                "--confirm",
                "incorrect",
                "--source-offline",
                fail=True,
            )
            assert counts(dst.data)["pending"] == 0
            # A regular backup needs a deliberate disaster-recovery acknowledgement.
            dst.cli("backup", "activate", "--confirm", saved["id"], fail=True)
        dst.cli("backup", "activate", "--confirm", saved["id"], "--source-offline")
        start = time.monotonic()
        with dst.running():
            after = counts(dst.data)
            src.check(
                "authorization reset and schedules paused",
                all(after[n] == 0 for n in ["pending", "enabled", "live", "invites"])
                and all(after[n] == old[n] for n in ["roles", "policies", "links"]),
            )
            src.evidence["restored"] = after
            for token in [src.owner, device["token"]]:
                dst.request(
                    "/v1/me", token=token, status=(401, 403), raw=True, remote=True
                )
            dst.request(
                "/v1/skills/manifest",
                headers={"X-Link-Profile": "worker"},
                token=legacy,
                status=(401, 403),
                raw=True,
                remote=True,
            )
            dst.request(
                "/v1/pair",
                {"invite": invite, "device": "old"},
                status=(400, 401, 403),
                raw=True,
                remote=True,
            )
            assert dst.cli("skills", "show", "manual")["revision"] == revision
            rows = {}
            for name, expected in [("alpha", ["alpha", "third"]), ("beta", ["beta"])]:
                observed = value(dst, name, "status")
                assert [r["value"] for r in observed["rows"]] == expected and observed[
                    "last"
                ] == expected[-1]
                rows[name] = len(expected)
            src.evidence["restoredRows"] = rows
            src.check(
                "real restored credential reaches expected provider",
                value(dst, "alpha", "provider") == "verified"
                and calls == [("/hold", True), ("/who", True)],
            )
            src.evidence["recoveryMs"] = round((time.monotonic() - start) * 1000)
        env_home = root / "env-data"
        env_cfg = {
            **src.env,
            "LINK_DATA_DIR": str(env_home),
            "LINK_ENCRYPTION_KEY": json.loads(vault.read_text())["encryptionKey"],
        }
        backup(src, "restore", live, "--to", env_home, env=env_cfg)
        env_empty = {**src.env, "LINK_DATA_DIR": str(env_home)}
        src.cli(
            "backup",
            "activate",
            "--confirm",
            saved["id"],
            "--source-offline",
            env=env_empty,
            fail=True,
        )
        src.cli(
            "backup",
            "activate",
            "--confirm",
            saved["id"],
            "--source-offline",
            env=env_cfg,
        )
        src.cli(
            "--standalone",
            "status",
            env={**env_cfg, "LINK_ENCRYPTION_KEY": secrets.token_hex(32)},
            fail=True,
        )
        src.cli("--standalone", "status", env=env_empty, fail=True)
        src.cli("--standalone", "status", env=env_cfg)
        src.check(
            "missing environment key never replaced",
            not (env_home / "keys.json").exists(),
        )
        if "--keychain" in sys.argv:
            dst.env["HOME"] = str(Path.home())
            account = dst.cli("keys", "status")["profile"]
            try:
                previous = dst.cli("keys", "migrate-to-keychain")
                migrated = {**dst.env, "LINK_KEY_STORAGE": "os"}
                active = dst.cli("keys", "status", env=migrated)
                with dst.running(LINK_KEY_STORAGE="os"):
                    assert value(dst, "alpha", "provider") == "verified"
                src.check(
                    "rebound to destination native keychain",
                    previous["fingerprint"] == active["fingerprint"]
                    and active["backend"] == "keychain"
                    and not (dst.data / "keys.json").exists(),
                )
            finally:
                cleanup = subprocess.run(
                    [
                        "/usr/bin/security",
                        "delete-generic-password",
                        "-s",
                        "link.vault",
                        "-a",
                        account,
                    ],
                    capture_output=True,
                    check=False,
                    timeout=8,
                )
                assert cleanup.returncode == 0 or (
                    cleanup.returncode == 44 and sys.exc_info()[0] is not None
                )
        # A separate planned handoff needs an offline source and a fenced rollback.
        handoff = backup(src, "create", final, "--handoff")
        src.cli("--standalone", "status", fail=True)
        backup(src, "restore", final, "--to", standby.data, "--vault-key-file", vault)
        standby.cli("backup", "activate", "--confirm", handoff["id"])
        with standby.running():
            assert value(standby, "beta", "provider") == "verified"
            src.cli("--standalone", "status", fail=True)
            backup(standby, "retire", root / "return", fail=True)
        backup(standby, "retire", root / "return")
        standby.cli("--standalone", "status", fail=True)
        backup(src, "rollback", root / "return", archive_key=wrong, fail=True)
        backup(src, "rollback", root / "return")
        backup(src, "rollback", root / "return", fail=True)
        with src.running():
            src.check(
                "single-writer handoff and authenticated rollback",
                value(src, "alpha", "status")["last"] == "third",
            )
        provider.shutdown()
        src.save(sys.argv[2])
