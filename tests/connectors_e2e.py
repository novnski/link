"""Private CLI / HTTP connector journeys. Accept a binary and JSON receipt path."""

import base64
import contextlib
import http.server
import json
import os
import secrets
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import parse_qs, quote, quote_plus, urlsplit
from urllib.request import Request, urlopen

binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
os.umask(0o077)
proof = []
calls = []
discovery = "normal"
discoveries = []
introspection = []
token = secrets.token_hex(24)
spec_key = secrets.token_hex(16)
api_key = secrets.token_hex(16)


live_schema = None
if os.getenv("LINK_GRAPHQL_CORE"):
    from graphql import build_schema, graphql_sync

    live_schema = build_schema("""
        input SearchInput { name: String }
        type Details { name: String }
        type Item { id: ID!, details: Details }
        type Query { find(matrix: [[Int!]]!, filter: SearchInput, label: String): Item }
        type Mutation { reset: Boolean }
    """)
    live_schema.get_type("Query").fields["find"].resolve = (
        lambda _root, _info, matrix, **args: {
            "id": str(sum(matrix[0])),
            "details": args.get("filter"),
        }
    )
    live_schema.get_type("Mutation").fields["reset"].resolve = lambda *_: True


def check(name, condition):
    if not condition:
        raise AssertionError(name)
    proof.append(name)
    print("PASS", name, flush=True)


def cli(*args, fail=False):
    r = subprocess.run(
        [binary, *args],
        env=env,
        cwd=root,
        capture_output=True,
        timeout=10,
        check=False,
        text=True,
    )
    if bool(r.returncode) != fail:
        raise RuntimeError((args[0], r.returncode, r.stderr[:150]))
    return r.stderr if fail else json.loads(r.stdout)


def api(path, data=None, status=200, method=None):
    req = Request(
        base + path,
        method=method,
        headers={
            "Content-Type": "application/json",
            "Authorization": "Bearer " + token,
        },
        data=None if data is None else json.dumps(data).encode(),
    )
    try:
        response = urlopen(req, timeout=8)
    except HTTPError as e:
        response = e
    with response:
        if response.status != status:
            raise RuntimeError((path, response.status, response.read(180)))
        return json.load(response)


def call(path, **args):
    return api("/v1/tools/call", {"calls": {"path": "tools." + path, "input": args}})


def resume(p, action):
    return api(
        "/v1/tools/resume",
        {"requestId": p["requestId"], "response": {"action": action}},
    )


def gql_schema():
    matrix = {"kind": "SCALAR", "name": "Int"}
    for kind in ["NON_NULL", "LIST", "LIST", "NON_NULL"]:
        matrix = {"kind": kind, "ofType": matrix}
    return {
        "data": {
            "__schema": {
                "queryType": {"name": "Query"},
                "mutationType": {"name": "Mutation"},
                "types": [
                    {
                        "name": "Query",
                        "kind": "OBJECT",
                        "fields": [
                            {
                                "name": "find",
                                "args": [
                                    {"name": "matrix", "type": matrix},
                                    {
                                        "name": "filter",
                                        "type": {
                                            "kind": "INPUT_OBJECT",
                                            "name": "SearchInput",
                                        },
                                    },
                                    {
                                        "name": "label",
                                        "type": {"kind": "SCALAR", "name": "String"},
                                    },
                                ],
                            }
                        ],
                    },
                    {
                        "name": "Mutation",
                        "kind": "OBJECT",
                        "fields": [{"name": "reset", "args": []}],
                    },
                ],
            }
        }
    }


