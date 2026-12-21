"""Two real Tailscale nodes behind an isolated Headscale control plane.
Never interact with the host's own tailnet, accounts or DNS. Publish no ports.
Only print fixed names for failed operations. Verify all test objects are removed.
"""

import contextlib
import json
import os
import secrets
import subprocess
import tempfile
import time
from pathlib import Path

IMAGES = {
    "headscale": "headscale/headscale:0.29.8@sha256:f549a444481d7ab0ad8b506a7ee43cadb00001a20fbaec34b56f8ccb136735e0",
    "tailscale": "tailscale/tailscale:v1.106.6@sha256:b6f00ab1c0a8423591e587847c58ac21f64c043fc644a161a7f85791dbd94f45",
    "caddy": "caddy:2-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0",
    "curl": "curlimages/curl:8.17.0@sha256:935d9100e9ba842cdb060de42472c7ca90cfe9a7c96e4dacb55e79e560b3ff40",
}
ORIGIN = "https://link.private.test"
HOST = "link.private.test"
CONFIG = """
server_url: http://coordinator:8080
listen_addr: 0.0.0.0:8080
metrics_listen_addr: 127.0.0.1:9090
grpc_listen_addr: 127.0.0.1:50443
disable_check_updates: true
noise:
  private_key_path: /var/lib/headscale/noise_private.key
prefixes:
  v4: 100.64.0.0/10
  v6: fd7a:115c:a1e0::/48
  allocation: sequential
derp:
  server:
    enabled: true
    region_id: 999
    region_code: internal
    region_name: Private test
    verify_clients: true
    stun_listen_addr: 0.0.0.0:3478
    private_key_path: /var/lib/headscale/derp_private.key
    automatically_add_embedded_derp_region: true
  urls: []
  paths: []
  auto_update_enabled: false
database:
  type: sqlite
  sqlite:
    path: /var/lib/headscale/fixture.db
    write_ahead_log: true
policy:
  mode: file
  path: ""
dns:
  magic_dns: false
  override_local_dns: false
  base_domain: test.invalid
  nameservers:
    global: []
logtail:
  enabled: false
unix_socket: /tmp/headscale.sock
"""
# TLS on loopback only. A second network namespace must use the overlay even
# though it shares an underlying Docker test network with the first.
CADDY = r"""
{
  admin off
  skip_install_trust
  auto_https disable_redirects
  log default {
    output discard
  }
}
https://link.private.test:8443 {
  bind 127.0.0.1
  tls internal
  handle /network-test {
    respond "private-only" 200
  }
  reverse_proxy 127.0.0.1:8080
}
http://127.0.0.1:9100 {
  bind 127.0.0.1
  header Content-Type application/json
  respond /meta {"issuer":"http://127.0.0.1:9100","authorization_endpoint":"http://127.0.0.1:9100/authorize","token_endpoint":"http://127.0.0.1:9100/token","authorization_response_iss_parameter_supported":true}
  respond /token {"access_token":"synthetic-only","token_type":"Bearer","expires_in":3600}
}
"""


