"""Exercise native macOS key storage with two disposable profile identities."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

binary = Path(sys.argv[1]).resolve()
proof = []


def check(label, condition):
    if not condition:
        raise AssertionError(label)
    proof.append(label)
    print("PASS", label, flush=True)


with tempfile.TemporaryDirectory(prefix="link-keys-") as d:
    root = Path(d).resolve()
    ids = []

    def cli(profile, *args, mode="auto"):
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("LINK_", "EXECUTOR_"))
        }
        env.update(LINK_DATA_DIR=str(profile), LINK_KEY_STORAGE=mode)
        r = subprocess.run(
            [binary, "--standalone", *args],
            env=env,
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        if r.returncode:
            raise RuntimeError(r.stderr[:135])
        return json.loads(r.stdout)

    try:
        first = root / "a"
        second = root / "b"
        a = cli(first, "keys", "status")
        ids.append(a["profile"])
        check(
            "51 native default",
            a["backend"] == "keychain" and not (first / "keys.json").exists(),
        )
        check(
            "51 distinct profile id",
            a["profile"] == hashlib.sha256(str(first).encode()).hexdigest(),
        )
        private = root / "fields"
        private.write_text('{"token":"disposable"}')
        private.chmod(0o600)
        cli(
            second,
            "accounts",
            "add",
            "--provider",
            "fixture",
            "--label",
            "Test",
            "--fields-file",
            str(private),
            "--host",
            "example.test",
            mode="file",
        )
        previous = cli(second, "keys", "status")
        check("51 existing file retained", previous["backend"] == "file")
        migrated = cli(second, "keys", "migrate-to-keychain")
        ids.append(migrated["profile"])
        check(
            "51 migration and separate keys",
            migrated["fingerprint"] == previous["fingerprint"] != a["fingerprint"]
            and not (second / "keys.json").exists(),
        )
        check(
            "51 reopen same identity",
            cli(second, "keys", "status", mode="os")["fingerprint"]
            == previous["fingerprint"],
        )
        check(
            "51 verify encrypted rows again",
            cli(second, "keys", "export-to-file")["fingerprint"]
            == previous["fingerprint"]
            and (second / "keys.json").is_file(),
        )
    finally:
        for item in ids:
            subprocess.run(
                [
                    "/usr/bin/security",
                    "delete-generic-password",
                    "-s",
                    "link.vault",
                    "-a",
                    item,
                ],
                capture_output=True,
                check=True,
                timeout=8,
            )
Path(sys.argv[2]).write_text(json.dumps(proof, indent=2))
