"""Disposable CLI, real gateway processes, and a loopback TLS reverse proxy.

Only synthetic secrets enter this fixture. Never log request URLs or payloads.
"""

import contextlib
import http.client
import http.server
import json
import os
import secrets
import socket
import ssl
import subprocess
import threading
import time
from pathlib import Path


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def forward(self):
        hub = self.server.hub
        headers = {
            k: v
            for k, v in self.headers.items()
            if not k.lower().startswith("x-forwarded-")
            and k.lower() not in ("connection", "forwarded", "transfer-encoding")
        }
        headers["X-Forwarded-Proto"] = "https"
        headers["X-Forwarded-Host"] = self.headers["Host"]
        payload = self.rfile.read(int(self.headers.get("content-length", 0)))
        if hasattr(self, "observe") and self.observe(payload) is False:
            return
        client = http.client.HTTPConnection("127.0.0.1", hub.port, timeout=26)
        try:
            client.request(self.command, self.path, payload, headers)
            response = client.getresponse()
            self.send_response(response.status)
            for k, v in response.getheaders():
                if k.lower() not in ("connection", "transfer-encoding"):
                    self.send_header(k, v)
            self.end_headers()
            if (response.getheader("Content-Type") or "").startswith(
                "text/event-stream"
            ):
                while line := response.readline():
                    self.wfile.write(line)
                    self.wfile.flush()
            else:
                self.wfile.write(response.read())
        except ConnectionRefusedError:
            self.send_error(502, "Gateway offline")
        except (BrokenPipeError, ConnectionResetError, ssl.SSLEOFError):
            # A terminal may close its TLS socket while a long poll drains.
            self.close_connection = True
        finally:
            client.close()

    do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = forward


