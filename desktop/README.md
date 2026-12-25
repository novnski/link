# Link for macOS

The Mac app uses SwiftUI and the same live gateway as [the terminal](../docs/terminal.md). The app opens Connections. Use **1** for the overview of pending decisions, sign-in problems and recent changes. The app starts in the selected workspace, leaves credentials with Link and quits when its last window closes. The gateway keeps running.

## Install the released app

Starting with 0.4.0, [GitHub Releases](https://github.com/novnski/link/releases/latest) includes a desktop ZIP for each Mac architecture. The app uses the same local gateway as the CLI. Homebrew manages the CLI separately.

1. Install the CLI with `brew install novnski/tap/link`, or update it with `brew upgrade novnski/tap/link`. Start the gateway with `mlink service start`, or run `mlink service restart` after an upgrade to load the new binary.
2. Download `Link-aarch64-apple-darwin.zip` for Apple Silicon or `Link-x86_64-apple-darwin.zip` for Intel. Verify the archive against `SHA256SUMS` from the same release. With GitHub CLI, run `gh release verify-asset v0.4.0 Link-aarch64-apple-darwin.zip --repo novnski/link`, substituting your tag and file name.
3. Unzip, quit any older copy of Link and move `Link.app` to Applications. Open it from Finder or with `mlink desktop`. The app is ad hoc signed and has no Apple notarization. macOS may ask you to approve opening it.

## Build and open

Use stable Rust and Xcode. The app targets macOS 13 and newer. Build from the repository root. Skip service startup if you already have a matching gateway running.

```sh
./desktop/build-macos.sh
./target/release/mlink service start
open desktop/target/Link.app
```

Use Xcode with the macOS 26 SDK or newer. The app targets macOS 13 and later. The bundle is signed locally and contains a matching `mlink` under `Contents/Helpers`. Keep the bundle in a persistent location before saving agent configurations. The build never replaces an installed application.

To open an isolated local profile, set `LINK_DATA_DIR` for the executable. The optional `--background` flag opens the window without requesting focus. Use `--workspace` to go directly to Developer Tools.

```sh
LINK_DATA_DIR=/path/to/profile desktop/target/Link.app/Contents/MacOS/Link --background
```

## Workspaces and setup

Click the workspace name above the sidebar to switch between Personal and saved [paired gateways](../docs/operations.md#pair-a-second-machine). The CLI default stays unchanged. `mlink --remote shared desktop` opens a separate installed window for a named pairing. Confirm the target, member, profile, workspace suffix and endpoint before using an account. A disconnected pairing clears the current data. A normal refresh never resubmits a previous operation.

1. Choose **Connect your first app** or the plus button in Connections. Pick a provider, paste an MCP address or enter a trusted local program. Check the destination before discovery. [Private registration](../docs/operations.md#add-an-http-endpoint-by-url) may be required.
2. Save the connection and sign in if prompted. **Test connection** checks discovery inline, preserves your filter and never runs a tool or creates client files. For a new provider it can preview tools before saving them. **Refresh tools** saves the catalog.
3. Choose **Connect client** on the connection, or search **Clients** and select a client to set up or manage. **Manual setup** shows stdio and HTTP configuration for this workspace. **Test & connect** verifies the MCP bridge before and after saving. If this flow needs provider consent, finish signing in, then choose **Finish connecting**. A new managed local profile starts read only. A paired client inherits its workspace profile.

**Clients → Recent** shows observed requests separately from configured entries. Reported names and versions identify neither the signed-in person nor the provider account. See [client labels and storage](../docs/clients.md#start-without-a-client).

### Connection icons

Click the pencil on a connection’s icon. Choose a common built-in icon, **Automatic**, or **Initials**. For a custom image, choose a file or paste an HTTPS image, website or MCP address. Select **Preview**, then **Apply icon**. Website lookups run only on request, with a separate session that has no provider credentials. For an MCP or SSE path, Link looks at the site root for a declared icon or the conventional favicon.

The desktop limits the input to 5 MB and stores a PNG up to 96 pixels on its longest edge under the local profile’s `desktop-icons` directory. It discards the source address and image metadata. Custom artwork stays on this Mac. Choosing a built-in icon, **Automatic** or **Initials** clears the local image. The icon and initials are display hints only.

Use **Settings → Add work access** on this Mac to accept a private invitation. If the operator provided a private certificate authority, check the optional box and supply the absolute path to its public PEM certificate. The app stores trust for that gateway only. Select **Browse Personal + …** to see the chosen pairing’s services and skills alongside your private ones. A work item opens in the matching profile after a fresh read. The selected gateway gets no personal catalog. **Team administration** appears only for authorized accounts. An owner can review removal impact and choose individual provider sign-in or a dedicated company identity.

**Skills** works without a client. Profile assignment and [local sync](../docs/clients.md) are optional. For a personal standalone skill, **Share a copy** sends only the reviewed `SKILL.md` to a paired team where you can publish. An independent workspace owner must approve the new skill and its audience. The original and its attachments stay on your Mac.

## Navigate and inspect

- Press **1–7** to open Home, Connections, Skills, Clients, Approvals, Activity and Settings. **⌘F**, **⌘K** or **/** focuses search. Combine a provider name and tool name to narrow results. Text fields retain normal editing shortcuts.
- **Connections**, **Skills** and **Clients** have searchable lists with a detail pane. Narrow windows switch between list and detail. Use arrows, Return and Esc to navigate. Select **View source** in a skill to see its Markdown. **Copy** preserves the full document.
- In Connections, **Needs attention** filters problem services. A disclosure arrow reveals tools inline. **Search tools** appears above six or more tools and accepts a path or words from the display name. Open **Technical details** for the address, process scope and connection dates.
- **⌘C** copies selected text. **⇧⌘C** copies the current path or open schema. Copy the gateway URL from Settings or the Link Workspace menu. **⌘R** reloads the selected gateway. **⇧⌘R** refreshes a local service’s tools.
- Use **Refresh token**, **Sign in again** and **Cancel sign-in** when permitted. Last verification, last renewal and expiry are separate facts. Paired browser handoffs open on the connecting computer.
- Use an access picker or **⌘P**. In the editor, choose **1–4** and press Return to save. A dot marks an explicit rule. A tool override takes precedence over the service default. **Inherit** removes the selected rule. A newer edit by another client requires a fresh review.
- In **Approvals**, inspect the original request and account aliases when supplied. Choose once, session or always, decline, cancel or provide the requested JSON answer. Confirm the final decision explicitly. A paired device must use a separate reviewer session to approve a request.
- **Settings** (⌘,) controls appearance, start page, compact rows, original tool names and whether connections needing attention appear first. The technical detail preference is shared with the terminal for the selected workspace.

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

Use a logged-in Mac, Python 3.11+, OpenSSL and tmux. Native screenshot checks require macOS 26 or newer in the separate test build. They capture the app’s own windows. With `--background`, the journey build stays behind normal windows and ignores physical clicks. It exits with code 12 if it takes focus. The desktop test records a `backgroundChecks` count in its JSON receipt. Use disposable profiles. The production build excludes the driver.

```sh
./desktop/build-macos.sh --journey
app="$PWD/desktop/target/journey/Link.app/Contents/MacOS/Link"
python3 tests/desktop_e2e.py target/debug/mlink "$app" target/desktop-e2e.json
LINK_TEST_DESKTOP="$app" python3 tests/final_e2e.py target/debug/mlink target/final-desktop-e2e.json
```

For the browser and native handoff, follow [the console checks](../docs/console.md#verify-and-measure). See [the memory and resize checks](bench/README.md) for performance limits and the original renderer. **SwiftUI exceeds the earlier 20 MB desktop limit on the test Mac.** Build the lower-memory GPUI catalog separately with `./desktop/build-macos.sh --gpui`. That creates `desktop/target/Link-GPUI.app` and requires the Metal tools.
