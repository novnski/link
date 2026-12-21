"""Optional #88 client checks. Only isolated protocol fixtures and local endpoints."""

import contextlib
import json
import queue
import secrets
import shutil
import socket
import subprocess
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


@contextlib.contextmanager
def process(command, env, cwd):
    with subprocess.Popen(
        command,
        cwd=cwd,
        env=env,
        text=True,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    ) as p:
        incoming = queue.Queue()

        def collect():
            for line in p.stdout:
                with contextlib.suppress(ValueError):
                    incoming.put(json.loads(line))

        worker = threading.Thread(target=collect, daemon=True)
        worker.start()

        def rpc(n, method, params=None, allow_error=False):
            packet = {"jsonrpc": "2.0", "method": method}
            if n is not None:
                packet["id"] = n
            if params is not None:
                packet["params"] = params
            p.stdin.write(json.dumps(packet) + "\n")
            p.stdin.flush()
            if n is None:
                return
            end = time.monotonic() + 18
            while time.monotonic() < end:
                reply = incoming.get(timeout=18)
                if reply.get("id") == n and not reply.get("method"):
                    if "error" in reply:
                        if allow_error:
                            return {"refused": reply["error"]["code"]}
                        raise AssertionError(
                            (
                                method,
                                reply["error"]["code"],
                                reply["error"].get("message", "")[:120],
                            )
                        )
                    return reply.get("result")
            raise AssertionError(method)

        try:
            yield rpc
        finally:
            p.stdin.close()
            try:
                p.wait(3)
            except subprocess.TimeoutExpired:
                p.terminate()
                try:
                    p.wait(4)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()
            worker.join(2)


def verify(isolated, project, home, revision, traffic):
    env = {
        **isolated,
        "NO_PROXY": "127.0.0.1,localhost",
        "HTTP_PROXY": "http://127.0.0.1:9",
        "HTTPS_PROXY": "http://127.0.0.1:9",
        "OPENCODE_DISABLE_MODELS_FETCH": "true",
        "OPENCODE_DISABLE_AUTOUPDATE": "true",
        "GEMINI_API_KEY": "synthetic",
        "GOOGLE_GEMINI_BASE_URL": "http://127.0.0.1:9",
    }
    report = {}

    def run(*cmd):
        proc = subprocess.run(
            cmd,
            env=env,
            cwd=project,
            timeout=32,
            text=True,
            capture_output=True,
            check=False,
        )
        assert proc.returncode == 0, (
            Path(cmd[0]).name,
            proc.returncode,
            (proc.stdout + proc.stderr)[:460] if cmd[0] == "opencode" else "",
        )
        return proc.stdout + (
            proc.stderr if cmd[0] == "gemini" and "--version" not in cmd else ""
        )

    if shutil.which("codex"):
        counts = traffic.copy()
        with process(["codex", "app-server"], env, project) as send:
            hello = send(
                1,
                "initialize",
                {
                    "clientInfo": {"name": "link-fixture", "version": "1.0.0"},
                    "capabilities": {"experimentalApi": True},
                },
            )
            assert hello
            send(None, "initialized")
            result = send(
                2, "mcpServerStatus/list", {"serverName": "link", "detail": "full"}
            )
            assert "skills" in str(result), (
                "codex status",
                list(result),
                dict(traffic - counts),
            )
            body = send(
                3,
                "mcpServer/resource/read",
                {"server": "link", "uri": "skill://standalone/runbook/SKILL.md"},
            )
            assert "Client receipt work" in str(body)
            visible = send(
                4, "skills/list", {"cwds": [str(project)], "forceReload": True}
            )
            assert "runbook" in str(visible) and "Link client fixture work" in str(
                visible
            )
        assert traffic["resources/read"] > counts["resources/read"]
        report["codex"] = {
            "version": run("codex", "--version").strip(),
            "mcp": True,
            "skillRead": True,
            "diskDiscovery": True,
        }
        print("PASS Codex app server discovery and actual resource read", flush=True)
    if shutil.which("agy"):
        counts = traffic.copy()
        assert "link" in run("agy", "mcp", "list")
        with process(
            [
                "agy",
                "acp",
                "--stdio",
                "--disable-telemetry",
                "--cloud_code_endpoint",
                "http://127.0.0.1:9",
                "--include-default-customizations=false",
            ],
            env,
            project,
        ) as send:
            reply = send(
                1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}}
            )
            assert reply["protocolVersion"] == 1
            session = send(
                2,
                "session/new",
                {"cwd": str(project), "mcpServers": []},
                allow_error=True,
            )
            for _ in range(90):
                if traffic["tools/list"] > counts["tools/list"]:
                    break
                time.sleep(0.1)
            assert traffic["tools/list"] > counts["tools/list"], (
                "Antigravity discovery",
                dict(traffic - counts),
            )
        report["antigravityCLI"] = {
            "version": run("agy", "--version").strip(),
            "mcp": True,
            "toolsList": True,
            "sessionAuthorized": "refused" not in session,
        }
        print("PASS Antigravity ACP handshake and tools/list", flush=True)
    if shutil.which("gemini"):
        counts = traffic.copy()
        output = run("gemini", "mcp", "list")
        assert "link" in output, (output[:130], dict(traffic - counts))
        assert (
            traffic["initialize"] > counts["initialize"]
            or traffic["server/discover"] > counts["server/discover"]
        )
        skills = run("gemini", "skills", "list", "--all")
        assert "Link client fixture work" in skills and "runbook" in skills
        report["geminiCLI"] = {
            "version": run("gemini", "--version").strip(),
            "mcp": True,
            "diskDiscovery": True,
        }
        print("PASS Gemini CLI handshake and skill discovery", flush=True)
    executable, oc_version = opencode(env, project, 2)
    if executable:
        counts = traffic.copy()
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        local = {**env, "OPENCODE_PASSWORD": secrets.token_hex(32)}
        with subprocess.Popen(
            [executable, "serve", "--hostname", "127.0.0.1", "--port", str(port)],
            env=local,
            cwd=project,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ) as server:
            try:
                for _ in range(60):
                    if server.poll() is not None:
                        raise AssertionError(("OpenCode startup", server.returncode))
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                            break
                    except OSError:
                        time.sleep(0.12)
                for _ in range(18):
                    result = subprocess.run(
                        [
                            executable,
                            "mcp",
                            "list",
                            "--server",
                            f"http://127.0.0.1:{port}",
                        ],
                        env=local,
                        cwd=project,
                        capture_output=True,
                        text=True,
                        timeout=5,
                        check=False,
                    )
                    if (
                        result.returncode == 0
                        and "link" in result.stdout.lower()
                        and "connected" in result.stdout
                        and traffic["tools/list"] > counts["tools/list"]
                    ):
                        break
                    time.sleep(0.16)
                else:
                    safe = (
                        (result.stdout + result.stderr)
                        .replace(local["OPENCODE_PASSWORD"], "[redacted]")
                        .replace(str(home), "~")[:180]
                    )
                    raise AssertionError(
                        (
                            "OpenCode session",
                            server.poll(),
                            result.returncode,
                            safe,
                            dict(traffic - counts),
                        )
                    )
            finally:
                server.terminate()
                try:
                    server.wait(6)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()
        report["opencode"] = {
            "version": oc_version,
            "mcp": True,
        }
        print("PASS OpenCode private server handshake", flush=True)
    sdk = ROOT / "target/shared/client-study/agysdk/bin/python"
    if sdk.is_file():
        counts = traffic.copy()
        proc = subprocess.run(
            [sdk, Path(__file__).with_name("antigravity_sdk_probe.py").resolve()],
            cwd=project,
            env=env,
            text=True,
            capture_output=True,
            check=False,
            timeout=42,
        )
        assert proc.returncode == 0, (
            "Antigravity SDK",
            proc.returncode,
            proc.stderr[-390:],
            proc.stdout[-180:],
        )
        value = json.loads(proc.stdout.splitlines()[-1])
        assert (
            value["skillRead"]
            and value["revision"] == revision
            and traffic["skill-call"] > counts["skill-call"]
        ), (value["skillRead"], value["revision"] == revision, dict(traffic - counts))
        report["antigravitySDK"] = value
        print("PASS Antigravity SDK tool read and revision", flush=True)
    assert len(report) >= 2, "Install at least two independent clients to run --real"
    return report


