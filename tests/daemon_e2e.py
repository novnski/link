"""Real binary, synthetic profile, loopback only. Pass the executable and receipt path."""

import contextlib
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

binary = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
proof = []
os.umask(0o077)


def check(name, passed):
    if not passed:
        raise AssertionError(name)
    proof.append(name)
    print("PASS", name, flush=True)


def api(path, data=None, status=200, method=None):
    r = Request(
        base + path,
        data=None if data is None else json.dumps(data).encode(),
        method=method,
        headers={"Content-Type": "application/json", "Authorization": "Bearer " + key},
    )
    try:
        res = urlopen(r, timeout=8)
    except HTTPError as err:
        res = err
    with res:
        raw = res.read()
        if res.status != status:
            raise RuntimeError((path, res.status, raw[:280]))
        return json.loads(raw) if raw else {}


def tool(name, **args):
    return api(
        "/mcp",
        {
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {"name": name, "arguments": args},
        },
    )["result"]


def call(path, **args):
    return api("/v1/tools/call", {"calls": {"path": "tools." + path, "input": args}})


def execute(code):
    return api("/v1/tools/execute", {"code": code})


def resume(pause, action, **content):
    return api(
        "/v1/tools/resume",
        {
            "requestId": pause["requestId"],
            "response": {"action": action, "content": content},
        },
    )


def deploy(name, code):
    return api(
        "/v1/apps",
        {"name": name, "slug": name, "files": [{"path": "index.ts", "content": code}]},
    )


def cli(*args, fail=False):
    p = subprocess.run(
        [binary, *args], env=env, cwd=root, capture_output=True, timeout=12, check=False
    )
    if fail:
        if not p.returncode:
            raise AssertionError(args[0])
        return p.stderr.decode()
    if p.returncode:
        raise RuntimeError(p.stderr[:280])
    return json.loads(p.stdout)


