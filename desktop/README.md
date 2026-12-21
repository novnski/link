# Link for macOS

The Mac app uses SwiftUI and the same live gateway as [the terminal](../docs/terminal.md). Home shows pending decisions, sign-in problems and recent changes. The app starts in the selected workspace, leaves credentials with Link and quits when its last window closes. The gateway keeps running.

## Build and open

Use stable Rust and Xcode. The app targets macOS 13 and newer. Build from the repository root. Skip service startup if you already have a matching gateway running.

```sh
./desktop/build-macos.sh
./target/release/mlink service start
open desktop/target/Link.app
```

The bundle is signed locally and contains a matching `mlink` under `Contents/Helpers`. Keep the bundle in a persistent location before saving agent configurations. The build never replaces an installed application. After copying the bundle to Applications, use `mlink desktop` to open it. A release from before the unified interface uses the earlier catalog UI.

To open an isolated local profile, set `LINK_DATA_DIR` for the executable. The optional `--background` flag opens the window without requesting focus. Use `--workspace` to go directly to Developer Tools.

```sh
LINK_DATA_DIR=/path/to/profile desktop/target/Link.app/Contents/MacOS/Link --background
```

## Workspaces and setup

Click the workspace name above the sidebar to switch between Personal and saved [paired gateways](../docs/operations.md#pair-a-second-machine). The CLI default stays unchanged. `mlink --remote shared desktop` opens a separate installed window for a named pairing. Confirm the target, member, profile, workspace suffix and endpoint before using an account. A disconnected pairing clears the current data. A normal refresh never resubmits a previous operation.

1. On Home choose **Connect your first service** or use **Connections → Add connection**. Choose an existing service, [GitHub](https://github.com/github/github-mcp-server/blob/main/docs/server-configuration.md), [Slack](https://docs.slack.dev/ai/slack-mcp-server/), [Linear](https://linear.app/docs/mcp) or a custom server. The presets supply addresses. The provider may require authorization and a separate client registration.
2. Select the agent and review the client file. When the provider needs consent, save the provider first. Complete browser sign-in and use **Finish connecting** on Home.
3. **Test & connect** asks the real agent bridge to describe an available tool before and after updating the client entry. The test does not run the tool. Link protects unrelated settings and refuses unmanaged entries. A managed local profile starts read only. A paired agent inherits all permissions of the existing workspace profile.

In **Agents**, select a managed client to change its service access. Shared profiles remain under the workspace operator’s control. In **Skills**, read the instructions, then choose the agent that should receive them. Instructions do not grant permission to call a tool. To install skills on disk, follow the [client setup guide](../docs/clients.md).

## Navigate and inspect

- Press **1–7** to open Home, Connections, Skills, Agents, Approvals, Activity and Settings. **⌘F**, **⌘K** or **/** focuses search. Combine a provider name and tool name to narrow results. Text fields retain normal editing shortcuts.
- In Connections, **Needs attention** filters problem services. Click a service name for its detail page or its disclosure control for inline tools. **↑ / ↓** moves the selection. **→** enters tools, **←** returns to the connection, Return inspects a tool and Esc steps back.
- **⌘C** copies the current path or open schema. Click the endpoint in the sidebar to copy it. **⌘R** reloads the selected gateway. **⇧⌘R** refreshes a local service’s tools.
- The service actions menu supports **Refresh token**, **Sign in again** and **Cancel sign-in** when permitted. Last verification, last renewal and expiry are separate facts. Paired browser handoffs open on the connecting computer.
- Use an access picker or **⌘P**. In the editor, choose **1–4** and press Return to save. A dot marks an explicit rule. A tool override takes precedence over the service default. **Inherit** removes the selected rule. A newer edit by another client requires a fresh review.
- In **Approvals**, inspect the original request and account aliases when supplied. Choose once, session or always, decline, cancel or provide the requested JSON answer. Confirm the final decision explicitly. A paired device must use a separate reviewer session to approve a request.
- **Settings** controls appearance and the per-workspace technical detail preference shared with the TUI.

## Developer Tools

The sidebar and Link Workspace menu open **Developer Tools**. **⌘J** opens this area locally and the [browser console](../docs/console.md) on a paired gateway. A paired workspace offers scoped Playground calls and connection information. The gateway controls which actions the client can take.

| View | Operations |
| --- | --- |
| Playground | Select JavaScript or a tool, inspect its schema, run once, copy the result or review a pending request. The display is limited to 32,000 characters |
| Apps & accounts | Inspect deployed apps, requirements and links, attach or detach an account, and confirm a rollback to a selected deployment |
| Health | Inspect recent operations, service availability and gateway memory |
| Tool changes | Compare previous and current definitions and review or block the change |
| Grants | Inspect remembered approvals and clear session grants or all grants |

## Verification

Use a logged-in Mac, Python 3.11+, OpenSSL and tmux. Native screenshot checks require macOS 26 or newer in the separate test build. They capture the app’s own windows. Use disposable profiles. The production build excludes the driver.

```sh
./desktop/build-macos.sh --journey
app="$PWD/desktop/target/journey/Link.app/Contents/MacOS/Link"
python3 tests/desktop_e2e.py target/debug/mlink "$app" target/desktop-e2e.json
LINK_TEST_DESKTOP="$app" python3 tests/final_e2e.py target/debug/mlink target/final-desktop-e2e.json
```

For the browser and native handoff, follow [the console checks](../docs/console.md#verify-and-measure). See [the memory and resize checks](bench/README.md) for performance limits and the original renderer. **SwiftUI exceeds the earlier 20 MB desktop limit on the test Mac.** Build the lower-memory GPUI catalog separately with `./desktop/build-macos.sh --gpui`. That creates `desktop/target/Link-GPUI.app` and requires the Metal tools.
