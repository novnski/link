"""Build native archives with dist, then package exactly those binaries for npm."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

import tomllib

DIST = Path("target/distrib")
OUT = Path("target/release-assets")
CONFIG = tomllib.loads(Path("dist-workspace.toml").read_text())["dist"]
PROJECT = tomllib.loads(Path("Cargo.toml").read_text())["package"]
VERSION = PROJECT["version"]
PLATFORMS = {
    "aarch64-apple-darwin": "darwin-arm64",
    "x86_64-apple-darwin": "darwin-x64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "x86_64-unknown-linux-gnu": "linux-x64",
    "x86_64-pc-windows-msvc": "win32-x64",
}

# dist 0.34 skips SHA-256 verification when sha256sum is missing, even on
# systems with shasum. Preserve its interface and fail closed without either.
CHECKSUM_GUARD = """
if ! command -v sha256sum >/dev/null 2>&1; then
    if ! command -v shasum >/dev/null 2>&1; then
        echo "Link needs sha256sum or shasum to verify the download." >&2
        exit 1
    fi
    sha256sum() { shasum -a 256 "$@"; }
fi
"""


def host():
    info = subprocess.check_output(["rustc", "-vV"], text=True)
    return next(
        line.split()[1] for line in info.splitlines() if line.startswith("host: ")
    )


def build(kind, targets):
    tool = subprocess.check_output(["dist", "--version"], text=True).strip()
    if tool != "cargo-dist " + CONFIG["cargo-dist-version"]:
        raise SystemExit("Expected cargo-dist " + CONFIG["cargo-dist-version"])
    args = [
        "dist",
        "build",
        "--artifacts",
        kind,
        "--tag",
        "v" + VERSION,
        "--output-format=json",
    ]
    for target in targets:
        args.extend(["--target", target])
    env = os.environ.copy()
    if sys.platform == "darwin" and kind == "local":
        # rust-objcopy needs the active toolchain's libLLVM when stripping symbols.
        sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True)
        env["DYLD_LIBRARY_PATH"] = str(Path(sysroot.strip()) / "lib")
    manifest = subprocess.check_output(args, env=env)
    if kind == "local":
        (DIST / (targets[0] + "-dist-manifest.json")).write_bytes(manifest)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def build_desktop(target):
    # Use the CLI in the distribution archive, without a second cargo build.
    cli = DIST / f"link-{target}.tar.gz"
    if digest(cli) != (DIST / (cli.name + ".sha256")).read_text().split()[0]:
        raise SystemExit(f"Bad checksum for {cli.name}")
    env = os.environ.copy()
    sdk = subprocess.check_output(
        ["xcrun", "--sdk", "macosx", "--show-sdk-version"], text=True
    )
    if int(sdk.split(".")[0]) < 26:
        # Both macOS 15 runner images provide a newer, non-default SDK.
        options = sorted(Path("/Applications").glob("Xcode_26*.app/Contents/Developer"))
        if not options:
            raise SystemExit("The SwiftUI app requires the macOS 26 SDK or newer")
        env["DEVELOPER_DIR"] = str(options[-1])
    with tempfile.TemporaryDirectory() as directory, tarfile.open(cli) as archive:
        helper = Path(directory).resolve() / "mlink"
        helper.write_bytes(archive.extractfile(f"link-{target}/mlink").read())
        subprocess.run(
            ["./desktop/build-macos.sh", "--package", helper], env=env, check=True
        )
    app = DIST / f"Link-{target}.zip"
    subprocess.run(
        [
            "ditto",
            "-c",
            "-k",
            "--keepParent",
            "--norsrc",
            "desktop/target/package/Link.app",
            app,
        ],
        check=True,
    )
    (DIST / (app.name + ".sha256")).write_text(f"{digest(app)}  {app.name}\n")


def package(targets, host_only):
    # Validate every input before generating a publishable package.
    archives = {}
    desktops = []
    for target in targets:
        ext = ".zip" if "windows" in target else ".tar.gz"
        path = DIST / ("link-" + target + ext)
        expected = (DIST / (path.name + ".sha256")).read_text().split()[0]
        if digest(path) != expected:
            raise SystemExit(f"Bad checksum for {path.name}")
        archives[target] = path
        if target.endswith("-apple-darwin"):
            app = DIST / f"Link-{target}.zip"
            if digest(app) != (DIST / (app.name + ".sha256")).read_text().split()[0]:
                raise SystemExit(f"Bad checksum for {app.name}")
            desktops.append(app)

    build("global", targets)
    formula = DIST / "link.rb"
    shell = DIST / "link-installer.sh"
    base = f"{PROJECT['repository']}/releases/download/v{VERSION}/"
    for target, path in archives.items():
        if path.suffix == ".zip":
            continue
        for installer in (formula, shell):
            data = installer.read_text()
            if (
                base.rstrip("/") not in data
                or path.name not in data
                or digest(path) not in data
            ):
                raise SystemExit(
                    f"Missing URL or checksum for {target} in {installer.name}"
                )

    OUT.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUT.parent) as directory:
        stage = Path(directory)
        pkg = stage / "npm"
        pkg.mkdir()
        for target, path in archives.items():
            dest = pkg / "native" / PLATFORMS[target]
            dest.mkdir(parents=True)
            if path.suffix == ".zip":
                with zipfile.ZipFile(path) as archive:
                    binary = archive.read("mlink.exe")
                name = "mlink.exe"
            else:
                with tarfile.open(path) as archive:
                    binary = archive.extractfile(f"link-{target}/mlink").read()
                name = "mlink"
            if not binary:
                raise SystemExit(f"Empty executable in {path.name}")
            (dest / name).write_bytes(binary)
            (dest / name).chmod(0o755)

        metadata = {
            "name": "@novnski/link",
            "version": VERSION,
            "private": host_only,
            "description": PROJECT["description"],
            "license": PROJECT["license"],
            "repository": {
                "type": "git",
                "url": "git+" + PROJECT["repository"] + ".git",
            },
            "bin": {"mlink": "mlink.cjs"},
            "publishConfig": {"access": "public"},
            "engines": {"node": ">=22"},
            "os": ["darwin", "linux", "win32"],
            "cpu": ["arm64", "x64"],
        }
        (pkg / "package.json").write_text(json.dumps(metadata, indent=2) + "\n")
        for file in ["README.md", "LICENSE", "scripts/mlink.cjs"]:
            shutil.copy(file, pkg)
        (pkg / "mlink.cjs").chmod(0o755)
        assets = stage / "assets"
        assets.mkdir()
        subprocess.run(
            ["npm", "pack", "--ignore-scripts", "--pack-destination", assets.resolve()],
            cwd=pkg,
            check=True,
        )
        for file in [*archives.values(), *desktops, formula]:
            shutil.copy(file, assets)
        shebang, body = shell.read_text().split("\n", 1)
        (assets / shell.name).write_text(shebang + "\n" + CHECKSUM_GUARD + body)
        (assets / shell.name).chmod(0o755)
        lines = [f"{digest(file)}  {file.name}\n" for file in sorted(assets.iterdir())]
        (assets / "SHA256SUMS").write_text("".join(lines))
        if OUT.exists():
            shutil.rmtree(OUT)
        assets.rename(OUT)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("step", choices=["build", "package", "rehearse"])
    args = parser.parse_args()
    if set(PLATFORMS) != set(CONFIG["targets"]):
        raise SystemExit("Update the npm platform map to match dist-workspace.toml")
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-beta\.\d+)?", VERSION):
        raise SystemExit("Expected a stable or beta version in Cargo.toml")
    if args.step in ("build", "rehearse"):
        subprocess.run(
            ["cargo", "metadata", "--locked", "--format-version=1"],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        build("local", [host()])
        if sys.platform == "darwin":
            build_desktop(host())
    if args.step == "package":
        package(CONFIG["targets"], False)
    if args.step == "rehearse":
        package([host()], True)


if __name__ == "__main__":
    main()
