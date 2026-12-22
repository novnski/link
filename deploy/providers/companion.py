"""Serve one operator-installed, offline Linux MCP image on a private Unix socket.

The operator starts this outside Link. Requests can select no path, image,
command, runtime flag, environment or destination. Abort on any mismatch.
"""

import argparse
import asyncio
import contextlib
import hashlib
import json
import os
import re
import secrets
import shutil
import signal
import stat
import tempfile
from pathlib import Path

MAX_FILE = 1024 * 1024
MAX_LINE = 4 * 1024 * 1024


def private(path):
    meta = path.lstat()
    if meta.st_uid != os.geteuid() or meta.st_mode & 0o077 or path.is_symlink():
        raise ValueError("Use a private owner-only file and directory")


def read_scope(manifest, profile):
    private(manifest)
    cfg = json.loads(manifest.read_text())
    if cfg["transport"] != "stdio" or set(cfg) - {"label", "transport", "processScope"}:
        raise ValueError("Expected an isolated stdio manifest")
    scope = cfg["processScope"]
    if (
        len(scope) != 9
        or scope["mode"] != "container"
        or scope["scan"] != "passed"
        or scope["destinations"] != []
        or not re.fullmatch("sha256:[0-9a-f]{64}", scope["image"])
        or not re.fullmatch("[0-9a-f]{64}", scope["readSha256"])
    ):
        raise ValueError("Require a pinned offline image and reviewed input")
    for key in ("package", "source", "version"):
        if not re.fullmatch(r"[a-zA-Z0-9._/-]{1,128}", scope[key]):
            raise ValueError("Invalid provider metadata")
    source = Path(scope["readFile"])
    if (
        not source.is_absolute()
        or source.resolve(strict=True) != source
        or source.is_relative_to(profile)
        or not source.is_file()
    ):
        raise ValueError("Use a separate regular input file")
    return scope


def copy_approved(scope, target):
    # Copy one checked snapshot only. The provider cannot see its parent directory.
    source = Path(scope["readFile"])
    if source.resolve(strict=True) != source:
        return False
    with os.fdopen(
        os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb"
    ) as f:
        if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
            return False
        data = f.read(MAX_FILE + 1)
    if len(data) > MAX_FILE or hashlib.sha256(data).hexdigest() != scope["readSha256"]:
        return False
    target.write_bytes(data)
    target.chmod(0o444)
    return True


async def execute(*args, timeout=10):
    p = await asyncio.create_subprocess_exec(
        runtime,
        *args,
        stdin=asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.DEVNULL,
    )
    try:
        result, _ = await asyncio.wait_for(p.communicate(), timeout)
        if p.returncode:
            raise RuntimeError("Docker operation refused")
        return result
    finally:
        if p.returncode is None:
            p.kill()
            await p.wait()


async def pipe(reader, writer):
    while True:
        line = await reader.readline()
        if not line or len(line) > MAX_LINE or not line.endswith(b"\n"):
            return
        writer.write(line)
        await writer.drain()


