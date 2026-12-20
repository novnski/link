# End-to-end checks

Run `cargo test --locked` for the compiled CLI, stdio, HTTP lifecycle, connector, TUI, application, sandbox and approval tests.

For credential renewal, build the binary with `cargo build --locked`, then run the loopback test with Python 3.11 or newer on macOS or Linux.

```sh
python3 tests/gateway_e2e.py target/debug/link --output target/gateway-e2e.json
```

This creates an isolated profile with generated credentials, imports it into a real Link process and exercises the CLI and HTTP control plane. A local authorization server and a temporary browser handoff replace external accounts. The assertions cover single-flight rotation, status notifications, cancellation, stale callbacks, preservation after refusal, restart and credential storage. No real browser or accounts are needed. A successful run emits a JSON receipt containing only check names and results.
For the interactive journey install tmux and run the same check with `--tui`.

```sh
python3 tests/gateway_e2e.py target/debug/link --tui --output target/gateway-e2e.json
```

The additional journey uses a private tmux socket. It resolves an approval created by the CLI, inspects a filtered tool, changes an access rule and reads the result back through the gateway. It also resizes the live terminal, verifies mixed-script input and checks clean exit. A text capture of the synthetic connection screen is saved beside the JSON receipt.

## Reproduce release checks

Build with `cargo build --locked --release`. The full Unix journey uses Python 3.11+, tmux and a local pseudo-terminal. Its provider, browser and user login are fixtures. No external credentials are required.

```sh
python3 tests/gateway_e2e.py target/release/link --tui --terminal-helper --benchmark 1000 --output target/release-check.json
python3 tests/service_e2e.py target/release/link --output target/service-check.json
```

The benchmark expands the fixture to 300 tools, measures one cold query and runs 1,000 local requests across four clients, alternating HTTP search and QuickJS execution. It checks each path and removes the extra tools to verify index invalidation. The receipt includes timings in milliseconds. On macOS, `vmmap -summary PID` reports physical footprint and peak. Record RSS separately with `ps -p PID -o rss=` and measure the desktop PID independently.

To test macOS login management explicitly, run the following command from a logged-in graphical session. It briefly installs a unique test LaunchAgent for a temporary profile and removes it on exit.

```sh
python3 tests/service_e2e.py target/release/link --launchd --output target/launchd-check.json
```

For the installed desktop, open a disposable profile and verify connection search, a tool override, a changed connection default and restoration through Inherit. Verify the effective result independently with `link access` before and after tool discovery. Close the last window and check the original gateway PID is still ready.
