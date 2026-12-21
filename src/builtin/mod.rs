pub mod skills;

use crate::runtime::DiscoveredTool;
use serde_json::json;

/// All built-in management tools exposed under the `link` (and alias `executor`) namespace.
pub fn builtin_tools() -> Vec<DiscoveredTool> {
    vec![
        tool(
            "apps.list",
            "query",
            "List all installed apps in Link with their ids, slugs, kinds, and active deployments.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "apps.get",
            "query",
            "Get details for a single app by ID or slug, including its requirements and linked accounts.",
            json!({
                "type": "object",
                "properties": { "app": { "type": "string", "description": "App ID (app_...) or slug" } },
                "required": ["app"]
            }),
        ),
        tool(
            "apps.create",
            "mutation",
            "Create a new TypeScript/JavaScript app from source files (must include index.ts or index.js) and optionally deploy it immediately.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Display name for the app" },
                    "slug": { "type": "string", "description": "Optional explicit namespace slug" },
                    "files": {
                        "type": "array",
                        "description": "Complete source files array of { path, content }",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string" },
                                "content": { "type": "string" }
                            },
                            "required": ["path", "content"]
                        }
                    },
                    "deploy": { "type": "boolean", "default": true, "description": "Deploy immediately after creating" }
                },
                "required": ["name", "files"]
            }),
        ),
        tool(
            "apps.source",
            "query",
            "Read an app's current source files and head commit hash.",
            json!({
                "type": "object",
                "properties": { "app": { "type": "string", "description": "App ID or slug" } },
                "required": ["app"]
            }),
        ),
        tool(
            "apps.commit",
            "mutation",
            "Save a new source snapshot as a commit without activating it.",
            json!({
                "type": "object",
                "properties": {
                    "app": { "type": "string" },
                    "files": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string" },
                                "content": { "type": "string" }
                            },
                            "required": ["path", "content"]
                        }
                    },
                    "message": { "type": "string", "default": "Update source" },
                    "expected": { "type": "string", "description": "Optional expected head commit hash for optimistic concurrency" }
                },
                "required": ["app", "files"]
            }),
        ),
        tool(
            "apps.deploy",
            "mutation",
            "Build and activate a saved commit (or save new files and deploy them). Failed builds leave the active version unchanged.",
            json!({
                "type": "object",
                "properties": {
                    "app": { "type": "string" },
                    "commit": { "type": "string", "description": "Commit hash to deploy" },
                    "files": {
                        "type": "array",
                        "description": "Optional new source files to commit and deploy",
                        "items": {
                            "type": "object",
                            "properties": { "path": { "type": "string" }, "content": { "type": "string" } },
                            "required": ["path", "content"]
                        }
                    },
                    "message": { "type": "string", "default": "Deploy" }
                },
                "required": ["app"]
            }),
        ),
        tool(
            "apps.history",
            "query",
            "List commit and deployment history for an app.",
            json!({
                "type": "object",
                "properties": {
                    "app": { "type": "string" },
                    "limit": { "type": "integer", "default": 20 }
                },
                "required": ["app"]
            }),
        ),
        tool(
            "apps.rollback",
            "mutation",
            "Activate a previous deployment ID (dpl_...) for an app without altering its stored data.",
            json!({
                "type": "object",
                "properties": {
                    "app": { "type": "string" },
                    "deployment": { "type": "string", "description": "Previous deployment ID (dpl_...)" }
                },
                "required": ["app", "deployment"]
            }),
        ),
        tool(
            "apps.copy",
            "mutation",
            "Copy an app's source into a new independent app.",
            json!({
                "type": "object",
                "properties": {
                    "app": { "type": "string" },
                    "name": { "type": "string" }
                },
                "required": ["app", "name"]
            }),
        ),
        tool(
            "apps.delete",
            "mutation",
            "Delete an app and its deployments.",
            json!({
                "type": "object",
                "properties": { "app": { "type": "string" } },
                "required": ["app"]
            }),
        ),
        tool(
            "apps.importMcp",
            "mutation",
            "Import a remote HTTP MCP server as a Link app so its tools appear under tools.<slug>.*.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "slug": { "type": "string" },
                    "url": { "type": "string", "description": "Remote Streamable HTTP MCP URL" },
                    "headers": { "type": "object", "additionalProperties": { "type": "string" } }
                },
                "required": ["name","url"]
            }),
        ),
        tool(
            "apps.importOpenApi",
            "mutation",
            "Import an OpenAPI 3.x spec (JSON or YAML, from URL or inline string) as a Link app.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "slug": { "type": "string" },
                    "specUrl": { "type": "string", "description": "URL to fetch OpenAPI JSON or YAML" },
                    "spec": { "type": "string", "description": "Inline OpenAPI JSON or YAML string" },
                    "baseUrl": { "type": "string", "description": "Optional override for servers[0].url" },
                    "authHeader": { "type":"string", "description":"Header name for the linked token" },
                    "authPrefix": { "type":"string", "description":"Literal prefix for the linked token, including spaces" },
                    "headers": { "type": "object", "additionalProperties": { "type": "string" } }
                },
                "required": ["name"]
            }),
        ),
        tool(
            "apps.importGraphQl",
            "mutation",
            "Introspect a GraphQL endpoint and import its queries and mutations as a Link app.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "slug": { "type": "string" },
                    "endpoint": { "type": "string", "description": "GraphQL HTTP endpoint URL" },
                    "headers": { "type": "object", "additionalProperties": { "type": "string" } }
                },
                "required": ["name", "endpoint"]
            }),
        ),
        tool(
            "accounts.createConnectLink",
            "mutation",
            "Create a one-use account setup page on the configured gateway.",
            json!({"type":"object","properties":{"app":{"type":"string"},"requirement":{"type":"string"},"scope":{"type":"string"},"method":{"type":"string"}},"required":["app","requirement"]}),
        ),
        tool(
            "accounts.list",
            "query",
            "List saved downstream service accounts (credentials are never returned).",
            json!({
                "type": "object",
                "properties": {
                    "provider": { "type": "string", "description": "Optional provider ID (prv_...) filter" }
                }
            }),
        ),
        tool(
            "accounts.link",
            "mutation",
            "Link a saved account to an app's account requirement slot.",
            json!({
                "type": "object",
                "properties": {
                    "app": { "type": "string" },
                    "scope": { "type": "string", "enum": ["app", "user"], "default": "user" },
                    "requirement": { "type": "string" },
                    "account": { "type": "string" }
                },
                "required": ["app", "requirement", "account"]
            }),
        ),
        tool(
            "accounts.unlink",
            "mutation",
            "Unlink an account from an app's requirement slot.",
            json!({
                "type": "object",
                "properties": {
                    "app": { "type": "string" },
                    "scope": { "type": "string", "enum": ["app", "user"], "default": "user" },
                    "requirement": { "type": "string" },
                    "account": { "type": "string" }
                },
                "required": ["app", "requirement", "account"]
            }),
        ),
        tool(
            "activity.list",
            "query",
            "List recent tool call executions with durations and outcomes.",
            json!({
                "type": "object",
                "properties": { "limit": { "type": "integer", "default": 30 } }
            }),
        ),
        tool(
            "schedules.list",
            "query",
            "List configured background schedules across apps.",
            json!({
                "type": "object",
                "properties": { "app": { "type": "string" } }
            }),
        ),
        tool(
            "status.get",
            "query",
            "Return Link server status, live RSS memory usage, app count, and tool count.",
            json!({ "type": "object", "properties": {} }),
        ),
    ]
}

fn tool(
    name: &str,
    kind: &str,
    description: &str,
    input_schema: serde_json::Value,
) -> DiscoveredTool {
    DiscoveredTool {
        name: name.to_string(),
        kind: kind.to_string(),
        description: description.to_string(),
        input_schema,
        output_schema: None,
        has_approval: false,
        approval_static: None,
        annotations: json!({
            "readOnlyHint": kind == "query",
            "destructiveHint": name.contains("delete"),
        }),
    }
}
