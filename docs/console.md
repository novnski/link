# Manage a shared gateway from another device

The browser console is off by default. Enable it on a trusted [HTTPS deployment](../deploy/compose/README.md) with an initialized workspace. Set `LINK_WEB_CONSOLE=1` on the gateway and restart it. Unset the variable and restart to remove the console page and its API. Publish only the reverse proxy. Keep browser paths, queries, cookies and bodies out of logs.

## Choose your client

- **Browser** — Open `/console` on the gateway. Sign in with a two-minute code from `mlink --remote shared browser-login` or [organization sign-in](../deploy/identity/directory.md) if enabled. The private operator can issue a code with `mlink browser-login`. Enter the code only on the expected host. Never paste a gateway token into a URL.
- **Terminal** — Run `mlink --remote shared tui`. Press `2` for Connections and Enter to inspect the selection. Press `a` to renew or `b` to start browser sign-in on the connecting machine when the account permits it. See [terminal shortcuts](terminal.md#keyboard-map).
- **macOS** — Use a [matching desktop build](../desktop/README.md) and `mlink --remote shared desktop`. The sidebar identifies the workspace and account. Press ⌘J on a paired gateway to open its browser console. Run `mlink desktop` for the local gateway. A paired window uses the local CLI and never falls back to local credentials when the selected server fails.

## Find your way around

Home lists actionable approvals and services needing attention. Select the workspace at the top of the sidebar or on the phone toolbar to switch. Each gateway has its own session. Enter another gateway’s HTTPS address and verify the hostname before opening its console in a new tab. Use distinct hostnames for separate gateways. Cookies are scoped to hosts and can span different ports on the same host.

| Page | Keyboard | What you can do |
| --- | --- | --- |
| Home | `1` | Review pending work or start setup |
| Connections | `2` | Filter services and tools, check access and manage your sign-in |
| Skills | `3` | Read shared instructions and compare revisions with publishing permission |
| Agents | `4` | Check your device and profile. Owners and delegated administrators can also see the active workspace roster |
| Approvals | `5` | Review eligible requests when you have review access |
| Activity | `6` | Read this tab’s changes or, with audit access, the 50 latest workspace events in the last 90 days |
| Settings | `7` | Change appearance or show technical details |

Use `/`, ⌘K or Ctrl+K to search across the items you can access. Use the arrow keys and Enter to open a result. Esc closes search, clears the active connection filter or moves back. Press `?` for shortcuts. On small screens use the bottom bar and **More** to reach other pages. **Back** returns from a detail screen to the prior list. The browser’s Back action also restores open filters and drafts within this tab. New history entries contain the section and a navigation counter.

## Work safely

**Connections.** Check the selected account before refreshing tools, renewing a token or signing in again. Only the account owner can reauthorize or cancel the provider handoff. Catalog refresh on a member’s behalf requires management permission and the reviewed shared account. A private account binding cannot replace the shared catalog. A browser can inspect tool access. Use an authorized local client to change global rules.

**Setup.** A connection manager can select a service or supply a short name and MCP URL, check the current profile and run a read-only discovery test. Link reads metadata or lists tools without calling a business tool. If the catalog changes before submission, test it again. A provider that needs dynamic registration requires explicit consent. Use the operator CLI for private registration files. Adding a service requires independent review. Use the terminal or Mac app on the agent’s computer to write its configuration.

**Approvals.** Eligible reviewers see requests and proposals created while the console is enabled until they expire. Check the requester, account, destination and content. Select **Allow once** or **Decline** and confirm on the next screen. **Tool details** also offers session approval and cancellation. Input requests accept a JSON object. Never put provider credentials in a response. The original one-use handlers recheck the current permissions and request before recording the decision. Workflow requests use their dedicated review page. A proposal also requires the corresponding management or publishing grant. Members cannot review their own submissions. After an uncertain response, check the provider outcome before taking further action.

**Skills.** Only visible standalone skills appear. A publisher can compare the previous and current revisions, edit `SKILL.md` while preserving attachments, or request retirement. On a phone the two versions stack vertically. Unchanged metadata can be expanded. If another client edits the skill, Link keeps your draft and shows the new revision. **Use latest version** replaces the draft. **Keep my draft** retains your text for review against the newer revision. A different reviewer must approve the change. Local copies update through [skill sync](operations.md).

**Sessions.** Drafts stay in memory during navigation, resizing and a failed submission. Save a copy before leaving the page, reloading, signing out or letting the session expire. The only saved browser preferences are theme and technical detail visibility. Sign-out revokes the current session. Cookies are Secure, HttpOnly and same-site. The gateway checks the canonical origin, current session, request token and device access. Paired browser sessions last at most 15 minutes. A shorter directory deadline also applies. Revoke a lost device from a trusted operator terminal.

## Verify and measure

Use Chrome, Node 24, Python 3.11+, OpenSSL and tmux. Run the commands from the repository root. Omit `--terminal` on systems without tmux.

```sh
cargo +stable build --locked
npm --prefix tests/browser ci --ignore-scripts
npm --prefix tests/browser run check
python3 tests/console_e2e.py target/debug/mlink target/console-e2e.json --terminal
```

For macOS, prepare the [separate test bundle](../desktop/README.md#verification) and add `--desktop "$PWD/desktop/target/journey/Link.app/Contents/MacOS/Link"`. The journey uses two disposable HTTPS gateways, a local test provider and independent browser users. It checks permission boundaries, a competing decision, a changed catalog, sign-in cancellation, renewal, offline edits and server readback. It writes a JSON receipt with sanitized accessibility snapshots and a sibling `console/` directory of captures at 360, 390, 768, 1024 and 1240 pixels. Screenshots contain synthetic fixture data. Keep private browser profiles and production screenshots out of reports.

To measure release overhead, build the revision immediately before the console update and the new revision with the same toolchain. Run `python3 tests/console_cost.py /path/to/before /path/to/after target/console-cost.json --baseline ce33447`. The observer rotates five fresh processes per condition on a Mac, recording binary sizes, checksums and idle physical footprint. The measurement covers the gateway alone and excludes the desktop and browser.

On the Apple silicon test Mac, the unified console added 85,888 bytes to the release CLI relative to `ce33447`, or 30,968 bytes after gzip. Median idle gateway footprint was 5.06 MB before this change, 4.98 MB with the new console disabled and 4.93 MB with it enabled. The samples overlap.