def verify_http(env, project):
    env = {
        **env,
        "NO_PROXY": "127.0.0.1,localhost",
        "HTTP_PROXY": "http://127.0.0.1:9",
        "HTTPS_PROXY": "http://127.0.0.1:9",
    }
    with process(["codex", "app-server"], env, project) as send:
        send(
            1,
            "initialize",
            {
                "clientInfo": {"name": "link-fixture", "version": "1.0.0"},
                "capabilities": {"experimentalApi": True},
            },
        )
        send(None, "initialized")
        listing = send(
            2, "mcpServerStatus/list", {"detail": "full", "serverName": "link"}
        )
        assert "runbook" in str(listing)
        value = send(
            3,
            "mcpServer/resource/read",
            {"server": "link", "uri": "skill://standalone/runbook/SKILL.md"},
        )
        assert "Client receipt work" in str(value)
    print("PASS Codex native HTTP profile and resource read", flush=True)
    return {"loopback": True, "profile": True, "skillRead": True}


def opencode(env, project, major):
    for folder in dict.fromkeys(env["PATH"].split(":")):
        path = Path(folder) / "opencode"
        if not path.is_absolute() or not path.is_file():
            continue
        p = subprocess.run(
            [path, "--version"],
            cwd=project,
            env=env,
            text=True,
            capture_output=True,
            timeout=6,
            check=False,
        )
        version = p.stdout.strip()
        if p.returncode == 0 and version.removeprefix("opencode v").startswith(
            str(major) + "."
        ):
            return str(path), version
    return None, "unavailable"


def verify_classic(isolated, project, traffic):
    env = {
        **isolated,
        "NO_PROXY": "127.0.0.1,localhost",
        "HTTP_PROXY": "http://127.0.0.1:9",
        "HTTPS_PROXY": "http://127.0.0.1:9",
        "OPENCODE_DISABLE_MODELS_FETCH": "true",
        "OPENCODE_DISABLE_AUTOUPDATE": "true",
    }
    for k in ["XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"]:
        env[k] += "-classic"
    executable, version = opencode(env, project, 1)
    if not executable:
        return {"status": "unsupported"}
    before = traffic.copy()
    p = subprocess.run(
        [executable, "mcp", "list"],
        env=env,
        cwd=project,
        text=True,
        capture_output=True,
        check=False,
        timeout=30,
    )
    assert (
        p.returncode == 0
        and "link" in (p.stdout + p.stderr).lower()
        and traffic["initialize"] > before["initialize"]
    ), (
        "classic OpenCode",
        p.returncode,
        dict(traffic - before),
        (p.stdout + p.stderr).replace(env["HOME"], "~")[-275:],
    )
    print("PASS OpenCode classic handshake", flush=True)
    return {"version": version, "mcp": True}
