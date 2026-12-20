# Link

**One local gateway for apps, tools and agents.**

Link runs JavaScript and TypeScript apps, MCP providers over HTTP and stdio, OpenAPI 3.x specs and GraphQL APIs. Use the CLI, the terminal UI or the optional [GPUI desktop app](desktop/README.md) to work with the same service. The Rust gateway runs without a desktop process or a separate database server.

[Build](#install--build) · [Manage connections](#2-manage-connections) · [Migrate a profile](docs/operations.md) · [Contribute](CONTRIBUTING.md)

## Performance & Memory

The release build on macOS ARM64 measured about 4.5 MiB for the stripped CLI and gateway binary. The gateway's physical footprint was about 3.5 MiB just after startup and 8 MiB after a mixed workload. RSS includes shared pages and was about 16 MiB after load. These numbers exclude downstream processes.

The optional [GPUI desktop](desktop/README.md) exits when its last window closes. On macOS ARM64 its measured physical footprint peaked at **13.68 MB** across twelve signed package launches and **15.25 MB** during a longer 3,000-tool interaction run. These are process measurements on one machine. The [desktop memory check](desktop/bench/README.md) enforces a 20,000,000-byte peak budget in the test and reports RSS separately.

In the [repeatable loopback check](tests/README.md), four clients made 1,000 searches over 300 synthetic tools. Half used code mode. One release run measured 1.20 ms median and 1.98 ms p95, with a 1.63 ms first lookup. Results depend on hardware, profile and provider latency.

Link keeps a bounded index of public tool metadata and reads full schemas on demand. The gateway uses short-lived QuickJS runtimes, a small SQLite page cache, lazy HTTP initialization and expiring upstream sessions.

## Install & Build

Use current stable Rust and a C toolchain. The desktop builds separately.

```sh
git clone https://github.com/novnski/link.git
cd link
cargo build --locked --release
./target/release/link --version
```

The examples assume the built executable is first on your PATH. Run `export PATH="$PWD/target/release:$PATH"` in the current shell to try it. Some systems already have a utility named `link`.

## Quick Start

### 1. Connect your MCP client

```sh
link service start --port 4312
link service status
link mcp
```

Use `link mcp` as the stdio client command. It proxies to the running service. Use `link --standalone mcp` for explicit in-process operation on an isolated profile.

For HTTP, point the client at `http://127.0.0.1:4312/mcp` with a bearer credential from the profile's private `gateway.token` file. Keep the token in the client's protected configuration. See [operations and recovery](docs/operations.md) before importing a profile or configuring a login service.

### 2. Manage connections

```sh
link connections
link auth status
link tui
link desktop    # macOS, after installing Link.app
```

**Connections** opens by default when saved profiles exist. Press **6** to return to it. Use **/** to filter, **← / →** to switch panes and **Enter** to inspect a tool. Press **p** to set access, **f** to refresh discovery, **a** to renew, **b** for browser sign-in or **x** to cancel a pending login. The other tabs cover apps, code execution, accounts, approvals and activity. Press **?** for help.

The desktop and terminal show the same effective access rules and last successful renewal. The connection browser currently covers saved gateway profiles. Native app imports appear in **Apps & Tools** and `link apps list`.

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
link apps import-mcp --name Example --url https://example.org/mcp

# Local stdio MCP server
link apps import-mcp --name ExampleLocal --command /path/to/trusted-server

# OpenAPI 3.x spec (JSON or YAML, local file or URL)
link apps import-openapi --name Petstore --spec-url https://petstore3.swagger.io/api/v3/openapi.json

# GraphQL endpoint (auto-introspected)
link apps import-graphql --name Countries --endpoint https://countries.trevorblades.com/graphql
```

### 5. Host-locked downstream credentials (AES-256-GCM)

Declare a provider with `hosts: ["api.github.com"]`. App code only receives an opaque handle (`__link_secret_...`). Link substitutes the real decrypted secret in Rust **only** on requests targeting an allowed host, refuses any other host with `NetworkRefused`, and redacts echoed secrets in responses.

```sh
link accounts add --provider prv_... --label "Example" --fields-file /path/to/private-fields.json --host api.github.com
link accounts link --app github --requirement github --account acc_...
```

## MCP Tools

Link exposes 6 core MCP tools over Streamable HTTP (`/mcp`) and stdio (`link mcp`), supporting protocol versions `2026-07-28`, `2025-11-25`, `2025-06-18`, and `2025-03-26`:

- `skills` — list/read built-in (`link`, `code-mode`, `app-authoring`) and app-shipped skills
- `search` — ranked search across tool paths, descriptions, inputs, and account labels with namespace filter & pagination
- `describe` — full descriptions, TypeScript signatures, and fuzzy suggestions for missing paths
- `call` — direct calls with schema validation and defaults. Batches run up to four independent calls concurrently and return results in input order. Resume each paused item separately with its own `requestId`.
- `execute` — sandboxed QuickJS code mode (`tools.<slug>.<tool>`, `tools.search`, `tools.search.describe`, `console.log`, native MCP media/resource block extraction, mid-program pause/resume)
- `resume` — continue paused `apr_...` / `elc_...` executions with `accept`, `decline`, or `cancel`

## CLI Reference

```
link [tui]                    Interactive Ratatui TUI (default on TTY)
link serve                    Run foreground MCP + HTTP server (local or remote)
link service start|stop|restart|status
link service install|uninstall  macOS login service
link desktop                    Open the local GPUI app
link connections                Saved connection inventory
link auth status|refresh|cancel  Inspect or renew credentials
link refresh <connection>       Rediscover tools
link access <target> [action]   Inspect or change access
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
- `LINK_BIND` (alias `LINK_HOST_BIND`, default: `127.0.0.1`)
- `LINK_PORT` (default: `4312`)
- `LINK_SERVER` (connect CLI to a remote Link server URL)
- `LINK_SERVER_TOKEN` (bearer for an explicitly configured server)
- `LINK_ALLOW_PRIVATE_HOSTS` (comma-separated exact hosts or IPs for deliberate private HTTP connections, empty by default)
- `LINK_ACTIVITY=off` (disable local call history, set by the macOS login service)
- `LINK_APPROVALS` (alias `LINK_APPROVAL_MODE`, `model` | `automatic`, default: `model`)
- `LINK_ENCRYPTION_KEY` (64 hex chars; auto-generated in `keys.json` if omitted)
- `LINK_MCP_MAX_TOOL_CALLS` (default: `100`)
- `LINK_MCP_TIMEOUT_MS` (default: `300000`)
- `LINK_JS_MEMORY_MB` (default: `8`)

## Contributing

Check the [unassigned issues](https://github.com/novnski/link/issues?q=is%3Aissue+is%3Aopen+no%3Aassignee) and [open pull requests](https://github.com/novnski/link/pulls) before starting. Claim a ticket when you begin work. See [Contributing](CONTRIBUTING.md) for setup, checks and handoffs.

[Community guidelines](CODE_OF_CONDUCT.md) · [Security reports](SECURITY.md)

## License

[MIT](LICENSE)
