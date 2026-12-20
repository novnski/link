use crate::runtime::DiscoveredSkill;
use std::collections::HashMap;

pub const MCP_INSTRUCTIONS: &str = r#"# Link

## What Link is

Link is an ultra-fast, sub-10MB Rust host that runs apps: TypeScript/JavaScript packages, remote MCP proxies, OpenAPI specs, and GraphQL APIs exposed through one MCP endpoint. Agents reach every app through the MCP tools `skills`, `search`, `describe`, `call`, `execute`, and `resume`, with each app's slug as its namespace. Credentials stay encrypted in Link's vault and are injected only on allowed provider hosts, never exposed to chat or source code. Some calls pause for approval or input.

Read Link's built-in skills with `skills({ app: "link", name: "code-mode" })` or `skills({ app: "link", name: "app-authoring" })`; `skills({})` lists every skill.

## Find and call tools

`search({ query: "..." })` returns each tool's exact `path`, such as `tools.<slug>.<tool>`, and its TypeScript input type; `describe({ paths })` returns full descriptions and signatures. Never guess argument names. For one or a few independent calls, use `call({ calls: { path, input } })`; an array runs up to four independent calls concurrently and returns results in input order. Check each result for a pending requestId and resume each pause separately.

Write a JavaScript program for `execute` when one call's result feeds another, or when a large result should be filtered before returning. Inside `execute`, `tools.<slug>.<tool>(input)`, `tools.search(...)`, and `tools.search.describe({ paths })` are async functions. Return only the data you need. When `call` or `execute` pauses for approval or input, show the request to the user and call `resume`; never repeat the call or rerun the program.

## Saved connections

Read saved addresses with `await tools.link.coreTools.connections.list({})`. The alias `tools.executor` also works. Use `tools.search({query,limit})`, `tools.describe.tool({path})`, then `tools[path](input)`. For saved MCP calls check result.ok before using result.data and check upstream isError. Use `tools.link.coreTools.connections.authStatus({address})` and `refreshToken({address,mode:"silent"})` in that namespace. Only open browser sign-in with user permission. Never ask for private codes or replay a mutation on failure.

## Manage apps

Use the built-in `link` app (`tools.link.*`) or the `link` CLI to create, deploy, rollback, or delete apps, or import any remote MCP server, OpenAPI spec, or GraphQL API."#;

