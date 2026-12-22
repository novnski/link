"""Executable E2E. Isolated HOME, loopback authorization server, no real customer login."""

import argparse
import base64
import http.client
import http.server
import json
import os
import secrets
import socket
import sqlite3
import subprocess
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("--output", type=Path)
parser.add_argument(
    "--catalog-size", type=int, default=300, choices=range(3, 10001), metavar="TOOLS"
)
parser.add_argument(
    "--benchmark",
    type=int,
    default=0,
    help="Number of mixed searches to measure using 300 synthetic tools",
)
parser.add_argument(
    "--terminal-helper",
    action="store_true",
    help="Test interactive sign-in via a local pseudo-terminal",
)
parser.add_argument(
    "--tui", action="store_true", help="Exercise the terminal with tmux"
)
args = parser.parse_args()
binary = args.binary.resolve()
os.umask(0o077)
proof = {}


def require(ok, name):
    if not ok:
        raise RuntimeError(name)
    print("PASS", name, flush=True)
    proof[name] = True


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def json_response(self, data):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())

    def do_GET(self):
        self.json_response(
            {
                "issuer": issuer,
                "authorization_endpoint": issuer + "/authorize",
                "token_endpoint": issuer + "/advanced",
                "client_id_metadata_document_supported": True,
                "authorization_response_iss_parameter_supported": True,
            }
        )

    def do_POST(self):
        if self.path == "/advanced":
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if (
                body["resource"] != issuer + "/mcp"
                or body["grant_type"] == "refresh_token"
                and body.get("refresh_token") != issued["refresh_token"]
            ):
                self.send_error(400)
                return
            if (
                self.headers.get("Authorization")
                == "Basic "
                + base64.b64encode(b"private-client:fixture-private-key").decode()
            ):
                method = "client_secret_basic"
            elif body.get("client_secret") == "fixture-private-key":
                method = "client_secret_post"
            elif body.get("client_id") == "https://client.example.invalid/link.json":
                method = "none"
            else:
                self.send_error(401)
                return
            advanced.append(method)
            issued.update(
                access_token=secrets.token_urlsafe(),
                refresh_token=secrets.token_urlsafe(),
            )
            self.json_response(
                {
                    "nested": {"access_token": issued["access_token"]},
                    "refresh_token": issued["refresh_token"],
                    "token_type": "Bearer",
                    "expires_in": 7200,
                }
            )
            return
        if self.path == "/revoke":
            form = parse_qs(
                self.rfile.read(int(self.headers["Content-Length"])).decode()
            )
            if form.get("token") == [issued["refresh_token"]]:
                advanced.append("revoked")
            self.json_response({})
            return
        if self.path == "/mcp":
            message = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if self.headers.get("Authorization") != "Bearer " + issued["access_token"]:
                self.send_error(401)
                return
            method = message["method"]
            if method == "tools/call":
                if escalation.is_set():
                    escalation.clear()
                    self.send_response(403)
                    self.send_header(
                        "WWW-Authenticate",
                        'Bearer error="insufficient_scope", scope="admin"',
                    )
                    self.end_headers()
                    return
                seen.append(message["params"]["name"])
            result = {
                "initialize": {"protocolVersion": "2025-11-25", "capabilities": {}},
                "tools/list": {
                    "tools": [
                        {
                            "name": "ping",
                            "annotations": {"readOnlyHint": True},
                            "inputSchema": {
                                "type": "object",
                                "properties": {"fixture_field": {"type": "string"}},
                            },
                        },
                        {"name": "other", "annotations": {"readOnlyHint": True}},
                    ]
                },
                "tools/call": {"content": [{"type": "text", "text": "pong"}]},
            }.get(method, {})
            if method == "tools/list" and expanded.is_set():
                result["tools"].extend(
                    {
                        "name": f"fixture_tool_{index}",
                        "description": "Read one synthetic row by ID.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"recordId": {"type": "string"}},
                        },
                        "annotations": {"readOnlyHint": True},
                    }
                    for index in range(args.catalog_size - 2)
                )
            payload = json.dumps(
                {"jsonrpc": "2.0", "id": message.get("id"), "result": result}
            ).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
            return
        body = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
        valid = body.get("client_id") == ["test-client"] and self.path == "/token"
        kind = body.get("grant_type", [""])[0]
        calls.append(kind)
        if kind == "refresh_token":
            time.sleep(0.16)
            valid = (
                valid
                and body.get("refresh_token") == [issued["refresh_token"]]
                and not rejection.is_set()
            )
        elif kind == "authorization_code":
            valid = (
                valid
                and body.get("code") == ["example-code"]
                and len(body.get("code_verifier", [""])[0]) >= 43
                and body.get("redirect_uri") == [redirect]
            )
        else:
            valid = False
        if valid:
            issued.update(
                access_token=secrets.token_urlsafe(),
                refresh_token=secrets.token_urlsafe(),
            )
            data = issued
        else:
            data = {"error": "invalid_grant"}
        payload = json.dumps(data).encode()
        self.send_response(200 if valid else 400)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def free():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def endpoint(method, path, data=None, auth=True):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        headers = {"Content-Type": "application/json", "Host": "localhost:" + str(port)}
        if auth:
            headers["Authorization"] = "Bearer " + token
        c.request(method, path, None if data is None else json.dumps(data), headers)
        r = c.getresponse()
        raw = r.read().decode()
        for private in [
            issued["access_token"],
            issued["refresh_token"],
            token,
            "example-code",
        ]:
            if private in raw:
                raise RuntimeError("sensitive response")
        return (
            r.status,
            r.getheader("location"),
            json.loads(raw) if raw.startswith("{") else {},
        )
    finally:
        c.close()


