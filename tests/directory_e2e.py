"""#79. Disposable TLS directory, real OIDC client, Link and two devices.

Reject unenrolled identities, wrong issuer / subject / audience / state / nonce,
expired login, replay, role escalation, conflicting groups, stale SCIM updates and
authority during a prolonged outage. Never use email as the membership key.
"""

import contextlib
import http.client
import json
import os
import secrets
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from shared_fixture import Hub, free_port

os.umask(0o077)
repo = Path(__file__).resolve().parents[1]
schema = "urn:ietf:params:scim:schemas:core:2.0:User"
ttl = 10
subjects = [secrets.token_hex(20) for _ in range(3)]
email = "shared-" + secrets.token_hex(8) + "@example.invalid"
APP = """
import {defineApp,router,query,mutation,object} from "apps";
export default defineApp({}, {skills:[{name:"guide",description:"Approved guide",content:"CONTENT"}],
tools:router({
 read:query({input:object({})},async ()=>"read-ok"),
 send:mutation({input:object({}),approval:"Review this change"},async ()=>"completed-once")
})})
"""


def directory(
    member, sub, group, revision=1, op="invite", active=True, confirm=True, fail=False
):
    user = {
        "schemas": [schema],
        "externalId": sub,
        "active": active,
        "groups": [{"value": group}],
        "meta": {"version": str(revision)},
        "emails": [{"value": email}],
    }
    data = {"action": op, "member": member, "profile": "worker", "user": user}

    def request(value, fail=False):
        return h.cli("directory", "--file", "-", stdin=json.dumps(value), fail=fail)

    if fail:
        return request(data, True)
    preview = request(data)
    h.clean(str(preview))
    assert preview["role"] == "member" and preview["groups"] == (
        [mapping[group]] if active else []
    )
    assert preview["preview"] and preview["profile"] == "worker"
    if active:
        assert any(x["target"] == mapping[group] for x in preview["rules"])
    if not confirm:
        return preview
    request({**data, "confirm": "0" * 64}, True)
    return request({**data, "confirm": preview["revision"]})


@contextlib.contextmanager
def idp():
    with subprocess.Popen(
        ["node", str(repo / "deploy/identity/test-directory.mjs"), str(state)],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        stdin=subprocess.DEVNULL,
    ) as proc:
        try:
            for _ in range(125):
                if proc.poll() is not None:
                    raise AssertionError("directory issuer failed")
                c = http.client.HTTPSConnection(
                    "127.0.0.1", port, context=h.tls, timeout=1
                )
                try:
                    c.request("GET", "/.well-known/openid-configuration")
                    if c.getresponse().status == 200:
                        break
                except OSError:
                    time.sleep(0.04)
                finally:
                    c.close()
            else:
                raise AssertionError("directory not listening")
            yield
        finally:
            proc.terminate()
            out, err = proc.communicate(timeout=5)
            h.clean((out + err).decode(errors="replace"))


def update(sub, groups, **other):
    state.write_text(
        json.dumps(
            {**config, "subject": sub, "email": email, "groups": groups, **other}
        )
    )


def begin():
    headers, _ = h.request("/sso/start", raw=True, remote=True, status=303)
    headers = {k.lower(): v for k, v in headers.items()}
    loc = urlsplit(headers["location"])
    assert loc.scheme == "https" and loc.port == port and loc.path == "/authorize"
    cookie = headers["set-cookie"].split(";")[0]
    assert (
        cookie.startswith("__Host-")
        and "Secure" in headers["set-cookie"]
        and "HttpOnly" in headers["set-cookie"]
    )
    c = http.client.HTTPSConnection("127.0.0.1", port, context=h.tls, timeout=4)
    try:
        c.request("GET", loc.path + "?" + loc.query)
        res = c.getresponse()
        assert res.status == 303
        dest = urlsplit(res.getheader("Location"))
        assert dest.port == h.public_port and dest.path == "/sso/callback"
        return dest.path + "?" + dest.query, cookie
    finally:
        c.close()


def finish(path, cookie, status=303):
    headers, data = h.request(
        path, remote=True, raw=True, headers={"Cookie": cookie}, status=status
    )
    h.clean(data.decode())
    headers = {k.lower(): v for k, v in headers.items()}
    if status == 303:
        assert (
            headers["location"] == "/sso/account"
            and "no-store" in headers["cache-control"]
        )
        return headers["set-cookie"].split(";")[0]
    assert "set-cookie" not in headers


def signin(sub, groups, status=303, **fields):
    update(sub, groups, **fields)
    return finish(*begin(), status=status)


def account(session, status=200):
    _, data = h.request(
        "/sso/account",
        remote=True,
        headers={"Cookie": session},
        raw=True,
        status=status,
    )
    h.clean(data.decode())
    return data.decode()


