# End-to-end checks

Run `cargo test --locked` for the compiled CLI, stdio, HTTP lifecycle, connector, TUI, application, sandbox and approval tests.

For credential renewal, build the binary with `cargo build --locked`, then run the loopback test with Python 3.11 or newer on macOS or Linux.

```sh
python3 tests/gateway_e2e.py target/debug/link --output target/gateway-e2e.json
```

This creates an isolated profile with generated credentials, imports it into a real Link process and exercises the CLI and HTTP control plane. A local authorization server and a temporary browser handoff replace external accounts. The assertions cover single-flight rotation, status notifications, cancellation, stale callbacks, preservation after refusal, restart and credential storage. No real browser or accounts are needed. A successful run emits a JSON receipt containing only check names and results.