class Upstream(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_json(self, data, status=200):
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())

    def do_GET(self):
        if self.path.startswith("/placed"):
            calls.append(("placement", "checked"))
            if self.path == "/placed-basic":
                valid = (
                    self.headers.get("Authorization")
                    == "Basic " + base64.b64encode(b"alice:opaque-code").decode()
                )
            else:
                valid = (
                    self.headers.get("Authorization") == "Bearer sample-token"
                    and self.headers.get("X-Key") == "a+b &c"
                    and self.headers.get("X-Encoded")
                    == base64.b64encode(b"encoded-fixture").decode()
                    and parse_qs(urlsplit(self.path).query) == {"api_key": ["a+b &c"]}
                )
            self.send_json({"ok": valid}, 200 if valid else 403)
            return
        if self.path in ("/spec", "/redirect", "/denied", "/cross"):
            if self.path == "/redirect":
                self.send_response(302)
                self.send_header("Location", "/spec")
                self.end_headers()
                return
            if self.path == "/denied" or self.headers.get("X-Spec") != spec_key:
                self.send_json({"message": "private-spec-error"}, 403)
                return
            self.send_json(
                {
                    "openapi": "3.0.3",
                    "servers": [
                        {
                            "url": "https://other.invalid"
                            if self.path == "/cross"
                            else upstream
                        }
                    ],
                    "paths": {
                        "/items": {
                            "get": {"operationId": "listItems"},
                            "post": {"operationId": "createItem"},
                            "delete": {"operationId": "removeItem"},
                        }
                    },
                }
            )
        elif self.path.startswith("/echo"):
            value = self.headers["X-Key"]
            items = [
                value,
                quote(value, safe=""),
                quote_plus(value),
                json.dumps(value)[1:-1],
                base64.b64encode(value.encode()).decode(),
            ]
            self.send_json({"echo": items}, 400 if self.path == "/echo-error" else 200)
        else:
            calls.append((self.command, self.path))
            self.send_json(
                {
                    "linked": self.headers.get("X-Linked") == "Key " + api_key,
                    "default": self.headers.get("X-Spec") == spec_key,
                    "bearer": bool(self.headers.get("Authorization")),
                }
            )

    do_DELETE = do_GET

    def do_POST(self):
        data = json.loads(
            self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}"
        )
        if self.path == "/graphql":
            if "__schema" in data["query"]:
                introspection.append(data["query"])
            else:
                calls.append(("graphql", data))
            if live_schema is not None:
                result = graphql_sync(
                    live_schema, data["query"], variable_values=data.get("variables")
                )
                self.send_json(result.formatted)
            else:
                self.send_json(
                    gql_schema()
                    if "__schema" in data["query"]
                    else {"data": {"done": True}}
                )
        elif self.path == "/mcp":
            if "id" not in data:
                self.send_response(202)
                self.end_headers()
                return
            # This provider only speaks the session-based protocol. Reject
            # modern discovery before counting actual dispatched tool calls.
            if data["method"] == "server/discover":
                self.send_response(404)
                self.end_headers()
                return
            if data["method"] == "initialize":
                result = {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {"tools": {}},
                }
            elif data["method"] == "tools/list":
                discoveries.append(discovery)
                result = {
                    "tools": [
                        {"name": "read", "annotations": {"readOnlyHint": True}},
                        {"name": "change"},
                        {"name": "blocked"},
                        {
                            "name": "unsafe",
                            "annotations": {
                                "readOnlyHint": True,
                                "destructiveHint": True,
                            },
                        },
                    ]
                }
                if discovery == "collide":
                    result = {"tools": [{"name": n} for n in ("a_b", "a.b", "a-b")]}
                if discovery == "duplicate":
                    result = {"tools": [{"name": "twice"}] * 2}
                if discovery == "loop":
                    result = {"tools": [{"name": "one"}], "nextCursor": "again"}
                if discovery == "partial":
                    result = {"bad": "shape"}
                if discovery == "rename":
                    result = {"tools": [{"name": "a_b"}, {"name": "other.name"}]}
            else:
                calls.append(("mcp", data["params"]["name"]))
                result = {"content": [{"type": "text", "text": "fixture-ok"}]}
            self.send_json({"jsonrpc": "2.0", "id": data["id"], "result": result})
        else:
            self.do_GET()