def catalog(token, expected):
    def invoke(name, **kwargs):
        return h.rpc(token, "tools/call", {"name": name, "arguments": kwargs})[
            "result"
        ]["structuredContent"]

    paths = [
        v["path"]
        for v in invoke("search", query="read")["items"]
        if v["path"].endswith(".read")
    ]
    assert sorted(paths) == ["tools." + name + ".read" for name in expected], paths
    for name in mapping.values():
        text = str(
            h.rpc(token, "resources/read", {"uri": "skill://" + name + "/guide"})
        )
        assert (name + "-content" in text) == (name in expected)
    return paths


def pending(token):
    reply = h.rpc(
        token,
        "tools/call",
        {
            "name": "call",
            "arguments": {"calls": {"path": "tools.engineering.send", "input": {}}},
        },
        endpoint="/mcp?elicitation_mode=browser",
    )["result"]["structuredContent"]
    assert reply["status"] == "approval-required"
    h.canaries.append(reply["approvalUrl"])
    return urlsplit(reply["approvalUrl"]).path


def denied(token):
    h.request("/v1/me", token=token, remote=True, status=401, raw=True)


with tempfile.TemporaryDirectory(prefix="link-dir-") as tmp, Hub(tmp, sys.argv[1]) as h:
    root = Path(tmp).resolve()
    state = root / "directory.private.json"
    settings = root / "sso.private.json"
    port = free_port()
    issuer = f"https://127.0.0.1:{port}"
    mapping = {"ext-support": "support", "ext-eng": "engineering"}
    config = {
        "issuer": issuer,
        "clientId": "directory-app",
        "secret": secrets.token_urlsafe(40),
        "redirect": h.origin + "/sso/callback",
        "cert": str(root / "leaf.pem"),
        "key": str(root / "leaf.key"),
    }
    h.canaries.extend([*subjects, config["secret"], email])
    settings.write_text(
        json.dumps(
            {
                **{k: config[k] for k in ("issuer", "clientId", "secret")},
                "caFile": str(root / "tls.pem"),
                "groupMap": mapping,
                "maxAgeSeconds": ttl,
            }
        )
    )
    update(subjects[0], ["ext-support"])
    with h.running():
        h.request("/sso/start", remote=True, raw=True, status=404)
        h.cli("workspace", "init")
        for group in mapping.values():
            h.admin(
                "/v1/apps",
                {
                    "slug": group,
                    "name": group,
                    "files": [
                        {
                            "path": "index.ts",
                            "content": APP.replace("CONTENT", group + "-content"),
                        }
                    ],
                },
            )
            h.cli("workspace", "group", group)
            h.cli("policy", "set", "group:" + group, "app", group, "--effect", "allow")
            h.cli(
                "policy",
                "set",
                "group:" + group,
                "skill",
                "app/" + group + "/guide",
                "--effect",
                "allow",
            )
        h.cli(
            "profiles",
            "create",
            "worker",
            "--allow",
            "support",
            "--allow",
            "engineering",
        )
        h.cli("workspace", "add", "recovery", "--role", "admin")
        rescue = h.enroll("recovery", "admin")["token"]
    h.env["LINK_DIRECTORY_FILE"] = str(settings)
    with idp(), h.running():
        h.request("/v1/directory", {}, token=rescue, remote=True, status=404, raw=True)
        directory("local", subjects[0], "ext-support", fail=True)
        directory("recovery", subjects[0], "ext-support", fail=True)
        directory("alex", subjects[0], "ext-support", confirm=False)
        signin(subjects[0], ["ext-support"], 403)
        directory("alex", subjects[0], "ext-support")
        directory("bob", subjects[1], "ext-eng")
        directory("duplicate", subjects[0], "ext-support", fail=True)
        h.check("explicit invitation and fixed member role", True)
        signin(subjects[2], ["ext-support"], 403)
        for bad in ["badIssuer", "badAudience", "badNonce", "expired"]:
            signin(subjects[0], ["ext-support"], 403, **{bad: True})
        update(subjects[0], ["ext-support"])
        path, cookie = begin()
        finish(path, "", 403)
        state_value = parse_qs(urlsplit(path).query)["state"][0]
        finish(path.replace(state_value, "invalid"), cookie, 403)
        session = finish(path, cookie)
        finish(path, cookie, 403)
        assert "alex" in account(session)
        h.check(
            "issuer, subject, audience, browser, state, nonce, expiry and replay", True
        )
        alex = h.enroll("alex", "laptop")["token"]
        first = catalog(alex, ["support"])
        session_b = signin(subjects[1], ["ext-eng"])
        bob = h.enroll("bob", "laptop")["token"]
        catalog(bob, ["engineering"])
        assert "bob" in account(session_b)
        h.check("matching email does not merge tools or skills", True)
        session = signin(
            subjects[0], ["ext-support"], kid=1, email="changed@example.invalid"
        )
        assert "alex" in account(session)
        h.check(
            "key rollover and email rename preserve the subject",
            catalog(alex, ["support"]) == first,
        )
        started = time.monotonic()
        session = signin(subjects[0], ["ext-eng"], kid=1)
        after = catalog(alex, ["engineering"])
        h.evidence["groupChangeMs"] = round((time.monotonic() - started) * 1000, 1)
        signin(subjects[0], ["ext-eng", "ext-support"], 403, kid=1)
        denied(alex)
        signin(subjects[0], ["unmapped"], 403, kid=1)
        denied(alex)
        h.check("conflicting and unmapped group fail closed", True)
        session = signin(subjects[0], ["ext-eng"], kid=1)
        catalog(alex, ["engineering"])
        directory("alex", subjects[0], "ext-support", revision=2, op="sync")
        catalog(alex, ["support"])
        directory("alex", subjects[0], "ext-eng", revision=2, op="sync", fail=True)
        signin(subjects[0], ["ext-eng"], 403, kid=1)
        denied(alex)
        directory("alex", subjects[0], "ext-eng", revision=3, op="sync")
        session = signin(subjects[0], ["ext-eng"], kid=1)
        h.cli("workspace", "revoke-all", "alex")
        denied(alex)
        account(session, 403)
        session = signin(subjects[0], ["ext-eng"], kid=1)
        alex = h.enroll("alex", "other")["token"]
        approval = pending(alex)
        login_code = h.cli("browser-login")["code"]
        owner_header, _ = h.request(
            "/session",
            urlencode({"code": login_code}).encode(),
            headers={"Origin": h.origin},
            remote=True,
            raw=True,
        )
        owner_cookie = owner_header["Set-Cookie"].split(";")[0]
        h.request(approval, headers={"Cookie": owner_cookie}, remote=True, raw=True)

        started = time.monotonic()
        directory("alex", subjects[0], "ext-eng", revision=4, op="sync", active=False)
        denied(alex)
        account(session, 403)
        h.evidence["offboardingMs"] = round((time.monotonic() - started) * 1000, 1)
        h.request(
            approval,
            headers={"Cookie": session},
            remote=True,
            status=(401, 403, 410),
            raw=True,
        )
        h.request(
            approval,
            headers={"Cookie": owner_cookie},
            remote=True,
            status=410,
            raw=True,
        )
        signin(subjects[0], ["ext-eng"], 403, kid=1)
        h.check(
            "SCIM leave revokes sessions and approvals while peer continues",
            bool(catalog(bob, ["engineering"])),
        )
        h.evidence["beforeAfter"] = [first, after]
        signin(subjects[1], ["ext-eng"], kid=1)
        update(subjects[1], ["ext-eng"], offline=True)
        h.request("/sso/start", remote=True, raw=True, status=503)
        start = time.monotonic()
        while time.monotonic() - start < ttl + 2:
            code = h.request(
                "/v1/me", token=bob, remote=True, raw=True, status=(200, 401)
            )[1]
            if b'"subject":"bob"' not in code:
                break
            time.sleep(0.2)
        denied(bob)
        h.evidence["outageBoundSeconds"] = ttl
        h.evidence["observedExpirySeconds"] = round(time.monotonic() - start, 2)
        h.check(
            "bounded identity outage, independent break-glass owner",
            h.cli("workspace", "recover")["owner"] == "local",
        )
        h.request("/v1/me", token=rescue, remote=True)
        audit = h.cli("audit")
        h.clean(json.dumps(audit))
        assert "directory." in str(audit)
    # A different valid issuer can attest the same email and subject but
    # cannot inherit the original enrollment.
    port = free_port()
    issuer = f"https://127.0.0.1:{port}"
    config["issuer"] = issuer
    settings.write_text(
        json.dumps({**json.loads(settings.read_text()), "issuer": issuer})
    )
    update(subjects[1], ["ext-eng"])
    with idp(), h.running():
        signin(subjects[1], ["ext-eng"], 403)
        denied(bob)
        h.check(
            "second valid issuer cannot borrow an enrollment",
            h.cli("workspace", "recover")["owner"] == "local",
        )
    h.env.pop("LINK_DIRECTORY_FILE")
    with h.running():
        denied(bob)
        h.request("/v1/me", token=rescue, remote=True)
        h.cli("workspace", "recover")
    h.save(sys.argv[2])
