<p align="center">
  <a href="https://github.com/novnski/link"><img src="https://raw.githubusercontent.com/novnski/link/main/assets/link.png" width="108" height="108" alt="Link Router"></a>
</p>

<h1 align="center">Link</h1>

<p align="center"><strong>One MCP gateway for your tools and APIs.</strong></p>

<p align="center">
  <a href="https://github.com/novnski/link/actions/workflows/ci.yml"><img alt="Build and test status" src="https://img.shields.io/github/actions/workflow/status/novnski/link/ci.yml?branch=main&amp;label=CI&amp;logo=githubactions&amp;logoColor=white&amp;labelColor=24272b"></a>
  <a href="https://github.com/novnski/link/releases/latest"><img alt="Latest GitHub release" src="https://img.shields.io/github/v/release/novnski/link?logo=github&amp;label=release&amp;labelColor=24272b&amp;color=59616a"></a>
  <a href="https://www.npmjs.com/package/@novnski/link"><img alt="npm version" src="https://img.shields.io/npm/v/%40novnski%2Flink?logo=npm&amp;logoColor=white&amp;label=npm&amp;labelColor=24272b&amp;color=59616a"></a>
  <a href="https://github.com/novnski/homebrew-tap"><img alt="Homebrew tap" src="https://img.shields.io/badge/Homebrew-tap-59616a?logo=homebrew&amp;logoColor=white&amp;labelColor=24272b"></a>
  <a href="https://github.com/novnski/link/blob/main/LICENSE"><img alt="MIT license" src="https://img.shields.io/github/license/novnski/link?label=license&amp;labelColor=24272b&amp;color=59616a"></a>
</p>

<p align="center">
  <a href="#install--build">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#cli-reference">CLI</a> ·
  <a href="#performance--memory">Benchmarks</a> ·
  <a href="https://github.com/novnski/link/blob/main/docs/operations.md">Docs</a>
</p>

Connect your agent to Link once. Add MCP servers, OpenAPI specs, GraphQL APIs, or your own TypeScript tools as you go. Link handles discovery, credentials, and approvals across clients.

The local gateway, CLI, and terminal UI run from one Rust executable, `mlink`. The [macOS desktop app](desktop/README.md) is optional.

## Install & build

**Homebrew** · macOS and Linux

```sh
brew install novnski/tap/link
```

**npm** · Node.js 22+ · macOS, Linux, Windows

```sh
npm install -g @novnski/link
```

Try it without a global install using `npx @novnski/link --version`.

**Shell installer** · macOS and Linux

```sh
curl -fsSL https://github.com/novnski/link/releases/latest/download/link-installer.sh | sh
```

