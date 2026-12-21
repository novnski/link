# Manage Link from another device

The browser console is off by default. Enable it on a trusted [HTTPS deployment](../deploy/compose/README.md) for personal use or an initialized team workspace. Set `LINK_WEB_CONSOLE=1` on the gateway and restart it. Unset the variable and restart to remove the console page and its API. Publish only the reverse proxy. Keep browser paths, queries, cookies and bodies out of logs.

## Choose your client

- **Browser** — Open `/console` on the gateway. Sign in with a two-minute code from `mlink --remote shared browser-login` or [organization sign-in](../deploy/identity/directory.md) if enabled. The private operator can issue a code with `mlink browser-login`. Enter the code only on the expected host. Never paste a gateway token into a URL.
- **Terminal** — Run `mlink --remote shared tui`. Press `2` for Connections and Enter to inspect the selection. Press `a` to test access, `u` to renew or `b` to start browser sign-in on the connecting machine when the account permits it. See [terminal shortcuts](terminal.md#keyboard-map).
- **macOS** — Use a [matching desktop build](../desktop/README.md) and `mlink --remote shared desktop`. The sidebar identifies the workspace and account. Press ⌘J on a paired gateway to open its browser console. Run `mlink desktop` for the local gateway. A paired window uses the local CLI and never falls back to local credentials when the selected server fails.

## Find your way around

Connections opens first. With no services, start by selecting a provider or pasting an MCP address. Home remains available on `1` for approvals and sign-in problems. Select the workspace in the header or choose **Gateway & session** in your profile or **More** on a phone. Each gateway has its own session. Enter another gateway’s HTTPS address and verify the hostname before opening its console in a new tab. Use distinct hostnames for separate gateways. Cookies are scoped to hosts and can span different ports on the same host.

| Page | Keyboard | What you can do |
| --- | --- | --- |
| Home | `1` | Review pending work or start setup |
| Connections | `2` | Filter services and tools, check access and manage your sign-in |
| Skills | `3` | Read shared instructions and compare revisions with publishing permission |
| Clients | `4` | Inspect reported requests, manual connection details, setup guides and active devices within your permissions |
| Approvals | `5` | Review eligible requests when you have review access |
| Activity | `6` | Read this tab’s changes or, with audit access, the 50 latest workspace events in the last 90 days |
| Settings | `7` | Change appearance or show technical details |

Use `/`, ⌘K or Ctrl+K to search across the items you can access. Use the arrow keys and Enter to open a result. Esc closes search, clears the active connection filter or moves back. Press `?` for shortcuts. On small screens use the bottom bar and **More** to reach other pages. **Back** returns from a detail screen to the prior list. The browser’s Back action also restores open filters and drafts within this tab. New history entries contain the section and a navigation counter.

## Work safely

**Connections.** Check the selected account before refreshing tools, renewing a token or signing in again. Only the account owner can reauthorize or cancel the provider handoff. Catalog refresh on a member’s behalf requires management permission and the reviewed shared account. A private account binding cannot replace the shared catalog. The personal operator can review and edit supported access rules in the browser. A paired user can inspect effective access. Use the authorized administration view for team grants.

**Setup.** A connection manager can select a service or supply a short name and MCP URL, check the current profile and run a read-only discovery test. Link reads metadata or lists tools without calling a business tool. If the catalog changes before submission, test it again. A provider that needs dynamic registration requires explicit consent. Use the operator CLI for private registration files. A personal operator can save and test directly. Shared additions require independent review. Use **Clients → Any MCP client** for manual stdio and HTTP settings. The local example must run on the gateway computer. Use the terminal or Mac app on the client computer to install a configuration. A hosted console cannot read or write a laptop’s files.

**Approvals.** Eligible reviewers see requests and proposals created while the console is enabled until they expire. Check the requester, account, destination and content. Select **Allow once** or **Decline** and confirm on the next screen. **Tool details** also offers session approval and cancellation. Input requests accept a JSON object. Never put provider credentials in a response. The original one-use handlers recheck the current permissions and request before recording the decision. Workflow requests use their dedicated review page. A proposal also requires the corresponding management or publishing grant. Members cannot review their own submissions. After an uncertain response, check the provider outcome before taking further action.

**Skills.** Only visible standalone skills appear. A publisher can compare the previous and current revisions, edit `SKILL.md` while preserving attachments, or request retirement. On a phone the two versions stack vertically. Unchanged metadata can be expanded. If another client edits the skill, Link keeps your draft and shows the new revision. **Use latest version** replaces the draft. **Keep my draft** retains your text for review against the newer revision. A shared change requires a different reviewer. Personal edits apply directly. Local copies update through [skill sync](operations.md#sync-selected-skills-to-a-coding-agent).

**Sessions.** Drafts stay in memory during navigation, resizing and a failed submission. Save a copy before leaving the page, reloading, signing out or letting the session expire. The only saved browser preferences are theme and technical detail visibility. Sign-out revokes the current session. Cookies are Secure, HttpOnly and same-site. The gateway checks the canonical origin, current session, request token and device access. Paired browser sessions last at most 15 minutes. A shorter directory deadline also applies. Revoke a lost device from a trusted operator terminal.

## Work with a team

In **Team administration**, eligible administrators can create teams and add people. The operator can also edit membership, invite an employee to an existing profile, review effective access and see which services and skills a person would keep or lose. Check the final summary before saving. A changed roster or rule set requires a new preview. An explicit block overrides another team’s grant. A review requirement still applies when another rule allows the tool.

For recurring access, accept the single-use code on the client computer. For browser-only access, use **Have an invitation?** on the gateway sign-in page. This consumes the invitation for one session of at most 15 minutes. A change to the member’s access can end that session earlier. A service identity cannot use a browser invitation.

Choose an account model before granting a service. **Individual sign-in** requires managed OAuth with an HTTPS callback. Each employee signs in separately. Removing their last account grant clears the saved Link login. **Company account** requires a credential provisioned by the operator and a visible account label. Provision a dedicated identity, then grant the team only its required tools. The provider still decides what that identity can do. A grant cannot override the profile ceiling.

For a private skill, choose **Share a copy**, inspect the full text for sensitive information, then copy it. Sign in to the work gateway separately. An authorized publisher can use **Skills → Import a copy** to paste `SKILL.md`, choose a team and submit it. Only the workspace owner can approve this combined publish-and-grant request. An existing name, a conflicting rule or a change to the audience blocks publication. Attachments, client files and tool grants are excluded.

## Verify and measure

Use Chrome, Node 24, Python 3.11+, OpenSSL and tmux. Run the commands from the repository root. Omit `--terminal` on systems without tmux.

```sh
cargo +stable build --locked
npm --prefix tests/browser ci --ignore-scripts
npm --prefix tests/browser run check
python3 tests/console_e2e.py target/debug/mlink target/console-e2e.json --terminal
```

For macOS, prepare the [separate test bundle](../desktop/README.md#verification) and add `--desktop "$PWD/desktop/target/journey/Link.app/Contents/MacOS/Link"`. The journey uses two disposable HTTPS gateways, a local test provider and independent browser users. It checks permission boundaries, a competing decision, a changed catalog, sign-in cancellation, renewal, offline edits and server readback. It writes a JSON receipt with sanitized accessibility snapshots, a sibling `.geometry.json` report and a `console/` directory of captures. The layout pass measures alignment, borders, focus, contrast, tab stability and minimum target sizes at 15 widths from 320 through 1536 CSS pixels in light and dark. It also checks a 2× phone viewport, enlarged text, custom text spacing, reduced motion and the focused field in a shortened viewport. Screenshots contain synthetic fixture data. Keep private browser profiles and production screenshots out of reports.

To measure release overhead, build the revision immediately before the console update and the new revision with the same toolchain. Run `python3 tests/console_cost.py /path/to/before /path/to/after target/console-cost.json --baseline 48f84af`. The observer rotates five fresh processes per condition on a Mac, recording binary sizes, checksums and idle physical footprint. The measurement covers the gateway alone and excludes the desktop and browser.

On the Apple silicon test Mac, this revision with bundled fonts and marks added 1,309,280 bytes to the release CLI relative to `48f84af`, or 856,857 bytes after gzip. The gateway’s median idle footprint was 5.01 MB on that baseline, 4.95 MB with the new console disabled and 4.96 MB with it enabled. The difference between modes is within run-to-run variation. These measurements cover all gateway changes between revisions. The [Mac app measurements](../desktop/bench/README.md) are separate.
