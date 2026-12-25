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
  <a href="#share-a-gateway-with-a-team">Teams</a> ·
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

Try it without a global install using `npx @novnski/link --version`. Use a persistent installation for saved clients and login jobs because the npx cache can be cleared.

**Shell installer** · macOS and Linux

```sh
curl -fsSL https://github.com/novnski/link/releases/latest/download/link-installer.sh | sh
```

[Download native binaries and checksums](https://github.com/novnski/link/releases/latest) for Apple Silicon and Intel Macs, glibc Linux on ARM64 and x64, and Windows x64.

**Mac desktop app** · Download [Link for Apple Silicon](https://github.com/novnski/link/releases/latest/download/Link-aarch64-apple-darwin.zip) or [Link for Intel](https://github.com/novnski/link/releases/latest/download/Link-x86_64-apple-darwin.zip). The ZIP includes the matching helper. See the [installation and verification steps](desktop/README.md#install-the-released-app) before opening it.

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

## Quick start

For a local setup you only need `mlink`. Run `mlink --help` and an isolated JavaScript expression to check your installation. Look for `"value":42` in the result.

```sh
mlink --standalone execute --code 'return 6 * 7'
```

### 1. Add a connection

Start the gateway and check the address it reports.

```sh
mlink service start --port 4312
mlink service status
```

In a build from this source, run `mlink tui` and choose **Add a connection**. Save a service, sign in if required, then choose **Test connection**. Link reads the provider’s tool catalog without running a tool. You can also create a skill immediately. Both work with zero external clients.

**Optional client setup.** For clients that use `mcpServers`, add the following entry to your configuration. The client launches `mlink mcp` and connects to your running gateway.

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

After connecting, list the tools and call `skills` with `{"name":"link"}` to read the built-in guide.

For Codex or Cursor, preview the configuration change with `mlink connect --client codex,cursor --dry-run`. Remove `--dry-run` to save and verify it.

For Streamable HTTP, use `http://127.0.0.1:4312/mcp` and store the bearer token from your profile's private `gateway.token` file in the client's protected configuration. See [operations and recovery](docs/operations.md).

### 2. Manage connections

```sh
mlink connections
mlink auth status
mlink tui
```

The [terminal](docs/terminal.md) opens Connections. Press `1` for the overview of pending work and sign-in problems, `3` for Skills, `4` for Clients, `/` to find anything or `?` for shortcuts. Press `8` for Apps & Tools, `9` for Execute and `0` for Accounts.

On macOS, [install or build the SwiftUI app](desktop/README.md). Once installed in Applications, `mlink desktop` opens it. The desktop and terminal share the gateway's access rules and sign-in state. Both can show personal and paired catalogs together on your computer. For HTTPS deployments, the optional [web console](docs/console.md) uses the signed-in gateway’s permissions and leaves client files on your computer. Native app imports appear in **Apps & Tools** and `mlink apps list`.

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

To stop the local gateway when you finish testing, run `mlink service stop`.

## Share a gateway with a team

Use Link v0.3.0 or later for the shared gateway features below.

1. [Deploy Link with Docker Compose and Caddy](deploy/compose/README.md) on one persistent Linux host. See [other hosting options and their test results](deploy/volume/README.md) for private networks and the experimental Cloudflare setup.
2. [Invite a teammate and pair a second machine](docs/operations.md#five-minute-orientation-for-a-new-team). Use a separate identity per person and device. [Connect an agent](docs/clients.md), preview skill updates before installing them or read skills on demand.
3. [Manage the gateway remotely](docs/console.md). For centralized sign-in, see [directory integration](deploy/identity/directory.md) and [OAuth clients](deploy/identity/README.md).
4. Share [reviewed packages](docs/packages.md), run [durable workflows](docs/workflows.md) and subscribe to [signed events](docs/events.md).

## MCP tools

The default configuration exposes six tools over stdio and Streamable HTTP. [Other tool lists](docs/operations.md#select-the-mcp-tool-list) are available for specific clients. Link supports protocol versions `2026-07-28`, `2025-11-25`, `2025-06-18`, and `2025-03-26`.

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

The [local benchmark](docs/benchmarks/2026-12-21/results.md#1000-tools) ran six fresh profiles with 1,000 synthetic tools on an Apple M3 Max. These measurements describe commit `0f0a60f`. They exclude network provisioning, hosted services and the optional [macOS desktop](desktop/bench/README.md).

| Measurement | Median |
| --- | ---: |
| First start through tool listing | 27.77 ms |
| Search across two providers | 1.28 ms |
| Repeated single-provider lookup | 1.35 ms |
| Loaded gateway, idle | 4.73 MB |
| Sampled peak including downstream processes | 30.00 MB |

The installed runtime occupied 12.32 MB. See the [method, comparison and raw receipts](docs/benchmarks/README.md) to reproduce the measurements or compare other workloads.

Link keeps a bounded tool index, loads schemas on demand, and uses short-lived QuickJS runtimes, a small SQLite page cache, and expiring upstream sessions.

## Configuration

Command-line flags take precedence over environment variables. The shared HTTPS and server credential settings below require Link v0.3.0 or later.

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