def post(action, **fields):
    return endpoint(
        "POST", "/api/gateway/auth/" + action, {"address": "test_mcp", **fields}
    )[2]


def status():
    return endpoint("GET", "/api/gateway/auth/status")[2]["connections"][0]


def browser():
    for _ in range(100):
        if (home / "browser").exists():
            u = urlsplit((home / "browser").read_text())
            (home / "browser").unlink()
            return parse_qs(u.query)
        time.sleep(0.02)
    raise RuntimeError("No browser authorization")


def respond(**values):
    return endpoint("GET", "/api/oauth/callback?" + urlencode(values), auth=False)[1]


def start():
    global proc
    proc = subprocess.Popen(
        [binary, "serve"],
        env=env,
        cwd=home,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    for _ in range(100):
        if proc.poll() is not None:
            raise RuntimeError("Fixture server startup failed")
        try:
            if endpoint("GET", "/api/service")[0] == 200:
                return
        except OSError:
            time.sleep(0.025)
    raise RuntimeError("Fixture server timed out")


def stop():
    if proc.poll() is None:
        proc.terminate()
        proc.wait(timeout=9)
    errors = proc.stderr.read().decode()
    require(
        all(
            value not in errors
            for value in [
                issued["access_token"],
                issued["refresh_token"],
                token,
                "example-code",
            ]
        ),
        "no_secrets_in_logs",
    )


port = free()
token = secrets.token_urlsafe(32)
rejection = threading.Event()
expanded = threading.Event()
escalation = threading.Event()
advanced = []
calls = []
seen = []
issued = {
    "access_token": secrets.token_urlsafe(),
    "refresh_token": secrets.token_urlsafe(),
    "token_type": "Bearer",
    "expires_in": 7200,
    "scope": "read",
}
with tempfile.TemporaryDirectory(prefix="executor-private-fixture-") as tmp:
    home = Path(tmp)
    folder = home / ".executor"
    (folder / "server-control").mkdir(parents=True)
    (folder / "server-control/auth.json").write_text(json.dumps({"token": token}))
    original = {
        "access": issued["access_token"],
        "renew": issued["refresh_token"],
        "other": "untouched",
    }
    (folder / "auth.json").write_text(json.dumps(original))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    opener = home / "mock-browser"
    opener.write_text('#!/bin/sh\nprintf "%s" "$1" > "$HOME/browser"\n')
    opener.chmod(0o700)
    dest = home / "profile"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    issuer = "http://127.0.0.1:" + str(server.server_port)
    redirect = f"http://localhost:{port}/api/oauth/callback"
    env = {
        "HOME": tmp,
        "PATH": os.environ["PATH"],
        "LINK_PORT": str(port),
        "LINK_ALLOW_PRIVATE_HOSTS": "127.0.0.1",
        "LINK_KEY_STORAGE": "file",
        "LINK_DATA_DIR": str(dest),
        "LINK_BROWSER": str(opener),
        "LINK_ACTIVITY": "off",
    }
    db = sqlite3.connect(folder / "data.db")
    db.executescript("""
    create table integration (slug,plugin_id,name,description,config,tenant);
    create table connection (integration,owner,name,tenant,subject,template,provider,item_ids,expires_at,last_health,provider_state,refresh_item_id,oauth_client,oauth_client_owner,oauth_scope,oauth_token_url,row_id,updated_at);
    create table tool (integration,owner,connection,tenant,subject,name,description,input_schema,output_schema,annotations,plugin_id);
    create table tool_policy (id,owner,pattern,position,action,tenant);
    create table oauth_client(slug,owner,subject,tenant,origin_issuer,authorization_url,origin_redirect_uri,grant,token_endpoint_auth_method,origin_integration,client_id,client_secret_item_id,token_url,resource);
    """)
    db.execute(
        "insert into integration values ('test_mcp','mcp','Test','Example',?, 't')",
        (
            json.dumps(
                {
                    "transport": "remote",
                    "endpoint": issuer + "/mcp",
                    "authenticationTemplate": [
                        {"slug": "oauth", "kind": "oauth2", "scopes": ["read"]}
                    ],
                }
            ),
        ),
    )
    db.execute(
        """insert into connection values('test_mcp','user','default','t','s','oauth','file','{"token":"access"}',?,null,null,'renew','oauth','user','read',null,'fixture-id',0)""",
        (int(time.time() * 1000 + 999999),),
    )
    db.execute(
        """insert into oauth_client values('oauth','user','s','t',?,?,?,'authorization_code',null,'test_mcp','test-client',null,?,?)""",
        (issuer, issuer + "/authorize", redirect, issuer + "/token", issuer + "/mcp"),
    )
    db.commit()
    db.close()

    def cli(*args):
        proc = subprocess.run(
            [binary, *args],
            env=env,
            text=True,
            capture_output=True,
            timeout=10,
            check=True,
        )
        return json.loads(proc.stdout)

    split = "https://login.example.invalid"
    other = "https://api.example.invalid/token"

    def change_origins(origin, token_url):
        with sqlite3.connect(folder / "data.db") as cfg:
            cfg.execute(
                "UPDATE oauth_client SET origin_issuer=?,authorization_url=?,token_url=?",
                (origin, origin + "/authorize", token_url),
            )

    change_origins(split, other)
    try:
        cli("import-executor", "--from", str(folder), "--dry-run")
        raise AssertionError("unapproved issuer")
    except subprocess.CalledProcessError:
        require(True, "17_split_refused_by_default")
    env["LINK_OAUTH_ENDPOINTS"] = json.dumps({split: [other]})
    require(
        cli("import-executor", "--from", str(folder), "--dry-run")["connections"] == 1,
        "17_explicit_split_client",
    )
    env.pop("LINK_OAUTH_ENDPOINTS")
    change_origins(issuer, issuer + "/token")
    summary = cli("import-executor", "--from", str(folder), "--dry-run")
    require(
        summary["connections"] == 1 and not (dest / "gateway.token").exists(),
        "dry_run_no_credentials",
    )
    cli("import-executor", "--from", str(folder))
    start()
    try:
        require(
            status()["lastRefreshedAt"] is None and status()["canRefreshSilently"],
            "unknown_initial_time",
        )
        require(
            endpoint("POST", "/api/gateway/auth/refresh", {}, False)[0] == 401,
            "guarded_refresh",
        )
        require(
            not post("refresh", url="https://untrusted.invalid")["ok"],
            "reject_caller_endpoint",
        )
        initial_revision = endpoint("GET", "/api/gateway/auth/status")[2]["revision"]
        with ThreadPoolExecutor(5) as pool:
            watch = pool.submit(
                endpoint, "GET", "/api/gateway/auth/status?after=" + initial_revision
            )
            time.sleep(0.05)
            ok = list(pool.map(lambda n: post("refresh", mode="silent"), range(4)))
            change = watch.result()[2]
            require(
                change["revision"] != initial_revision
                and change["connections"][0]["state"] in ("refreshing", "connected"),
                "live_display_notified",
            )
        require(
            all(x.get("ok") for x in ok) and len(calls) == 1, "single_flight_refresh"
        )
        saved = json.loads((folder / "auth.json").read_text())
        require(saved == original, "source_unchanged")
        require(issued["refresh_token"] != original["renew"], "credential_rotation")
        require(
            cli("auth", "status", "test_mcp", "--json")["connections"][0] == status(),
            "same_cli_status",
        )
        require(
            cli("auth", "refresh", "test_mcp", "--silent", "--json")["connections"][0][
                "state"
            ]
            == "connected",
            "reuse_rotated_credential",
        )
        first = status()["lastRefreshedAt"]
        require(first and status()["lastMethod"] == "refresh_token", "success_time")
        address = "tools.test_mcp.user.default"
        path = address + ".ping"
        api = "/api/gateway/access"
        require(endpoint("POST", api, {}, False)[0] == 401, "guarded_policy")
        require(
            not cli("search", "ping", "--namespace", address)["items"],
            "empty_before_discovery",
        )
        require(cli("refresh", "test_mcp")["toolCount"] == 2, "discover_remote_tools")

        def policy():
            return {
                t["name"]: t["policy"]
                for t in endpoint("GET", "/api/gateway/catalog")[2]["servers"][0][
                    "tools"
                ]
            }

        require(policy() == {"ping": "approve", "other": "approve"}, "read_defaults")

        def search(term):
            return cli("search", term, "--namespace", address)["items"]

        require(search("fixture_field")[0]["path"] == path, "find_saved_input_property")
        require(search("ping")[0]["path"] == path, "warm_exact_match")
        require(
            cli("search", "--namespace", address, "--limit", "1")["remaining"] == 1,
            "namespace_paging",
        )
        require(
            not endpoint("POST", api, {"target": "tools.*", "action": "approve"})[2][
                "ok"
            ],
            "unknown_scope_rejected",
        )
        cli("access", address, "ask")
        cli("access", path, "block")
        require(
            policy() == {"ping": "block", "other": "ask"}, "shared_access_overrides"
        )
        cli("refresh", address)
        require(policy()["ping"] == "block", "refresh_keeps_rules")
        require(
            "policy_denied" in str(cli("call", path, "--input", "{}")) and not seen,
            "denied_before_upstream",
        )
        cli("access", path, "inherit")
        require(policy()["ping"] == "ask", "reset_inherits_connection")
        pending = cli("call", path, "--input", "{}")
        require("apr_" in str(pending) and not seen, "approval_paused")
        cli("access", address, "inherit")
        require(
            "pong" in str(cli("call", path, "--input", "{}")) and seen == ["ping"],
            "one_live_call",
        )
        if args.tui:
            from tui_journey import journey

            journey(binary, dest, cli, policy, require, args.output)
        if args.benchmark:
            from statistics import median

            before = cli("status")["physFootprintKb"]
            expanded.set()
            require(
                cli("refresh", address)["toolCount"] == args.catalog_size,
                "expanded_discovery",
            )

            after_discovery = cli("status")["physFootprintKb"]
            # Observe a normal launch with the same populated profile and no
            # upstream connection. Report discovery memory separately.
            stop()
            start()
            startup = cli("status")["physFootprintKb"]

            def sample(i):
                term = f"fixture_tool_{i % (args.catalog_size - 2)}"
                begin = time.perf_counter()
                if i % 2:
                    code = (
                        "return (await tools.search({query:"
                        + json.dumps(term)
                        + ",limit:1})).items[0].path"
                    )
                    result = endpoint("POST", "/v1/tools/execute", {"code": code})[2][
                        "execution"
                    ]["value"]
                else:
                    result = endpoint(
                        "POST", "/v1/tools/search", {"query": term, "limit": 1}
                    )[2]["items"][0]["path"]
                if result != address + "." + term:
                    raise RuntimeError("Incorrect ranked search")
                return 1000 * (time.perf_counter() - begin)

            cold = sample(0)
            with ThreadPoolExecutor(4) as pool:
                ms = list(pool.map(sample, range(args.benchmark)))
            time.sleep(2.2)  # Let the blocking pool reach its idle timeout.
            idle = cli("status")["physFootprintKb"]
            proof["search_timings"] = {
                "n": len(ms),
                "before_discovery_kib": before,
                "after_discovery_kib": after_discovery,
                "idle_loaded_profile_kib": startup,
                "after_search_kib": idle,
                "clients": 4,
                "tools": args.catalog_size,
                "cold_ms": round(cold, 2),
                "median_ms": round(median(ms), 2),
                "p95_ms": round(sorted(ms)[int(len(ms) * 0.95)], 2),
            }
            print("Measured", proof["search_timings"])
            expanded.clear()
            require(
                cli("refresh", address)["toolCount"] == 2
                and not search("fixture_tool_257"),
                "removed_tool_not_cached",
            )
        rejection.set()
        require(
            post("refresh")["data"]["state"] == "waiting_for_browser",
            "rejected_grant_falls_back",
        )
        q = browser()
        require(
            q["redirect_uri"] == [redirect]
            and q["code_challenge_method"] == ["S256"]
            and q["scope"] == ["read"],
            "bound_browser_flow",
        )
        require(
            post("refresh")["data"]["state"] == "waiting_for_browser"
            and not (home / "browser").exists(),
            "duplicate_browser_request",
        )
        state = q["state"][0]
        require(
            respond(state="wrong", code="example-code").endswith("failed")
            and status()["pendingUntil"],
            "reject_wrong_state",
        )
        require(
            respond(state=state, error="access_denied").endswith("failed")
            and status()["lastRefreshedAt"] == first
            and json.loads((folder / "auth.json").read_text()) == saved,
            "denial_preserves_previous_token_and_time",
        )
        post("refresh", mode="browser")
        state = browser()["state"][0]
        require(
            post("cancel")["ok"]
            and respond(state=state, code="example-code").endswith("failed"),
            "cancel_and_reject_late_callback",
        )
        post("refresh", mode="browser")
        state = browser()["state"][0]
        require(
            respond(
                state=state, iss="https://other.invalid", code="example-code"
            ).endswith("failed")
            and status()["lastRefreshedAt"] == first,
            "reject_wrong_issuer",
        )
        post("refresh", mode="browser")
        state = browser()["state"][0]
        waiting = endpoint("GET", "/api/gateway/auth/status")[2]
        with ThreadPoolExecutor(1) as pool:
            watch = pool.submit(
                endpoint, "GET", "/api/gateway/auth/status?after=" + waiting["revision"]
            )
            time.sleep(0.04)
            require(
                respond(state=state, iss=issuer, code="example-code").endswith(
                    "connected"
                ),
                "valid_browser_callback",
            )
            changed = watch.result()[2]
        if changed["connections"][0]["state"] == "exchanging":
            changed = endpoint(
                "GET", "/api/gateway/auth/status?after=" + changed["revision"]
            )[2]
        renewed = status()["lastRefreshedAt"]
        require(
            changed["connections"][0]["lastRefreshedAt"] == renewed
            and changed["connections"][0]["state"] == "connected",
            "callback_published_timestamp",
        )
        view = endpoint("GET", "/api/gateway/catalog")[2]
        require(view["servers"][0]["auth"] == status(), "display_snapshot_matches_cli")
        require(
            renewed != first
            and status()["lastMethod"] == "browser"
            and calls.count("authorization_code") == 1,
            "one_successful_exchange",
        )
        require(
            respond(state=state, code="example-code").endswith("failed"),
            "reject_replay",
        )
        stop()
        start()
        require(
            status()["lastRefreshedAt"] == renewed and not status()["pendingUntil"],
            "timestamp_survives_restart",
        )
        disk = b"".join(f.read_bytes() for f in dest.glob("link.db*"))
        require(
            all(
                v.encode() not in disk
                for v in [
                    token,
                    state,
                    "example-code",
                    issued["access_token"],
                    issued["refresh_token"],
                    original["access"],
                    original["renew"],
                ]
            ),
            "vault_secrets_not_in_plaintext",
        )
        require(
            all(
                ((dest / file).stat().st_mode & 0o777) == 0o600
                for file in ["gateway.token", "keys.json"]
            ),
            "private_key_files",
        )
        # Native lifecycle with a public client, no imported grant for this connection.
        settings = home / "new-connection.json"
        new = {
            "transport": "http",
            "endpoint": issuer + "/mcp",
            "label": "Initial",
            "oauth": {
                "client": "test-client",
                "issuer": issuer,
                "authorize": issuer + "/authorize",
                "token": issuer + "/token",
                "resource": issuer + "/mcp",
                "redirect": redirect,
                "scope": "read",
            },
        }
        settings.write_text(json.dumps(new))
        settings.chmod(0o600)

        def change(action):
            return cli("connection", action, "newclient", "--file", str(settings))

        address = change("add")["address"]
        require(address == "tools.newclient.user.default", "31_native_add")

        def manage(data):
            return endpoint("POST", "/api/gateway/manage", data)[2]

        require(
            not manage({"action": "add", "slug": "newclient", "config": new})["ok"],
            "31_duplicate_rejected",
        )
        invalid = {**new, "oauth": {**new["oauth"], "resource": issuer + "/other"}}
        require(
            not manage({"action": "edit", "slug": "newclient", "config": invalid})[
                "ok"
            ],
            "32_invalid_resource_rejected",
        )
        require(cli("access", address)["label"] == "Initial", "31_failed_edit_rollback")
        settings.write_text(json.dumps({**new, "label": "Updated"}))
        require(change("edit")["generation"] == 1, "31_edit")

        def begin():
            cli("auth", "refresh", address, "--browser", "--json")
            return browser()

        stale = begin()
        require(
            stale["code_challenge_method"] == ["S256"]
            and stale["resource"] == [issuer + "/mcp"],
            "32_setup_pkce_and_resource",
        )
        cli("auth", "cancel", address, "--json")
        require(
            respond(state=stale["state"][0], iss=issuer, code="example-code").endswith(
                "failed"
            ),
            "32_cancel_setup",
        )
        stale = begin()
        stop()
        start()
        require(
            cli("access", address)["label"] == "Updated"
            and respond(
                state=stale["state"][0], iss=issuer, code="example-code"
            ).endswith("failed"),
            "31_32_restart_preserves_edit_discards_flow",
        )
        q = begin()
        require(
            respond(state=q["state"][0], iss=issuer, code="example-code").endswith(
                "connected"
            ),
            "32_initial_authorization",
        )
        require(
            respond(state=q["state"][0], iss=issuer, code="example-code").endswith(
                "failed"
            ),
            "32_duplicate_refused",
        )
        rejection.clear()
        require(
            cli("auth", "refresh", address, "--silent", "--json")["connections"][0][
                "state"
            ]
            == "connected",
            "32_silent_after_setup",
        )
        require(cli("refresh", address)["toolCount"] == 2, "31_refresh_after_add")
        cli("access", address + ".ping", "ask")
        pending = cli("call", address + ".ping")
        require(cli("connection", "remove", "newclient")["preview"], "31_preview")
        require(
            cli("connection", "remove", "newclient", "--confirm", address)["removed"]
            == address,
            "31_confirm",
        )
        require(
            not any(
                row["address"] == address for row in cli("connections")["connections"]
            ),
            "31_gone",
        )
        with sqlite3.connect(dest / "link.db") as clean:
            require(
                all(
                    clean.execute(
                        "SELECT count(*) FROM " + table + " WHERE address=?", (address,)
                    ).fetchone()[0]
                    == 0
                    for table in [
                        "gateway_connections",
                        "gateway_tools",
                        "gateway_access",
                        "gateway_aliases",
                    ]
                ),
                "31_cascade",
            )
        require(
            cli("resume", pending["requestId"], "--action", "accept")["status"]
            == "unavailable",
            "31_stale_approval",
        )

        address = "tools.test_mcp.user.default"
        # Modern public and confidential client paths use only the local provider.
        modern = {
            "transport": "http",
            "endpoint": issuer + "/mcp",
            "oauth": {
                "issuer": issuer,
                "metadataUrl": issuer + "/metadata",
                "clientMetadataUrl": "https://client.example.invalid/link.json",
                "scope": "read write",
                "scopeSeparator": ",",
                "redirect": redirect,
                "resource": issuer + "/mcp",
                "tokenRequestFormat": "json",
                "tokenResponsePath": "nested.access_token",
                "revocationEndpoint": issuer + "/revoke",
            },
        }
        for variant in ("none", "client_secret_basic", "client_secret_post"):
            slug = "modern"
            config = {
                **modern,
                "oauth": {**modern["oauth"], "tokenEndpointAuthMethod": variant},
            }
            if variant != "none":
                config["oauth"].update(
                    client="private-client", clientSecret="fixture-private-key"
                )
            else:
                config.update(scriptApp="scripted", requirement="example")
            require(
                manage({"action": "add", "slug": slug, "config": config})["ok"],
                "55 register " + variant,
            )
            if variant == "none":
                source = """
import {defineApp,defineProvider,oauth2,query,object,router} from "apps";
const p=defineProvider({name:"Modern",hosts:["127.0.0.1"],auth:{oauth:oauth2({authorizationUrl:"ISSUER/authorize",tokenUrl:"ISSUER/advanced"})}});
export default defineApp({user:{accounts:{example:p}}},{tools:router({
test:query({input:object({})},async(ctx)=>ctx.user.accounts.example.fields.access_token.startsWith("__link_secret"))
})});
""".replace("ISSUER", issuer)
                endpoint(
                    "POST",
                    "/v1/apps",
                    {
                        "name": "Scripted",
                        "files": [{"path": "index.ts", "content": source}],
                    },
                )
                setup = cli(
                    "call",
                    "tools.link.accounts.createConnectLink",
                    "--input",
                    json.dumps({"app": "scripted", "requirement": "example"}),
                )
                require("/connect/" in str(setup), "55 script connection link")
            cli("auth", "refresh", slug, "--browser", "--json")
            q = browser()
            if variant == "none":
                require(
                    respond(state=q["state"][0], code="example-code").endswith("failed"),
                    "required issuer cannot be omitted",
                )
                cli("auth", "refresh", slug, "--browser", "--json")
                q = browser()
            require(
                q["scope"] == ["read,write"] and q["resource"] == [issuer + "/mcp"],
                "55 separator and resource " + variant,
            )
            if variant == "none":
                require(
                    q["client_id"] == [config["oauth"]["clientMetadataUrl"]], "55 CIMD"
                )
            require(
                respond(state=q["state"][0], code="example-code", iss=issuer).endswith(
                    "connected"
                ),
                "55 nested exchange " + variant,
            )
            require(advanced[-1] == variant, "55 token authentication " + variant)
            if variant == "none":
                require(
                    cli("call", "tools.scripted.test")["execution"]["value"]["value"]
                    is True,
                    "55 script handle",
                )
            old_refresh = issued["refresh_token"]
            cli("auth", "refresh", slug, "--silent", "--json")
            require(
                issued["refresh_token"] != old_refresh, "55 refresh rotation " + variant
            )
            cli("refresh", slug)
            escalation.set()
            result = cli("call", "tools.modern.user.default.ping")
            require(
                "insufficient_scope" in str(result) and "admin" in str(result),
                "55 incremental challenge " + variant,
            )
            cli("auth", "refresh", slug, "--browser", "--json")
            q = browser()
            require(
                set(q["scope"][0].split(",")) == {"read", "write", "admin"},
                "55 cumulative scope " + variant,
            )
            require(
                respond(state=q["state"][0], code="example-code", iss=issuer).endswith(
                    "connected"
                ),
                "55 upgrade " + variant,
            )
            cli("connection", "remove", slug, "--confirm", "tools.modern.user.default")
            require(advanced[-1] == "revoked", "55 revocation " + variant)

        if args.terminal_helper:
            stop()
            data = sqlite3.connect(folder / "data.db")
            cfg = {
                "transport": "remote",
                "endpoint": issuer + "/mcp",
                "authenticationTemplate": [{"slug": "none", "kind": "none"}],
            }
            data.execute("update integration set config=?", (json.dumps(cfg),))
            data.execute(
                "update connection set template='none',item_ids='{}',expires_at=null,oauth_client=null"
            )
            data.commit()
            data.close()
            dest = home / "helper"
            env["LINK_DATA_DIR"] = str(dest)
            terminal = home / "test-terminal"
            terminal.write_text("""#!/usr/bin/env python3
import os,pty,sys
pid,fd = pty.fork()
if not pid:
    os.execv(sys.argv[1], [sys.argv[1]])
os.waitpid(pid, 0)
""")
            terminal.chmod(0o700)
            env["LINK_TERMINAL"] = str(terminal)
            helper = home / "test-login"
            helper.write_text("""#!/bin/sh
test -t 0 && test -t 1 && test "$MARKER" = 'synthetic-helper-value' || exit 8
echo started > "$HOME/helper-started"
if test -e "$HOME/wait"; then exec /bin/sleep 40; fi
test ! -e "$HOME/fail"
""")
            helper.chmod(0o700)
            helpers = home / "helpers.json"
            helpers.write_text(
                json.dumps(
                    {
                        address: {
                            "program": str(helper),
                            "args": [],
                            "terminal": True,
                            "env": {"MARKER": "synthetic-helper-value"},
                        }
                    }
                )
            )
            cli("import-executor", "--from", str(folder), "--helpers", str(helpers))
            start()
            require(
                not post("refresh", program="/invalid")["ok"], "helper_target_is_fixed"
            )
            cli("auth", "refresh", "test_mcp", "--wait", "--json")
            stamp = status()["lastRefreshedAt"]
            require(
                stamp and (home / "helper-started").exists(), "terminal_helper_has_tty"
            )
            (home / "fail").touch()
            post("refresh")
            for _ in range(100):
                if not status()["pendingUntil"]:
                    break
                time.sleep(0.03)
            require(
                status()["lastFailure"] == "sign_in_failed"
                and status()["lastRefreshedAt"] == stamp,
                "helper_failure_preserves_success",
            )
            (home / "wait").touch()
            (home / "helper-started").unlink()
            post("refresh")
            for _ in range(100):
                if (home / "helper-started").exists():
                    break
                time.sleep(0.03)
            require(
                (home / "helper-started").exists()
                and post("cancel")["ok"]
                and status()["lastFailure"] == "cancelled",
                "terminal_cancel",
            )
    finally:
        stop()
        server.shutdown()
        server.server_close()
if args.output:
    args.output.write_text(json.dumps(proof, indent=2) + "\n")
