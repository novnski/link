# Experimental Cloudflare recovery rehearsal

Use [the volume-backed gateway](../compose/README.md) to serve people or run schedules. This separate kit is a disposable test with synthetic accounts, two pinned images and no outbound Internet from the container. It has no production mode. Never give it your existing data directory, provider credentials or production DNS.

## What is durable

The Worker checks HTTPS and a private lab key and accepts only the test controls, health, identity and two bounded journal tools. It never launches an arbitrary command. A [Durable Object with the durable-object scheduling policy](https://developers.cloudflare.com/containers/get-started/) binds a single stable installation identifier to the two approved Linux amd64 images. The native `mlink serve` binary runs as UID 10001 behind the container adapter. Its private loopback provider performs real token exchange and refresh with synthetic grants. Browser forms and callbacks are exercised internally. The harness never contacts a real identity provider.

1. The object takes one request at a time. Overlap returns 409. No client chooses an instance or image. The object authenticates the encrypted checkpoint and reads its sequence before starting work. Empty storage accepts only explicit enrollment. A missing or invalid archive after enrollment fails closed.
2. Before dispatch the object durably records an uncertain outcome. A warm adapter must still own the expected sequence. A cold adapter restores the sealed profile and verifies its origin, installation, inventory, hashes and generation. The native installation guard runs on every boot.
3. Under the gateway snapshot lock the adapter backs up and integrity-checks the main SQLite database and every app database. It includes the installation marker, external-key marker and synthetic issuer state. An independent key seals the bounded archive with its generation and installation as associated data. A single SQLite transaction replaces all chunks and advances the head. The object waits for durable storage before acknowledging. The container disk can be discarded at any time.
4. After an uncertain transition, stop sending writes. Compare the observed sequence with the last confirmed receipt, check any external effects and explicitly reconcile that sequence. In this test the adapter discards unconfirmed state, invalidates sessions, decisions, credentials and grants, disables schedules and re-pairs a fixture device. A wrong sequence fails. If even the last committed snapshot cannot be authenticated, keep the installation offline. Never replace it with an empty profile. Loss of the entire namespace or key is outside this test's recovery guarantee.

[Litestream](https://litestream.io/how-it-works/) replicates SQLite changes asynchronously. An R2 replica per database would require a coordinated inventory of every dynamic app database, a complete group of encrypted snapshots and a separately durable commit record. Replication might lag an acknowledged revocation or miss a newly created app database. This kit makes zero R2 backup requests and has no asynchronous replica. It waits for each checkpoint, including reads that can change audit state. There is no independent disaster backup or point-in-time rollback here.

## Observed results

The [redacted receipt](evidence.json) records 21 December 2026, native source `3946f40`, Cloudflare CLI 1.2.0, two images and the complete 24-check matrix. Both runs completed 45 consecutive checkpoints. One of four racing writes committed. The other three received busy responses. A native kill between the journal insert and cache update and an interrupted checkpoint after a completed call produced two uncertain outcomes. Recovery preserved **all acknowledged rows**. No consumed approval, old callback, revoked device or invalidated grant was accepted. Stale, missing, incomplete and unavailable storage conditions were injected inside the object. They were not Cloudflare service incidents.

| Metric | Local Worker with CPU-limited Docker on Apple silicon | Live Cloudflare lite |
| --- | ---: | ---: |
| First start | 19,952 ms | 4,496 ms |
| Warm median / p95, 34 requests | 1,004 / 3,202 ms | 550 / 582 ms |
| Largest seal and durable commit interval | 89 ms | 28 ms |
| Largest sampled native process RSS | 22,500 KiB | 11,004 KiB |
| Final encrypted bytes | 84,884 | 85,620 |
| Checkpoint chunk inserts | 88 | 88 |

Timings include a fresh HTTP connection per request. The live test includes eleven cold operations and an actual change from blue to green. Sleep is forced by destroying the running instance. The idle timeout is 45 seconds. There is no running scheduler during sleep. URL handoff state survives replacement within the native ten-minute window. Streams, tasks, scheduled work, arbitrary upstream writes and large profiles are excluded. Each dispatch has a 30-second deadline after readiness, with no retry after intent. Raw archives are capped at 8 MiB and ciphertext at 3 MiB. A lost response after commit still needs reconciliation. The observed loss window for acknowledged rows was zero in these runs. This is a small synthetic workload and RSS excludes the adapter. Re-measure before sizing any other workload.

### Cost example

At [Cloudflare's published rates](https://developers.cloudflare.com/containers/platform/pricing/), 30 days with 60 active minutes per day including idle time on lite consumes 7.5 GiB-hours of memory, at most 112.5 vCPU-minutes and 60 GB-hours of disk. Those fit within 25 GiB-hours, 375 vCPU-minutes and 200 GB-hours on Workers Paid. Running one such 81-request test daily would give 2,430 Worker requests and at most that many object calls. It inserts 2,640 checkpoint chunks monthly plus chunk deletions, intent and head writes. Even allowing 20 SQLite row writes for every request gives 48,600 writes, within the [included 50 million](https://developers.cloudflare.com/durable-objects/platform/pricing/). The example assumes unused account allowances, no other traffic and no paid egress. Budget the $5/month plan separately. Account-wide use, Worker CPU, storage, duration, build services and egress can change the bill.

## Repeat on an isolated installation

Use Bash, Python 3.11+, Docker with Buildx, Node 24 and a clean checkout. Keep shell tracing off. Use a new name and key set per run. Check for pre-existing resources and stop on a collision. From the repository root, run the following in a shell you keep open. The private directory contains temporary secrets. Use a local Docker engine and the normal Docker context.

```bash
set -euo pipefail
umask 077
lab=$(mktemp -d)
name=link-qa-$(openssl rand -hex 6)
base=$name:base
docker buildx build --platform linux/amd64 --load -t "$base" .
cd deploy/cloudflare
test ! -e .dev.vars
npm ci --ignore-scripts
export PATH="$PWD/node_modules/.bin:$PATH"
npm run check
npm run build
for color in blue green
do
  docker buildx build --platform linux/amd64 --provenance=false --load \
    --build-arg LINK_BASE="$base" --build-arg COLOR="$color" -t "$name:$color" .
done
python3 - "$lab" <<'PY'
import json, secrets, sys
from pathlib import Path
lab = Path(sys.argv[1])
for mode in ["local", "stage"]:
    keys = {k: secrets.token_hex(16 if k == "PROFILE_ID" else 32)
            for k in ["LAB_KEY","PROFILE_ID","INTERNAL","OWNER","VAULT","SEAL"]}
    (lab / (mode+".json")).write_text(json.dumps(keys))
    if mode == "local":
        Path(".dev.vars").write_text("".join(f"{k}={v}\n" for k,v in keys.items()))
        names = {"ID":"PROFILE_ID","OWNER":"OWNER","VAULT":"VAULT","INTERNAL":"INTERNAL"}
        (lab/"container.vars").write_text("".join(
            f"LINK_LAB_{k}={keys[v]}\n" for k,v in names.items()))
PY
for color in blue green
do
  docker run -d --rm --platform linux/amd64 --cap-drop ALL \
    --memory=256m --cpus=.0625 --name "$name-$color" \
    --env-file "$lab/container.vars" -p 127.0.0.1::8080 "$name:$color"
  address=$(docker port "$name-$color" 8080/tcp)
  printf 'LOCAL_%s=http://%s\n' "$(echo "$color"|tr a-z A-Z)" "$address" >> .dev.vars
done
cf dev --host 127.0.0.1 --port 18719 >"$lab/dev.log" 2>&1 &
dev=$!
```

Wait for the local server to respond. An anonymous request returns 404. Local Docker may need several minutes on emulated hosts. Keep the JSON receipts outside the temporary directory.

```bash
python3 rehearse.py --url http://127.0.0.1:18719 --keys "$lab/local.json" \
  --out ../../target/cloudflare-local.json
kill "$dev"
docker stop "$name-blue" "$name-green"
rm .dev.vars
```

If the local Vite process is still listening, stop only its verified child. Remove the disposable local object state in `.cloudflare/state` when using a dedicated checkout.

### Optional live run

Use an authenticated `cf` account with Workers Paid and a workers.dev subdomain. Confirm that `cf workers list`, `cf durable-objects namespaces list`, `cf containers applications list` and `cf containers images list --filter "$name"` contain no match. Use a separate Docker config directory for registry login if sharing your workstation. Keep the engine reachable through the correct `DOCKER_HOST`. A dry run only checks the bundle and bindings.

```bash
export LINK_LAB_NAME="$name"
for color in blue green
do
  cf containers push --tag "$name:$color" >"$lab/$color.log" 2>&1
done
repo=$(grep -Eo "registry.cloudflare.com/[0-9a-f]{32}/$name" "$lab/blue.log"|tail -1)
blue=$(grep -Eo 'sha256:[0-9a-f]{64}' "$lab/blue.log"|tail -1)
green=$(grep -Eo 'sha256:[0-9a-f]{64}' "$lab/green.log"|tail -1)
test -n "$repo"
test -n "$blue"
test -n "$green"
test "$green" != "$blue"
export LINK_LAB_BLUE="$repo@$blue" LINK_LAB_GREEN="$repo@$green"
cf deploy --dry-run --secrets-file "$lab/stage.json"
cf deploy --secrets-file "$lab/stage.json" >"$lab/deploy.log" 2>&1
url=$(grep -Eo "https://$name\.[a-zA-Z0-9-]+\.workers\.dev" "$lab/deploy.log"|tail -1)
python3 rehearse.py --url "$url" --keys "$lab/stage.json" --live \
  --out ../../target/cloudflare-live.json
```

### Always tear down

On any error, clean up just the resources created in this run. Verify the disposable name against the inventory before deletion. Registry uploads can succeed even if deployment fails. In that case remove just the uploaded tags. Allow asynchronous application deletion to finish.

```bash
cf workers delete "$name" --delete-containers
cf containers images delete "$name:blue"
cf containers images delete "$name:green"
cf workers list
cf durable-objects namespaces list
cf containers applications list
cf containers images list --filter "$name"
docker image rm "$repo:blue" "$repo:green" "$name:blue" "$name:green" "$base"
docker ps -a --filter "name=$name"
```

Check for zero matches across all four Cloudflare inventories, both local tags and both local containers. Confirm nothing listens on port 18719. Delete only the private temporary directory you created above, including keys, logs and temporary registry credentials. Never publish the raw logs. Keep just the sanitized receipts and inventory counts.
