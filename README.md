# Link

**Ultra-fast, sub-10MB Rust MCP runtime — everything your agent needs, drivable as code.**

Link is a single ~4 MB native Rust binary that runs TypeScript/JavaScript apps (`defineApp`), remote MCP servers (HTTP & stdio), OpenAPI 3.x specs, and GraphQL APIs behind **one MCP endpoint** (`/mcp` or stdio) with encrypted downstream credentials, host-locked secret handles, approvals/resume, and an interactive keyboard TUI.

No desktop shell, no Node/Bun runtime, no external database server. Just pure MCP + apps + CLI + TUI.

## Performance & Memory

Measured on macOS ARM64 (`cargo build --release`, stripped binary `4.1 MB`):

| Metric | Link (Rust) |
| --- | --- |
| Binary size (stripped) | **4.1 MB** |
| Idle physical footprint (`phys_footprint`) | **~3.0 MB** |
| Post-load physical footprint (after TS app deploy + QuickJS code mode) | **~4.0 MB** |
| Idle RSS (`ps -o rss=`, incl. dyld shared cache) | **~8.9 MB** |
| TypeScript tool call latency (`execute` + `call`) | **1–2 ms** |

How Link stays tiny:
- **Single-thread Tokio runtime** + up to 4 short-lived blocking threads (exit after 2s idle)
- **Ephemeral QuickJS runtimes** (`rquickjs`, capped heap, dropped + `malloc_zone_pressure_relief` / `malloc_trim` immediately after execution -> **0 B JS heap at idle**)
- **Bundled SQLite** in WAL mode with 128 KiB page cache, `mmap_size = 0`, and `PRAGMA shrink_memory`
- **Lazy outbound HTTP/TLS client** (`OnceLock<reqwest::Client>` -> 0 B TLS root bundle at idle)

## Install & Build

```sh
git clone https://github.com/novnski/link.git
cd link
cargo build --release
# Optional: strip symbols (~4.1 MB)
strip target/release/link
```

## Quick Start

### 1. Connect your MCP client

**Stdio (zero daemon needed — or auto-proxies to running daemon):**

```sh
claude mcp add link -- link mcp
```

**Streamable HTTP (local daemon or remote server):**

```sh
# Local background daemon
link service start --port 4312

# Or foreground on a server / Docker
link serve --bind 0.0.0.0 --port 4312 --approvals automatic

# Point any MCP client at:
# http://127.0.0.1:4312/mcp
```

### 2. Interactive TUI

```sh
link tui   # or simply `link` in an interactive terminal
```

Tabs: `1` Apps & Tools · `2` Execute (Code Mode Playground) · `3` Accounts · `4` Approvals · `5` Activity.
Press `?` for keybindings, `/` to filter tools (extended-grapheme Unicode-safe), `q` to quit cleanly.

### 3. Build & deploy a TypeScript app

Save `hello/index.ts`:

```ts
import { defineApp, router, query, object, string } from "apps";

export default defineApp(
  {},
  {
    tools: router({
      greet: query(
        { description: "Greet someone by name", input: object({ name: string().default("world") }) },
        async (_ctx, { name }) => ({ message: `Hello, ${name}!` }),
      ),
    }),
  },
);
```

Deploy and run it:

```sh
link apps create --name Hello --files ./hello
link search greet
link describe tools.hello.greet
link call tools.hello.greet --input '{"name":"Link"}'
link execute --code 'return await tools.hello.greet({ name: "Code Mode" })'
```

### 4. Import MCP servers, OpenAPI specs, or GraphQL APIs

```sh
# Remote Streamable HTTP MCP server
link apps import-mcp --name Linear --url https://mcp.linear.app/mcp --header "Authorization: Bearer $TOKEN"

# Local stdio MCP server
link apps import-mcp --name Filesystem --command npx --arg -y --arg @modelcontextprotocol/server-filesystem --arg /tmp

# OpenAPI 3.x spec (JSON or YAML, local file or URL)
link apps import-openapi --name Petstore --spec-url https://petstore3.swagger.io/api/v3/openapi.json

# GraphQL endpoint (auto-introspected)
link apps import-graphql --name Countries --endpoint https://countries.trevorblades.com/graphql
```

### 5. Host-locked downstream credentials (AES-256-GCM)

Declare a provider with `hosts: ["api.github.com"]`. App code only receives an opaque handle (`__link_secret_...`). Link substitutes the real decrypted secret in Rust **only** on requests targeting an allowed host, refuses any other host with `NetworkRefused`, and redacts echoed secrets in responses.

```sh
link accounts add --provider prv_... --label "GitHub PAT" --fields '{"token":"ghp_..."}' --host api.github.com
link accounts link --app github --requirement github --account acc_...
```

## MCP Tools

Link exposes 6 core MCP tools over Streamable HTTP (`/mcp`) and stdio (`link mcp`), supporting protocol versions `2026-07-28`, `2025-11-25`, `2025-06-18`, and `2025-03-26`:

- `skills` — list/read built-in (`link`, `code-mode`, `app-authoring`) and app-shipped skills
- `search` — ranked search across tool paths, descriptions, inputs, and account labels with namespace filter & pagination
- `describe` — full descriptions, TypeScript signatures, and fuzzy suggestions for missing paths
- `call` — direct single or batch tool calls with schema validation, defaults, and approval/elicitation pauses
- `execute` — sandboxed QuickJS code mode (`tools.<slug>.<tool>`, `tools.search`, `tools.search.describe`, `console.log`, native MCP media/resource block extraction, mid-program pause/resume)
- `resume` — continue paused `apr_...` / `elc_...` executions with `accept`, `decline`, or `cancel`

## CLI Reference

```
link [tui]                    Interactive Ratatui TUI (default on TTY)
link serve                    Run foreground MCP + HTTP server (local or remote)
link service start|stop|restart|status
link mcp                      Stdio MCP server (standalone or proxy to daemon)
link search [query]           Search tools
link describe <paths...>      Inspect full tool TypeScript signatures
link call [path]              Call one or more tools directly
link execute --code|--file    Run a JS code-mode program
link resume <request-id>      Resume a paused approval/elicitation
link skills                   List or read skills
link apps list|get|create|source|commit|deploy|rollback|history|copy|delete
link apps import-mcp|import-openapi|import-graphql
link accounts list|add|link|unlink|delete
link approvals list|decide
link activity                 Inspect recent tool call history
link schedules                List app background schedules
link status                   Server status, live RAM/RSS, app & tool counts
```

## Configuration

Flags override environment variables:

- `LINK_DATA_DIR` (default: `~/.link`)
- `LINK_BIND` (default: `127.0.0.1`)
- `LINK_PORT` (default: `4312`)
- `LINK_SERVER` (connect CLI to a remote Link server URL)
- `LINK_APPROVALS` (`model` | `automatic`, default: `model`)
- `LINK_ENCRYPTION_KEY` (64 hex chars; auto-generated in `keys.json` if omitted)
- `LINK_MCP_MAX_TOOL_CALLS` (default: `100`)
- `LINK_MCP_TIMEOUT_MS` (default: `300000`)
- `LINK_JS_MEMORY_MB` (default: `8`)

## Contributing

Check the [unassigned issues](https://github.com/novnski/link/issues?q=is%3Aissue+is%3Aopen+no%3Aassignee) and [open pull requests](https://github.com/novnski/link/pulls) before starting. Claim a ticket when you begin work. See [Contributing](CONTRIBUTING.md) for setup, checks and handoffs.

[Community guidelines](CODE_OF_CONDUCT.md) · [Security reports](SECURITY.md)

## License

[MIT](LICENSE)
