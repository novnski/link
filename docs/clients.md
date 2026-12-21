# Client setup and compatibility

## Start without a client

Add, authorize, inspect and test a service directly in Link. Read or create instructions in Skills. The Clients page separates optional setup guides, managed entries found on this computer and recent requests received by this gateway. An installed entry does not prove a connection. Built-in checks and installer probes are excluded from reported activity.

For a custom client, choose **Any MCP client**. Use `mlink --remote local mcp` on the gateway computer or `mlink --remote work mcp` on a device already paired as `work`. The generated example also preserves a non-default data directory. For Streamable HTTP use the displayed endpoint and the credential for that exact profile. Keep credentials in protected client settings, outside the URL. A web console cannot inspect a laptop’s files or discover its saved aliases.

A [legacy MCP client](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) can supply `clientInfo` in `initialize`. For [2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic) a client can supply `params._meta["io.modelcontextprotocol/clientInfo"]` on individual requests. Missing names appear as **Unknown client**. Names, versions and artwork are unverified labels. The authenticated member, device, selected profile and provider identity control access.

Link shows up to 50 recent observations from the last seven days for the current device or the local gateway. The observation log is capped at 4,096 entries and pruned on insert. It records a timestamp, reported label and version, operation, transport and caller context. The log excludes tool arguments, results and credentials. For the separate operator audit log see [workspace audit](operations.md#workspace-audit).

## Connect a second machine

Pair a device using the [private invitation workflow](operations.md#pair-a-second-machine). Give each device its own scoped credential. The following commands assume a paired remote named `work`. Select the clients you actually use.

```sh
mlink remote test work
mlink clients --remote work
mlink connect --remote work --guided
```

The guided flow accepts comma-separated client names and offers a recommended skills directory. Enter a directory for a managed install or leave it blank to fetch skills on demand. Review the target, paths and changed entries before confirming. Use the following form for an explicit plan.

```sh
mlink connect --remote work --client codex,antigravity --sync-skills "$HOME/.agents/skills" --skill standalone/runbook --dry-run
mlink connect --remote work --client codex,antigravity --sync-skills "$HOME/.agents/skills" --skill standalone/runbook
mlink connect --remote work --client cursor --on-demand
mlink disconnect cursor
```

The directory flag authorizes local installation. Add `--watch-skills` only if the selected bridge should maintain that selection. A normal installation is a one-time sync. An on-demand connection creates no skill files. Review unexpected scripts, permission changes and local modifications with [skills sync](operations.md#sync-selected-skills-to-a-coding-agent). Existing paths are preserved on conflicts.

Run a separate connect command for a different gateway, transport or profile. A paired bridge includes the stable CLI path, data directory, device's remote name and profile. Changing the default gateway cannot retarget it. Only the local Codex HTTP adapter uses `--transport http` and a client-managed `LINK_SERVER_TOKEN` environment variable. Named remotes use stdio and Link's credential store. No paired secret goes into the client file or command line.

If another gateway already manages Link for your agent, keep that connection and skip direct installation. Check the dry run for a conflicting entry or workspace override. An existing unmanaged server called `link` needs its owner's attention. Link preserves sibling entries, validates before writing and stores private backups under the selected Link data directory in `client/backups`. The installer rejects unsupported formats such as JSON with comments instead of silently rewriting them. A failed verification restores the original file contents. Disconnect skips unmanaged entries and refuses externally edited Link settings. Disconnecting the last configured consumer retires clean installations it created. Existing local skills and modified copies stay in place.

## Client matrix v1

The recorded checks used macOS, isolated homes, an HTTPS test CA and a paired workspace. Every adapter's generated command initialized Link, listed tools and read the same skill revision in a fresh process. “Config only” means those checks ran without the vendor's own app. It does not certify the app's parser or reload behavior.

| Client | Configuration and discovery | Observed acceptance | Refresh |
| --- | --- | --- | --- |
| [Codex](https://learn.chatgpt.com/docs/extend/mcp?surface=cli) 0.172.0 | `$CODEX_HOME/config.toml` or `~/.codex/config.toml`, `mcp_servers.link`, shared skills | [App server](https://learn.chatgpt.com/docs/app-server) listed tools and read a resource through the named stdio bridge and local HTTP. Disk skill discovery verified | Fresh process, explicit skills reload verified |
| [Antigravity](https://antigravity.google/docs/mcp/) CLI 1.5.29 | `~/.gemini/config/mcp_config.json`, `mcpServers.link` | CLI recognized the entry. ACP initialized it and listed tools. The clean CLI session required sign-in before chat | Fresh process verified for discovery |
| [Antigravity SDK](https://antigravity.google/docs/sdk/mcp/) 0.1.24 | Test passes the generated stdio command to the official SDK explicitly | A deterministic loopback protocol fixture invoked the read-only skills tool and obtained the exact published revision | Fresh SDK runtime |
| [Gemini CLI](https://geminicli.com/docs/tools/mcp-server/) 0.29.5 | `~/.gemini/settings.json`, `mcpServers.link` and [shared skills](https://geminicli.com/docs/cli/using-agent-skills/) | Native MCP handshake and skill description discovery | Fresh CLI invocation |
| [OpenCode](https://opencode.ai/docs/mcp-servers/) 2.5.1, classic 1.18.34 | `~/.config/opencode/opencode.json`, `mcp.servers.link` by default or `mcp.link` with `--opencode-format v1` | Both versions completed a handshake. V2 discovery runs asynchronously | Recheck MCP status after startup. [Skill paths](https://opencode.ai/docs/skills/) are documented, native discovery unverified |
| [Claude Code](https://code.claude.com/docs/en/mcp) | `~/.claude.json`, `mcpServers.link`, [skills](https://code.claude.com/docs/en/skills) under `~/.claude/skills` | Config only | Restart and verify |
| Claude Desktop | Platform configuration directory, `Claude/claude_desktop_config.json`, `mcpServers.link` | Config only. On-demand skill access | Restart and verify |
| Cursor | `~/.cursor/mcp.json`, `mcpServers.link`, shared skills | Config only | Restart and verify |
| [VS Code](https://code.visualstudio.com/docs/agent-customization/mcp-servers) | Platform configuration directory, `Code/User/mcp.json`, `servers.link` | Config only. Check the active user profile and agent harness | Restart and verify |
| [Zed](https://zed.dev/docs/ai/mcp) | `~/.config/zed/settings.json`, `context_servers.link`, [shared skills](https://zed.dev/docs/ai/skills) | Config only | Restart and verify |
| Windsurf | `~/.codeium/windsurf/mcp_config.json`, `mcpServers.link`, `~/.codeium/windsurf/skills` | Legacy layout, config only | Check the installed version and restart |

[Antigravity skills](https://antigravity.google/docs/skills/) under `~/.gemini/config/skills` take precedence over `~/.agents/skills`. Link checks for an existing same-name skill there. It reports the current workspace's `.agents/mcp_config.json` and the historical `~/.gemini/antigravity/mcp_config.json` without migrating either. Start setup from the intended workspace. Inspect any project-specific overrides before testing another project. For OpenCode use one major-version layout per home and check `opencode --version` in the shell that launches it.

Clients that already discover `~/.agents/skills` share the same files. A client-specific directory can use one managed link per skill or a verified copy with `--placement copy`. Automatic placement falls back to copies when links are unavailable. A link follows updates to the managed tree. A copy is a snapshot. Disconnect and reconnect to refresh an unmodified copy. Managed updates cannot revoke a file someone has copied elsewhere or instructions already loaded into a conversation.

## Reproduce or extend acceptance

```sh
cargo +stable build --locked
python3 tests/clients_e2e.py target/debug/mlink target/clients-e2e.json
```

For optional macOS client probes install the desired client binaries on PATH. Use an isolated environment for the SDK. No model, sign-in or hosted prompt is required.

```sh
uv venv --python 3.12 target/shared/client-study/agysdk
uv pip install --only-binary :all: --python target/shared/client-study/agysdk/bin/python google-antigravity==0.1.24
python3 tests/clients_e2e.py target/debug/mlink target/clients-real-e2e.json --real
```

For a client marked config only, use an isolated OS profile and a disposable gateway. Review the preview, connect, restart the client, locate Link, list the allowed tools and read `skill://standalone/runbook/SKILL.md`. Verify the revision against the gateway and repeat after a reference edit. Change the default remote and confirm the pinned session still uses the original account. Disconnect, relaunch and verify unrelated settings and skills. Record the app version, transport, reload steps, tool count and sanitized skill digest. Stop on unexpected consent, wrong scope, wrong origin or an unowned conflict.
