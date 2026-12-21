"""#96. Publish a private package, consume it on two accounts, pin and roll back.

Failures: injected secrets or hooks, moving git revisions, unauthorized discovery,
approval races, unavailable dependencies, destination expansion, unchecked account
sharing, change after preview and a failed install after the first database write.
"""

import http.server
import json
import os
import re
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import threading
from collections import Counter
from pathlib import Path
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub

os.umask(0o077)
tokens = {name: secrets.token_hex(32) for name in ["one", "two", "changed"]}
hits = Counter()
source = """
import {defineApp,defineProvider,router,query,mutation,string,secrets,object} from "apps";
const service=defineProvider({name:"ReportEndpoint",hosts:["HOST"],auth:{token:secrets({fields:object({token:string()})})}});
export default defineApp({user:{accounts:{report:service}}},{
skills:[{name:"manual",description:"Report instructions",content:"TEXT",files:{"ref.txt":"Example"}}],
tools:router({
 read:query({input:object({})},async c=>(await (await c.fetch("http://HOST:PORT/identity",{headers:{Authorization:"Bearer "+c.user.accounts.report.fields.token}})).json()).actor),
 EXTRA
})})
"""


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        who = next(
            (
                user
                for user, v in tokens.items()
                if self.headers.get("Authorization") == "Bearer " + v
            ),
            "unexpected",
        )
        hits[who] += 1
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps({"actor": who}).encode())


def pair(name):
    folder = root / name
    folder.mkdir()
    env = {key: value for key, value in h.env.items() if not key.startswith("LINK_")}
    env.update(
        HOME=str(folder), LINK_DATA_DIR=str(folder / "data"), LINK_KEY_STORAGE="file"
    )
    envs[name] = env
    code = h.workspace("invite", member=name, profile="worker")["invite"]
    h.canaries.append(code)
    h.cli(
        "remote",
        "add",
        "work",
        h.origin,
        "--device",
        "machine",
        "--ca-file",
        h.root / "tls.pem",
        env=env,
        stdin=code,
    )


def client(who, *args, bad=False, payload=None):
    return h.cli(
        "--remote",
        "work",
        *args,
        env=envs[who],
        fail=bad,
        stdin=json.dumps(payload) if payload is not None else None,
    )


def catalog(who, *args, **opts):
    return client(who, "packages", *args, **opts)


def member(who, name, op):
    result = client(
        who,
        "mcp",
        payload={
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "call",
                "arguments": {"calls": {"path": f"tools.{name}.{op}", "input": {}}},
            },
        },
    )
    h.clean(str(result))
    return result["result"]["structuredContent"]["execution"]["value"]


def export(label, extra="", host="127.0.0.1", dependency=None, bad=False):
    (author / "index.ts").write_text(
        source.replace("TEXT", label)
        .replace("EXTRA", extra)
        .replace("HOST", host)
        .replace("PORT", str(provider.server_port))
    )
    path = root / (label + ".json")
    h.cli(
        "packages",
        "export",
        "reports",
        "--from",
        author,
        "--owner",
        "publisher",
        "--group",
        "support",
        "--out",
        path,
        *(["--require", dependency] if dependency else []),
        fail=bad,
    )
    if bad:
        assert not path.exists()
        return None
    bundle = json.loads(path.read_text())
    h.clean(str(bundle))
    assert str(root) not in str(bundle) and "credential" not in str(bundle).lower()
    return path


def preview(path):
    return catalog("publisher", "preview", "--file", path)


def propose(path, previous="*"):
    return catalog("publisher", "publish", "--file", path, "--expected", previous)


def review(proposal, expected, status=200):
    assert proposal["status"] == "review-required"
    link = proposal["reviewUrl"]
    h.canaries.append(link)
    path = urlsplit(link).path
    _, html = h.request(path, headers=head, remote=True, raw=True)
    assert expected.encode() in html
    csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', html)[1].decode()
    data = urlencode({"csrf": csrf, "action": "approve"}).encode()
    h.request(path, data, headers=head, remote=True, status=status, raw=True)
    h.request(path, data, headers=head, remote=True, status=410, raw=True)


def install(member, plan, token, action="install", bad=False):
    return catalog(
        member,
        action,
        "reports",
        "--revision",
        plan["revision"],
        "--accept",
        plan["revision"],
        "--accounts-file",
        "-",
        payload={"report": {"method": "token", "fields": {"token": tokens[token]}}},
        bad=bad,
    )


