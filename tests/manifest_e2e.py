"""#81. Compare two filtered HTTP views and their exact network traffic."""

import base64
import concurrent.futures
import json
import os
import sys
import tempfile
from urllib.parse import urlencode

from shared_fixture import Hub

os.umask(0o077)
with tempfile.TemporaryDirectory() as tmp, Hub(tmp, sys.argv[1]) as h:
    path = "/v1/skills/manifest"
    traffic = []

    def read(token, tag="", status=200, profile="", **options):
        headers = {}
        if tag:
            headers["If-None-Match"] = tag
        if profile:
            headers["X-Link-Profile"] = profile
        meta, data = h.request(
            path + "?" + urlencode(options),
            headers=headers,
            remote=True,
            token=token,
            status=status,
            raw=True,
        )
        traffic.append([status, len(data)])
        if status == 304:
            assert not data
            return meta["ETag"], None
        if status != 200:
            return "", None
        assert "private" in meta["Cache-Control"]
        return meta["ETag"], json.loads(data)

    def current(row):
        return {s["key"]: s["revision"] for s in row["skills"]}

    def diff(token, prior):
        return h.request(
            "/v1/skills/diff",
            {
                "scope": prior["scope"],
                "digest": prior["digest"],
                "known": current(prior),
            },
            token=token,
            remote=True,
        )

    def publish(name, content="hello", version=None):
        folder = h.root / name
        folder.mkdir(exist_ok=True)
        (folder / "SKILL.md").write_text(
            f"---\nname: {name}\ndescription: Help\n---\nFixture"
        )
        (folder / "data.bin").write_bytes(content.encode())
        return h.cli(
            "skills", "import", folder, *(["--if-match", version] if version else [])
        )

    def content(token, skill, revision, status=200, file=None):
        opts = {"key": "standalone/" + skill, "revision": revision}
        if file:
            opts["file"] = file
        return h.request(
            "/v1/skills/content?" + urlencode(opts),
            token=token,
            remote=True,
            status=status,
            raw=True,
        )

    with h.running():
        h.cli("workspace", "init")
        old = h.cli("profiles", "create", "legacy", "--allow", "*")["token"]
        h.cli("profiles", "create", "worker", "--allow", "*")
        for name in ["alex", "sam"]:
            h.cli("workspace", "add", name)
        a = h.enroll("alex", "one")["token"]
        b = h.enroll("sam", "two")["token"]
        h.cli(
            "policy", "set", "member:alex", "source", "standalone", "--effect", "allow"
        )
        h.cli(
            "policy",
            "set",
            "member:sam",
            "skill",
            "standalone/public",
            "--effect",
            "allow",
        )
        public = publish("public")
        private = publish("private")
        h.check(
            "legacy skills stay private", not current(read(old, profile="legacy")[1])
        )
        named = h.cli(
            "profiles", "create", "sync", "--allow-skill", "standalone/public"
        )["token"]
        h.check(
            "scoped profile",
            list(current(read(named, profile="sync")[1])) == ["standalone/public"],
        )
        h.request("/v1/status", remote=True, token=named, status=404, raw=True)
        tag, original = read(a)
        btag, other = read(b)
        assert len(current(original)) == 2 and list(current(other)) == [
            "standalone/public"
        ]
        h.check(
            "distinct validators", tag != btag and tag == '"' + original["digest"] + '"'
        )
        read(a, tag, 304)
        read(b, tag)
        _, p1 = read(a, limit=1)
        assert p1["next"]
        _, p2 = read(a, cursor=p1["next"], limit=1)
        assert not p2["next"] and set(current(p1)) | set(current(p2)) == set(
            current(original)
        )
        read(b, cursor=p1["next"], status=409)
        private2 = publish("private", "second", private["etag"])
        read(b, btag, 304)
        h.check("hidden reference edit is invisible", read(b)[1] == other)
        read(a, cursor=p1["next"], status=409)
        content(b, "private", private2["revision"], 404)
        content(a, "private", private["revision"], 409)
        meta, raw = content(a, "private", private2["revision"], file="data.bin")
        h.check("pinned bytes", raw == b"second" and meta["Content-Length"] == "6")
        _, bundle = content(a, "private", private2["revision"])
        assert (
            base64.b64decode(
                next(f for f in json.loads(bundle)["files"] if f["path"] == "data.bin")[
                    "data"
                ]
            )
            == raw
        )
        third = publish("extra")
        h.cli("skills", "delete", "public", "--if-match", public["etag"])
        change = diff(a, original)
        h.check(
            "exact delta",
            change["added"] == ["standalone/extra"]
            and change["updated"] == ["standalone/private"]
            and change["removed"] == ["standalone/public"],
        )
        full = h.request("/v1/skills/diff", {"digest": "unknown"}, remote=True, token=a)
        h.check("no guesses from a hash", full["fullRefresh"] is True)
        h.check("incomplete page forces full refresh", diff(a, p1)["fullRefresh"])
        _, new = read(a)
        with concurrent.futures.ThreadPoolExecutor() as pool:
            future = pool.submit(read, a, after=new["digest"], waitMs=3000)
            publish("extra", "updated", third["etag"])
            h.check(
                "visible change wakes reader",
                future.result(timeout=6)[1]["digest"] != new["digest"],
            )
        headers, _ = h.request(
            "/mcp",
            {"jsonrpc": "2.0", "id": 7, "method": "tools/list"},
            remote=True,
            token=a,
            headers={"X-Link-Skills-Revision": new["digest"]},
            raw=True,
        )
        h.check("next request freshness", headers["X-Link-Skills-Status"] == "stale")
        tag, prior = read(a)
        h.cli("policy", "remove", "member:alex", "source", "standalone")
        h.check(
            "permission change invalidates cache",
            not read(a, tag)[1]["skills"] and diff(a, prior)["fullRefresh"],
        )
        h.cli(
            "policy", "set", "member:alex", "source", "standalone", "--effect", "allow"
        )
        h.check("fresh authorization", len(current(read(a)[1])) == 2)
        owner = h.admin(path)
        h.check(
            "builtins included for owner",
            any(k.startswith("app/link/") for k in current(owner)),
        )
        h.cli("profiles", "rotate-token", "sync")
        read(named, profile="sync", status=401)
        h.check("revoked profile denied", True)
        h.evidence["traffic"] = traffic
        h.save(sys.argv[2])