@contextlib.contextmanager
def service():
    global key
    proc = subprocess.Popen(
        [binary, "serve"],
        cwd=root,
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    try:
        for _ in range(200):
            if proc.poll() is not None:
                raise RuntimeError(proc.stderr.read()[:240])
            if (profile / "gateway.token").is_file():
                key = (profile / "gateway.token").read_text().strip()
                try:
                    if api("/health")["pid"] == proc.pid:
                        break
                except OSError:
                    pass
            time.sleep(0.025)
        else:
            raise RuntimeError("startup timeout")
        yield proc
    finally:
        if proc.poll() is None:
            proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        proc.stderr.close()


APP = """
import {defineApp,router,query,mutation,object,string} from "apps";
export default defineApp({}, {tools:router({
approve:mutation({input:object({target:string()}),approval:"Review change"},async (_,x)=>x.target),
ping:query({input:object({})},async ()=>42)
})});
"""


def approvals():
    deploy("review", APP)
    p = execute(
        'await tools.review.approve({target:"first"});return await tools.review.approve({target:"second"});'
    )
    check("5 first preview", p["invocation"]["input"] == {"target": "first"})
    for bad in [
        {},
        {"response": None},
        {"response": {"decision": "accept"}},
        {"response": {"action": "typo"}},
        {"response": {"action": "accept", "content": []}},
    ]:
        r = tool("resume", requestId=p["requestId"], **bad)
        check(
            "1 malformed reply retained",
            r["isError"]
            and "InvalidToolInput" in str(r)
            and len(api("/v1/approvals")["pending"]) == 1,
        )
    second = resume(p, "accept")
    check("5 second preview", second["invocation"]["input"] == {"target": "second"})
    check(
        "1 valid response", resume(second, "accept")["execution"]["value"] == "second"
    )
    check("19 recent answer", resume(second, "accept")["reason"] == "answered")
    if os.getenv("LINK_CHECK_HISTORY"):
        for _ in range(1000):
            item = call("review.approve", target="discard")
            resume(item, "decline")
        check(
            "19 bounded history",
            resume(second, "accept")["reason"] == "not-found"
            and resume(item, "accept")["reason"] == "answered",
        )


def stdio():
    stub = root / "provider.py"
    stub.write_text("""import sys,os,json
from pathlib import Path
Path('invoked').write_text('yes')
for line in sys.stdin:
 req=json.loads(line)
 if 'id' not in req:continue
 assert 'PRIVATE_PARENT' not in os.environ
 assert os.environ.get('EXPLICIT')=='fixture'
 result={'protocolVersion':'2025-11-25'}
 if req['method']=='tools/list':
  if 'cursor' not in req['params']:
   cursor=str(os.getpid())
   result={'tools':[{'name':'probe','inputSchema':{'type':'object'}}], 'nextCursor':cursor}
  else:
   assert req['params']['cursor']==cursor
   result={'tools':[{'name':'get_info', 'description':'Details: '+os.environ['API_TOKEN'],
                     'annotations':{'readOnlyHint':True}, 'inputSchema':{'type':'object',
                     'properties':{'info_level':{'type':'string','enum':['info','warn']}}}}]}
 elif req['method']=='tools/call':
  assert req['params']['name']=='get_info'
  assert req['params']['arguments']=={'info_level':'info'}
  result={'structuredContent':{'info_level':os.environ['LOG_LEVEL'],'echo':os.environ['API_TOKEN']}}
 print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}),flush=True)
""")
    data = {"name": "Fixture", "command": sys.executable, "args": [str(stub)]}
    for r in [
        call("link.apps.importMcp", **data),
        execute("return await tools.executor.apps.importMcp(" + json.dumps(data) + ")"),
    ]:
        check(
            "57 local registration restricted",
            "trusted CLI" in str(r) and not (root / "invoked").exists(),
        )
    marker = "private-stdio-canary"
    settings = {"EXPLICIT": "fixture", "LOG_LEVEL": "info", "API_TOKEN": marker}
    imported = api("/v1/apps/import/mcp", dict(data, env=settings))
    check("stdio cursor stays on one child", imported["toolsCount"] == 2)
    check("2 isolated child environment", (root / "invoked").exists())
    check("stdio identifiers preserved", "get_info" in imported["tools"])
    listing = api(
        "/mcp?tool_mode=direct", {"jsonrpc": "2.0", "id": 9, "method": "tools/list"}
    )
    entry = next(t for t in listing["result"]["tools"] if t["name"].endswith("__get_info"))
    check(
        "stdio schema and redaction",
        entry["inputSchema"]["properties"]["info_level"]["enum"] == ["info", "warn"]
        and marker not in str(listing)
        and "[REDACTED]" in entry["description"],
    )
    reply = call(imported["slug"] + ".get_info", info_level="info")
    check(
        "advertised stdio tool is callable",
        reply["execution"]["value"]["value"]["structuredContent"]
        == {"info_level": "info", "echo": "[REDACTED]"},
    )


def runtime_checks():
    import http.server
    import threading

    gate = threading.Barrier(2, timeout=3)

    class Local(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            if self.path == "/parallel":
                try:
                    gate.wait()
                except threading.BrokenBarrierError:
                    self.send_error(503)
                    return
            self.send_response(302 if self.path == "/redirect" else 200)
            if self.path == "/redirect":
                self.send_header("Location", "/ok")
            self.end_headers()
            self.wfile.write(b"sample")

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Local) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        source = """
import {defineProvider,defineApp,secrets,router,query,mutation,object,string} from "apps";
const mock=defineProvider({name:"Demo",hosts:["127.0.0.1"],auth:{token:secrets({fields:object({word:string(),number:string()})})}});
const atLoad=typeof globalThis.__host_sql;
export default defineApp({user:{accounts:{demo:mock}}},{tools:router({
parallel:query({input:object({})},async(ctx)=>(await ctx.fetch("BASE/parallel")).status),
fetcher:query({input:object({})},async(ctx)=>(await ctx.fetch("BASE/ok")).status),
redirect:query({input:object({})},async(ctx)=>(await ctx.fetch("BASE/redirect")).status),
bridge:query({input:object({})},async(ctx)=>[atLoad,typeof globalThis.__host_sql,typeof globalThis.__host_cache,typeof globalThis.__host_fetch,typeof globalThis.__host_enter]),
numeric:query({input:object({})},async()=>({year:2025,nested:["approval","2025"]})),
guard:mutation({input:object({}),approval:"approval"},async()=>42),
cacheWrite:query({input:object({})},async(ctx)=>ctx.cache.set("forbidden",true)),
cacheRead:query({input:object({})},async(ctx)=>(await ctx.cache.get("forbidden"))??null),
read:query({input:object({})},async(ctx)=>ctx.sql.exec("CREATE TABLE forbidden(x)")),
recurse:query({input:object({})},async()=>{function f(){return f()}return f()})
})});
""".replace("BASE", f"http://127.0.0.1:{server.server_port}")
        deploy("fixture", source)
        prov = api("/v1/apps/fixture")["providers"][0]["providerId"]
        account = api(
            "/v1/accounts",
            {
                "provider": prov,
                "label": "Sample",
                "method": "token",
                "fields": {"word": "approval", "number": "2025"},
            },
        )
        api(
            "/v1/accounts/link",
            {
                "app": "fixture",
                "scope": "user",
                "requirement": "demo",
                "account": account["id"],
            },
        )

        def value(n):
            item = call("fixture." + n)["execution"]["value"]
            return item.get("value", item)

        check("62 private host bindings", value("bridge") == ["undefined"] * 5)
        check("62 query write refused", value("read").get("ok") is False)
        check(
            "62 query cache write refused",
            value("cacheWrite").get("ok") is False and value("cacheRead") is None,
        )
        check(
            "63 non-string values preserved",
            value("numeric") == {"year": 2025, "nested": ["[REDACTED]"] * 2},
        )
        pause = call("fixture.guard")
        check(
            "63 kind not redacted",
            pause["status"] == "approval-required"
            and "REDACTED" in pause["elicitation"]["message"],
        )
        resume(pause, "decline")
        check("13 no redirect", value("redirect") == 302)
        pair = api(
            "/v1/tools/call", {"calls": [{"path": "tools.fixture.parallel"}] * 2}
        )
        check(
            "16 requests overlap at provider barrier",
            [row["value"] for row in pair["execution"]["value"]] == [200, 200],
        )
        check(
            "59 nested fetch",
            execute("return await tools.fixture.fetcher({})")["execution"]["value"]
            == 200,
        )
        for response in [
            execute("function f(){return f()}return f()"),
            call("fixture.recurse"),
            execute("return await tools.fixture.recurse({})"),
        ]:
            check(
                "60 stack limit",
                "stack" in str(response).lower()
                and "false" in json.dumps(response).lower(),
            )
        check("60 daemon responsive", value("fetcher") == 200)
        e = execute(
            "const s='界'.repeat(5000);for(let i=0;i<100;i++)console.log(s);return 7"
        )["execution"]
        sizes = [len(s.encode()) for s in e["logs"]]
        check(
            "64 bounded UTF-8 logs",
            e["value"] == 7
            and max(sizes) <= 4096
            and sum(sizes) <= 65536
            and "truncat" in e["logs"][-1],
        )
        logs = execute(
            "console.log('[logs truncated]');for(let i=0;i<400;i++)console.log('x'.repeat(1024))"
        )["execution"]["logs"]
        check(
            "64 cumulative cap",
            len(logs) > 2
            and sum(len(line.encode()) for line in logs) <= 65536
            and logs[-1] == "[logs truncated]",
        )
        server.shutdown()


def unicode_inputs():
    for text in ["🚀", "é", "日本語"]:
        result = execute(f'console.log("{text}");return "{text}"')["execution"]
        check(
            "61 Unicode punctuation",
            result["value"] == text and result["logs"] == [text],
        )
    check("61 identifier", execute("const é=4;return +é")["execution"]["value"] == 4)
    check("61 malformed comment handled", not execute("/*é")["execution"]["ok"])
    deploy("accent", APP.replace("import {", "import { /* é */ "))
    check("61 import length", call("accent.ping")["execution"]["value"]["value"] == 42)
    api(
        "/v1/apps",
        {
            "name": "bad",
            "files": [{"path": "index.ts", "content": 'import "' + chr(92)}],
        },
        status=400,
    )
    check("61 server alive", api("/health")["status"] == "ready")


def lifecycle():
    import sqlite3

    source = """
import {defineProvider,defineApp,secrets,router,query,object,string,appInterval} from "apps";
const auth = secrets({fields:object({token:string()})});
auth.exposure={token:"raw"};
const provider=defineProvider({name:"Limited",hosts:["127.0.0.1"],auth:{key:auth}});
export default defineApp({user:{accounts:{slot:provider}}},{
 schedules:{older:appInterval(86400,async()=>1)},
 tools:router({
  fields:query({input:object({})},async(ctx)=>{
   const f=ctx.user.accounts.slot.fields;
   return [f.token,f.nested.arr[0],f.nested.arr[1].value].map(v=>v.startsWith("__link_secret_"));
  }),
  denied:query({input:object({})},async(ctx)=>{
    const f=ctx.user.accounts.slot.fields;
    return await ctx.fetch("http://localhost:1/no",{headers:{"X-Key":f.nested.arr[0]}});
  })
 })
});
"""
    old = deploy("lifecycle", source)
    target = "/v1/apps/lifecycle"
    prov = api(target)["providers"][0]["providerId"]
    data = {
        "provider": prov,
        "label": "Example",
        "method": "key",
        "fields": {
            "token": "fixture-token",
            "nested": {"arr": ["inner-key", {"value": "third-key"}]},
        },
    }
    acc = api("/v1/accounts", data)
    api(
        "/v1/accounts/link",
        {
            "app": "lifecycle",
            "scope": "user",
            "requirement": "slot",
            "account": acc["id"],
        },
    )
    check(
        "58 nested handles and raw exposure refused",
        call("lifecycle.fields")["execution"]["value"]["value"] == [True] * 3,
    )

    def redeploy(code):
        return api(
            target + "/deploy", {"files": [{"path": "index.ts", "content": code}]}
        )

    def names():
        return [r["name"] for r in api("/v1/schedules?app=lifecycle")["schedules"]]

    changed = source.replace('"127.0.0.1"', '"127.0.0.1","localhost"').replace(
        "older:", "newer:"
    )
    redeploy(changed)
    check(
        "58 account host remains authoritative",
        "NetworkRefused" in str(call("lifecycle.denied")),
    )
    check(
        "58 provider defaults preserved",
        api("/v1/accounts", data)["hosts"] == ["127.0.0.1"],
    )
    check("20 previous schedule pruned", names() == ["newer"])
    redeploy(changed.replace("Limited", "Other").replace("newer:", "third:"))
    check(
        "58 incompatible provider link rejected",
        "RequirementMismatch" in str(call("lifecycle.fields")),
    )
    api(target + "/rollback", {"deployment": old["deployment"]})
    details = api(target)
    check(
        "20 restored schedule and provider",
        names() == ["older"]
        and json.loads(details["app"]["requirementsJson"])[0]["providerId"] == prov
        and call("lifecycle.fields")["execution"]["value"]["ok"],
    )
    redeploy(
        source.replace('"127.0.0.1"', '"localhost"').replace(
            "http://localhost:1", "http://127.0.0.1:1"
        )
    )
    check(
        "58 disjoint hosts fail closed",
        "NetworkRefused" in str(call("lifecycle.denied")),
    )
    api(target + "/rollback", {"deployment": old["deployment"]})
    with sqlite3.connect(profile / "link.db") as db:
        before = db.execute(
            "SELECT active_deployment,requirements_json FROM apps WHERE slug='lifecycle'"
        ).fetchone()
        db.execute(
            "CREATE TRIGGER fail_sync BEFORE INSERT ON schedules WHEN NEW.name='newer' BEGIN SELECT RAISE(ABORT,'fixture failure'); END"
        )
        db.commit()
        api(
            target + "/deploy",
            {"files": [{"path": "index.ts", "content": changed}]},
            status=400,
        )
        after = db.execute(
            "SELECT active_deployment,requirements_json FROM apps WHERE slug='lifecycle'"
        ).fetchone()
        check(
            "20 failed activation stays atomic",
            before == after and names() == ["older"],
        )
        db.execute("DROP TRIGGER fail_sync")


def catalog_and_calls():
    paths = ["tools.revew.ping", "tools.fixture.numeric"]
    reply = api("/v1/tools/describe", {"paths": paths})
    check(
        "21 mixed exact and missing namespaces",
        reply["missing"][0]["matches"][0] == "tools.review.ping"
        and len(reply["items"]) == 1,
    )
    check(
        "21 unknown namespace",
        api("/v1/tools/describe", {"paths": paths[:1]})["missing"][0]["matches"][0]
        == "tools.review.ping",
    )
    deploy(
        "prompt",
        """
import {defineApp,router,query,object} from "apps";
export default defineApp({}, {tools:router({
 ask:query({input:object({})},async(ctx)=>ctx.elicit({message:"Choose",requestedSchema:{type:"object",properties:{}}}))
})});
""",
    )
    batch = [
        {"path": "tools.review.approve", "input": {"target": "first"}},
        {"path": "tools.review.ping"},
        {"path": "tools.prompt.ask"},
        {"path": "tools.review.missing"},
        {"path": "tools.fixture.numeric"},
    ]
    request = api("/v1/tools/call", {"calls": batch})
    results = request["execution"]["value"]
    check(
        "16 ordered mixed batch",
        len(results) == 5
        and results[0]["status"] == "approval-required"
        and results[1]["value"] == 42
        and results[2]["status"] == "input-required"
        and not results[3]["ok"]
        and results[4]["value"]["year"] == 2025,
    )
    check(
        "16 independent pending IDs",
        results[0]["requestId"] != results[2]["requestId"]
        and len(request["execution"]["toolCalls"]) == 5,
    )
    check("16 independent approval", resume(results[0], "accept")["execution"]["ok"])
    check("16 independent input", resume(results[2], "accept")["execution"]["ok"])
    api("/v1/tools/call", {"calls": [batch[0], {}]}, status=400)
    check("16 malformed batch runs nothing", not api("/v1/approvals")["pending"])
    args = {
        "target": "private-argument",
        "password": "secret-marker",
        "nested": {"refreshToken": "sensitive-marker", "id": "__link_secret_FAKE__"},
    }
    call("review.missing", **args)
    execute("return await tools.review.missing(" + json.dumps(args) + ")")
    rows = [
        c
        for c in api("/v1/activity")["calls"]
        if c["appSlug"] == "review" and c["tool"] == "missing"
    ]
    check(
        "10 direct and inline error summaries",
        len(rows) >= 2
        and all(
            "UnknownTool" in r["errorMessage"]
            and "target" in json.loads(r["inputJson"])
            and "REDACTED" in r["inputJson"]
            for r in rows[:2]
        ),
    )
    check(
        "10 no raw arguments or handles",
        all(
            v not in json.dumps(rows)
            for v in (
                "secret-marker",
                "sensitive-marker",
                "__link_secret_",
                "private-argument",
            )
        ),
    )
    call("review.missing", **{f"argument{i}": "long" * 50 for i in range(1200)})
    item = api("/v1/activity?limit=1")["calls"][0]
    check(
        "10 bounded valid JSON",
        len(item["inputJson"].encode()) <= 2048 and bool(json.loads(item["inputJson"])),
    )


def decision_checks():
    from concurrent.futures import ThreadPoolExecutor

    code = 'return await tools.review.approve({target:"freeze"})'
    with ThreadPoolExecutor(max_workers=5) as pool:
        paused = list(pool.map(execute, [code] * 5))
    check("6 five paused sessions coexist", len({p["requestId"] for p in paused}) == 5)
    check(
        "6 blocking pool remains available",
        call("review.ping")["execution"]["value"]["value"] == 42
        and execute("return 7")["execution"]["value"] == 7,
    )
    for item in paused[:-1]:
        resume(item, "decline")
    deploy(
        "answers",
        """
import {defineApp,router,query,object} from "apps";
export default defineApp({}, {tools:router({
ask:query({input:object({})},async(ctx)=>{
 const a=await ctx.elicit({message:"First",requestedSchema:{type:"object"}});
 const b=await ctx.elicit({message:"Second",requestedSchema:{type:"object"}});
 return [a,b];
}),
big:query({input:object({})},async()=>Array.from({length:1400},(_,i)=>({i,text:"雪".repeat(30)})))
})});
""",
    )
    first = call("answers.ask")
    second = resume(first, "decline")
    check(
        "15 second prompt has separate identity",
        second["requestId"] != first["requestId"]
        and second["elicitation"]["message"] == "Second",
    )
    answer = resume(second, "cancel")["execution"]["value"]["value"]
    check(
        "15 pass through negative answers",
        [a["action"] for a in answer] == ["decline", "cancel"],
    )
    check(
        "15 approval still aborts",
        not resume(call("review.approve", target="refuse"), "cancel")["execution"][
            "ok"
        ],
    )
    pending = call("review.approve", target="private-resume-marker")
    other = resume(call("answers.ask"), "accept", word="saved-answer-marker")
    import sqlite3

    with contextlib.closing(sqlite3.connect(profile / "link.db")) as db:
        records = db.execute(
            "select payload from pending_decisions where claimed=0 and payload is not null"
        ).fetchall()
        check(
            "7 pending input and answers encrypted",
            len(records) == 2
            and all(
                b"private-resume-marker" not in b and b"saved-answer-marker" not in b
                for (b,) in records
            ),
        )
    big = tool("call", calls={"path": "tools.answers.big"})
    check(
        "48 bounded array",
        big["structuredContent"]["truncated"]
        and big["structuredContent"]["totalItems"] == 1400
        and len(json.dumps(big, ensure_ascii=False).encode()) < 65536,
    )
    check(
        "48 internal values intact",
        tool("execute", code="return (await tools.answers.big({})).length")[
            "structuredContent"
        ]["execution"]["value"]
        == 1400,
    )
    nested = tool("execute", code='return {keep:42,outer:{inside:"雪".repeat(30000)}}')[
        "structuredContent"
    ]
    check(
        "48 valid nested UTF-8",
        nested["truncated"]
        and nested["execution"]["value"]["keep"] == 42
        and "truncated" in nested["execution"]["value"]["outer"]["inside"],
    )
    media = tool(
        "execute",
        code='return {type:"image",mimeType:"image/png",data:"QUJD".repeat(20000)}',
    )
    check("48 preserve binary blocks", media["content"][1]["data"] == "QUJD" * 20000)
    return paused[-1], pending, other


def decisions_after_restart(state):
    code, pending, other = state
    check(
        "7 interrupted execution marked ended",
        resume(code, "accept")["reason"] == "ended",
    )
    check(
        "7 resume after restart",
        resume(pending, "accept")["execution"]["value"]["value"]
        == "private-resume-marker",
    )
    check("7 reject duplicate", resume(pending, "accept")["reason"] == "answered")
    ans = resume(other, "accept", word="next")["execution"]["value"]["value"]
    check(
        "7 recovered indexed answers",
        [a["content"]["word"] for a in ans] == ["saved-answer-marker", "next"],
    )


def modules():
    files = {
        "index.ts": """
import {
   defineApp,
   router,query,object
} from "apps";
import {
   number as num, other
} from "./lib";
import { more } from "./next";
const text=`start
import broken from "./absent"
export default token`;
const marker=/import [^/]+ from/;
function id<T = number>(x: T) { return x }
function copy<T>(obj: T) { return id<{ [K in keyof T]: T[K] }>(obj) }
export default defineApp({},{tools:router({
check:query({input:object({})},async()=>[copy({num}).num!,other,more,text,marker.test("import hi from")])
})});
""",
        "lib/index.js": 'export { number } from "../value"; export * from "./other";',
        "lib/other.ts": "export const other=7;",
        "value.js": "export const number=3;",
        "next/index.ts": "export const more=9;",
    }
    api(
        "/v1/apps",
        {
            "name": "Modules",
            "files": [{"path": k, "content": v} for k, v in files.items()],
        },
    )
    value = call("modules.check")["execution"]["value"]["value"]
    check("22 multiline imports, JS and index resolution", value[:3] == [3, 7, 9])
    generic = execute(
        'function id<T = string>(x: T) { return x } '
        'const less = 1 < 2, more = 3 > (4); '
        'const row = id<{ [K in "count"]: number }>({count: 7}); '
        'return [id("ok"), id<42>(42), less, more, row.count]'
    )
    check(
        "generic defaults, mapped types and comparisons",
        generic["execution"]["value"] == ["ok", 42, True, False, 7],
    )
    check(
        "22 template and regex survive",
        value[3].endswith('import broken from "./absent"\nexport default token')
        and value[4],
    )


def modes():
    def rpc(mode, method, **params):
        return api(
            "/mcp" + ("?tool_mode=" + mode if mode else ""),
            {"jsonrpc": "2.0", "id": 8, "method": method, "params": params},
        )

    def listing(mode):
        return rpc(mode, "tools/list")["result"]

    check("46 default six core tools", len(listing("")["tools"]) == 6)
    direct = listing("direct")
    names = {t["name"]: t for t in direct["tools"]}
    check(
        "46 direct schema and hints",
        names["review__ping"]["annotations"]["readOnlyHint"]
        and names["review__approve"]["inputSchema"]["properties"]["target"]["type"]
        == "string",
    )
    check(
        "46 per-app router",
        len([t for t in listing("per-app")["tools"] if t["name"] == "review"]) == 1,
    )
    for mode, name, arguments in [
        ("direct", "review__approve", {"target": "checked"}),
        ("per-app", "review", {"tool": "approve", "input": {"target": "checked"}}),
    ]:
        pending = rpc(mode, "tools/call", name=name, arguments=arguments)["result"][
            "structuredContent"
        ]
        check("46 approval via " + mode, pending["status"] == "approval-required")
        done = rpc(
            mode,
            "tools/call",
            name="resume",
            arguments={
                "requestId": pending["requestId"],
                "response": {"action": "accept"},
            },
        )["result"]
        check(
            "46 resume " + mode,
            done["structuredContent"]["execution"]["value"]["value"] == "checked",
        )
    packet = {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}
    result = subprocess.run(
        [binary, "mcp", "--tool-mode", "per-app"],
        input=json.dumps(packet) + "\n",
        env=env,
        cwd=root,
        text=True,
        capture_output=True,
        timeout=8,
        check=True,
    )
    check(
        "46 stdio proxy mode",
        any(
            t["name"] == "review" for t in json.loads(result.stdout)["result"]["tools"]
        ),
    )
    api("/mcp?tool_mode=bogus", packet, status=400)


def limited_mode():
    msg = {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}
    small = api("/mcp", msg)["result"]
    check(
        "46 profile mode enforces cap",
        len(small["tools"]) == 2
        and small["_meta"]["truncated"]
        and "codemode" in small["_meta"]["hint"],
    )
    blocked = api(
        "/mcp",
        {
            **msg,
            "method": "tools/call",
            "params": {"name": "review__approve", "arguments": {"target": "hidden"}},
        },
    )
    check("46 hidden names blocked", blocked["error"]["code"] == -32602)
    check(
        "46 override scoped to request",
        len(api("/mcp?tool_mode=codemode", msg)["result"]["tools"]) == 6
        and len(api("/mcp", msg)["result"]["tools"]) == 2,
    )


def rank_checks():
    code = """
import {defineApp,router,query,object,string} from "apps";
export default defineApp({}, {tools:router({
 sendMessage:query({description:"Send a message",input:object({channelId:string()})},async()=>1),
 create_pull_request:query({input:object({})},async()=>2),
 listRepositories:query({input:object({})},async()=>3),
 other:query({description:"Send an unrelated routine message",input:object({})},async()=>4)
})});
"""
    initial = deploy("ranking", code)

    def find(q):
        return [
            r["path"]
            for r in api("/v1/tools/search", {"query": q, "namespace": "ranking"})[
                "items"
            ]
        ]

    for q, expected in [
        ("send message", "sendMessage"),
        ("create pull request", "create_pull_request"),
        ("list repos", "listRepositories"),
        ("tools.ranking.other", "other"),
        ("channel id", "sendMessage"),
    ]:
        hits = find(q)
        check("47 ranked " + q, bool(hits) and hits[0] == "tools.ranking." + expected)
    for q in ["???", "* OR :::", "雪", '"()', "🚀"]:
        check("47 safe empty query " + q, not find(q))
    api(
        "/v1/apps/ranking/deploy",
        {
            "files": [
                {
                    "path": "index.ts",
                    "content": code.replace("listRepositories", "fetchProjects"),
                }
            ]
        },
    )
    check(
        "47 deploy reindexed", not find("list repos") and bool(find("fetch projects"))
    )
    api("/v1/apps/ranking/rollback", {"deployment": initial["deployment"]})
    check(
        "47 rollback reindexed", bool(find("list repos")) and not find("fetch projects")
    )
    api("/v1/apps/ranking", method="DELETE")
    check("47 deletion purged", not find("list repos"))
    import sqlite3

    with contextlib.closing(sqlite3.connect(profile / "link.db")) as db:
        check(
            "47 no stale index rows",
            db.execute(
                "SELECT count(*) FROM tool_search_fts WHERE app_slug='ranking'"
            ).fetchone()[0]
            == 0,
        )


def execution_deadlines():
    import http.server
    import threading

    class Slow(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            time.sleep(0.6)
            self.send_response(200)
            self.end_headers()

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Slow) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        deploy("budget", """
import {defineApp,router,mutation,query,object} from "apps";
export default defineApp({}, {tools:router({
 slow:query({input:object({})},async c=>(await c.fetch("BASE/")).status),
 write:mutation({input:object({})},async c=>c.cache.set("late",true)),
 check:query({input:object({})},async c=>(await c.cache.get("late"))??false),
 ask:mutation({approval:true,input:object({})},async c=>true)
})});
""".replace("BASE", f"http://127.0.0.1:{server.server_port}"))
        code = "try { await tools.budget.slow({}) } catch (_) {} return await tools.budget.write({})"
        for after_pause in [False, True]:
            if after_pause:
                pending = execute("await tools.budget.ask({});" + code)
                time.sleep(0.3)
                result = resume(pending, "accept")
            else:
                result = execute(code)
            check("deadline includes provider time", result["execution"]["error"]["kind"] == "TimeoutExceeded")
        time.sleep(0.7)
        check("no write after timeout", call("budget.check")["execution"]["value"]["value"] is False)
        pending = execute("return await tools.budget.ask({})")
        time.sleep(0.3)
        check("review wait excluded", resume(pending, "accept")["execution"]["value"] is True)
        server.shutdown()


def run():
    rank_checks()
    modules()
    approvals()
    modes()
    runtime_checks()
    unicode_inputs()
    lifecycle()
    catalog_and_calls()
    stdio()


with tempfile.TemporaryDirectory(prefix="link-acceptance-") as tmp:
    root = Path(tmp)
    profile = root / "data"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    env = {
        "PATH": os.environ["PATH"],
        "HOME": tmp,
        "LINK_ALLOW_PRIVATE_HOSTS": "127.0.0.1",
        "LINK_KEY_STORAGE": "file",
        "LINK_DATA_DIR": str(profile),
        "LINK_PORT": str(port),
        "PRIVATE_PARENT": "fixture",
    }
    with service():
        run()
        pending_state = decision_checks()
    env["LINK_ACTIVITY"] = "off"
    with service():
        decisions_after_restart(pending_state)
        before = api("/v1/activity")["calls"]
        call("review.missing", probe="secret")
        check("10 disabled activity unchanged", api("/v1/activity")["calls"] == before)
    env["LINK_MCP_TIMEOUT_MS"] = "200"
    with service():
        execution_deadlines()
    del env["LINK_MCP_TIMEOUT_MS"]
    (profile / "profile.json").write_text(
        json.dumps({"tool_mode": "direct", "direct_max_tools": 2})
    )
    with service():
        limited_mode()
    receipt.write_text(json.dumps(proof, indent=2) + "\n")
