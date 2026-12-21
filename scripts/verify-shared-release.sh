#!/bin/sh
# Two committed source exports and independent temporary machine homes.
set -eu
umask 077
cd "$(git rev-parse --show-toplevel)"
root=$PWD
commit=$(git rev-parse --verify HEAD)
out="$root/target/shared-release"
mkdir -p "$out"
scratch=$(mktemp -d "${TMPDIR:-/tmp}/link-release.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT
trap 'exit 1' HUP INT TERM
if command -v agent-python >/dev/null 2>&1; then
    interpreter=agent-python
else
    interpreter=python3
fi
export LINK_KEY_STORAGE=file
git archive --format=tar "$commit" > "$scratch/source.tar"
for iteration in 1 2; do
    src="$scratch/source-$iteration"
    mkdir "$src"
    tar -xf "$scratch/source.tar" -C "$src"
    (
        cd "$src"
        export CARGO_TARGET_DIR="$src/target"
        cargo +stable build --locked
        "$interpreter" tests/shared_release_e2e.py target/debug/mlink "$scratch/run-$iteration.json"
    )
done
"$interpreter" - "$scratch" "$out" "$commit" <<'PY'
from pathlib import Path
import json,sys
scratch,out=map(Path,sys.argv[1:3])
records=[json.loads((scratch/f"run-{i}.json").read_text()) for i in (1,2)]
for r in records:
    assert r["result"]=="pass" and r["scenarios"]["release-journey"]=="pass"
    assert "fail" not in r["scenarios"].values()
    assert r["upstream"]["local-fallback"]==r["upstream"]["team-writes"]==0
for k in ("routes","scenarios","upstream"):
    assert records[0][k]==records[1][k],k
for i,r in enumerate(records,1):
    (out/f"run-{i}.json").write_text(json.dumps(r,indent=2,sort_keys=True)+"\n")
(out/"commit.txt").write_text(sys.argv[3]+"\n")
print("PASS two clean releases",sys.argv[3],[r["timingMs"] for r in records])
PY
