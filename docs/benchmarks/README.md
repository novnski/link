# Local gateway comparison

Start with the [measured results](2026-12-21/results.md). These are synthetic correctness and resource measurements. Performance should be interpreted only for the matched local paths. The [per-request receipt](2026-12-21/raw.json.gz), [full statistics](2026-12-21/summary.json) and [separate Link journeys](2026-12-21/other.json) include the run conditions and exceptions.

## What changed in Link

The original personal gateway kept one idle stdio provider. An investigation that used Orders and Billing repeatedly restarted providers. The [original six-round observations](2026-12-21/before.json.gz) at revision `8efeaff` recorded a median 28 launches per round. With two recent personal providers retained for up to ten seconds, the median fell to four. The lifetime and generation rules remain in effect. A third provider evicts the least recently used idle worker. Shared identities and isolated companions keep their tighter limit.

With 1,000 tools, median time for the two-service operation fell from 20.26 ms to 1.66 ms. The p95 changed from 23.04 to 21.45 ms, so cold provider starts still matter. The median sampled full-tree peak rose from 21.78 to 30.00 MB. These before and after series used the same fixture but ran consecutively. Compare them separately from the alternating Link and Executor runs. Reproduce the original behavior with the original release binary, the current harness and `--source 8efeaff`.

The matched runs included 1,296 validated results per product. At 1,000 tools, median loaded gateway physical footprint was 4.73 MB for Link and 136.78 MB for Executor. Median warm single-provider content was 192 UTF-8 bytes for Link versus 11 for Executor. This includes each product's normal response formatting. The Link desktop's separate 300-tool journey peaked at 14.96 MB.

## Reproduce

Use an Apple silicon Mac, the current stable Rust toolchain and Python 3.11 or later. The observer uses Darwin process accounting. Keep other workloads quiet and make sure the same Python executable is available to both gateways. All test homes, profiles, local control tokens, logs and ports are disposable. The harness never invokes a globally installed Executor shim or edits an agent configuration.

Build the locked release with `cargo +stable build --release --locked`. For a Link-only baseline run `python3 tests/benchmark_e2e.py target/release/mlink --out target/bench-link`. To include the [pinned Executor 1.6.11 release](https://github.com/UsefulSoftwareCo/executor/releases/tag/v1.6.11), use a new directory and run the following commands in Bash. The script also verifies each unpacked file against the pinned archive before executing it.

```bash
set -euo pipefail
umask 077
ref=$(mktemp -d)
gh release download v1.6.11 -R UsefulSoftwareCo/executor \
  --pattern executor-darwin-arm64.zip --dir "$ref"
(
  cd "$ref"
  echo '2d8fcf19174632ee2f1cf557a5dec175dd391ef822962a08798088011256996d  executor-darwin-arm64.zip' | shasum -a 256 -c -
  unzip -q executor-darwin-arm64.zip
)
python3 tests/benchmark_e2e.py target/release/mlink --reference "$ref" \
  --out target/bench-comparison --runs 6 --samples 12
python3 tests/benchmark_report.py target/bench-comparison
```

Keep the three sanitized outputs and discard the temporary reference installation after checking the path. The comparison is opt-in and does not run in automated CI. One development batch ended early when the reference CLI parsed a synthetic token beginning with a dash as an option. It produced no comparison. The recorded run uses an alphabetic prefix and equal token lengths. Regenerating the comparison table from the committed receipt requires no upstream download. Run `python3 tests/benchmark_report.py docs/benchmarks/2026-12-21` on the same platform.

## Matched workload

- Both products run as separate local operators, one at a time. The order reverses on alternate rounds. Each size gets six fresh profiles and one restart per round. The client uses Streamable HTTP, protocol 2025-11-25, a bearer issued only for the fixture and a new HTTP connection per request. Initialization, session negotiation and tool listing are included in the startup timer.
- Both attach the exact same two Python stdio providers with equal catalog sizes. Orders and Billing collectively expose 300 or 1,000 tools. Link uses its default user namespace. Executor provisions an organization connection for this fixture. The adapter translates that namespace and each product's result envelope. Setup uses each shipped CLI. The reference's first-use prompts are checked against the exact synthetic arguments before acceptance. No real credentials or hosted accounts are used.
- A round checks the first read, restart and cold read, then three more negotiated sessions. There are 12 uninterrupted serial lookups, 12 two-provider investigations each followed by a return to Orders, 12 code-mode searches and 48 concurrent lookups split over four clients. Each catalog search must find both exact paths. Four more operations reduce a 48 KiB intermediate value to its length, and four call a provider that waits 80 ms. A final policy block and integration removal each require a denied result and zero provider dispatches. Setup action count is the number of CLI requests including accepted fixture prompts. The count excludes typing, installation time and human decisions.
- The script matches each operation's exact expected output and compares the multiset of service, tool and integer key against the fixture log. Malformed replies, missing or duplicated calls, forbidden dispatches, failed restarts and remaining provider processes fail the trial. Both products must pass the same number of operations before the summary is produced. The report generator independently checks service counts, failures and recalculated statistics.
- Each time includes request construction, transport, execution and parsing. Median, nearest-rank p95, minimum, maximum and population standard deviation are stored. A six-sample p95 is the slowest sample. Reported bytes count UTF-8 text fields in MCP content. Response body bytes are also recorded. Neither is a tokenizer measurement or a billing estimate. Provider timing measures work in the provider before serialization. Process scheduling and pipe overhead are in the end-to-end measurements.

## Boundaries

The installation total is the main Link executable or every file in the reference CLI archive, including runtime helpers. Both ZIP figures use the same deflate level. The original upstream archive size is kept separately. Python, operator data and desktop applications are excluded. The gateway's physical high-water mark comes from the kernel. Idle is sampled 650 ms after a successful initialized connection. Full-tree numbers are simultaneous sums over the gateway and its descendants, including provider processes and helper runtimes, sampled approximately every 120 ms. Short spikes can be missed and summed RSS can count shared pages more than once. The harness process is excluded.

The separate Link team trial uses two synthetic people, distinct device credentials, HTTPS and two active local MCP subscriptions. It includes group-independent tool and skill grants, verified publication content, membership changes, device replacement and continued rejection of the old device. A separate [shared release test](../../tests/README.md) verifies multi-machine setup with independent homes. Client simulations on one host do not measure physical network distance or human onboarding effort.

The existing Link-only mixed searches use four concurrent clients and 1,000 calls per size. Repeat `python3 tests/gateway_e2e.py target/release/mlink --catalog-size 300 --benchmark 1000 --output target/bench-300.json` and repeat with `1000` tools. They alternate direct search and code mode. The desktop is measured separately by the [macOS window observer](../../desktop/bench/README.md) on its isolated synthetic catalog. No figure for the reference desktop, provider HTTP performance, hosted performance or organization onboarding is inferred from the common local comparison. The reference HTTP setup did not yield a verified catalog in the pilot, so the matched workload uses stdio for both products.
