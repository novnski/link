"""Check npm launcher exit and signal handling without installing the package (Unix)."""

import os
import shutil
import signal
import subprocess
import tempfile
from pathlib import Path

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    wrapper = root / "mlink.cjs"
    shutil.copyfile(Path(__file__).resolve().parents[1] / "scripts/mlink.cjs", wrapper)
    platform = subprocess.check_output(
        ["node", "-p", "process.platform + '-' + process.arch"], text=True
    ).strip()
    exe = root / "native" / platform / "mlink"
    exe.parent.mkdir(parents=True)
    missing = subprocess.run(
        ["node", wrapper], capture_output=True, check=False, timeout=5
    )
    assert missing.returncode == 1 and b"Cannot run mlink" in missing.stderr
    exe.write_text("#!/bin/sh\nexit 17\n")
    exe.chmod(0o700)
    assert subprocess.run(["node", wrapper], check=False, timeout=5).returncode == 17
    for sig in (signal.SIGHUP, signal.SIGTERM):
        exe.write_text("#!/bin/sh\necho $$\nread -r line\n")
        with subprocess.Popen(
            ["node", wrapper], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        ) as launcher:
            pid = int(launcher.stdout.readline())
            try:
                launcher.send_signal(sig)
                assert launcher.wait(timeout=5) == -sig
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    pass
                else:
                    raise AssertionError("wrapper left the native command running")
            finally:
                launcher.stdin.close()
    print("PASS npm launcher: missing binary, exit status, SIGHUP and SIGTERM")