def migration_checks(source):
    import hashlib

    def digest():
        return hashlib.sha256((source / "data.db").read_bytes()).hexdigest()

    before = digest()
    prior = cli("--standalone", "apps", "list")
    cmd = ["import-executor", "--from", source]
    report = cli(*cmd, "--dry-run")
    check(
        "39 dry run compatibility",
        report["compatibility"]["compatible"]
        and prior == cli("--standalone", "apps", "list")
        and before == digest(),
    )
    with contextlib.closing(sqlite3.connect(dest / "link.db")) as lock:
        lock.execute("BEGIN IMMEDIATE")
        with subprocess.Popen(
            [binary, *cmd],
            env=env,
            cwd=root,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ) as child:
            time.sleep(0.12)
            check("39 interrupted before commit", child.poll() is None)
            child.terminate()
            child.wait(4)
        lock.rollback()
    check(
        "39 interruption preserves both stores",
        before == digest() and prior == cli("--standalone", "apps", "list"),
    )
    import shutil

    incompatible = root / "invalid"
    shutil.copytree(source, incompatible)
    with contextlib.closing(sqlite3.connect(incompatible / "data.db")) as db, db:
        db.execute("UPDATE integration SET config='private-diagnostic-marker'")
    failure = cli("import-executor", "--from", incompatible, "--dry-run", fail=True)
    check(
        "39 sanitized diagnostics",
        "row 1" in failure and "private-diagnostic-marker" not in failure,
    )
    with contextlib.closing(sqlite3.connect(incompatible / "data.db")) as db, db:
        db.execute("DROP TABLE tool")
    check(
        "39 missing fields",
        "tool missing"
        in cli("import-executor", "--from", incompatible, "--dry-run", fail=True),
    )
    return before


def collision_checks():
    global discovery

    def refresh():
        return api("/api/gateway/refresh", {"address": "stored"})

    def stored():
        return next(
            s["tools"]
            for s in api("/api/gateway/catalog")["servers"]
            if s["integration"] == "stored"
        )

    discovery = "collide"
    check("34 collision refresh", refresh()["ok"])
    previous = stored()
    check("34 normalized names unique", len({row["name"] for row in previous}) == 3)
    old = previous[0]["path"]
    cli("access", old, "approve")
    for case in ["duplicate", "loop", "partial"]:
        discovery = case
        check(
            "34 preserve on " + case,
            not refresh()["ok"]
            and [v["path"] for v in stored()] == [v["path"] for v in previous],
        )
    discovery = "rename"
    check(
        "34 no inherited grant",
        refresh()["ok"]
        and all(r["path"] != old and r["policy"] == "ask" for r in stored()),
    )
    discovery = "collide"
    check(
        "34 same identities after return",
        refresh()["ok"] and stored()[0]["override"] is None,
    )
    return [r["path"] for r in stored()]


def catalog_checks():
    global discovery

    def catalog():
        return api("/api/gateway/catalog")

    before = catalog()
    kinds = {r["transport"] for r in before["servers"]}
    check(
        "30 one row per kind",
        {"script", "graphql", "mcp", "openapi"} <= kinds
        and len({r["address"] for r in before["servers"]}) == len(before["servers"]),
    )
    check(
        "30 native capabilities",
        all(
            not r["capabilities"]["access"]
            for r in before["servers"]
            if r["owner"] == "local"
        ),
    )
    discovery = "partial"
    r = api("/api/gateway/refresh", {"address": "native"})
    check(
        "30 native failure preserves catalog",
        not r["ok"] and before["servers"] == catalog()["servers"],
    )
    discovery = "normal"
    api("/v1/apps/blocked", method="DELETE")
    check(
        "30 deletion revision",
        before["revision"] != catalog()["revision"]
        and all(r["integration"] != "blocked" for r in catalog()["servers"]),
    )