def allow(plan):
    app = plan["app"]
    h.cli("policy", "set", "group:support", "app", app, "--effect", "allow")
    h.cli("policy", "set", "group:support", "source", "app/" + app, "--effect", "allow")


def git(*args):
    return subprocess.check_output(
        [
            "git",
            "-C",
            repo,
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            *args,
        ],
        text=True,
        env={"HOME": str(tmp), "PATH": os.environ["PATH"]},
    ).strip()


def check_git():
    git("init", "-q", "--initial-branch=main")
    folder = repo / "git-note"
    folder.mkdir()
    note = folder / "SKILL.md"
    for text in ["first", "second"]:
        note.write_text(f"---\nname: git-note\ndescription: Git guide\n---\n{text}")
        git("add", "--", "git-note/SKILL.md")
        git("commit", "-qm", text)
        assert git("log", "--oneline", "-3") and not git("status", "--porcelain")
        if text == "first":
            pin = git("rev-parse", "HEAD")

    def import_git(commit, bad=False):
        return client(
            "publisher",
            "skills",
            "import-git",
            "--repo",
            repo,
            "--commit",
            commit,
            "--subdir",
            "git-note",
            bad=bad,
        )

    import_git("main", True)
    proposal = import_git(pin)
    assert not h.cli("skills", "search", "git-note")["skills"]
    review(proposal, pin)
    result = h.cli("skills", "show", "git-note")
    h.check(
        "git pinned despite branch movement",
        pin in result["provenance"]
        and result["revision"] == proposal["revision"]
        and pin != git("rev-parse", "main"),
    )
    (folder / "linked").symlink_to(note)
    git("add", "--", "git-note/linked")
    git("commit", "-qm", "link")
    assert git("log", "--oneline", "-3") and not git("status", "--porcelain")
    import_git(git("rev-parse", "HEAD"), True)
    h.check("git links rejected", True)


