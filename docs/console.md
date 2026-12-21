# Manage a shared gateway from another device

The browser console is off by default. Enable it only on a trusted [HTTPS deployment](../deploy/compose/README.md) with an initialized workspace. Set `LINK_WEB_CONSOLE=1` on the gateway process and restart. Leave it unset to remove both the page and its POST endpoint. Publish the reverse proxy only. Do not log browser paths, queries, cookies or bodies.

## Choose your client

- **Browser** — Open `/console` on the gateway. Sign in with a two-minute code from `mlink --remote shared browser-login` or [organization sign-in](../deploy/identity/directory.md) if enabled. The local operator can issue their own code with `mlink browser-login`. Enter it only on the expected host. Never paste a gateway token into a URL.
- **Terminal** — Run `mlink --remote shared tui`. Confirm the named target, profile and server in the title. Apps & Tools opens first. Press `6` for Connections. Use the arrow keys and Enter to inspect a tool. Press `a` to renew or `b` to open sign-in on the connecting machine when the account permits it. A paired terminal cannot change a global access rule.
- **macOS** — Use a [matching desktop build](../desktop/README.md) and `mlink --remote shared desktop`. The window shows the paired name, member, profile, workspace suffix and MCP endpoint. Expand a connection to inspect authorized tools. Use ⌘J for the console. Run `mlink desktop` for the ordinary local gateway. A remote window uses the local paired CLI for bounded requests. It never opens a remote data directory, accepts a raw server override, or falls back to local credentials when the paired target fails.

## Work safely

**Connections.** Inspect the account and host before changing anything. Only the account owner can reauthorize through its protected handoff. An authorized manager can propose an HTTP endpoint by short name and URL. Registration choices that need private credentials remain on the operator CLI. Review an existing connection's tool access in its detail view. Catalog refresh on a member's behalf requires management permission and the reviewed shared account. A member's private binding cannot replace the shared catalog.

**Requests.** Browser approvals and change proposals created while the console is enabled are discoverable by eligible reviewers until they expire. Selecting a request opens its normal one-use approval page. A proposal still needs the associated management or publishing permission. Members cannot review their own submissions. Check the requested action, requester and account, then decide once. If a write loses its response, check the upstream result before doing it again.

**Skills.** Only visible standalone skills are listed here. A publisher can compare the previous revision, edit `SKILL.md` while preserving the other files, or request retirement. An edit uses the exact revision originally opened. A concurrent change keeps your draft and displays the new server version. Copy any text you want to keep before selecting **Use latest version**. Drafts survive resizing and a failed request within this tab. They are intentionally held only in memory. After approval, local copies update through [skill sync](operations.md). The console cannot report the state of every laptop.

**Sign out** revokes the current browser session. Cookies are Secure, HttpOnly and same-site. Browser operations require the canonical origin, current session and matching request token. The gateway rechecks permissions and device revocation. Paired sign-in sessions last at most 15 minutes. A shorter directory deadline also applies. To recover a lost device, revoke it from a trusted operator terminal.

## Verify and measure

Build with `cargo +stable build --locked`. Install Chrome and the pinned browser test dependencies with `npm --prefix tests/browser ci --ignore-scripts`. Run the mobile and laptop journeys from the repository root.

```sh
python3 tests/console_e2e.py target/debug/mlink target/console-e2e.json --terminal
```

For macOS, prepare the separate test bundle using the [window benchmark instructions](../desktop/bench/README.md). Add `--desktop /absolute/path/to/benchmark/Link.app/Contents/MacOS/Link` to the same command. It operates only on generated profiles, launches behind existing windows, and records labels and controls from the actual GPUI frame. It covers a local window and a paired window. Production builds exclude the driver.

For the size and idle study, build release binaries from `a9bcee1` and the console revision with the same toolchain. Run `python3 tests/console_cost.py /path/to/before /path/to/after target/console-cost.json`. On the test Apple silicon Mac the release change was 81,408 bytes, or 27,265 after gzip. Five fresh processes per condition gave median idle physical footprints of 5.01 MB before, 4.80 MB disabled and 4.93 MB enabled. The samples overlap. This measures the gateway alone and excludes the optional desktop and Chrome.