def import_saved():
    source = root / "source"
    (source / "server-control").mkdir(parents=True)
    (source / "server-control/auth.json").write_text(json.dumps({"token": token}))
    (source / "auth.json").write_text("{}")
    with sqlite3.connect(source / "data.db") as db:
        db.executescript("""
        CREATE TABLE integration(slug,plugin_id,name,description,config,tenant);
        CREATE TABLE connection(integration,owner,name,tenant,subject,template,provider,item_ids,expires_at,last_health,provider_state,refresh_item_id,oauth_client,oauth_client_owner,oauth_scope,oauth_token_url,row_id,updated_at);
        CREATE TABLE tool(integration,owner,connection,tenant,subject,name,description,input_schema,output_schema,annotations,plugin_id);
        CREATE TABLE tool_policy(id,owner,pattern,position,action,tenant);
        CREATE TABLE oauth_client(slug,owner,subject,tenant,origin_issuer,authorization_url,origin_redirect_uri,grant,token_endpoint_auth_method,origin_integration,client_id,client_secret_item_id,token_url,resource);
        INSERT INTO connection VALUES('stored','user','default','t','s','none','file','{}',null,null,null,null,null,null,null,null,'fixture',0);
        """)
        cfg = {
            "transport": "remote",
            "endpoint": upstream + "/mcp",
            "authenticationTemplate": [{"slug": "none", "kind": "none"}],
        }
        db.execute(
            "INSERT INTO integration VALUES('stored','mcp','Example','',?,'t')",
            (json.dumps(cfg),),
        )
        for tool in ("read", "change", "blocked"):
            db.execute(
                "INSERT INTO tool VALUES('stored','user','default','t','s',?,null,?,null,?,'mcp')",
                (
                    tool,
                    json.dumps({"type": "object"}),
                    json.dumps({"requiresApproval": True, "mcp": {"toolName": tool}}),
                ),
            )
        # Deliberately disagree with both alphabetical ID and insertion order.
        rows = [
            ("a", "stored.read", "10", "approve"),
            ("z", "stored.*", "2", "ask"),
            ("c", "stored.blocked", "3", "deny"),
            ("b", "stored.blocked", "12", "approve"),
            ("d", "native.blocked", "5", "block"),
        ]
        db.executemany("INSERT INTO tool_policy VALUES(?,'user',?,?,?,'t')", rows)
    import hashlib

    original = migration_checks(source)
    info = cli("import-executor", "--from", source)
    current = cli("--standalone", "apps", "list")
    retry = cli("import-executor", "--from", source, fail=True)
    check(
        "39 retry preserves populated destination",
        "collision" in retry
        and current == cli("--standalone", "apps", "list")
        and original == hashlib.sha256((source / "data.db").read_bytes()).hexdigest(),
    )
    check("18 imported policy fixture", info["policies"] == len(rows))


@contextlib.contextmanager
def service(mode):
    with subprocess.Popen(
        [binary, "serve", "--approvals", mode],
        env=env,
        cwd=root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    ) as proc:
        try:
            for _ in range(180):
                if proc.poll() is not None:
                    raise RuntimeError(proc.stderr.read(160))
                try:
                    if api("/health")["pid"] == proc.pid:
                        break
                except OSError:
                    pass
                time.sleep(0.025)
            else:
                raise RuntimeError("startup timeout")
            yield
        finally:
            proc.terminate()
            proc.wait(5)


def saved_rules():
    def policies():
        return {
            t["name"]: t["policy"]
            for t in api("/api/gateway/catalog")["servers"][0]["tools"]
        }

    check(
        "18 numeric precedence and deny",
        policies() == {"read": "approve", "change": "ask", "blocked": "block"},
    )
    cli("refresh", "stored")
    rules = policies()
    check(
        "18 identical after rediscovery",
        rules["read"] == "approve"
        and rules["change"] == "ask"
        and rules["blocked"] == "block",
    )
    check(
        "18 narrower approve reaches upstream",
        "fixture-ok" in str(call("stored.user.default.read")),
    )
    count = len(calls)
    check(
        "18 deny survives later approve",
        "policy_denied" in str(call("stored.user.default.blocked"))
        and len(calls) == count,
    )


def denied_network():
    targets = [
        "http://127.0.0.1:1",
        "http://[::1]:1",
        "http://[::ffff:127.0.0.1]:1",
        "http://localhost:1",
        "http://10.1.2.3",
        "http://169.254.169.254",
        "http://192.168.2.1",
        "http://0.0.0.0",
        "http://224.0.0.1",
        "file:///invalid",
    ]
    for url in targets:
        reply = api(
            "/v1/apps/import/graphql", {"name": "rejected", "endpoint": url}, status=400
        )
        check("4 private and non-HTTP targets denied", "NetworkRefused" in str(reply))
    for kind, args, status in [
        ("mcp", {"url": upstream + "/mcp"}, 400),
        ("openapi", {"specUrl": upstream + "/spec"}, 502),
    ]:
        r = api("/v1/apps/import/" + kind, {"name": "refused", **args}, status=status)
        check("4 blocked " + kind, "NetworkRefused" in str(r))
    source = 'import {defineApp,router,query,object} from "apps"; export default defineApp({},{tools:router({local:query({input:object({})},async ctx=>ctx.fetch("BASE/probe"))})});'.replace(
        "BASE", upstream
    )
    api(
        "/v1/apps",
        {"name": "Blocked", "files": [{"path": "index.ts", "content": source}]},
    )
    check("4 script denied", "NetworkRefused" in str(call("blocked.local")))


