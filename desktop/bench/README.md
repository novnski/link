# Desktop memory and resize checks

Run these from the `desktop` directory on a logged-in Mac. Use stable Rust, Xcode and Python 3.11 or newer. The observer uses a temporary profile with a generated credential and a synthetic loopback gateway. It leaves the regular profile and installed service alone. Test windows are opened behind the current window.

## What counts

The regression gate uses **20,000,000 bytes** for the desktop's lifetime peak physical footprint. The observer reads `proc_pid_rusage` with `RUSAGE_INFO_V4` and includes the kernel high-water mark in every sample. Short-lived spikes between samples are included. The limit is an acceptance check. macOS does not reserve or enforce a fixed quota for this app.

The report also records sampled resident size, which includes shared mappings. RSS and physical footprint answer different questions. The gateway and provider processes are excluded from both. Output includes startup timing for the fixture request, a memory timeline, operations, exit behavior and pass or fail. The catalog timestamp measures the time until the first fixture response. First-paint timing is outside the scope of this check.

## Reproduce

First build the normal, locally signed package. A timed run samples the window, then terminates only the test process. Use `--wait-close --seconds 120` to close it manually and require a clean exit.

```sh
./build-macos.sh
for count in 0 1 13 130; do
    python3 bench/footprint.py target/Link.app/Contents/MacOS/Link \
        --servers "$count" --runs 3 --seconds 3 --output "target/startup-$count.json"
done
```

Build the opt-in journey into an isolated copy. It uses the same release renderer, scoped to a fixture marker in the temporary profile. Rebuild the normal bundle after changing application code. The distributed app has no journey driver.

```sh
cargo build --release --locked --features window-bench
work=$(mktemp -d target/bench.XXXXXX)
cp -R target/Link.app "$work/Link.app"
exe="$work/Link.app/Contents/MacOS/Link"
cp target/release/link-desktop "$exe"
codesign --force --sign - "$work/Link.app"
python3 bench/footprint.py "$exe" --journey --runs 5 --output target/journeys.json
python3 bench/footprint.py "$exe" --journey --runs 1 --servers 130 \
    --stress-frames 1500 --output target/stress.json
```

This exercises expansion, tool details, a single rule change and reset, discovery, simulated interactive sign-in, cancellation, renewal, filtering, keyboard editing, pointer targeting, scrolling, resizing and normal close. It checks the GPUI viewport and the actual AppKit layer geometry at 715 × 501, 1096 × 792, 1640 × 1000 and 970 × 714 points. An outdated content layer fails even if the outer window has resized successfully. `LINK_BENCH_LIGHT=1` selects the light appearance in the test build only.

## Isolate the original launch cost

These diagnostics intentionally run the stock renderer or submit a Metal render pass. They can transiently use substantially more than the desktop budget.

```sh
cargo build --release --locked --example blank
python3 bench/footprint.py target/release/examples/blank --baseline-window \
    --servers 0 --runs 3 --budget 0 --output target/stock-gpui.json
xcrun clang -fobjc-arc -Os -Wall -Werror bench/metal.m \
    -framework Metal -framework Foundation -o target/metal-probe
target/metal-probe empty
target/metal-probe clear
```

Each Metal invocation runs in a fresh process and prints the phase, current footprint, peak footprint and resident size in bytes. Both allocate the same private target. Only `clear` encodes a color-clear render pass. On this test Mac, the empty command completed at 4.59 MB peak and the clear pass reached 230.18 MB even without a window or catalog. This localizes the spike to first render submission. It does not identify the driver's internal allocation or establish a cost on other hardware.

## Observed results

macOS 27.2.1, ARM64, 2× display, GPUI 0.3.0, release builds. Decimal MB, rounded to two places. Baseline Link was revision `46b98ad`. The old window used 1088 × 734 points. The updated window opens at 970 × 714 and the interaction test grows beyond both sizes.

| Scenario | Runs | Highest physical footprint |
| --- | ---: | ---: |
| Stock GPUI, blank window | 3 | 246.61 MB |
| Original Link, two tools | 3 | 267.57 MB |
| Original Link, 300 tools | 3 | 255.21 MB |
| Updated package, empty profile | 3 | 11.50 MB |
| Updated package, two tools | 3 | 11.63 MB |
| Updated package, 300 tools | 3 | 13.06 MB |
| Updated package, 3,000 tools | 3 | 13.68 MB |
| Interaction journey, 300 tools | 10 | 15.17 MB |
| 3,000 tools and 1,500 extra transitions | 1 | 15.25 MB |

The standard macOS launch path requests the system allocator's space-efficient mode through [LSEnvironment](https://developer.apple.com/documentation/bundleresources/information-property-list/lsenvironment). A direct invocation can bypass Launch Services. In that case Link selects the same local setting before app initialization using a single process-image replacement. An explicit allocator preference is respected. This affects only the desktop process. No persistent system settings change.
