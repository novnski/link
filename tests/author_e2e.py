"""#82. Real editors, conditional HTTP requests and independent review."""

import base64
import concurrent.futures
import json
import os
import re
import subprocess
import sys
import tempfile
from urllib.parse import urlencode, urlsplit

from shared_fixture import Hub

os.umask(0o077)
with (
    tempfile.TemporaryDirectory() as tmp,
    Hub(tmp, sys.argv[1]) as h,
    h.running(LINK_APPROVALS="automatic"),
):
    a = h.root / "a" / "guide"
    b = h.root / "b" / "guide"
    a.mkdir(parents=True)
    card = "---\nname: guide\ndescription: Serve requests\nallowed-tools: Read\n---\n"
    (a / "SKILL.md").write_text(card + "Original")
    (a / "assets").mkdir()
    (a / "assets" / "data").write_bytes(b"\0\1")
    h.cli("workspace", "init")
    h.cli("profiles", "create", "worker", "--allow", "demo")
    devices = []
    for member in ("publisher", "reader"):
        h.cli("workspace", "add", member)
        h.cli(
            "policy",
            "set",
            "member:" + member,
            "skill",
            "standalone/guide",
            "--effect",
            "allow",
        )
        devices.append(h.enroll(member, "machine")["token"])
    h.cli("policy", "set", "member:publisher", "admin", "publish", "--effect", "allow")
    delivered = h.cli("skills", "push", a, "--create")
    initial = delivered["etag"]
    h.cli("skills", "pull", "guide", "--out", b, "--revision", delivered["revision"])
    h.check("binary round trip", (b / "assets" / "data").read_bytes() == b"\0\1")
    h.check(
        "no silent overwrite",
        bool(h.cli("skills", "pull", "guide", "--out", a, fail=True)),
    )
    (b / "gateway.token").write_text("fixture-credential")
    h.check(
        "private config refused",
        bool(h.cli("skills", "push", b, "--if-match", initial, fail=True)),
    )
    (b / "gateway.token").unlink()
    h.check("clean status", h.cli("skills", "status", a)["state"] == "current")
    for path in [a, b]:
        (path / "SKILL.md").write_text(card + path.parent.name)
        h.check(
            "diff " + path.parent.name,
            h.cli("skills", "diff", path)["files"] == ["SKILL.md"],
        )

    def push(path):
        r = subprocess.run(
            [h.binary, "skills", "push", path, "--if-match", initial],
            cwd=h.root,
            env=h.env,
            timeout=12,
            capture_output=True,
            text=True,
            check=False,
        )
        if r.returncode:
            assert "412" in r.stderr and "Version changed" in r.stderr
            return None
        return json.loads(r.stdout)["etag"]

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        versions = list(pool.map(push, [a, b]))
    assert versions.count(None) == 1
    current = next(v for v in versions if v)
    h.check(
        "both sets of local edits remain",
        all((p / "SKILL.md").read_text() == card + p.parent.name for p in [a, b]),
    )

    def upload(text):
        return {
            "action": "import",
            "name": "guide",
            "files": [
                {
                    "path": "SKILL.md",
                    "data": base64.b64encode((card + text).encode()).decode(),
                }
            ],
        }

    endpoint = "/v1/skills/publish"
    h.admin(
        endpoint,
        upload("late"),
        headers={"If-Match": '"' + initial + '"'},
        status=412,
    )
    h.admin(endpoint, upload("late"), headers={"If-None-Match": "*"}, status=412)
    h.admin(endpoint, upload("late"), status=428)
    h.check(
        "HTTP conflict checks",
        len(h.cli("skills", "history", "guide")["versions"]) == 2,
    )
    h.request(
        endpoint,
        upload("late"),
        headers={"If-Match": '"' + current + '"'},
        token=devices[1],
        remote=True,
        status=403,
    )

    def propose(token, op):
        return h.rpc(
            token, "tools/call", {"name": "link_skill_proposal", "arguments": op}
        )["result"]

    denied = propose(devices[1], {**upload("no"), "expected": current})
    assert denied["isError"]
    h.check(
        "no app replacement",
        propose(devices[0], {**upload("x"), "name": "app/demo/guide", "expected": "*"})[
            "isError"
        ],
    )
    login = h.cli("browser-login")
    header, _ = h.request(
        "/session",
        urlencode({"code": login["code"]}).encode(),
        remote=True,
        headers={"Origin": h.origin},
        raw=True,
    )
    headers = {"Cookie": header["Set-Cookie"].split(";")[0], "Origin": h.origin}

    def approve(plan, status=200):
        path = urlsplit(plan["reviewUrl"]).path
        _, form = h.request(path, headers=headers, remote=True, raw=True)
        assert b"guide" in form and b"SKILL.md" in form
        csrf = re.search(rb'name=csrf value="([a-f0-9]+)"', form)[1].decode()
        action = urlencode({"csrf": csrf, "action": "approve"}).encode()
        h.request(path, action, headers=headers, remote=True, status=status, raw=True)
        h.request(path, action, headers=headers, remote=True, status=410, raw=True)

    older = propose(devices[0], {**upload("old"), "expected": current})[
        "structuredContent"
    ]
    newer = propose(devices[0], {**upload("publishing"), "expected": current})[
        "structuredContent"
    ]
    h.check(
        "automatic mode still pending",
        newer["status"] == "review-required"
        and len(h.cli("skills", "history", "guide")["versions"]) == 2,
    )
    approve(newer)
    approve(older, 409)

    def history():
        return h.request(
            "/v1/skills/history?name=guide", token=devices[1], remote=True
        )["versions"]

    last = history()[0]
    assert last["version"] == 3
    retire = propose(
        devices[0], {"action": "delete", "name": "guide", "expected": last["etag"]}
    )["structuredContent"]
    approve(retire)
    h.check(
        "deleted for both",
        not h.cli("skills", "search", "guide")["skills"] and history()[0]["deleted"],
    )
    restore = propose(
        devices[0],
        {
            "action": "rollback",
            "name": "guide",
            "version": 1,
            "expected": history()[0]["etag"],
        },
    )["structuredContent"]
    approve(restore)
    h.check(
        "restored",
        history()[0]["revision"] == delivered["revision"] and len(history()) == 5,
    )
    h.check(
        "search reflects restore",
        len(h.cli("skills", "search", "guide")["skills"]) == 1,
    )
    h.evidence["versions"] = [i["etag"] for i in history()]
    h.evidence["http"] = [412, 412, 428, 403, 200, 409, 200, 200]
    h.save(sys.argv[2])