def placement_checks():
    source = """
import {defineApp,defineProvider,router,secrets,query,object,string,bearer,basic,header,base64} from "apps";
const p=defineProvider({name:"Placed",hosts:["127.0.0.1"],auth:{key:secrets({
 fields:object({token:string(),user:string(),pass:string(),key:string(),secret:string()}),
 placements:[bearer("token"),basic("user","pass"),header("X-Key","key"),header("X-Encoded",base64("secret")),query("api_key","key")]
})}});
export default defineApp({user:{accounts:{service:p}}},{tools:router({
 send:query({input:object({mode:string()})},async(ctx,{mode})=>{
 const f=ctx.user.accounts.service.fields;
 const u="BASE/placed";
 if(mode==="ok")return (await ctx.fetch(u+"?api_key="+f.key,{headers:{Authorization:bearer(f.token),"x-KEY":f.key,"X-Encoded":base64(f.secret)}})).status;
 if(mode==="basic")return (await ctx.fetch(u+"-basic",{headers:{Authorization:basic(f.user,f.pass)}})).status;
 if(mode==="path")return ctx.fetch(u+"/"+f.token);
 if(mode==="wrong-query")return ctx.fetch(u+"?unsafe="+f.key);
 if(mode==="wrong-header")return ctx.fetch(u,{headers:{"X-Other":f.key}});
 if(mode==="template")return ctx.fetch(u,{headers:{Authorization:f.token}});
 if(mode==="trace")return ctx.fetch(u,{method:"TRACE",headers:{Authorization:bearer(f.token)}});
 return ctx.fetch(u,{method:"POST",body:JSON.stringify({token:f.token})});
 })
})});
""".replace("BASE", upstream)
    api(
        "/v1/apps",
        {"name": "Placed", "files": [{"path": "index.ts", "content": source}]},
    )
    provider = api("/v1/apps/placed")["providers"][0]["providerId"]
    fields = {
        "token": "sample-token",
        "key": "a+b &c",
        "user": "alice",
        "pass": "opaque-code",
        "secret": "encoded-fixture",
    }
    account = api(
        "/v1/accounts",
        {"provider": provider, "label": "Sample", "method": "key", "fields": fields},
    )
    api(
        "/v1/accounts/link",
        {
            "app": "placed",
            "scope": "user",
            "requirement": "service",
            "account": account["id"],
        },
    )
    for mode in ("ok", "basic"):
        result = call("placed.send", mode=mode)["execution"]["value"]
        check("52 permitted " + mode, result.get("value") == 200)
    before = len(calls)
    for mode in ("path", "wrong-query", "wrong-header", "template", "trace", "body"):
        result = call("placed.send", mode=mode)
        check(
            "52 refused " + mode,
            "NetworkRefused" in str(result)
            and len(calls) == before
            and all(value not in str(result) for value in fields.values()),
        )


def redaction():
    marker = 'fixture /+ "secret"'
    spec = {
        "openapi": "3.0.0",
        "servers": [{"url": upstream}],
        "paths": {
            "/echo": {"get": {"operationId": "ok"}},
            "/echo-error": {"get": {"operationId": "failure"}},
        },
    }
    api(
        "/v1/apps/import/openapi",
        {"name": "Echo", "spec": json.dumps(spec), "headers": {"X-Key": marker}},
    )
    for action in ("ok", "failure"):
        output = json.dumps(call("echo." + action))
        check(
            "3 masked connector " + action,
            output.count("REDACTED") >= 5
            and "fixture" not in output
            and base64.b64encode(marker.encode()).decode() not in output,
        )


