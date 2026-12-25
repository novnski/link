"""Read the real app's Kitty protocol frames in a private PTY.

Reject data from URLs, an altered PNG, missing fallback text, unbounded chunks,
unrelated image deletion, or persistence of graphics after the user disables them.
"""

import base64
import fcntl
import hashlib
import json
import os
import pty
import re
import runpy
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import zlib
from pathlib import Path

from shared_fixture import Hub


def check_transparent_icons(directory):
    """Run the bundle optimizer on keyed RGB and grayscale icons with known pixels."""
    script = Path(__file__).resolve().parents[1] / "scripts/optimize-art.py"
    decode = runpy.run_path(str(script))["decode_png_rgba"]

    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data))
        )

    for mode, key, opaque in [
        (0, b"\x08", b"\x09"),
        (2, b"\x08\x07\x06", b"\x09\x07\x06"),
    ]:
        row = b"\0" + (key + opaque) * 8
        png = (
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", 16, 16, 8, mode, 0, 0, 0))
            + chunk(b"tRNS", b"".join(struct.pack(">H", value) for value in key))
            + chunk(b"IDAT", zlib.compress(row * 16, level=0))
            + chunk(b"IEND", b"")
        )
        icon = directory / "test.icns"
        icon.write_bytes(
            struct.pack(">4sI4sI", b"icns", len(png) + 16, b"icp4", len(png) + 8) + png
        )
        subprocess.run([sys.executable, script, "--icns", icon], check=True)
        _, _, _, pixels = decode(icon.read_bytes()[16:])
        expected = key.ljust(3, key[:1]) + b"\0" + opaque.ljust(3, opaque[:1]) + b"\xff"
        assert pixels == expected * 128, f"PNG color type {mode} lost transparency"


os.umask(0o077)
exe = Path(sys.argv[1]).resolve()
receipt = Path(sys.argv[2]).resolve()
marks = json.loads(
    (Path(__file__).resolve().parents[1] / "src/library/art/terminal.json").read_text()
)
with (
    tempfile.TemporaryDirectory(prefix="link-tty-") as home,
    Hub(home, exe, public=False) as h,
    h.running(LINK_ALLOW_PRIVATE_HOSTS="127.0.0.1"),
):
    # Configuring a server by file saves metadata only. The test never
    # connects to the service or downloads any asset.
    address = "tools.sample.user.default"
    assert h.admin(
        "/api/gateway/manage",
        {
            "action": "add",
            "slug": "sample",
            "config": {
                "transport": "http",
                "label": "Reference",
                "endpoint": f"http://127.0.0.1:{h.port}/sample",
            },
        },
    )["ok"]
    assert h.admin(
        "/v1/library", {"action": "icon", "address": address, "icon": "github"}
    )["saved"]
    data = Path(home) / "terminal"
    data.mkdir()
    data.joinpath("service.json").write_bytes((h.data / "service.json").read_bytes())
    data.joinpath("gateway.token").write_text(h.owner)

    def drive(term):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 120, 0, 0))
        env = {
            "HOME": home,
            "TERM": term,
            "LANG": "en_US.UTF-8",
            "PATH": os.environ["PATH"],
            "LINK_DATA_DIR": str(data),
            "LINK_KEY_STORAGE": "file",
        }

        def receive(until):
            b = bytearray()
            end = time.monotonic() + 5
            while (until not in b) and time.monotonic() < end:
                if select.select([master], [], [], 0.25)[0]:
                    b += os.read(master, 65536)
            assert until in b
            return b

        try:
            with subprocess.Popen(
                [exe, "--remote", "local", "tui"],
                env=env,
                cwd=home,
                stdin=slave,
                stdout=slave,
                stderr=subprocess.DEVNULL,
            ) as proc:
                try:
                    if term == "xterm-kitty":
                        raw = receive(b"\x1b\\")
                        assert b"Reference" in raw
                        assert b"Add a connection" not in raw, (
                            "Startup must focus the first real service"
                        )
                        while not re.search(rb"m=0;[^\\]*?\x1b\\", raw):
                            raw += receive(b"\x1b\\")
                        transfers = re.findall(
                            rb"\x1b_G([^;]+);([a-zA-Z0-9+/=]+)\x1b\\", raw
                        )
                        assert transfers and all(len(x) <= 4096 for _, x in transfers)
                        image = base64.b64decode(
                            b"".join(x for _, x in transfers), validate=True
                        )
                        assert image == base64.b64decode(marks["github"])
                        ident = re.search(rb",i=(\d+),", transfers[0][0])[1]
                        os.write(master, b"i")
                        off = receive(b"d=I,i=" + ident)
                        assert b"d=A" not in off and b"a=T," not in off
                        h.evidence["pngDigest"] = hashlib.sha256(image).hexdigest()
                        os.write(master, b"\r")
                        detail = receive(b"AVAILABLE TOOLS")
                        assert b"Reference" in detail
                    else:
                        raw = receive(b"Reference")
                        assert b"\x1b_G" not in raw
                    os.write(master, b"q")
                    until = time.monotonic() + 6
                    while proc.poll() is None and time.monotonic() < until:
                        if select.select([master], [], [], 0.05)[0]:
                            os.read(master, 65536)
                    assert proc.wait(1) == 0
                finally:
                    if proc.poll() is None:
                        proc.terminate()
        finally:
            os.close(master)
            os.close(slave)

    index = json.loads(
        (Path(__file__).resolve().parents[1] / "src/library/art/index.json").read_text()
    )
    assert set(index["names"]) == set(marks)
    for encoded in marks.values():
        content = base64.b64decode(encoded, validate=True)
        assert content.startswith(b"\x89PNG\r\n\x1a\n") and struct.unpack(
            ">II", content[16:24]
        ) == (48, 48)
    h.check("every service mark has a bounded high-density terminal tile", True)
    drive("xterm-256color")
    h.check("plain terminal has a text label and no graphics packets", True)
    drive("xterm-kitty")
    h.check("bundled PNG crossed PTY and toggling off removed only Link graphics", True)
    h.check("first Enter after launch opens the existing service", True)
    check_transparent_icons(Path(home))
    h.check("optimized grayscale and RGB icons preserve transparent color keys", True)
    h.save(receipt)
