"""#83. Read through both MCP surfaces, using a read-only empty client directory."""

import base64
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from shared_fixture import Hub

os.umask(0o077)
with tempfile.TemporaryDirectory() as tmp, Hub(tmp, sys.argv[1]) as h, h.running():
    source = h.root / "guide"
    source.mkdir()
    (source / "assets").mkdir()
    (source / "references").mkdir()
    (source / "assets/icon.bin").write_bytes(b"\0\xff\1\2")
    (source / "references/part one.md").write_text("nested reference")
    (source / "script.sh").write_text("touch FAIL\n")
    body = "---\nname: guide\ndescription: billing notes\nlicense: MIT\nmetadata:\n  team: operations\n---\non-demand instructions"
    (source / "SKILL.md").write_text(body)
    version = h.cli("skills", "import", source)
    client = h.root / "client"
    client.mkdir(mode=0o500)

    def inventory():
        return hashlib.sha256(
            json.dumps(sorted(str(p.name) for p in client.iterdir())).encode()
        ).hexdigest()

    original = inventory()
    h.admin(
        "/v1/apps",
        {
            "name": "example",
            "slug": "example",
            "files": [
                {
                    "path": "index.ts",
                    "content": """
import {defineApp,router} from "apps"; export default defineApp({}, {tools:router({}),skills:[{name:"guide",description:"legacy",content:"app-specific"}]});
""",
                }
            ],
        },
    )
    h.cli("workspace", "init")
    h.cli("profiles", "create", "worker", "--allow", "example")
    for name in ["alex", "sam"]:
        h.cli("workspace", "add", name)
    h.cli("policy", "set", "member:alex", "source", "standalone", "--effect", "allow")
    h.cli(
        "policy",
        "set",
        "member:alex",
        "skill",
        "app/example/guide",
        "--effect",
        "allow",
    )
    a = h.enroll("alex", "first")["token"]
    b = h.enroll("sam", "other")["token"]
    transcript = []

    def rpc(m, p, token=a, mode="codemode"):
        reply = h.rpc(token, m, p, endpoint="/mcp?tool_mode=" + mode)
        transcript.append([m, len(json.dumps(reply).encode())])
        return reply

    def tool(**args):
        return rpc("tools/call", {"name": "skills", "arguments": args})["result"]

    uri = "skill://standalone/guide/SKILL.md"
    ext = rpc("server/discover", {})["result"]["capabilities"]["extensions"]
    h.check(
        "extension declared",
        "io.modelcontextprotocol/skills" in ext
        and not ext["io.modelcontextprotocol/skills"].get("directoryRead"),
    )
    page = rpc("skills/list", {"limit": 1})["result"]
    page2 = rpc("skills/list", {"cursor": page["nextCursor"]})["result"]
    assert (
        page["cacheScope"] == "private" and len(page["skills"] + page2["skills"]) == 2
    )
    detail = rpc("skills/get", {"uri": uri})["result"]["skill"]
    assert detail["frontmatter"]["license"] == "MIT"
    h.check(
        "metadata only",
        len(detail["resources"]) == 4
        and "on-demand instructions" not in str(detail) + str(page) + str(page2),
    )
    h.check("ambiguous name requires source", tool(name="guide")["isError"])
    h.check(
        "old app content",
        tool(app="example", name="guide")["structuredContent"]["content"]
        == "app-specific",
    )
    h.check(
        "shared tool",
        tool(source="standalone", name="guide")["structuredContent"]["content"] == body,
    )
    h.check(
        "search and paging",
        len(tool(query="billing", limit=1)["structuredContent"]["skills"]) == 1,
    )
    binary = tool(source="standalone", name="guide", file="assets/icon.bin")[
        "structuredContent"
    ]["blob"]
    assert base64.b64decode(binary) == (source / "assets/icon.bin").read_bytes()
    for mode in ("direct", "per-app", "codemode"):
        item = rpc("resources/read", {"uri": uri}, mode=mode)["result"]["contents"][0]
        assert item["text"] == body
        assert (
            rpc(
                "resources/read",
                {"uri": uri.replace("SKILL.md", "assets/icon.bin")},
                mode=mode,
            )["result"]["contents"][0]["blob"]
            == binary
        )
        h.check(mode + " resource compatibility", True)
    assert "nested reference" in str(
        rpc(
            "resources/read",
            {"uri": uri.replace("SKILL.md", "references/part%20one.md")},
        )
    )
    assert "error" in rpc("resources/read", {"uri": uri}, b)
    assert "error" in rpc(
        "resources/read", {"uri": uri.replace("SKILL.md", "references/%2e%2e/SKILL.md")}
    )
    if "--sdk" in sys.argv:
        out = subprocess.run(
            [
                "node",
                Path(__file__).with_name("skills_sdk_e2e.mjs").resolve(),
                f"http://127.0.0.1:{h.port}/mcp",
            ],
            env={"HOME": str(client), "PATH": os.environ["PATH"], "FIXTURE_BEARER": a},
            cwd=client,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        h.clean(out.stderr)
        if out.returncode:
            raise RuntimeError(out.stderr[:1050])
        h.evidence["sdk"] = json.loads(out.stdout)
    (source / "SKILL.md").write_text(body + " edited")
    h.cli("skills", "import", source, "--if-match", version["etag"])
    h.check(
        "stale pin rejected",
        tool(key="standalone/guide", revision=version["revision"]).get("isError"),
    )
    h.check(
        "fresh read",
        rpc("resources/read", {"uri": uri})["result"]["contents"][0]["text"]
        == body + " edited",
    )
    h.cli("policy", "remove", "member:alex", "source", "standalone")
    h.check(
        "grant removed",
        "error" in rpc("skills/get", {"uri": uri})
        and "error" in rpc("resources/read", {"uri": uri}),
    )
    h.check(
        "no local writes", inventory() == original and not (h.root / "FAIL").exists()
    )
    h.evidence.update(before=original, after=inventory(), requests=transcript)
    h.save(sys.argv[2])
    client.chmod(0o700)