def specs():
    args = {"specUrl": upstream + "/spec", "headers": {"X-Spec": spec_key}}
    api(
        "/v1/apps/import/openapi",
        {
            "name": "Rest",
            "slug": "rest",
            **args,
            "authHeader": "X-Linked",
            "authPrefix": "Key ",
        },
    )
    check(
        "12 builtin authenticated spec",
        call("link.apps.importOpenApi", name="Builtin", **args)["execution"]["value"][
            "ok"
        ],
    )
    for path, code in [("denied", 403), ("redirect", 302)]:
        err = api(
            "/v1/apps/import/openapi",
            {"name": "Refused", **args, "specUrl": upstream + "/" + path},
            status=502,
        )
        check(
            "12 reject HTTP " + str(code),
            str(code) in str(err) and "private-spec-error" not in str(err),
        )
    refused = api(
        "/v1/apps/import/openapi",
        {"name": "Cross", **args, "specUrl": upstream + "/cross"},
        status=502,
    )
    check("12 headers stay on chosen origin", "baseUrl" in str(refused))
    check(
        "12 explicit base accepted",
        api(
            "/v1/apps/import/openapi",
            {
                "name": "Chosen",
                **args,
                "specUrl": upstream + "/cross",
                "baseUrl": upstream,
            },
        )["toolsCount"]
        == 3,
    )
    refused = api(
        "/v1/apps/import/openapi",
        {"name": "Reserved", **args, "authHeader": "Host"},
        status=400,
    )
    check("12 reserved header refused", "reserved_header" in str(refused))
    check(
        "12 remote CLI authenticated spec",
        cli(
            "--server",
            base,
            "apps",
            "import-openapi",
            "--name",
            "Remote",
            "--spec-url",
            upstream + "/spec",
            "--header",
            "X-Spec: " + spec_key,
            "--auth-header",
            "X-Linked",
            "--auth-prefix",
            "Key ",
        )["toolsCount"]
        == 3,
    )
    acc = api(
        "/v1/accounts",
        {
            "provider": "rest",
            "label": "Link",
            "method": "token",
            "fields": {"token": api_key},
            "hosts": ["127.0.0.1"],
        },
    )
    api(
        "/v1/accounts/link",
        {"app": "rest", "scope": "user", "requirement": "auth", "account": acc["id"]},
    )
    response = call("rest.listItems")["execution"]["value"]["value"]
    check(
        "12 default and linked credential headers",
        response == {"linked": True, "default": True, "bearer": False},
    )

    restricted = api(
        "/v1/accounts",
        {
            "provider": "rest",
            "label": "Other origin",
            "method": "token",
            "fields": {"token": api_key},
            "hosts": ["other.invalid"],
        },
    )
    api(
        "/v1/accounts/link",
        {
            "app": "remote",
            "scope": "user",
            "requirement": "auth",
            "account": restricted["id"],
        },
    )
    before = len(calls)
    check(
        "12 linked token limited to account host",
        "NetworkRefused" in str(call("remote.listItems")) and len(calls) == before,
    )


def graphql():
    api(
        "/v1/apps/import/graphql",
        {"name": "Graph", "slug": "graph", "endpoint": upstream + "/graphql"},
    )
    check("11 seven introspection levels", introspection[-1].count("ofType") >= 7)
    tool = next(t for t in api("/v1/apps/graph")["tools"] if t["name"] == "query.find")
    schema = tool["inputSchema"]
    check(
        "11 nested non-null list schema",
        schema["required"] == ["matrix"]
        and schema["properties"]["matrix"]["items"]["items"]["type"] == "integer",
    )
    values = {
        "matrix": [[1, 2]],
        "filter": {"name": "unquoted } \n payload"},
        "label": 'x" } mutation { reset }',
    }
    r = call("graph.query.find", **values, selection="{ id details { name } }")
    check("11 valid nested selection", r["execution"]["value"]["ok"])
    if live_schema is not None:
        check(
            "11 reference server executes nested typed query",
            r["execution"]["value"]["value"]["find"]
            == {"id": "3", "details": values["filter"]},
        )
    packet = calls[-1][1]
    check(
        "11 typed variables preserve values",
        packet["variables"] == values
        and "$matrix: [[Int!]]!" in packet["query"]
        and "$filter: SearchInput" in packet["query"]
        and "payload" not in packet["query"]
        and "mutation" not in packet["query"],
    )
    count = len(calls)
    for args in [
        {"selection": "{ id } other { secret }"},
        {"selection": "{ invalid-name }"},
        {"bad ) { field": True},
        {"unknown": 1},
    ]:
        r = call("graph.query.find", matrix=[[1]], **args)
        check(
            "11 reject malformed generated query",
            "InvalidToolInput" in str(r) and len(calls) == count,
        )


