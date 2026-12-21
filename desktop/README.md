# Link for macOS

The desktop is a GPUI client of the running Link gateway. It displays saved connections and tools. The gateway owns credentials, discovery, sessions and permissions. Closing the last window exits the desktop and leaves the gateway running.

## Build and open

Use current stable Rust and Xcode, including its Metal build tools for the upstream GPUI dependency. Run these commands from the repository root. Skip service startup if your gateway is already running.

```sh
cargo build --locked --release
./target/release/mlink service start
./desktop/build-macos.sh
open desktop/target/Link.app
```

The bundle is ad hoc signed for local use. Quit an older window before replacing the application. Copy `desktop/target/Link.app` into Applications and run `mlink desktop` to reopen it.

For a different local profile, set `LINK_DATA_DIR` when launching the executable. The optional `--background` flag opens the same window without requesting focus.

```sh
LINK_DATA_DIR=/path/to/profile desktop/target/Link.app/Contents/MacOS/Link --background
```

## Open a paired gateway

With a matching CLI and desktop, run `mlink --remote shared desktop` to open a separate window on an already paired workspace. Verify the selected name, user, profile, workspace suffix and endpoint before using an account. The remote catalog refreshes every five seconds. Global rule changes are unavailable from a member window. Press ⌘J to open the [optional browser console](../docs/console.md). The public gateway sends a scoped catalog, and the local CLI holds the paired credential.

## Find a connection or tool

- **⌘F** or **⌘K** selects the search field. Filter by connection, namespace, transport or tool. A query can combine a server name with a tool name. Matching tools appear inline.
- The filter beside search shows connections that need attention. Click it again to restore the list. The amber indicator marks a pending problem.
- Select a row to expand it. **↑ / ↓** move between visible entries. **→** enters the tools and **←** returns to the connection. **Return** inspects the selected tool. **Escape** dismisses the current overlay or clears the search.
- **⌘C** copies the selected namespace or tool path. Click the endpoint in the footer to copy the gateway URL.

## Update the live gateway

**Refresh tools** or **⇧⌘R** asks the selected provider for its current tools. **⌘R** reloads the local snapshot. The actions menu on each connection lists its supported commands.

**Refresh token** requests renewal. **Sign in again** opens an interactive flow on the gateway machine. A pending sign-in can be cancelled. The last successful renewal survives failed attempts. A verification-only provider reports its last check separately when no renewal is recorded.

Click the access value, or press **⌘P**. Choose an option with **1–4** and press **Return** to save. A dot marks an explicit rule. A tool override takes precedence over the connection default. **Inherit** removes the selected override. If another client changes the same rule, the gateway rejects the stale save.

The browser includes saved connections and native apps. The desktop does not open the database.

## Rendering and measurement

The Rust view constructs a GPUI canvas and a matching tree of accessible hit targets. On macOS the window presents this canvas through reusable Core Animation layers. Only visible rows need text and control layers. A resize updates the content area and input bounds together in logical points. The display scale is applied to the backing layers.

The [memory and resize checks](bench/README.md) cover the package, an isolated GPUI window, a synthetic provider and an opt-in interactive benchmark. The desktop's memory budget is independent of the gateway and any downstream processes.

## Link Workspace

Use **⌘J** or the Edit menu to open the native workspace. A selected tool opens its schema in Playground. Use the tab strip for pending decisions, apps and accounts, the playground, health and activity, and changes to previously discovered tools. Reload reads a new snapshot without repeating any submitted operation. Rollback requires a second click on the same deployment.

For an isolated window journey, build with `cargo build --manifest-path desktop/Cargo.toml --features window-bench --locked --release --target-dir desktop/target`. Point `LINK_TEST_DESKTOP` to that absolute executable when running `tests/final_e2e.py`. The normal package excludes test input handling.