async def serve_provider(reader, writer, scope, folder):
    try:
        async with asyncio.timeout(4):
            proposed = await reader.readline()
        if len(proposed) > 8192 or json.loads(proposed) != scope:
            writer.write(b"!")
            return
        approved = folder / "approved.txt"
        if not copy_approved(scope, approved):
            writer.write(b"?")
            return
        # Create first and use its returned ID for all further operations.
        # No auto-pull, device, socket, writable bind or secret forwarding.
        image = scope["image"]
        details = json.loads(await execute("image", "inspect", image))[0]
        if (
            details["Os"] != "linux"
            or details["Id"] != image
            or details["Config"].get("Volumes")
        ):
            raise RuntimeError("Unsupported image")
        cid = (
            (
                await execute(
                    "create",
                    "--rm",
                    "--pull=never",
                    "--init",
                    "--interactive",
                    "--name",
                    "mlink-isolated-" + secrets.token_hex(12),
                    "--label",
                    "link.provider=" + scope["package"],
                    "--cap-drop=ALL",
                    "--network=none",
                    "--read-only",
                    "--user=65532:65532",
                    "--security-opt=no-new-privileges",
                    "--pids-limit=24",
                    "--cpus=0.5",
                    "--memory=96m",
                    "--memory-swap=96m",
                    "--log-driver=none",
                    "--mount",
                    f"type=bind,src={approved},dst=/input/approved.txt,readonly",
                    image,
                )
            )
            .decode()
            .strip()
        )
        if not re.fullmatch("[0-9a-f]{64}", cid):
            raise RuntimeError("Invalid container identity")
        proc = None
        relays = []
        try:
            proc = await asyncio.create_subprocess_exec(
                runtime,
                "start",
                "--attach",
                "--interactive",
                cid,
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.DEVNULL,
                limit=MAX_LINE,
            )
            writer.write(b"+")
            await writer.drain()
            relays = [
                asyncio.create_task(pipe(reader, proc.stdin)),
                asyncio.create_task(pipe(proc.stdout, writer)),
            ]
            await asyncio.wait(relays, return_when=asyncio.FIRST_COMPLETED, timeout=300)
        finally:
            for relay in relays:
                relay.cancel()
            await asyncio.gather(*relays, return_exceptions=True)
            writer.close()
            # Removing the namespace terminates the full tree even if the
            # provider keeps the pipe open through a grandchild.
            try:
                with contextlib.suppress(RuntimeError, TimeoutError, OSError):
                    await execute("rm", "-f", cid)
            finally:
                if proc is not None:
                    try:
                        await asyncio.wait_for(proc.wait(), 2)
                    finally:
                        if proc.returncode is None:
                            with contextlib.suppress(ProcessLookupError):
                                proc.kill()
                            await proc.wait()
    except (
        ValueError,
        KeyError,
        TypeError,
        RuntimeError,
        OSError,
        TimeoutError,
        IndexError,
    ):
        if not writer.is_closing():
            writer.write(b"-")
    finally:
        writer.close()


async def main(args):
    socket_dir = args.socket.parent.resolve(strict=True)
    profile = args.profile.resolve(strict=True)
    if (
        not args.socket.is_absolute()
        or socket_dir != args.socket.parent
        or socket_dir.is_relative_to(profile)
        or any(c in str(socket_dir) for c in ',"\r\n')
    ):
        raise ValueError("Use a dedicated private socket directory")
    private(socket_dir)
    scope = read_scope(args.manifest, profile)
    stopping = asyncio.Event()
    active = set()
    for sig in [signal.SIGINT, signal.SIGTERM]:
        asyncio.get_running_loop().add_signal_handler(sig, stopping.set)

    async def launch(reader, writer):
        if stopping.is_set() or len(active) >= 4:
            writer.close()
            return
        active.add(writer)
        try:
            with tempfile.TemporaryDirectory(dir=socket_dir) as td:
                await serve_provider(reader, writer, scope, Path(td))
        finally:
            active.discard(writer)

    if args.socket.exists() or args.socket.is_symlink():
        raise ValueError("Socket already exists")
    async with await asyncio.start_unix_server(
        launch, path=args.socket, limit=MAX_LINE
    ) as server:
        args.socket.chmod(0o600)
        try:
            await stopping.wait()
        finally:
            server.close()
            for writer in active:
                writer.close()
            while active:
                await asyncio.sleep(0.05)
            args.socket.unlink(missing_ok=True)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("manifest", "socket", "profile"):
        parser.add_argument("--" + name, type=Path, required=True)
    runtime = shutil.which("docker")
    if (
        not runtime
        or os.name != "posix"
        or not os.getenv("DOCKER_HOST", "unix://").startswith("unix://")
    ):
        parser.error("Use a local Linux Docker engine with Unix sockets")
    try:
        asyncio.run(main(parser.parse_args()))
    except (KeyError, OSError, TypeError, ValueError, RuntimeError):
        parser.error(
            "Check the private manifest, profile, approved file, socket and Docker runtime"
        )
