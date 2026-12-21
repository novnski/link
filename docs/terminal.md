# Link terminal

Start `mlink tui` in an interactive terminal. The terminal opens **Connections**. An empty installation offers the first service and a custom address. Press `1` for an overview of requests waiting for review, services needing sign-in and the latest change. Press `?` for help or `m` for all destinations. Move with the arrow keys or `j` and `k`. Open a selection with Enter. Esc returns to the preceding screen.

## Choose the workspace

Run `mlink --remote local tui` for this computer or `mlink --remote work tui` for a [paired device](operations.md#pair-a-second-machine). Press `g` or click the workspace name to switch for this session. The switcher leaves the CLI default untouched and clears the previous workspace’s selections, drafts and results. Check **Settings → Gateway details** for the endpoint, role, profile and local resource counts. Display preferences are stored per workspace in the private client directory.

From Personal, use **Add work access** to accept an invitation. For a private certificate authority, press `Ctrl+T` while entering the HTTPS address. Supply the absolute path to the operator’s public PEM certificate. The extra trust applies only to this saved gateway. The [CLI pairing command](operations.md#pair-a-second-machine) also supports `--ca-file`. **Browse together** reads a selected work catalog alongside your personal one. It sends no personal catalog to the server. Choosing a work item rechecks the pairing and opens the work profile. This view grants no cross-workspace permissions. Use the [explicit combined bridge](operations.md#combine-a-private-laptop-profile-with-a-shared-gateway) if a client needs access to both.

Local mode uses the registered service when available. `mlink --standalone tui` opens an independent engine for offline use. Run the service before renewing credentials. A paired device sees its allowed catalog and can renew only an authorized connection. Changing gateway-wide access, deleting local data or approving its own request requires a different operator context. A lost pairing clears the workspace view. Reconnect or choose another workspace explicitly.

## Save and test a service

1. In **Connections**, press `+`. Pick a preset, paste a custom MCP URL or supply a trusted local program as an absolute path or JSON argument list. Reviewing a local command can start the program on your computer. Shared gateways require an [isolated provider](../deploy/providers/README.md).
2. Check the address, registration details and discovered tools. Save the service. Complete sign-in when required. Some providers require [private client registration](operations.md#add-an-http-endpoint-by-url).
3. Choose **Test connection**. Link asks the provider for its tools without calling a business tool, enabling a client or overwriting the saved list. A first sign-in can show discovered tools before any catalog has been saved. Press `f` on the connection to save the current catalog.

## Connect an agent

This step is optional. **Clients → Any MCP client** shows the selected gateway’s stdio and HTTP settings. The [client guide](clients.md) explains the difference between configured entries and reported requests.

For a managed installation, use **Setup guides** or **Guided client setup**. Review the destination, profile and changes. **Test & connect** runs the MCP bridge before and after writing the entry. A new local profile starts read only. A paired installation uses the existing workspace profile. For browser consent use **Finish connecting** after sign-in. Reload the client as described in the [client matrix](clients.md).

## Manage instructions

Press `3` to read instructions and `+` to create your own. Managed profile grants and [sync](operations.md#sync-selected-skills-to-a-coding-agent) are optional. For **Share a copy**, select a personal standalone skill and a paired workspace where you can publish. Check the destination team and every line of `SKILL.md`. The copy requires an independent workspace owner’s approval. Attachments stay on this computer. Sharing a skill never grants tool permissions.

## Appearance

Icons come from the [bundled artwork](../src/library/art/NOTICE.txt). Direct Kitty and Ghostty terminals can show inline PNGs with the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/). In other compatible terminals you can explicitly set `LINK_TUI_ICONS=kitty`. Multiplexers, `NO_COLOR` and unsupported terminals retain text labels. Press `i` to turn images off and `t` to switch between light and dark. Use `o` on a saved local connection to choose a known mark, `auto` or `generic`.

## Keyboard map

| Key | Destination or action |
| --- | --- |
| `1` · `2` · `3` · `4` | Overview · Connections · Skills · Clients |
| `5` · `6` · `7` | Approvals · Activity · Settings |
| `8` · `9` · `0` | Apps & Tools · Execute · Accounts |
| `/` · `Ctrl+F` | Search the workspace · filter one service, skill list or app |
| `Tab` · `Shift+Tab` | Next or previous control |
| `Home` · `End` · `PgUp` · `PgDn` | Jump to a boundary or move through long content |
| `r` · `g` · `m` | Reload · switch workspace · open the navigation menu |
| `+` · `t` · `i` | Add on the current library tab · change theme · toggle inline icons |
| `q` · `Ctrl+C` | Quit outside an editor · interrupt from any screen |

Press `2`, choose a service and press Enter or → to browse its tools. ← or Esc returns. Open **Tool details** to inspect the full path, signature and policy. Changed definitions show both versions. On a saved local connection or tool press `p`, select `1` Always run, `2` Require approval, `3` Blocked or `4` Inherit and press Enter to save. Esc cancels. A newer change from another client requires fresh review.

| Context | Keys |
| --- | --- |
| Connections | `a` tests access or opens sign-in. `f` refreshes tools, `u` renews, `b` opens browser sign-in and `x` cancels pending sign-in. `o` changes the local icon |
| Approvals | `a` once, `s` session, `w` always, `x` decline, `c` clear session grants. Review the final selection and confirm explicitly |
| Input requests | Enter a JSON object matching the requested fields. Never put provider credentials in the answer |
| Apps & Tools | ↑ ↓ select an app, `[` and `]` select a tool, Enter loads its call into Execute |
| Execute | `e` edits, `Ctrl+U` clears, `Ctrl+R` runs. Enter runs while editing. Esc returns to output navigation and `x` runs the current draft |
| Apps & Tools or Accounts | `d` opens deletion confirmation. Check the target and press `y` to delete or `n` to cancel |

The UI uses the terminal’s font. Width, shaping and joined emoji rendering depend on the emulator. Text edits use extended grapheme clusters. Bracketed paste never submits the program. Narrow windows collapse the sidebar and stack status labels below the item. Set `NO_COLOR=1` for a monochrome session.