[Download native binaries and checksums](https://github.com/novnski/link/releases/latest) for Apple Silicon and Intel Macs, glibc Linux on ARM64 and x64, and Windows x64.

<details>
<summary><strong>Build from source</strong></summary>

Use stable Rust and a C toolchain. The desktop builds separately.

```sh
git clone https://github.com/novnski/link.git
cd link
cargo build --locked --release
./target/release/mlink --version
export PATH="$PWD/target/release:$PATH"
```

</details>

<details>
<summary><strong>Upgrade an existing installation</strong></summary>

Use `brew upgrade novnski/tap/link` or reinstall with `npm install -g @novnski/link@latest`. Stop the service first on Windows. Restart the gateway after updating.

To run a shared gateway on one Linux server, follow the [Docker Compose and Caddy guide](deploy/compose/README.md). It covers one-time setup, pairing, persistent storage, upgrades and recovery.

Moving from the old `link` executable? Your profile stays in `~/.link`. Follow the [upgrade guide](docs/operations.md#upgrade-the-cli) to update saved commands and macOS login jobs.

</details>

## Quick start

Run an isolated JavaScript expression to check your installation. Look for `"value":42` in the result.

```sh
mlink --standalone execute --code 'return 6 * 7'
```

### 1. Connect your MCP client

Start the gateway and check the address it reports.

```sh
mlink service start --port 4312
mlink service status
```

For clients that use `mcpServers`, add the following entry to your configuration. The client launches `mlink mcp` and connects to your running gateway.

```json
{
  "mcpServers": {
    "link": {
      "command": "mlink",
      "args": ["mcp"]
    }
  }
}
```

For Codex or Cursor, preview the configuration change with `mlink connect --client codex,cursor --dry-run`. Remove `--dry-run` to save and verify it.

For Streamable HTTP, use `http://127.0.0.1:4312/mcp` and store the bearer token from your profile's private `gateway.token` file in the client's protected configuration. See [operations and recovery](docs/operations.md).

### 2. Manage connections

```sh
mlink connections
mlink auth status
mlink tui
```

Open **Connections** with `6`. Use `/` to filter, the arrow keys to switch panes, and Enter to inspect a tool. Press `p` to set access or `?` for all shortcuts.

On macOS, `mlink desktop` opens the separately installed Link.app. The desktop and terminal share the gateway's access rules and sign-in state. Native app imports appear in **Apps & Tools** and `mlink apps list`.

### 3. Build a TypeScript tool

Save this example as `hello/index.ts`.

```ts
import { defineApp, router, query, object, string } from "apps";

export default defineApp(
  {},
  {
    tools: router({
      greet: query(
        {
          description: "Greet someone by name",
          input: object({ name: string().default("world") }),
        },
        async (_ctx, { name }) => ({ message: `Hello, ${name}!` }),
      ),
    }),
  },
);
```

Deploy the app, find the tool, then call it directly or from JavaScript.

```sh
mlink apps create --name Hello --files ./hello
mlink search greet
mlink describe tools.hello.greet
mlink call tools.hello.greet --input '{"name":"Link"}'
mlink execute --code 'return await tools.hello.greet({ name: "Code Mode" })'
```

### 4. Import MCP servers, OpenAPI specs, or GraphQL APIs

```sh
# Remote Streamable HTTP MCP server
mlink apps import-mcp --name Example --url https://example.org/mcp

# Local stdio MCP server
mlink apps import-mcp --name ExampleLocal --command /path/to/trusted-server

# OpenAPI 3.x spec (JSON or YAML, local file or URL)
mlink apps import-openapi --name Petstore --spec-url https://petstore3.swagger.io/api/v3/openapi.json

# GraphQL endpoint (auto-introspected)
mlink apps import-graphql --name Countries --endpoint https://countries.trevorblades.com/graphql
```

### 5. Restrict where credentials can be sent

Declare a provider with `hosts: ["api.github.com"]`. The app receives an opaque handle. Link stores credentials using AES-256-GCM and substitutes the secret only when a request targets an allowed host. It refuses other destinations with `NetworkRefused` and redacts echoed secrets in responses.

```sh
mlink accounts add --provider prv_... --label "Example" --fields-file /path/to/private-fields.json --host api.github.com
mlink accounts link --app github --requirement github --account acc_...
```

## MCP tools

Agents use the same six tools over stdio and Streamable HTTP. Link supports protocol versions `2026-07-28`, `2025-11-25`, `2025-06-18`, and `2025-03-26`.

| Tool | Purpose |
| --- | --- |
| `skills` | Read built-in guides and instructions shipped by installed apps. |
| `search` | Find tools by path, description, input, or account label. |
| `describe` | Load full schemas and TypeScript signatures for selected tools. |
| `call` | Validate inputs and run a tool or a batch of calls, up to four at a time. |
| `execute` | Combine tools in sandboxed JavaScript with `tools.search` and `tools.<app>.<tool>`. |
| `resume` | Continue a paused call after approval or a request for input. |

## CLI reference

| Task | Commands |
| --- | --- |
| Open a UI | `mlink tui` · `mlink desktop` |
| Manage the gateway | `mlink service start` · `stop` · `restart` · `status` |
| Configure a macOS login job | `mlink service install` · `mlink service uninstall` |
| Run in the foreground | `mlink serve` · `mlink --standalone mcp` |
| Configure clients | `mlink clients` · `mlink connect` · `mlink disconnect` |
| Inspect connections | `mlink connections` · `mlink auth status` · `mlink refresh <connection>` |
| Discover tools | `mlink search [query]` · `mlink describe <paths...>` · `mlink skills` |
| Run tools | `mlink call <path>` · `mlink execute --file <path>` · `mlink resume <id>` |
| Manage apps and accounts | `mlink apps` · `mlink accounts` · `mlink keys` |
| Review access | `mlink access <target>` · `mlink approvals list` · `mlink activity` |
| Inspect the service | `mlink status` · `mlink schedules` |

Use `mlink --help` or append `--help` to any command for all options.

## Performance & memory

| Measurement | Observed result |
| --- | --- |
| Stripped CLI and gateway on Apple Silicon | About 4.5 MiB in the benchmark build |
| Gateway physical footprint | About 3.5 MiB at startup and 8 MiB after a mixed workload |
| Loopback search latency | 1.20 ms median · 1.98 ms p95 · 1.63 ms first lookup |
| Optional macOS desktop peak | 13.68 MB across 12 launches · 15.25 MB during a 3,000-tool run |

The [loopback benchmark](tests/README.md) used four clients, 1,000 searches, and 300 synthetic tools. Half the requests used code mode. Physical footprint excludes downstream processes. RSS includes shared pages and reached about 16 MiB after load. The [desktop check](desktop/bench/README.md) reports the desktop process separately. Results vary by machine, profile, and workload.

Link keeps a bounded tool index, loads schemas on demand, and uses short-lived QuickJS runtimes, a small SQLite page cache, and expiring upstream sessions.

## Configuration

Command-line flags take precedence over environment variables.

- `LINK_DATA_DIR` (default: `~/.link`)
- `LINK_BIND` (alias `LINK_HOST_BIND`, default: `127.0.0.1`)
- `LINK_PORT` (default: `4312`)
- `LINK_SERVER` (connect CLI to a remote Link server URL)
- `LINK_SERVER_TOKEN` (bearer for an explicitly configured server)
- `LINK_PUBLIC_URL` and `LINK_TRUSTED_PROXIES` (optional [HTTPS proxy boundary](docs/operations.md#serve-behind-a-tls-proxy))
- `LINK_GATEWAY_TOKEN_FILE` or `LINK_GATEWAY_TOKEN` (private control credential supplied to the server)
- `LINK_ALLOW_PRIVATE_HOSTS` (comma-separated exact hosts or IPs for deliberate private HTTP connections, empty by default)
- `LINK_ACTIVITY=off` (disable local call history, set by the macOS login service)
- `LINK_APPROVALS` (alias `LINK_APPROVAL_MODE`, `model` | `automatic`, default: `model`)
- `LINK_ENCRYPTION_KEY` (64 hex characters for an explicit key, see [key storage](docs/operations.md#client-access-and-profile-keys))
- `LINK_MCP_MAX_TOOL_CALLS` (default: `100`)
- `LINK_MCP_TIMEOUT_MS` (default: `300000`)
- `LINK_JS_MEMORY_MB` (default: `8`)

## Contributing

Check the [unassigned issues](https://github.com/novnski/link/issues?q=is%3Aissue+is%3Aopen+no%3Aassignee) and [open pull requests](https://github.com/novnski/link/pulls) before starting. Claim a ticket when you begin work. See [Contributing](CONTRIBUTING.md) for setup, checks and handoffs.

[Community guidelines](CODE_OF_CONDUCT.md) · [Security reports](SECURITY.md)

## License

[MIT](LICENSE)