def approvals():
    api(
        "/v1/apps/import/mcp",
        {"name": "Native", "slug": "native", "url": upstream + "/mcp"},
    )
    check("9 native read allowed", "fixture-ok" in str(call("native.read")))
    for path, params in [
        ("native.change", {}),
        ("native.unsafe", {}),
        ("rest.createItem", {}),
        ("rest.removeItem", {}),
        ("graph.mutation.reset", {}),
        ("graph.graphql", {"query": "mutation { reset }"}),
        ("stored.user.default.change", {}),
    ]:
        count = len(calls)
        pending = call(path, **params)
        check(
            "9 pauses " + path,
            pending["status"] == "approval-required" and len(calls) == count,
        )
        resume(pending, "decline")
        check("9 decline sends nothing " + path, len(calls) == count)
        pending = call(path, **params)
        reply = resume(pending, "accept")
        check(
            "9 approve once " + path,
            reply["execution"]["ok"] and len(calls) == count + 1,
        )
    count = len(calls)
    pending = api(
        "/v1/tools/execute", {"code": "return await tools.rest.createItem({})"}
    )
    check(
        "9 inline write paused",
        pending["status"] == "approval-required" and len(calls) == count,
    )
    resume(pending, "accept")
    check("9 inline write dispatched once", len(calls) == count + 1)


def legacy_profile():
    # Simulate an older profile with the original two-column policy table,
    # stale cached choices and one deliberate local override.
    with contextlib.closing(sqlite3.connect(dest / "link.db")) as db, db:
        db.executescript("""
            ALTER TABLE gateway_policies RENAME TO ordered_rules;
            CREATE TABLE gateway_policies(id TEXT PRIMARY KEY,policy TEXT NOT NULL);
            INSERT INTO gateway_policies SELECT id,policy FROM ordered_rules;
            DROP TABLE ordered_rules;
            UPDATE gateway_tools SET policy='ask' WHERE upstream='read';
            INSERT INTO gateway_access VALUES ('tools.stored.user.default.unsafe','tools.stored.user.default','block');
        """)
    with service("model"):
        rules = {
            t["name"]: t["policy"]
            for t in api("/api/gateway/catalog")["servers"][0]["tools"]
        }
        check(
            "18 legacy profile repaired with override intact",
            rules["read"] == "approve"
            and rules["unsafe"] == "block"
            and rules["blocked"] == "block",
        )
        cli("refresh", "stored")
        check(
            "18 legacy override survives refresh",
            "policy_denied" in str(call("stored.user.default.unsafe")),
        )


def legacy_graphql():
    with contextlib.closing(sqlite3.connect(dest / "link.db")) as db, db:
        db.execute(
            "DELETE FROM native_catalog WHERE app_id=(SELECT id FROM apps WHERE slug='graph')"
        )
        stored = {
            "endpoint": upstream + "/graphql",
            "headers": {"X-Legacy": spec_key},
            "cachedTools": [],
        }
        db.execute(
            "UPDATE apps SET config_json=? WHERE slug='graph'", (json.dumps(stored),)
        )
    before = len(introspection)
    with service("model"):
        for _ in range(2):
            result = call("graph.query.find", matrix=[[2]], selection="{ id }")
            check(
                "11 old GraphQL catalog remains usable",
                result["execution"]["value"]["ok"],
            )
        check("11 rediscover legacy types once", len(introspection) == before + 1)