pub fn builtin_skills() -> Vec<DiscoveredSkill> {
    let mut authoring_files = HashMap::new();
    authoring_files.insert(
        "tools.md".to_string(),
        r#"# Declaring Tools & Routers

```ts
import { defineApp, router, query, mutation, object, string, number } from "apps";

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
      issues: router(
        {
          list: query({ description: "List issues", input: object({}) }, async () => []),
          close: mutation(
            {
              description: "Close an issue",
              input: object({ id: string() }),
              approval: true,
            },
            async (_ctx, { id }) => ({ closed: id }),
          ),
        },
        { title: "Issues", description: "Issue management tools." },
      ),
    }),
  },
);
```

Schema helpers: `object`, `string`, `number`, `boolean`, `array`, `record`, `literal`, `json`, `jsonSchema`.
Use `.optional()` and `.default(v)` on any schema field.
"#
        .to_string(),
    );
    authoring_files.insert(
        "accounts.md".to_string(),
        r#"# Provider Accounts & Credential Isolation

Declare providers with `defineProvider({ name, hosts, auth })` and `secrets(...)`.
When `hosts` is declared (e.g. `["api.github.com", "*.github.com"]`), secret fields reach app code as opaque handles.
`ctx.fetch` substitutes the real secret ONLY on requests to allowed hosts and rejects any other host with `NetworkRefused`.

```ts
import { defineApp, defineProvider, secrets, object, string, query, router, decodeJson } from "apps";

const github = defineProvider({
  name: "GitHub",
  hosts: ["api.github.com"],
  auth: {
    token: secrets({
      label: "Personal Access Token",
      fields: object({ token: string({ minLength: 1 }) }),
    }),
  },
});

export default defineApp(
  { user: { accounts: { github } } },
  {
    tools: router({
      me: query({ description: "Current GitHub user", input: object({}) }, async (ctx) => {
        const res = await ctx.fetch("https://api.github.com/user", {
          headers: { Authorization: `Bearer ${ctx.user.accounts.github.fields.token}` },
        });
        return decodeJson(res, object({ login: string() }));
      }),
    }),
  },
);
```
"#
        .to_string(),
    );
    authoring_files.insert(
        "storage.md".to_string(),
        r#"# Per-App SQLite Storage & Cache

Every app gets an isolated SQLite database via `ctx.sql` and a TTL key-value cache via `ctx.cache`:
- Queries (`query(...)`) have read-only SQL access (`SELECT`, `WITH`).
- Mutations (`mutation(...)`) have read-write SQL access (`CREATE TABLE`, `INSERT`, `UPDATE`, `DELETE`).

```ts
await ctx.sql.exec("CREATE TABLE IF NOT EXISTS notes (id TEXT PRIMARY KEY, body TEXT)");
await ctx.sql.exec("INSERT INTO notes (id, body) VALUES (?, ?)", [id, body]);
const rows = await ctx.sql.query("SELECT id, body FROM notes");
```
"#
        .to_string(),
    );
    authoring_files.insert(
        "integrations.md".to_string(),
        r#"# Importing MCP Servers, OpenAPI Specs & GraphQL APIs

You can import external services without writing boilerplate:
- Remote MCP (HTTP or stdio): `tools.link.apps.importMcp({ name, url, headers })` or `mlink apps import-mcp`
- OpenAPI 3.x (JSON or YAML): `tools.link.apps.importOpenApi({ name, specUrl, baseUrl })` or `mlink apps import-openapi`
- GraphQL endpoint: `tools.link.apps.importGraphQl({ name, endpoint, headers })` or `mlink apps import-graphql`
"#
        .to_string(),
    );

    vec![
        DiscoveredSkill {
            name: "link".to_string(),
            description: "Overview of Link: apps, tools, accounts, approvals, and MCP code mode.".to_string(),
            content: MCP_INSTRUCTIONS.to_string(),
            files: HashMap::new(),
        },
        DiscoveredSkill {
            name: "executor".to_string(),
            description: "Executor-compatible overview skill (alias for the link skill).".to_string(),
            content: MCP_INSTRUCTIONS.to_string(),
            files: HashMap::new(),
        },
        DiscoveredSkill {
            name: "code-mode".to_string(),
            description: "Call Link app tools from execute. Search and signatures, slugs, accounts, approvals and resume, limits and errors.".to_string(),
            content: r#"# Code mode

`execute` runs one JavaScript program over every app in Link. App tools are async functions under `tools.<slug>.<tool>(input)`.

## Find tools and read signatures
```js
const found = await tools.search({ query: "issues", namespace: "github", limit: 10 });
const details = await tools.search.describe({ paths: found.items.map(i => i.path) });
return details;
```

## Parallel calls & error handling
Use `Promise.allSettled` when independent calls should not abort each other. Use `console.log(...)` for debugging; output is returned in `logs`.

## Approvals & input
When a tool requires approval or calls `ctx.elicit`, `call` or `execute` pauses and returns `status: "approval-required"` or `"input-required"` with a `requestId`.
Show the prompt to the user, then call `resume({ requestId, response: { action: "accept", content } })` (or `"decline"` / `"cancel"`). Never re-run the program from scratch.

## Media & file blocks
Return `{ type: "image", mimeType, data }`, `{ type: "audio", mimeType, data }`, or `{ type: "resource", resource: { uri, mimeType, blob } }` to emit native MCP media/resource content blocks instead of raw base64 text.
"#.to_string(),
            files: HashMap::new(),
        },
        DiscoveredSkill {
            name: "app-authoring".to_string(),
            description: "Build and deploy Link/Executor TypeScript apps with tools, storage, accounts, approvals, and schedules.".to_string(),
            content: r#"# Build a Link App

A Link app is TypeScript or JavaScript source exporting `default defineApp(requirements, definition)` from `"apps"` (or `"link"`).
Deploy via `tools.link.apps.create` / `tools.link.apps.deploy` or `mlink apps create --name ... --files ./dir` and `mlink apps deploy`.

Reference files in this skill:
- `tools.md`: Declare queries, mutations, routers, schemas, approvals
- `accounts.md`: Declare providers, host-locked secret handles, account linking
- `storage.md`: Per-app SQLite (`ctx.sql`) and cache (`ctx.cache`)
- `integrations.md`: Import remote MCP servers, OpenAPI specs, and GraphQL APIs
"#.to_string(),
            files: authoring_files,
        },
    ]
}
