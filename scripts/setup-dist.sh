#!/usr/bin/env bash
# Install the pinned dist binary into a disposable GitHub Actions runner directory.
set -euo pipefail
host=$(rustc -vV | awk '/^host:/ {print $2}')
case "$host" in
    aarch64-apple-darwin) checksum=d1eec30e63eed23e5a5bd48fe96eae314799811bffca254ec1d2264638ba1890 ;;
    x86_64-apple-darwin) checksum=6aa89bb1e7c18f51ae8b148ce2fc6ab00ac46ed8173d4f2ed9afa12101218773 ;;
    aarch64-unknown-linux-gnu) checksum=58efb33edf01342875bfd0c3ce2befa9d73075579ca1b3e5dd75b98c88f92e83 ;;
    x86_64-unknown-linux-gnu) checksum=7fee44ff3ff71ed0064b32d4ec62fee6b58bd37c5887b12a86aedddc5af0c7b5 ;;
    x86_64-pc-windows-msvc) checksum=7bb53fbc998321f77a3bbb044084a52747c8ed041cf6d6a604802aa57b9c80c6 ;;
    *) echo "Unsupported runner $host" >&2; exit 1 ;;
esac
file="cargo-dist-$host.tar.xz"
if [[ $host == *-windows-* ]]; then file="cargo-dist-$host.zip"; fi
mkdir -p "$RUNNER_TEMP/link-dist"
cd "$RUNNER_TEMP/link-dist"
gh release download v0.34.0 --repo axodotdev/cargo-dist --pattern "$file"
if command -v sha256sum >/dev/null; then
    echo "$checksum  $file" | sha256sum -c -
else
    echo "$checksum  $file" | shasum -a 256 -c -
fi
if [[ $host == *-windows-* ]]; then
    python -m zipfile -e "$file" .
    cygpath -w "$PWD" >> "$GITHUB_PATH"
else
    tar -xf "$file" --strip-components 1
    echo "$PWD" >> "$GITHUB_PATH"
fi
