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
from urllib.request import Request, urlopen
from urllib.error import HTTPError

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
        [binary, *args], env=env, cwd=root, capture_output=True, timeout=12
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
 print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':{'protocolVersion':'2025-11-25','tools':[{'name':'probe','inputSchema':{'type':'object'}}]}}),flush=True)
""")
    data = dict(name="Fixture", command=sys.executable, args=[str(stub)])
    for r in [
        call("link.apps.importMcp", **data),
        execute("return await tools.executor.apps.importMcp(" + json.dumps(data) + ")"),
    ]:
        check(
            "57 local registration restricted",
            "trusted CLI" in str(r) and not (root / "invoked").exists(),
        )
    api("/v1/apps/import/mcp", dict(data, env={"EXPLICIT": "fixture"}))
    check("2 isolated child environment", (root / "invoked").exists())


def run():
    approvals()
    stdio()


with tempfile.TemporaryDirectory(prefix="link-acceptance-") as tmp:
    root = Path(tmp)
    profile = root / "data"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    env = dict(
        PATH=os.environ["PATH"],
        HOME=tmp,
        LINK_DATA_DIR=str(profile),
        LINK_PORT=str(port),
        PRIVATE_PARENT="fixture",
    )
    with service():
        run()
    receipt.write_text(json.dumps(proof, indent=2) + "\n")
