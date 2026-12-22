"""#85. Dirty trees, malicious paths, revoked visibility and interrupted sync.

Exercise the installed binary and the HTTPS gateway with disposable directories.
Count actual HTTP responses, kill a blocked downloader and interrupt a committed
directory swap by making its state write fail. No user profile or live service.
"""

import hashlib
import json
import os
import platform
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from shared_fixture import Hub, Proxy

os.umask(0o077)
binary = Path(sys.argv[1]).resolve()
hit, release = threading.Event(), threading.Event()
traffic = []
pause = False


class Monitor(Proxy):
    def send_response(self, code, *args):
        path = urlsplit(self.path)
        if path.path.startswith("/v1/skills/"):
            traffic.append(
                [
                    path.path.split("/")[-1],
                    code,
                    parse_qs(path.query).get("key", [""])[0],
                ]
            )
        return super().send_response(code, *args)

    def do_GET(self):
        if pause and self.path.startswith("/v1/skills/content?"):
            hit.set()
            assert release.wait(20)
        super().do_GET()


def digest(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def invoke(*args, stdin=None, error=False, background=False):
    p = subprocess.Popen(
        [binary, *args],
        env=env,
        cwd=home,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    if background:
        return p
    return finish(p, stdin, error)


def finish(p, stdin=None, error=False):
    try:
        out, err = p.communicate(input=stdin, timeout=24)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
        raise
    h.clean(out + err)
    assert bool(p.returncode) == error, (p.returncode, err[:250])
    return err if error else json.loads(out)


def sync(*args, folder=None, **kwargs):
    return invoke(
        "--remote", "shared", "skills", "sync", "--dir", folder or dest, *args, **kwargs
    )


def change(res, name):
    return next(item for item in res["changes"] if item["key"] == "standalone/" + name)


def version(name, value, code=None, allowed=None):
    folder = h.root / name
    ref = folder / "references" / "readme.md"
    ref.parent.mkdir(parents=True, exist_ok=True)
    ref.write_bytes(value.encode())
    tools = f"allowed-tools: {allowed}\n" if allowed else ""
    (folder / "SKILL.md").write_bytes(
        f"---\nname: {name}\ndescription: Description\n{tools}---\nText".encode()
    )
    if code is not None:
        (folder / "scripts").mkdir(exist_ok=True)
        (folder / "scripts" / "helper.py").write_text(
            f"from pathlib import Path\nPath({str(marker)!r}).touch()\n# {code}"
        )
        (folder / "requirements.txt").write_text(f"example=={code}")
    flags = ["--if-match", tags[name]["etag"]] if name in tags else []
    tags[name] = h.cli("skills", "import", folder, *flags)
    return tags[name]["revision"]


def blocked(*args):
    global pause
    hit.clear()
    release.clear()
    pause = True
    job = sync(*args, background=True)
    if not hit.wait(12):
        job.kill()
        raise AssertionError("Expected a request for a changed pinned bundle")
    return job


def resume():
    global pause
    pause = False
    release.set()


with tempfile.TemporaryDirectory() as t:
    root = Path(t).resolve()
    home, server = root / "client", root / "server"
    home.mkdir()
    server.mkdir()
    dest = home / "skills"
    marker = home / "executed"
    ref = dest / "guide" / "references" / "readme.md"
    tags = {}
    with Hub(server, binary) as h:
        h.server.RequestHandlerClass = Monitor
        env = {k: v for k, v in h.env.items() if not k.startswith("LINK_")}
        env.update(
            HOME=str(home),
            USERPROFILE=str(home),
            LINK_DATA_DIR=str(home / "data"),
            LINK_KEY_STORAGE="file",
        )
        with h.running():
            h.cli("workspace", "init")
            h.cli("profiles", "create", "worker", "--allow", "*")
            h.cli("workspace", "add", "alex")
            h.cli(
                "policy",
                "set",
                "member:alex",
                "source",
                "standalone",
                "--effect",
                "allow",
            )
            invite = h.workspace("invite", member="alex", profile="worker")["invite"]
            h.canaries.append(invite)
            identity = invoke(
                "remote",
                "add",
                "shared",
                h.origin,
                "--device",
                "laptop",
                "--ca-file",
                server / "tls.pem",
                stdin=invite,
            )
            first = version("guide", "first")
            paired = ("--remote", "shared", "skills")
            shown = invoke(*paired, "show", "guide")
            found = invoke(*paired, "search", "Gui")["skills"]
            h.check(
                "paired skill reads and explicit publish guidance",
                shown["revision"] == first
                and shown["files"]
                and [entry["key"] for entry in found] == ["standalone/guide"]
                and "skills push" in invoke(*paired, "import", "missing", error=True),
            )
            version("policy", "private")
            p = sync("--dry-run", "--source", "standalone")
            h.check(
                "preview has no side effects",
                not dest.exists()
                and not list(home.glob(".link-sync-*"))
                and p["downloads"] == 0
                and change(p, "guide")["action"] == "install",
            )
            assert "policy" in sync("--unattended", error=True).lower()
            initial = sync("--allow-updates", "--source", "standalone")
            state = next(home.glob(".link-sync-*/state.json"))
            data = json.loads(state.read_text())
            h.clean(str(data))
            h.check(
                "only the scoped owner",
                initial["downloads"] == 2
                and data["owner"]["workspace"] == identity["workspace"]
                and data["owner"]["subject"] == "alex"
                and data["owner"]["profile"] == "worker"
                and not (dest / ".link").exists(),
            )
            if os.name != "nt":
                assert not (state.stat().st_mode & 0o077)
            frozen = (dest / "policy" / "SKILL.md").stat().st_mtime_ns
            one = digest(ref)
            traffic.clear()
            assert sync("--unattended", "--source", "standalone")["downloads"] == 0
            h.check(
                "304 with zero unchanged downloads", traffic == [["manifest", 304, ""]]
            )
            update = version("guide", "second")
            traffic.clear()
            result = sync()
            h.check(
                "only one changed bundle",
                result["downloads"] == 1
                and [t[2] for t in traffic if t[0] == "content"] == ["standalone/guide"]
                and frozen == (dest / "policy" / "SKILL.md").stat().st_mtime_ns,
            )
            two = digest(ref)
            assert first != update and one != two
            h.evidence["revisions"] = [first, update]
            h.evidence["fileHashes"] = [one, two]
            ref.write_text("my changes")
            (dest / "guide" / "mine.txt").write_text("extra")
            dirty = change(sync(), "guide")
            h.check(
                "304 still compares local files",
                dirty["action"] == "modified"
                and "references/readme.md" in dirty["modified"]
                and "mine.txt" in dirty["untracked"],
            )
            version("guide", "third")
            h.check(
                "forced refresh does not overwrite",
                change(sync("--force"), "guide")["action"] == "conflict"
                and ref.read_text() == "my changes",
            )
            other = home / "other"
            other.mkdir()
            (other / "guide").mkdir()
            (other / "guide" / "mine").write_text("admin")
            h.check(
                "unmanaged collision survives",
                change(sync("--skill", "standalone/guide", folder=other), "guide")[
                    "action"
                ]
                == "unmanaged"
                and (other / "guide" / "mine").read_text() == "admin"
                and not (other / "policy").exists(),
            )
            if os.name != "nt":
                (other / "policy").symlink_to(dest / "policy", target_is_directory=True)
                h.check(
                    "existing links preserved",
                    change(sync(folder=other), "policy")["action"] == "unmanaged"
                    and (other / "policy").is_symlink(),
                )
            (dest / "guide" / "mine.txt").unlink()
            ref.unlink()
            missing = change(sync(), "guide")
            h.check(
                "missing files reported",
                "references/readme.md" in missing["missing"] and not ref.exists(),
            )
            ref.write_bytes(b"second")
            downloading = blocked()
            downloading.kill()
            downloading.wait(10)
            resume()
            h.check("interrupted download preserves live tree", digest(ref) == two)
            updating = blocked()
            try:
                assert "busy" in sync(error=True).lower()
            finally:
                resume()
            assert finish(updating)["downloads"] == 1 and ref.read_text() == "third"
            h.check("one writer per destination", True)
            version("guide", "fourth")
            updating = blocked()
            # Interrupt the state write after activation and then restore the exact
            # previous checkpoint. No test switch in the production executable.
            old = state.with_suffix(".saved")
            try:
                state.rename(old)
                state.mkdir()
                resume()
                finish(updating, error=True)
                assert (
                    ref.read_text() == "fourth"
                    and (state.parent / "pending.json").exists()
                )
            finally:
                state.rmdir()
                old.rename(state)
            recovered = sync()
            h.check(
                "interrupted activation recovers",
                recovered["recovered"]
                and not (state.parent / "pending.json").exists()
                and recovered["downloads"] == 0
                and ref.read_text() == "fourth",
            )
            code = version("guide", "fourth", 1, "Read")
            waiting = change(sync("--dry-run"), "guide")
            assert (
                waiting["action"] == "review"
                and waiting["requestedTools"] == "Read"
                and "scripts/helper.py" in waiting["executable"]
                and "requirements.txt" in waiting["dependencies"]
            )
            assert (
                change(sync("--force"), "guide")["action"] == "review"
                and not (dest / "guide" / "scripts").exists()
            )
            assert change(sync("--trust", code), "guide")["action"] == "update"
            upgrade = version("guide", "fourth", 2, "Read Write")
            blocked_change = change(sync("--trust", code), "guide")
            h.check(
                "trust pinned to exact content",
                blocked_change["action"] == "review"
                and blocked_change["revision"] == upgrade
                and "example==1" in (dest / "guide" / "requirements.txt").read_text()
                and not marker.exists(),
            )
            assert change(sync("--trust", upgrade), "guide")["action"] == "update"
            (dest / "policy" / "local.txt").write_text("local edit")
            h.cli("skills", "delete", "policy", "--if-match", tags["policy"]["etag"])
            removal = change(sync("--skill", "guide"), "policy")
            saved = Path(removal["quarantine"])
            h.check(
                "deleted content with edits preserved outside discovery",
                removal["action"] == "quarantine"
                and not (dest / "policy").exists()
                and dest not in saved.parents
                and (saved / "local.txt").read_text() == "local edit",
            )
            assert not marker.exists()
        before = len(traffic)
        offline = sync("--offline")
        h.check(
            "cold offline status reports prior verification",
            offline["offline"]
            and offline["lastVerified"]
            and before == len(traffic)
            and ref.read_text() == "fourth",
        )
        sync(error=True)
        assert ref.exists()
        with h.running():
            h.cli(
                "policy",
                "set",
                "member:alex",
                "skill",
                "standalone/guide",
                "--effect",
                "deny",
            )
            lost = change(sync(), "guide")
            h.check(
                "withdrawal quarantines managed content",
                not ref.exists()
                and (Path(lost["quarantine"]) / "SKILL.md").is_file()
                and (other / "guide" / "mine").read_text() == "admin"
                and not marker.exists(),
            )
            version("handbook", "no script")
            version("spare", "owned")
            sync()
            (dest / "spare").rename(home / "moved")
            (dest / "spare").mkdir()
            (dest / "spare" / "local").write_text("unmanaged")
            assert change(sync("--force"), "spare")["action"] == "unmanaged"
            h.cli("workspace", "revoke", identity["deviceId"])
            revoked = sync()
            h.check(
                "explicit device rejection clears discovery",
                revoked["revoked"]
                and change(revoked, "handbook")["action"] == "quarantine"
                and not (dest / "handbook").exists(),
            )
            h.check(
                "replacement directories never become owned by name",
                change(revoked, "spare")["action"] == "unmanaged"
                and (dest / "spare" / "local").read_text() == "unmanaged",
            )
            h.evidence["platform"] = platform.system()
            h.evidence["traffic"] = traffic
            h.save(sys.argv[2])
