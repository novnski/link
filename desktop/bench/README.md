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

Build the test-only SwiftUI application separately. The package and the interactive build both use the SwiftUI views. Only the test build links `bench/NativeJourney.swift`. It uses a separate bundle identifier and a private clipboard.

```sh
./build-macos.sh --journey
exe=target/journey/Link.app/Contents/MacOS/Link
python3 bench/footprint.py "$exe" --journey --runs 1 --output target/journeys.json
python3 bench/footprint.py "$exe" --journey --runs 1 --servers 130 \
    --stress-frames 1500 --output target/stress.json
```

The journey exercises expansion, inspection, access changes and restoration, discovery, browser handoff, cancellation, silent renewal, filtering, keyboard actions and normal close. It checks the actual AppKit content area at 715 × 501, 1096 × 792, 1640 × 1000 and 970 × 714 points. The [cross-client journey](../README.md#verification) uses real Link services and HTTP test providers.

The SwiftUI build **exceeds the 20 MB threshold**. The observer writes a report and exits nonzero. On a Mac with Apple silicon and macOS 27.2.1, three 3-second launches per catalog size produced these peak physical footprints. The startup measurements used the extracted release bundle. Each interaction measurement used a separate journey build.

| Servers | Tools | Startup range (MB) | Interaction peak (MB) |
| ---: | ---: | ---: | ---: |
| 0 | 0 | 37.59–38.11 | |
| 1 | 2 | 43.30–43.78 | |
| 13 | 300 | 48.10–48.50 | 54.38 |
| 130 | 3,000 | 49.07–49.38 | 88.36 |

Both journeys closed normally after the seven expected operations. The larger run included 1,500 further transitions and took 90.13 seconds. Its final sample was 60.11 MB. Initial direct launches of the new interface peaked at 118.92 MB during this workload. Keeping the split view through search, limiting row updates and respecting the existing bundle allocator preference in direct launches reduced that peak. The earlier interface at `48f84af` took 58.66 seconds and peaked at 92.03 MB in a prior stress run. Durations include the scripted waits and layout work. They are not per-action latency measurements.

For the original low-memory desktop, use `./build-macos.sh --gpui` and substitute `target/Link-GPUI.app/Contents/MacOS/Link` in the startup commands. Two 300-tool checks of that build stayed below 13.1 MB. The Cargo `window-bench` feature and `bench/journey.rs` continue to exercise the original GPUI renderer separately.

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

## Historical GPUI measurements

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

Both the SwiftUI and original GPUI bundles request the system allocator's space-efficient mode through [LSEnvironment](https://developer.apple.com/documentation/bundleresources/information-property-list/lsenvironment). A direct invocation can bypass Launch Services. In that case Link selects the same local setting before app initialization using a single process-image replacement. An explicit allocator preference is respected. This affects only the desktop process. No persistent system settings change.
