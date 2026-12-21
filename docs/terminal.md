# Link terminal

Start `mlink tui` in an interactive terminal. The default view is Home. It shows requests waiting for review, services that need sign-in and the most recent change. An empty installation offers first setup. Press `?` for help or `m` for all destinations. Move with the arrow keys or `j` and `k`. Open a selection with Enter. Esc returns to the preceding screen.

## Choose the workspace

Run `mlink --remote local tui` for this computer or `mlink --remote work tui` for a [paired device](operations.md#pair-a-second-machine). Press `g` or click the workspace name to switch for this session. The switcher leaves the CLI default untouched and clears the previous workspace’s selections, drafts and results. Check **Settings → Gateway details** for the endpoint, role, profile and local resource counts. Technical detail preferences are stored by workspace in the private client directory.

Local mode uses the registered service when available. `mlink --standalone tui` opens an independent engine for offline use. Run the service before renewing credentials. A paired device sees its allowed catalog and can renew only an authorized connection. Changing gateway-wide access, deleting local data or approving its own request requires a different operator context. A lost pairing clears the workspace view. Reconnect or choose another workspace explicitly.

## Connect an agent

1. Choose **Connect your first service** on Home or **Add a connection** in Connections. Pick an existing service, one of the provider addresses or a custom MCP URL. Discovery reads metadata before saving. For a local program, supply an absolute path or a JSON array containing the executable and its arguments. Only use trusted programs. Shared gateways require an [isolated provider](../deploy/providers/README.md).
2. Pick an agent. Review the destination file and permissions. Existing unmanaged or externally edited entries must be resolved by their owner. For a provider requiring browser consent, save the provider, complete sign-in and return to **Finish connecting**. Providers that require manual registration need the [private OAuth setup](operations.md#add-an-http-endpoint-by-url).
3. Choose **Test & connect**. Link uses the agent’s MCP bridge to read a real tool description before and after saving the entry. This checks discovery and permissions without calling a business tool. A newly managed local profile starts read only. Paired setup uses all services granted to the selected workspace profile. After connecting, reload the agent as described in the [client matrix](clients.md).

In **Agents**, select a managed profile to grant or remove services. Allowing changes applies the service’s tool policies. In **Skills**, inspect instructions before granting them to an eligible agent. Granting instructions does not grant tool access. Skills remain on demand unless you [choose a sync directory](operations.md#sync-selected-skills-to-a-coding-agent).

## Keyboard map

| Key | Destination or action |
| --- | --- |
| `1` · `2` · `3` · `4` | Home · Connections · Skills · Agents |
| `5` · `6` · `7` | Approvals · Activity · Settings |
| `8` · `9` · `0` | Apps & Tools · Execute · Accounts |
| `/` · `Ctrl+F` | Search the workspace · filter one service, skill list or app |
| `Tab` · `Shift+Tab` | Next or previous control |
| `Home` · `End` · `PgUp` · `PgDn` | Jump to a boundary or move through long content |
| `r` · `g` · `m` | Reload · switch workspace · open the navigation menu |
| `q` · `Ctrl+C` | Quit outside an editor · interrupt from any screen |

Press `2`, choose a service and press Enter or → to browse its tools. ← or Esc returns. Open **Tool details** to inspect the full path, signature and policy. Changed definitions show both versions. On a saved local connection or tool press `p`, select `1` Always run, `2` Require approval, `3` Blocked or `4` Inherit and press Enter to save. Esc cancels. A newer change from another client requires fresh review.

| Context | Keys |
| --- | --- |
| Connections | `f` refreshes tools, `a` renews, `b` opens browser sign-in and `x` cancels pending sign-in when supported |
| Approvals | `a` once, `s` session, `w` always, `x` decline, `c` clear session grants. Review the final selection and confirm explicitly |
| Input requests | Enter a JSON object matching the requested fields. Never put provider credentials in the answer |
| Apps & Tools | ↑ ↓ select an app, `[` and `]` select a tool, Enter loads its call into Execute |
| Execute | `e` edits, `Ctrl+U` clears, `Ctrl+R` runs. Enter runs while editing. Esc returns to output navigation and `x` runs the current draft |
| Apps & Tools or Accounts | `d` opens deletion confirmation. Check the target and press `y` to delete or `n` to cancel |

The UI uses the terminal’s font. Width, shaping and joined emoji rendering depend on the emulator. Text edits use extended grapheme clusters. Bracketed paste never submits the program. Narrow windows collapse the sidebar and stack status labels below the item. Set `NO_COLOR=1` for a monochrome session.