with (
    tempfile.TemporaryDirectory() as tmp,
    http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider,
):
    root = Path(tmp)
    server = root / "hub"
    author = root / "author"
    repo = root / "git"
    for p in [server, author, repo]:
        p.mkdir()
    envs = {}
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    with Hub(server, sys.argv[1]) as h, h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"):
        h.canaries += list(tokens.values())
        h.cli("workspace", "init")
        h.cli("profiles", "create", "worker", "--allow", "*")
        h.cli("workspace", "group", "support")
        for subject in ["publisher", "one", "two", "outside"]:
            h.cli("workspace", "add", subject)
            if subject != "outside":
                h.cli("workspace", "join", subject, "--group", "support")
            pair(subject)
        h.cli(
            "policy", "set", "member:publisher", "admin", "publish", "--effect", "allow"
        )
        header, _ = h.request(
            "/session",
            urlencode({"code": h.cli("browser-login")["code"]}).encode(),
            remote=True,
            headers={"Origin": h.origin},
            raw=True,
        )
        head = {"Cookie": header["Set-Cookie"].split(";")[0], "Origin": h.origin}
        (author / ".env").write_text(tokens["one"])
        export("denied", bad=True)
        (author / ".env").unlink()
        (author / "install.sh").write_text(f"touch {root}/ran")
        export("hook", bad=True)
        assert not (root / "ran").exists()
        (author / "install.sh").unlink()
        export("hardcoded", extra="// Authorization: Bearer " + tokens["one"], bad=True)
        first = export("first")
        plan = preview(first)
        base = plan["revision"]
        h.check(
            "metadata and scope",
            plan["manifest"]["destinations"] == ["127.0.0.1"]
            and plan["manifest"]["skills"]["manual"]
            and plan["manifest"]["slots"][0]["name"] == "report",
        )
        pending = propose(first)
        duplicate = propose(first)
        assert not catalog("one", "list")["packages"]
        catalog("outside", "publish", "--file", first, "--expected", "*", bad=True)
        review(pending, "reports")
        review(duplicate, "reports", 409)
        h.check(
            "independent content-bound publication",
            len(catalog("one", "list")["packages"]) == 1
            and not catalog("outside", "list")["packages"],
        )
        one = catalog("one", "plan", "reports")
        assert one["revision"] == base and one["missing"]
        install("one", one, "one", bad=True)
        allow(one)
        one = catalog("one", "plan", "reports")
        two = catalog("two", "plan", "reports")
        assert not one["missing"] and not two["missing"]
        catalog("outside", "plan", "reports", bad=True)
        catalog(
            "one",
            "install",
            "reports",
            "--revision",
            base,
            "--accept",
            "wrong",
            bad=True,
        )
        install("one", one, "one")
        install("two", two, "two")
        assert (
            member("one", one["app"], "read")["value"] == "one"
            and member("two", one["app"], "read")["value"] == "two"
        )
        assert not member("outside", one["app"], "read")["ok"]
        h.check(
            "two personal identities",
            hits["one"] == hits["two"] == 1 and hits["unexpected"] == 0,
        )
        skills = client(
            "one",
            "mcp",
            payload={"jsonrpc": "2.0", "id": 9, "method": "skills/list", "params": {}},
        )
        assert one["manifest"]["skills"]["manual"] in str(skills)
        assert "manual" not in str(
            client(
                "outside",
                "mcp",
                payload={
                    "jsonrpc": "2.0",
                    "id": 8,
                    "method": "skills/list",
                    "params": {},
                },
            )
        )
        catalog("one", "pin", "reports", "--revision", base)
        missing = export("missing", dependency="missing=" + "b" * 64)
        assert preview(missing)["missing"]
        catalog("publisher", "publish", "--file", missing, "--expected", base, bad=True)
        changed = export("instructions")
        diff = preview(changed)
        assert diff["changes"]["skills"] and not diff["changes"]["permissions"]
        mutation = 'save:mutation({approval:"Review",input:object({})},async()=>true)'
        planned = preview(export("permissions", extra=mutation))
        elsewhere = preview(export("destination", host="example.test"))
        h.check(
            "review diff",
            planned["changes"]["permissions"]
            and planned["changes"]["toolSchemas"]
            and elsewhere["changes"]["destinations"],
        )
        review(propose(changed, base), "instructions")
        now = catalog("two", "plan", "reports")
        assert now["revision"] != base
        allow(now)
        install("one", now, "changed", action="update", bad=True)
        assert member("one", one["app"], "read")["value"] == "one"
        with sqlite3.connect(h.data / "link.db") as db:
            db.execute(
                "CREATE TRIGGER interrupt_install BEFORE UPDATE ON package_installs BEGIN SELECT RAISE(ABORT,'interrupted');END"
            )
        install("two", now, "changed", action="update", bad=True)
        assert member("two", one["app"], "read")["value"] == "two"
        with sqlite3.connect(h.data / "link.db") as db:
            db.execute("DROP TRIGGER interrupt_install")
        h.check(
            "atomic activation and pin", not member("two", now["app"], "read")["ok"]
        )
        install("two", now, "changed", action="update")
        assert member("two", now["app"], "read")["value"] == "changed"
        assert not member("two", one["app"], "read")["ok"]
        catalog("two", "rollback", "reports", "--revision", base, "--accept", base)
        h.check(
            "rollback under active permissions",
            member("two", one["app"], "read")["value"] == "two",
        )
        # Another reviewed package depends on the exact selected reports version.
        (author / "index.ts").write_text(
            'import {defineApp,router,query,object} from "apps";export default defineApp({},{tools:router({check:query({input:object({})},async()=>"dependent")})});'
        )
        pinned = root / "dependent.json"
        h.cli(
            "packages",
            "export",
            "downstream",
            "--from",
            author,
            "--owner",
            "publisher",
            "--group",
            "support",
            "--require",
            "reports=" + base,
            "--out",
            pinned,
        )
        review(propose(pinned), "downstream")
        dep = catalog("one", "plan", "downstream")
        allow(dep)
        catalog(
            "one",
            "install",
            "downstream",
            "--revision",
            dep["revision"],
            "--accept",
            dep["revision"],
        )
        assert member("one", dep["app"], "check")["value"] == "dependent"
        withdrawal = catalog(
            "publisher", "withdraw", "reports", "--expected", now["revision"]
        )
        review(withdrawal, "withdraw")
        h.check(
            "withdraw removes access",
            not any(
                p["manifest"]["name"] == "reports"
                for p in catalog("one", "list")["packages"]
            )
            and not member("one", one["app"], "read")["ok"],
        )
        h.check(
            "lost dependency denies dependent execution",
            not member("one", dep["app"], "check")["ok"]
            and catalog("one", "plan", "downstream")["missing"],
        )
        check_git()
        h.evidence.update(
            example=json.loads(first.read_text()),
            installPlans=[one, two],
            approvalDigests=[pending["digest"], withdrawal["digest"]],
            identities=dict(hits),
        )
        h.clean(json.dumps(h.evidence))
        assert str(root) not in str(h.evidence)
        h.save(sys.argv[2])
    provider.shutdown()