def docker(*args, stdin=None, bad=False, timeout=50):
    try:
        result = subprocess.run(
            ["docker", *args],
            input=stdin,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
    except subprocess.TimeoutExpired:
        raise RuntimeError(("Docker timeout", args[0])) from None
    if bool(result.returncode) != bad:
        raise RuntimeError(
            ("Docker operation", args[0], "unexpected exit", result.returncode)
        )
    if args[0] == "logs":
        return result.stdout + result.stderr
    return result.stdout.strip()


def retry(action, limit=18):
    end = time.monotonic() + limit
    while time.monotonic() < end:
        try:
            result = action()
            if result:
                return result
        except (RuntimeError, ValueError):
            pass
        time.sleep(0.33)
    raise AssertionError("setup not ready")


class Lab:
    def __init__(self, folder):
        self.folder = Path(folder).resolve()
        self.prefix = "linkprivate" + secrets.token_hex(6)
        self.network = self.prefix + "-net"
        self.names = set()
        self.volumes = set()
        self.overlay = ""
        self.stages = []

    def start(self, name, *cmd, join=False):
        full = self.prefix + "-" + name
        assert full not in self.names
        net = "container:" + self.prefix + "-hub" if join else self.network
        flags = [] if join else ["--network-alias", name]
        docker("run", "-d", "--name", full, "--network", net, *flags, *cmd)
        self.names.add(full)
        return full

    def remove(self, name):
        full = self.prefix + "-" + name
        assert full in self.names
        docker("container", "rm", "--force", "--volumes", full)
        self.names.remove(full)

    def volume(self, label):
        name = self.prefix + "-" + label
        assert not docker("volume", "ls", "--quiet", "--filter", "name=^" + name + "$")
        assert docker("volume", "create", name) == name
        self.volumes.add(name)
        return name

    def command(self, name, *args, stdin=None, bad=False):
        full = self.prefix + "-" + name
        assert full in self.names
        return docker("exec", "-i", full, *args, stdin=stdin, bad=bad)

    def check(self, label, valid):
        assert valid, label
        self.stages.append(label)
        print("PASS", label, flush=True)

    def path(self, path, token=None, data=None, cookie=None, accept=200, form=False):
        lines = [
            "silent",
            "show-error",
            "include",
            "max-time = 10",
            "connect-timeout = 4",
            'cacert = "/tmp/lab-ca.crt"',
            'socks5 = "127.0.0.1:1055"',
            'resolve = "' + HOST + ":443:" + self.overlay + '"',
            "url = " + json.dumps(ORIGIN + path),
        ]

        def header(k, v):
            lines.append("header = " + json.dumps(k + ": " + v))

        if token:
            header("Authorization", "Bearer " + token)
        if cookie:
            header("Cookie", cookie)
        if data is not None:
            header(
                "Content-Type",
                "application/x-www-form-urlencoded" if form else "application/json",
            )
            header("Origin", ORIGIN)
            lines.append(
                "data-binary = " + json.dumps(data if form else json.dumps(data))
            )
        raw = docker(
            "run",
            "--rm",
            "-i",
            "--network",
            "container:" + self.prefix + "-laptop",
            "-v",
            str(self.folder / "ca.crt") + ":/tmp/lab-ca.crt:ro",
            IMAGES["curl"],
            "--http1.1",
            "--config",
            "-",
            stdin="\n".join(lines) + "\n",
        )
        top, _, body = raw.partition("\n\n")
        status = int(top.split()[1])
        if status != accept:
            raise AssertionError(
                ("private HTTPS", path.split("/")[1].split("?")[0], accept, status)
            )
        headers = {
            k.lower(): v.strip()
            for k, sep, v in (line.partition(":") for line in top.splitlines()[1:])
            if sep
        }
        return headers, body

    def setup(self):
        (self.folder / "config.yaml").write_text(CONFIG)
        (self.folder / "Caddyfile").write_text(CADDY)
        docker("network", "create", "--internal", self.network)
        assert (
            docker("network", "inspect", self.network, "--format", "{{.Internal}}")
            == "true"
        )
        self.start(
            "coordinator",
            "--tmpfs",
            "/var/lib/headscale:mode=0700",
            "-v",
            str(self.folder / "config.yaml") + ":/etc/headscale/config.yaml:ro",
            IMAGES["headscale"],
            "serve",
        )

        def admin(*cmd):
            return json.loads(
                self.command(
                    "coordinator", "/ko-app/headscale", *cmd, "--output", "json"
                )
            )

        retry(lambda: not admin("users", "list"))
        user = admin("users", "create", "fixture")
        self.check("isolated control plane", user["name"] == "fixture")
        for node in ("hub", "laptop"):
            self.start(
                node,
                "--cap-drop",
                "ALL",
                "--entrypoint",
                "tailscaled",
                IMAGES["tailscale"],
                "--tun=userspace-networking",
                "--state=mem:",
                "--socks5-server=127.0.0.1:1055",
                "--no-logs-no-support",
            )
            retry(lambda node=node: self.command(node, "tailscale", "status", "--json"))
            key = admin(
                "preauthkeys", "create", "--user", str(user["id"]), "--expiration", "5m"
            )["key"]
            self.command(
                node, "sh", "-c", "umask 077; cat > /tmp/fixture-key", stdin=key
            )
            self.command(
                node,
                "tailscale",
                "up",
                "--accept-dns=false",
                "--login-server=http://coordinator:8080",
                "--hostname=" + node,
                "--auth-key=file:/tmp/fixture-key",
                "--timeout=20s",
            )
            self.command(node, "sh", "-c", "unlink /tmp/fixture-key")
        self.overlay = self.command("hub", "tailscale", "ip", "-4")
        other = self.command("laptop", "tailscale", "ip", "-4")
        self.check(
            "two different overlay devices",
            self.overlay != other
            and self.overlay.startswith("100.")
            and other.startswith("100."),
        )
        self.start(
            "tls",
            "--tmpfs",
            "/data",
            "--tmpfs",
            "/config",
            "-v",
            str(self.folder / "Caddyfile") + ":/etc/caddy/Caddyfile:ro",
            IMAGES["caddy"],
            join=True,
        )
        pem = retry(
            lambda: self.command(
                "tls", "cat", "/data/caddy/pki/authorities/local/root.crt"
            )
        )
        (self.folder / "ca.crt").write_text(pem + "\n")
        (self.folder / "ca.crt").chmod(0o644)
        self.command(
            "hub",
            "tailscale",
            "serve",
            "--bg",
            "--yes",
            "--tcp=443",
            "tcp://127.0.0.1:8443",
        )
        self.check(
            "private Serve path verifies TLS",
            retry(lambda: self.path("/network-test")[1] == "private-only", 25),
        )

    def check_outside(self):
        for port in [443, 8443, 8080, 4312]:
            reply = docker(
                "run",
                "--rm",
                "--network",
                self.network,
                IMAGES["curl"],
                "--connect-timeout",
                "2",
                "--max-time",
                "3",
                "-s",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                f"http://hub:{port}/",
                bad=True,
            )
            self.check(
                "unenrolled device cannot reach port " + str(port), reply == "000"
            )

    def cleanup(self):
        for name in sorted(self.names, key=lambda n: n.endswith("-hub")):
            docker("container", "rm", "--force", "--volumes", name)
        for volume in self.volumes:
            docker("volume", "rm", volume)
        docker("network", "rm", self.network)
        for query in [("ps", "-aq"), ("network", "ls", "-q"), ("volume", "ls", "-q")]:
            assert not docker(*query, "--filter", "name=" + self.prefix), (
                "test objects remain"
            )


@contextlib.contextmanager
def private_network():
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="private-link-") as tmp:
        lab = Lab(tmp)
        try:
            lab.setup()
            yield lab
        finally:
            lab.cleanup()


if __name__ == "__main__":
    with private_network() as lab:
        lab.check_outside()
        print("PASS private network")
