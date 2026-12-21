"""#90. An empty volume, wrong identity, absent keys or a second writer must fail closed."""

import json
import os
import secrets
import sys
import tempfile

from shared_fixture import Hub

os.umask(0o077)
with tempfile.TemporaryDirectory() as tmp, Hub(tmp, sys.argv[1]) as h:
    token = h.root / "control"
    token.write_text(h.owner)
    vault = h.root / "vault"
    vault.write_text(secrets.token_hex(32))
    h.canaries.append(vault.read_text())
    h.env.pop("LINK_GATEWAY_TOKEN")
    h.env.update(
        LINK_GATEWAY_TOKEN_FILE=str(token),
        LINK_ENCRYPTION_KEY_FILE=str(vault),
        LINK_INSTALLATION_ID=secrets.token_hex(16),
    )
    h.refuses_start("empty volume refused")
    assert not (h.data / "link.db").exists() and not (h.data / "keys.json").exists()
    first = h.cli("installation", "init")
    h.check(
        "explicit private initialization",
        first["workspace"] and first["installationId"] == h.env["LINK_INSTALLATION_ID"],
    )
    h.cli("installation", "init", fail=True)
    h.cli("installation", "ready", fail=True)
    with h.running():
        h.check("private readiness probe", h.cli("installation", "ready")["ready"])
        h.check(
            "public probe only reveals readiness",
            h.request("/health", remote=True) == {"status": "ready"},
        )
        h.refuses_start("single active writer")
        h.cli("profiles", "create", "worker", "--allow", "*")
        h.cli("workspace", "add", "alex")
        client = h.enroll("alex", "laptop")
        h.cli("installation", "adopt", fail=True)
    marker = h.data / "installation.json"
    baseline = marker.read_bytes()
    for p in [vault, token]:
        good = p.read_bytes()
        p.write_text(secrets.token_hex(32))
        h.refuses_start("mismatched " + p.name)
        p.unlink()
        h.refuses_start("missing " + p.name)
        assert marker.read_bytes() == baseline
        p.write_bytes(good)
    h.refuses_start(
        "wrong installation identity", LINK_INSTALLATION_ID=secrets.token_hex(16)
    )
    h.refuses_start("empty replacement volume", LINK_DATA_DIR=str(h.root / "empty"))
    h.refuses_start(
        "ambiguous encryption source", LINK_ENCRYPTION_KEY=secrets.token_hex(32)
    )
    with h.running():
        me = h.request("/v1/me", token=client["token"], remote=True)
        h.check(
            "existing identity survived failed starts",
            me["workspace"] == first["workspace"],
        )
        h.check(
            "no plaintext fallback",
            not (h.data / "keys.json").exists()
            and not (h.data / "gateway.token").exists(),
        )
    key = h.root / "archive.key"
    archive = h.root / "archive"
    h.cli("backup", "keygen", "--key-file", key)
    backup = h.cli("backup", "create", archive, "--key-file", key, "--handoff")
    recovered = h.root / "recovered"
    h.cli("backup", "restore", archive, "--key-file", key, "--to", recovered)
    h.env["LINK_DATA_DIR"] = str(recovered)
    h.cli("installation", "adopt", fail=True)
    h.cli("backup", "activate", "--confirm", backup["id"])
    h.refuses_start("require adoption after remote restore")
    h.cli("installation", "adopt")
    with h.running():
        h.request("/v1/me", token=client["token"], remote=True, status=401, raw=True)
        h.check(
            "recovered database adopted with fresh device access",
            h.cli("installation", "ready")["workspace"] == first["workspace"],
        )
    h.clean(json.dumps(h.evidence))
    h.save(sys.argv[2])