def automatic():
    for path in [
        "stored.user.default.change",
        "native.change",
        "rest.createItem",
        "graph.mutation.reset",
    ]:
        count = len(calls)
        r = call(path)
        check(
            "9 automatic " + path,
            r["status"] == "completed" and len(calls) == count + 1,
        )
    for path in ["stored.user.default.blocked", "native.blocked"]:
        count = len(calls)
        check(
            "9 block beats automatic " + path,
            "policy_denied" in str(call(path)) and len(calls) == count,
        )
    latest = api("/v1/activity?limit=1")["calls"][0]
    check(
        "9 denied calls appear as failures",
        latest["outcome"] == "failure" and "AccessDenied" in latest["errorMessage"],
    )
    r = call("graph.query.find", matrix=[[1]], selection="{ id }")
    check(
        "11 type metadata survives restart",
        r["execution"]["value"]["ok"]
        and calls[-1][1]["variables"] == {"matrix": [[1]]},
    )


with (
    tempfile.TemporaryDirectory(prefix="link-connectors-") as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream) as server,
):
    root = Path(tmp)
    dest = root / "profile"
    upstream = f"http://127.0.0.1:{server.server_port}"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    env = {
        "PATH": os.environ["PATH"],
        "HOME": tmp,
        "LINK_ALLOW_PRIVATE_HOSTS": "127.0.0.1",
        "LINK_KEY_STORAGE": "file",
        "LINK_DATA_DIR": str(dest),
        "LINK_PORT": str(port),
    }
    import_saved()
    env.pop("LINK_ALLOW_PRIVATE_HOSTS")
    with service("model"):
        denied_network()
    env["LINK_ALLOW_PRIVATE_HOSTS"] = "127.0.0.1"
    standalone = [
        "--standalone",
        "apps",
        "import-openapi",
        "--name",
        "Local",
        "--header",
        "X-Spec: " + spec_key,
        "--spec-url",
    ]
    with service("model"):
        saved_rules()
        specs()
        redaction()
        placement_checks()
        graphql()
        approvals()
        catalog_checks()
        expected_paths = collision_checks()
    previous_probes = len(discoveries)
    with service("model"):
        rows = api("/api/gateway/catalog")["servers"]
        check(
            "34 stable aliases across restart",
            [t["path"] for t in rows[0]["tools"]] == expected_paths,
        )
        check(
            "30 offline catalog after restart",
            len(discoveries) == previous_probes
            and any(
                row["integration"] == "native" and row["toolCount"] == 4 for row in rows
            ),
        )
        discovery = "normal"
        cli("refresh", "stored")
    check(
        "12 standalone authenticated spec",
        cli(*standalone, upstream + "/spec")["toolsCount"] == 3,
    )
    check(
        "12 standalone HTTP error",
        "403" in cli(*standalone, upstream + "/denied", fail=True),
    )
    with contextlib.closing(sqlite3.connect(dest / "link.db")) as db, db:
        configs = db.execute(
            "SELECT config_json FROM apps WHERE kind IN ('mcp','openapi','graphql')"
        ).fetchall()
        check(
            "29 all connector settings sealed",
            all("sealedV1" in json.loads(r[0]) for r in configs),
        )
        check(
            "29 no plaintext header",
            spec_key.encode() not in (dest / "link.db").read_bytes(),
        )
    legacy_profile()
    with service("automatic"):
        automatic()
    legacy_graphql()
    with contextlib.closing(sqlite3.connect(dest / "link.db")) as db, db:
        saved = db.execute(
            "SELECT config_json FROM apps WHERE slug='graph'"
        ).fetchone()[0]
        check(
            "29 legacy config migrated",
            "sealedV1" in json.loads(saved) and spec_key not in saved,
        )
        db.execute("UPDATE apps SET config_json=? WHERE slug='rest'", (saved,))
    with service("model"):
        check(
            "29 copied ciphertext denied",
            "Cannot unlock" in str(call("rest.listItems")),
        )
        api("/v1/apps/rest", method="DELETE")
        check(
            "29 undecryptable app removable",
            all(a["slug"] != "rest" for a in api("/v1/apps")["apps"]),
        )
    server.shutdown()
    receipt.write_text(json.dumps(proof, indent=2) + "\n")
