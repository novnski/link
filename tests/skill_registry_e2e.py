"""#80. Exercise the registry through an installed CLI, HTTP and a real SQLite profile."""

import base64
import hashlib
import os
import sqlite3
import sys
import tempfile
from pathlib import Path

from shared_fixture import Hub

os.umask(0o077)
with tempfile.TemporaryDirectory() as home, Hub(home, sys.argv[1]) as h:
    root = Path(home) / "sample-guide"
    ref = root / "references" / "part.md"
    asset = root / "assets" / "photo.bin"
    main = root / "SKILL.md"
    ref.parent.mkdir(parents=True)
    asset.parent.mkdir()
    content = """---
name: sample-guide
description: Help with fixtures
license: MIT
compatibility: Offline
metadata:
    owner: example
allowed-tools: Write
---
# Demo guide
"""
    main.write_text(content)
    ref.write_text("Use the first method")
    asset.write_bytes(bytes(range(256)))
    script = root / "test.sh"
    script.write_text("touch SHOULD_NOT_EXIST\n")
    script.chmod(0o700)

    def run(*args, **kw):
        return h.cli("skills", *args, **kw)

    def check_manifest(record):
        digest = {}
        for f in record["files"]:
            expected = (root / f["path"]).read_bytes()
            expected_hash = "sha256:" + hashlib.sha256(expected).hexdigest()
            h.check(
                "verified " + f["path"],
                f["size"] == len(expected)
                and f["digest"] == expected_hash
                and base64.b64decode(f["data"]) == expected,
            )
            digest[f["path"]] = expected_hash
        assert len(digest) == 4
        h.evidence["expected v" + str(record["version"])] = digest

    with h.running():
        h.admin(
            "/v1/apps",
            {
                "name": "Builtin test",
                "slug": "example",
                "files": [
                    {
                        "path": "index.ts",
                        "content": """
import {defineApp,router} from "apps";
export default defineApp({}, {tools:router({}),skills:[{name:"sample-guide",description:"App",content:"App version"}]});
""",
                    }
                ],
            },
        )
        created = run("import", root)
        h.check(
            "created private version",
            created["version"] == 1
            and created["source"] == "standalone"
            and created["owner"] == "local",
        )
        one = run("show", root.name)
        check_manifest(one)
        h.check(
            "existing app reader",
            run("--app", "example", "--name", root.name)["content"] == "App version",
        )
        h.check("existing builtin alias", bool(run("--name", "execute")["content"]))
        a = run("search", "fixtures")["skills"]
        h.check("indexed once", len(a) == 1 and a[0]["id"] == created["id"])
        h.check("idempotent import", run("import", root)["version"] == 1)
        shuffled = list(
            reversed([{"path": f["path"], "data": f["data"]} for f in one["files"]])
        )
        data = {"action": "import", "name": root.name, "files": shuffled}

        def send(**updates):
            return h.admin("/v1/skills/registry", {**data, **updates})

        h.check("order independent", send()["version"] == 1)
        for bad in (
            "../part",
            "/path",
            "a\\file",
            "C:/doc",
            ".git/file",
            "NUL.txt",
            "assets/PHOTO.bin",
            "assets./item",
            "SKILL.md/sub",
            "sub/.env",
        ):
            _, body = h.admin(
                "/v1/skills/registry",
                {**data, "files": shuffled + [{"path": bad, "data": "YQ=="}]},
                status=400,
                raw=True,
            )
            h.check("refused " + bad, bool(body))
        for i, wrong in enumerate(
            (
                "bad YAML",
                content.replace(root.name, "other"),
                content.replace("Help with fixtures", ""),
                content.replace("MIT", "{}"),
                content.replace("Offline", "x" * 501),
            )
        ):
            main.write_text(wrong)
            h.check(
                f"invalid header {i}",
                bool(run("import", root, "--if-match", one["etag"], fail=True)),
            )
        main.write_text(content)
        link = root / "unsafe"
        link.symlink_to(ref)
        h.check("symlink rejected", bool(run("import", root, fail=True)))
        link.unlink()
        huge = root / "large"
        huge.write_bytes(b"a" * (2 * 1024 * 1024 + 1))
        h.check("oversize rejected", bool(run("import", root, fail=True)))
        huge.unlink()
        h.check("unchanged after validation failures", run("show", root.name) == one)
        ref.write_text("Use the second method")
        h.check("requires baseline", bool(run("import", root, fail=True)))
        second = run("import", root, "--if-match", one["etag"])
        h.check(
            "reference affects revision",
            second["version"] == 2 and one["revision"] != second["revision"],
        )
        h.evidence["versions"] = [one["revision"], second["revision"]]
    with h.running():
        two = run("show", root.name)
        check_manifest(two)
        h.check("same ID after restart", two["id"] == one["id"])
        with sqlite3.connect(h.data / "link.db") as db:
            db.execute("""CREATE TRIGGER interrupt_publish BEFORE INSERT ON shared_skill_files
                BEGIN SELECT RAISE(ABORT,'simulated interruption'); END""")
        main.write_text(content.replace("fixtures", "unpublished"))
        h.check(
            "interrupted publish",
            bool(run("import", root, "--if-match", two["etag"], fail=True)),
        )
        with sqlite3.connect(h.data / "link.db") as db:
            db.execute("DROP TRIGGER interrupt_publish")
        h.check(
            "transactional recovery",
            run("show", root.name) == two
            and not run("search", "unpublished")["skills"]
            and len(run("history", root.name)["versions"]) == 2,
        )
        back = run("rollback", root.name, "1", "--if-match", two["etag"])
        h.check(
            "rollback retains history",
            back["revision"] == one["revision"]
            and back["version"] == 3
            and back["etag"] != one["etag"],
        )
        h.check("rollback files", run("show", root.name)["files"] == one["files"])
        removed = run("delete", root.name, "--if-match", back["etag"])
        h.check(
            "tombstone", removed["deleted"] and not run("search", "fixtures")["skills"]
        )
        h.check("no active version", bool(run("show", root.name, fail=True)))
        h.check("history retained", len(run("history", root.name)["versions"]) == 4)
        h.check(
            "import did not execute scripts", not (h.root / "SHOULD_NOT_EXIST").exists()
        )
        h.check(
            "app unaffected",
            run("--app", "example", "--name", root.name)["content"] == "App version",
        )
        h.save(sys.argv[2])