class Hub:
    def __init__(self, root, binary, *, public=True):
        self.root = Path(root)
        self.binary = Path(binary).resolve()
        self.data = self.root / "data"
        self.port = free_port()
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
        self.server.hub = self
        self.public_port = self.server.server_port
        self.origin = f"https://127.0.0.1:{self.public_port}"
        self.owner = secrets.token_hex(32)
        self.canaries = [self.owner]
        self.evidence = {}
        self.env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("LINK_", "EXECUTOR_"))
        }
        self.env.update(
            HOME=str(self.root),
            LINK_DATA_DIR=str(self.data),
            LINK_PORT=str(self.port),
            LINK_KEY_STORAGE="file",
            LINK_PUBLIC_URL=self.origin,
            LINK_TRUSTED_PROXIES="127.0.0.1",
            LINK_GATEWAY_TOKEN=self.owner,
        )
        if not public:
            self.env.pop("LINK_PUBLIC_URL")
            self.env.pop("LINK_TRUSTED_PROXIES")
        cert, key = self.root / "tls.pem", self.root / "server.key"
        config = self.root / "openssl.cnf"
        config.write_text(
            "[req]\ndistinguished_name=dn\nx509_extensions=ext\n[dn]\n[ext]\nsubjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,digitalSignature,keyEncipherment,keyCertSign\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n"
        )
        subprocess.run(
            [
                "openssl",
                "req",
                "-new",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-x509",
                "-config",
                str(config),
                "-days",
                "1",
                "-subj",
                "/CN=127.0.0.1",
                "-keyout",
                str(key),
                "-out",
                str(cert),
            ],
            check=True,
            capture_output=True,
            timeout=20,
        )
        server_key = self.root / "leaf.key"
        csr = self.root / "leaf.csr"
        leaf = self.root / "leaf.pem"
        ext = self.root / "leaf.cfg"
        ext.write_text(
            "basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n"
        )
        subprocess.run(
            [
                "openssl",
                "req",
                "-new",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-subj",
                "/CN=link.test",
                "-out",
                csr,
                "-keyout",
                server_key,
            ],
            check=True,
            capture_output=True,
            timeout=20,
        )
        subprocess.run(
            [
                "openssl",
                "x509",
                "-req",
                "-in",
                csr,
                "-CA",
                cert,
                "-CAkey",
                key,
                "-set_serial",
                "43",
                "-out",
                leaf,
                "-days",
                "1",
                "-extfile",
                ext,
            ],
            check=True,
            capture_output=True,
            timeout=20,
        )
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(leaf, server_key)
        self.tls = ssl.create_default_context(cafile=str(cert))
        self.server.socket = ctx.wrap_socket(self.server.socket, server_side=True)

    def check(self, name, valid):
        if not valid:
            raise AssertionError(name)
        self.evidence[name] = True

    def clean(self, text):
        self.check("no canaries in output", all(v not in text for v in self.canaries))

    def __enter__(self):
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(3)

    def request(
        self,
        path,
        body=None,
        *,
        token=None,
        remote=False,
        headers=None,
        method=None,
        status=200,
        raw=False,
    ):
        hdr = {"Content-Type": "application/json"}
        if token is not None:
            hdr["Authorization"] = "Bearer " + token
        if headers:
            hdr.update(headers)
        data = (
            body
            if isinstance(body, bytes)
            else json.dumps(body).encode()
            if body is not None
            else None
        )
        c = (
            http.client.HTTPSConnection(
                "127.0.0.1", self.public_port, context=self.tls, timeout=15
            )
            if remote
            else http.client.HTTPConnection("127.0.0.1", self.port, timeout=15)
        )
        try:
            c.request(method or ("GET" if body is None else "POST"), path, data, hdr)
            r = c.getresponse()
            content = r.read()
            if r.status not in (status if isinstance(status, tuple) else (status,)):
                raise AssertionError(
                    f"HTTP expected {status}, received {r.status} on /{path.split('/')[1].split('?')[0]}"
                )
            if raw:
                return r.headers, content
            return json.loads(content) if content else None
        finally:
            c.close()

    def admin(self, path, body=None, **kwargs):
        return self.request(path, body, token=self.owner, **kwargs)

    def cli(self, *args, env=None, fail=False, stdin=None):
        p = subprocess.run(
            [self.binary, *args],
            env=env or self.env,
            cwd=self.root,
            capture_output=True,
            text=True,
            timeout=18,
            check=False,
            input=stdin,
        )
        self.clean(p.stderr)
        if bool(p.returncode) != fail:
            detail = p.stderr[:220] if args[0] in ("backup", "keys") else ""
            raise AssertionError(
                f"CLI {args[0]} unexpected exit {p.returncode} {detail}"
            )
        return p.stderr if fail else json.loads(p.stdout)

    @contextlib.contextmanager
    def running(self, **options):
        with subprocess.Popen(
            [self.binary, "serve"],
            env={**self.env, **options},
            cwd=self.root,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as proc:
            try:
                for _ in range(240):
                    if proc.poll() is not None:
                        _, detail = proc.communicate(timeout=3)
                        text = detail.decode(errors="replace")
                        self.clean(text)
                        raise AssertionError(
                            "Unexpected gateway startup failure: " + text[:250]
                        )
                    try:
                        if self.request("/health")["pid"] == proc.pid:
                            break
                    except OSError:
                        pass
                    time.sleep(0.025)
                else:
                    raise AssertionError("gateway not ready")
                yield proc
            finally:
                if proc.poll() is None:
                    proc.terminate()
                try:
                    out, err = proc.communicate(timeout=6)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise
                self.clean((out + err).decode(errors="replace"))

    def refuses_start(self, name, **options):
        with subprocess.Popen(
            [self.binary, "serve"],
            env={**self.env, **options},
            cwd=self.root,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as proc:
            try:
                out, err = proc.communicate(timeout=2)
            except subprocess.TimeoutExpired:
                proc.terminate()
                proc.wait(4)
                raise AssertionError("Unexpected startup: " + name) from None
            self.clean((out + err).decode(errors="replace"))
            self.check(name, proc.returncode != 0 and b"error:" in err)

    def save(self, path):
        Path(path).write_text(
            json.dumps(self.evidence, indent=2, sort_keys=True) + "\n"
        )
        print("PASS", len(self.evidence), "checks")

    def workspace(self, action, status=200, **args):
        return self.admin("/v1/workspace", {"action": action, **args}, status=status)

    def enroll(self, member, device, profile="worker", lifetime=86400):
        invite = self.workspace(
            "invite", member=member, profile=profile, lifetime=lifetime
        )
        self.canaries.append(invite["invite"])
        result = self.request(
            "/v1/pair", {"invite": invite["invite"], "device": device}, remote=True
        )
        self.canaries.append(result["token"])
        return result

    def rpc(self, token, method="tools/list", params=None, endpoint="/mcp", status=200):
        return self.request(
            endpoint,
            {"jsonrpc": "2.0", "id": 17, "method": method, "params": params or {}},
            remote=True,
            token=token,
            status=status,
        )
