"""Install the actual release assets under a disposable home, without registry writes."""

import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import tomllib

parser = argparse.ArgumentParser()
parser.add_argument(
    "--brew", action="store_true", help="Use a disposable Homebrew prefix"
)
parser.add_argument("--assets", type=Path, default=Path("target/release-assets"))
parser.add_argument("--output", type=Path, default=Path("target/install-e2e.json"))
args = parser.parse_args()
assets = args.assets.resolve()
version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
tarball = assets / f"novnski-link-{version}.tgz"
checks = []


def check(label, condition):
    if not condition:
        raise AssertionError(label)
    checks.append(label)
    print("PASS", label, flush=True)


def run(*command, **extra):
    return subprocess.check_output(
        command, cwd=home, env={**env, **extra}, text=True, timeout=150
    ).strip()


def verify(folder, channel):
    windows = sys.platform == "win32"
    program = folder / ("mlink.cmd" if windows else "mlink")
    check(channel + " command", run(program, "--version") == "mlink " + version)
    check(
        channel + " leaves link alone",
        not any(
            (folder / name).is_file()
            for name in ["link", "link.cmd", "link.exe", "link.ps1"]
        ),
    )
    data = json.loads(run(program, "--standalone", "execute", "--code", "return 42"))
    check(channel + " native gateway", data["execution"]["value"] == 42)


def brew_install():
    # A copied brew executable infers its prefix from its own path. Never run
    # install against the machine's real prefix or change its tap registry.
    repo = Path(run("brew", "--repository"))
    prefix = home / "brew"
    brew = prefix / "bin/brew"
    brew.parent.mkdir(parents=True)
    shutil.copy2(repo / "bin/brew", brew)
    shutil.copytree(
        repo / "Library/Homebrew", prefix / "Library/Homebrew", symlinks=True
    )
    env.update(
        HOMEBREW_NO_AUTO_UPDATE="1",
        HOMEBREW_NO_ANALYTICS="1",
        HOMEBREW_NO_INSTALL_CLEANUP="1",
        HOMEBREW_NO_ENV_HINTS="1",
        HOMEBREW_CACHE=str(home / "cache"),
        HOMEBREW_LOGS=str(home / "logs"),
    )
    check("isolated Homebrew", Path(run(brew, "--prefix")).resolve() == prefix)
    path = prefix / "Library/Taps/novnski/homebrew-tap/Formula/link.rb"
    path.parent.mkdir(parents=True)
    url = f"https://github.com/novnski/link/releases/download/v{version}"
    path.write_text((assets / "link.rb").read_text().replace(url, assets.as_uri()))
    run(brew, "install", "novnski/tap/link")
    verify(prefix / "bin", "Homebrew")


for line in (assets / "SHA256SUMS").read_text().splitlines():
    expected, name = line.split()
    with (assets / name).open("rb") as stream:
        check(
            "SHA256 " + name,
            hashlib.file_digest(stream, "sha256").hexdigest() == expected,
        )
with tempfile.TemporaryDirectory(prefix="mlink-install-", dir="target") as directory:
    home = Path(directory).resolve()
    env = {
        key: os.environ[key]
        for key in ("PATH", "SystemRoot", "ComSpec", "PATHEXT", "TMP", "TEMP")
        if key in os.environ
    }
    env.update(
        HOME=str(home),
        USERPROFILE=str(home),
        LINK_KEY_STORAGE="file",
        LINK_DATA_DIR=str(home / "profile"),
        npm_config_cache=str(home / "npm-cache"),
        npm_config_offline="true",
        npm_config_audit="false",
        npm_config_fund="false",
    )
    npm = shutil.which("npm.cmd" if os.name == "nt" else "npm")
    npx = shutil.which("npx.cmd" if os.name == "nt" else "npx")
    prefix = home / "npm"
    run(npm, "install", "--ignore-scripts", "--global", "--prefix", prefix, tarball)
    verify(prefix if os.name == "nt" else prefix / "bin", "npm")
    check(
        "npx",
        run(npx, "--yes", f"--package={tarball.as_uri()}", "--", "mlink", "--version")
        == "mlink " + version,
    )
    if os.name != "nt":
        dest = home / "shell"
        run(
            "sh",
            assets / "link-installer.sh",
            LINK_DOWNLOAD_URL=assets.as_uri(),
            LINK_UNMANAGED_INSTALL=str(dest),
        )
        verify(dest, "shell")
        # Exercise a minimal macOS PATH where shasum is the only SHA-256 tool.
        damaged = home / "damaged"
        damaged.mkdir()
        for archive in assets.glob("*.tar.gz"):
            copy = shutil.copy(archive, damaged)
            with open(copy, "ab") as output:
                output.write(b"modified")
        rejected = home / "rejected"
        result = subprocess.run(
            ["sh", assets / "link-installer.sh"],
            cwd=home,
            timeout=45,
            capture_output=True,
            check=False,
            text=True,
            env={
                **env,
                "PATH": "/usr/bin:/bin",
                "LINK_DOWNLOAD_URL": damaged.as_uri(),
                "LINK_UNMANAGED_INSTALL": str(rejected),
            },
        )
        check(
            "shell rejects modified archive",
            result.returncode != 0
            and "checksum mismatch" in result.stderr + result.stdout
            and not (rejected / "mlink").exists(),
        )
    if args.brew:
        brew_install()

args.output.write_text(
    json.dumps(
        {
            "version": version,
            "platform": sys.platform,
            "arch": platform.machine(),
            "passed": checks,
        },
        indent=2,
    )
    + "\n"
)
