# Contributing to Link

Start with the [unassigned issues](https://github.com/novnski/link/issues?q=is%3Aissue+is%3Aopen+no%3Aassignee). A small, reproducible bug report is as useful as a code change.

## Avoid duplicate work

1. Check the issue, recent comments, [open pull requests](https://github.com/novnski/link/pulls) and the latest `main`. Ask about overlap if another contributor is active.
2. **Claim work when you start it.** Assign yourself if you have access. Otherwise leave a short comment describing what you have begun and which files or behavior you expect to change. Maintainers can assign you from that comment.
3. Keep future plans unassigned. If you pause or hand off, release the assignment and leave a short note with the remaining work and any branch or draft PR.
4. Open a draft PR early if the change spans components. Link the issue and call out changes to the protocol, stored data, credential handling or public commands.

For an idea without a ticket, [open an issue](https://github.com/novnski/link/issues/new/choose) explaining the user workflow and how to tell when it works. For sensitive reports, follow [SECURITY.md](SECURITY.md).

## Build a disposable workspace

Use a current stable Rust toolchain with Cargo, Clippy and rustfmt, a C compiler, Git and Python 3.11 or newer for the gateway check. Fork the repository if needed, then make a topic branch from current `main`.

```sh
git switch -c fix/short-description
cargo build --locked
export LINK_DATA_DIR="$(mktemp -d)"
unset LINK_SERVER LINK_SERVER_TOKEN EXECUTOR_SERVER
./target/debug/link --version
./target/debug/link --standalone apps list
```

Use the binary in `target/debug` to avoid running a system utility with the same name. Keep development profiles separate from daily work. Use generated credentials and loopback services. Never attach a profile, access key, browser URL with a query string, raw request log or production screenshot.

## Find the relevant code

| Area | Entry point |
| --- | --- |
| CLI, service and terminal | `src/cli/`, `src/tui/` |
| HTTP, stdio and protocol | `src/http.rs`, `src/mcp/` |
| Discovery, policy and authentication | `src/gateway/` |
| Apps, execution and persistence | `src/engine.rs`, `src/runtime/`, `src/db.rs` |
| Connector adapters | `src/connectors/` |
| Executable checks | [tests/README.md](tests/README.md) |

## Verify a change

Describe the expected result and relevant failure cases before implementing a fix. Prefer an end-to-end reproduction through a real entry point. Check a failure and recovery as well as the successful path. Keep fixtures synthetic and make the outcome repeatable.

```sh
cargo build --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
python3 tests/gateway_e2e.py target/debug/link --output target/gateway-e2e.json
git diff --check
```

Run rustfmt on the Rust files you edited. Keep unrelated formatting changes out of the diff. For terminal changes, exercise navigation, narrow and wide sizes, mixed scripts, and clean exit. For performance work, describe the platform, build profile, workload and sampling tool. Measure the service and client processes separately.

## Send a pull request

Target `main`. Explain what changed for a user, include the issue number and list the commands you ran. Attach a small sanitized result or a reproducible demonstration. Note remaining limitations and provide a rollback path for persistent changes. Review the staged diff for generated files or secrets.

Contributions follow the [MIT license](LICENSE) and [Code of Conduct](CODE_OF_CONDUCT.md).
