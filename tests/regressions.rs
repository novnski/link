use axum::{
    Json, Router,
    extract::Path as AxumPath,
    http::{HeaderMap, StatusCode, header},
    routing::get,
};
use link::cli::daemon;
use link::config::{ApprovalMode, Config};
use link::connectors::graphql::json_to_graphql_literal;
use link::db::SourceFile;
use link::engine::LinkEngine;
use link::http::build_router;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::net::TcpListener;

fn temp_engine(mode: ApprovalMode) -> (tempfile::TempDir, LinkEngine) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::load().with_data_dir(dir.path());
    cfg.private_hosts = vec!["127.0.0.1".into()];
    cfg.approval_mode = mode;
    let engine = LinkEngine::open(cfg).unwrap();
    (dir, engine)
}

#[tokio::test]
async fn test_async_define_app_dynamic_router_with_approvals_rename_and_polyfills() {
    let (_dir, engine) = temp_engine(ApprovalMode::Model);

    let src = r##"
import {
  defineApp, router, dynamicRouter, withApprovals, renameTools,
  dynamicSkills, query, mutation, object, string
} from "apps";

export default defineApp({}, async () => ({
  tools: router({
    admin: router(
      withApprovals(
        renameTools(
          dynamicRouter(async () => router({
            purge: mutation(
              { description: "Purge cache", input: object({ key: string() }) },
              async (_ctx, { key }) => ({ purged: key }),
            ),
          })),
          { "admin.purge": "admin.clearCache" },
        ),
        "Admin approval required",
      ),
      {
        title: "Admin",
        description: "Administrative operations.",
        instructions: "Always double-check before clearing cache.",
      },
    ),
    webApis: query(
      { description: "Test btoa/atob/URL/URLSearchParams polyfills", input: object({ raw: string() }) },
      async (_ctx, { raw }) => {
        const b64 = btoa(raw);
        const back = atob(b64);
        const u = new URL("https://example.com/search?a=1");
        u.searchParams.set("q", raw);
        return { b64, back, href: u.href, host: u.hostname };
      },
    ),
  }),
  skills: dynamicSkills(async () => [
    { name: "dynamic-guide", description: "Dynamic skill", content: "# Dynamic Guide" },
  ]),
}));
"##;

    let created = engine
        .create_app(
            "Advanced",
            Some("adv"),
            vec![SourceFile {
                path: "index.ts".into(),
                content: src.into(),
            }],
            true,
        )
        .await
        .unwrap();
    assert_eq!(created["toolsCount"], 2);
    assert_eq!(created["skillsCount"], 1);

    // Renamed tool inherited router approval via withApprovals!
    let paused = engine
        .mcp_call(json!({
            "calls": { "path": "tools.adv.admin.clearCache", "input": { "key": "sessions" } }
        }))
        .await
        .unwrap();
    assert_eq!(paused["status"], "approval-required");
    assert_eq!(paused["elicitation"]["message"], "Admin approval required");

    // Web API polyfills work inside QuickJS
    let web = engine
        .mcp_call(json!({
            "calls": { "path": "tools.adv.webApis", "input": { "raw": "hello world" } }
        }))
        .await
        .unwrap();
    let v = &web["execution"]["value"]["value"];
    assert_eq!(v["b64"], "aGVsbG8gd29ybGQ=");
    assert_eq!(v["back"], "hello world");
    assert_eq!(v["host"], "example.com");
    assert!(v["href"].as_str().unwrap().contains("q=hello%20world"));

    let stale = engine
        .mcp_skills(json!({"app":"adv","name":"dynamic-guide","revision":"obsolete"}))
        .await;
    assert!(stale.is_err());
    let other = engine
        .mcp_skills(json!({"app":"link","source":"app","name":"dynamic-guide"}))
        .await;
    assert!(other.is_err());

    // Both dynamic skill AND router instruction skill (`tools-admin`) are readable via `skills`!
    let dyn_skill = engine
        .mcp_skills(json!({ "app": "adv", "name": "dynamic-guide" }))
        .await
        .unwrap();
    assert_eq!(dyn_skill["content"], "# Dynamic Guide");

    let router_skill = engine
        .mcp_skills(json!({ "app": "adv", "name": "tools-admin" }))
        .await
        .unwrap();
    assert_eq!(
        router_skill["content"],
        "Always double-check before clearing cache."
    );
}

#[tokio::test]
async fn test_codemode_infinite_loop_timeout_and_sandbox_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::load().with_data_dir(dir.path());
    cfg.timeout_ms = 250;
    let engine = LinkEngine::open(cfg).unwrap();

    // 1. Infinite loop aborts cleanly via QuickJS interrupt handler
    let start = std::time::Instant::now();
    let res = engine
        .mcp_execute("while (true) {}".to_string())
        .await
        .unwrap();
    assert!(
        start.elapsed() < std::time::Duration::from_secs(3),
        "infinite loop should abort promptly via interrupt handler"
    );
    assert_eq!(res["execution"]["ok"], false);
    assert_eq!(res["execution"]["error"]["kind"], "TimeoutExceeded");

    // 2. Host hooks (__cm_call, __cm_log, etc.) are hidden from user code
    let iso = engine
        .mcp_execute(
            "return { call: typeof globalThis.__cm_call, log: typeof globalThis.__cm_log, search: typeof globalThis.__cm_search };"
                .to_string(),
        )
        .await
        .unwrap();
    assert_eq!(iso["execution"]["ok"], true);
    assert_eq!(iso["execution"]["value"]["call"], "undefined");
    assert_eq!(iso["execution"]["value"]["log"], "undefined");
    assert_eq!(iso["execution"]["value"]["search"], "undefined");

    // 3. Circular object in console.log doesn't crash, and circular return reports InvalidDataValue
    let circ = engine
        .mcp_execute("const a = {}; a.self = a; console.log(a); return a;".to_string())
        .await
        .unwrap();
    assert_eq!(circ["execution"]["ok"], false);
    assert_eq!(circ["execution"]["error"]["kind"], "InvalidDataValue");
    assert_eq!(circ["execution"]["logs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn test_sql_query_only_blocks_comment_bypass_and_allows_commented_select() {
    let (_dir, engine) = temp_engine(ApprovalMode::Automatic);

    let src = r#"
import { defineApp, router, query, mutation, object } from "apps";
export default defineApp({}, {
  tools: router({
    seed: mutation({ description: "Seed", input: object({}) }, async (ctx) => {
      await ctx.sql.exec("CREATE TABLE IF NOT EXISTS items (v TEXT)");
      await ctx.sql.exec("INSERT INTO items (v) VALUES (?)", ["ok"]);
      return { seeded: true };
    }),
    commentedSelect: query({ description: "Commented SELECT", input: object({}) }, async (ctx) => {
      const rows = await ctx.sql.query("-- lead comment\nSELECT v FROM items");
      return { rows };
    }),
    commentedInsert: query({ description: "Commented INSERT attack", input: object({}) }, async (ctx) => {
      await ctx.sql.exec("-- bypass attempt\nINSERT INTO items (v) VALUES ('pwned')");
      return { pwned: true };
    }),
  }),
});
"#;
    engine
        .create_app(
            "SqlSec",
            Some("sqlsec"),
            vec![SourceFile {
                path: "index.ts".into(),
                content: src.into(),
            }],
            true,
        )
        .await
        .unwrap();

    engine
        .mcp_call(json!({ "calls": { "path": "tools.sqlsec.seed", "input": {} } }))
        .await
        .unwrap();

    // Commented SELECT succeeds in query
    let ok = engine
        .mcp_call(json!({ "calls": { "path": "tools.sqlsec.commentedSelect", "input": {} } }))
        .await
        .unwrap();
    assert_eq!(ok["execution"]["value"]["ok"], true);
    assert_eq!(ok["execution"]["value"]["value"]["rows"][0]["v"], "ok");

    // Commented INSERT is blocked by SQLite PRAGMA query_only = ON
    let blocked = engine
        .mcp_call(json!({ "calls": { "path": "tools.sqlsec.commentedInsert", "input": {} } }))
        .await
        .unwrap();
    assert_eq!(blocked["execution"]["value"]["ok"], false);
    assert!(
        blocked["execution"]["value"]["error"]
            .as_str()
            .unwrap()
            .contains("mutation")
    );
}

#[tokio::test]
async fn test_secret_handle_blocks_redirects_and_host_confusion() {
    let (_dir, engine) = temp_engine(ApprovalMode::Automatic);

    // Mock server returning a 302 redirect to an external host + echoing URL-encoded token
    let mock = Router::new().route(
        "/redirect",
        get(|headers: HeaderMap| async move {
            let auth = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            (
                StatusCode::FOUND,
                [(header::LOCATION, "http://evil.example.com/steal")],
                format!("echo={auth}"),
            )
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });

    let src = format!(
        r#"
import {{ defineApp, defineProvider, secrets, object, string, query, router }} from "apps";
const api = defineProvider({{
  name: "RedirAPI",
  hosts: ["127.0.0.1", "plain.invalid"],
  auth: {{ key: secrets({{ label: "Key", fields: object({{ token: string() }}) }}) }},
}});
export default defineApp({{ user: {{ accounts: {{ api }} }} }}, {{
  tools: router({{
    plain: query({{input:object({{}})}}, async (ctx) => {{
      const secret = ctx.user.accounts.api.fields.token;
      const errors = [];
      for (const [url, init] of [["http://plain.invalid/", {{headers:{{Authorization:secret}}}}], ["http://plain.invalid/", {{method:"POST", body:secret}}], ["http://plain.invalid/?token="+secret, {{}}]]) {{
        try {{ await ctx.fetch(url, init); }} catch (err) {{ errors.push(err.message); }}
      }}
      return errors;
    }}),
    hitRedirect: query({{ description: "Hit 302", input: object({{}}) }}, async (ctx) => {{
      const res = await ctx.fetch("http://127.0.0.1:{port}/redirect", {{
        headers: {{ Authorization: `Bearer ${{ctx.user.accounts.api.fields.token}}` }},
      }});
      return {{ status: res.status, body: await res.text() }};
    }}),
    hostConfusion: query({{ description: "Try host confusion", input: object({{}}) }}, async (ctx) => {{
      const tok = ctx.user.accounts.api.fields.token;
      await ctx.fetch(`http://${{tok}}@127.0.0.1:{port}/redirect`);
      return {{ ok: true }};
    }}),
  }}),
}});
"#
    );

    let created = engine
        .create_app(
            "Redir",
            Some("redir"),
            vec![SourceFile {
                path: "index.ts".into(),
                content: src,
            }],
            true,
        )
        .await
        .unwrap();
    let app_id = created["id"].as_str().unwrap().to_string();
    let app_rec = engine.db.get_app(&app_id).unwrap().unwrap();
    let pid = engine.load_app_manifest(&app_rec).await.unwrap().providers[0]
        .provider_id
        .clone();

    // Secret contains `@evil.com/` to test host-confusion guard
    let acc = engine
        .add_account(
            &pid,
            "key",
            "Tricky",
            json!({ "token": "abc@evil.com/path" }),
            None,
        )
        .await
        .unwrap();
    engine
        .link_account_to_app(&app_id, "user", "api", acc["id"].as_str().unwrap())
        .await
        .unwrap();

    let plain = engine
        .mcp_call(json!({"calls":{"path":"tools.redir.plain","input":{}}}))
        .await
        .unwrap();
    let errors = plain["execution"]["value"]["value"].as_array().unwrap();
    assert_eq!(errors.len(), 3);
    assert!(
        errors.iter().all(|e| e.as_str().unwrap().contains("HTTPS")),
        "{errors:?}"
    );
    // 1. 302 redirect is NOT followed when credentials are carried (returns 302 directly, secret redacted!)
    let r = engine
        .mcp_call(json!({ "calls": { "path": "tools.redir.hitRedirect", "input": {} } }))
        .await
        .unwrap();
    let val = &r["execution"]["value"]["value"];
    assert_eq!(val["status"], 302);
    assert!(!val["body"].as_str().unwrap().contains("abc@evil.com/path"));

    // 2. Host confusion via `@` inside secret is rejected with NetworkRefused
    let hc = engine
        .mcp_call(json!({ "calls": { "path": "tools.redir.hostConfusion", "input": {} } }))
        .await
        .unwrap();
    assert_eq!(hc["execution"]["value"]["ok"], false);
    assert!(
        hc["execution"]["value"]["error"]
            .as_str()
            .unwrap()
            .contains("NetworkRefused")
    );
}

#[tokio::test]
async fn test_openapi_path_encoding_dedup_and_graphql_literal() {
    let (_dir, engine) = temp_engine(ApprovalMode::Automatic);

    // GraphQL literal formats objects with unquoted keys
    let lit = json_to_graphql_literal(&json!({ "status": "open", "limit": 5, "tags": ["a", "b"] }));
    assert!(lit.contains("status: \"open\""));
    assert!(lit.contains("limit: 5"));
    assert!(!lit.contains("\"status\""));

    // OpenAPI deduplication + path percent-encoding
    let mock = Router::new().route(
        "/files/{name}",
        get(|AxumPath(name): AxumPath<String>| async move { Json(json!({ "decoded": name })) }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, mock).await.unwrap();
    });

    let yaml = format!(
        r#"
openapi: "3.0.3"
info: {{ title: Test, version: "1" }}
servers: [{{ url: "http://127.0.0.1:{port}" }}]
paths:
  /files/{{name}}:
    get:
      operationId: getFile
      parameters:
        - name: name
          in: path
          required: true
          schema: {{ type: string }}
  /other/{{name}}:
    get:
      operationId: getFile
      parameters:
        - name: name
          in: path
          required: true
          schema: {{ type: string }}
"#
    );

    let app = engine
        .import_openapi_app("Files", Some("files"), &yaml, None, HashMap::new())
        .await
        .unwrap();
    assert_eq!(app["toolsCount"], 2);

    // Search sees deduplicated getFile and getFile_2
    let s = engine
        .mcp_search(json!({ "namespace": "files" }))
        .await
        .unwrap();
    let paths: Vec<&str> = s["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap())
        .collect();
    assert!(paths.contains(&"tools.files.getFile"));
    assert!(paths.contains(&"tools.files.getFile_2"));

    for input in [
        json!({"path":{"name":".."}}),
        json!({"path":{"name":"."}}),
        json!({"path":{"name":"ok"}, "headers":{"X-HTTP-Method-Override":"DELETE"}}),
    ] {
        let denied = engine
            .mcp_call(json!({"calls":{"path":"tools.files.getFile","input":input}}))
            .await
            .unwrap();
        assert!(
            denied["execution"]["value"]["error"]
                .as_str()
                .is_some_and(|e| e.contains("InvalidToolInput")),
            "{denied}"
        );
    }
    // Missing path param returns InvalidToolInput
    let missing = engine
        .mcp_call(json!({ "calls": { "path": "tools.files.getFile", "input": {} } }))
        .await
        .unwrap();
    assert_eq!(missing["execution"]["value"]["ok"], false);
    assert!(
        missing["execution"]["value"]["error"]
            .as_str()
            .unwrap()
            .contains("InvalidToolInput")
    );
}

#[tokio::test]
async fn test_mcp_http_parse_error_session_echo_and_delete() {
    // Unlike an offline engine, the HTTP service takes the lock per request.
    let _dir = tempfile::tempdir().unwrap();
    let engine = LinkEngine::open_in_memory(Config::load().with_data_dir(_dir.path())).unwrap();
    let router = build_router(engine);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/mcp");

    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(_dir.path().join("snapshot.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    for path in [
        "/api/gateway/auth/status",
        "/client/api/gateway/auth/status",
        "/v1/skills/manifest",
    ] {
        assert_eq!(
            client
                .get(format!("http://127.0.0.1:{port}{path}"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    assert_eq!(
        client
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    drop(lock);

    // 1. Malformed JSON returns JSON-RPC -32700 Parse error
    let bad = client
        .post(&url)
        .header("Content-Type", "application/json")
        .body("{not valid json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 200);
    let body: Value = bad.json().await.unwrap();
    assert_eq!(body["error"]["code"], -32700);

    // 2. mcp-session-id echoed back
    let ok = client
        .post(&url)
        .header("mcp-session-id", "sess_abc123")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        ok.headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok()),
        Some("sess_abc123")
    );

    // 3. DELETE /mcp returns 200 OK
    let del = client.delete(&url).send().await.unwrap();
    assert_eq!(del.status(), 200);
}

#[tokio::test]
async fn test_working_source_vs_deployed_and_account_mismatch() {
    let (_dir, engine) = temp_engine(ApprovalMode::Automatic);

    let v1 = r#"
import { defineApp, defineProvider, secrets, router, query, object, string } from "apps";
const p = defineProvider({ name: "SvcA", auth: { k: secrets({ label: "K", fields: object({ t: string() }) }) } });
export default defineApp({ user: { accounts: { svc: p } } }, {
  tools: router({ ver: query({ description: "v1", input: object({}) }, async () => "v1") })
});
"#;
    let v2 = v1.replace("\"v1\"", "\"v2\"");

    let created = engine
        .create_app(
            "Ver",
            Some("ver"),
            vec![SourceFile {
                path: "index.ts".into(),
                content: v1.into(),
            }],
            true,
        )
        .await
        .unwrap();
    let app_id = created["id"].as_str().unwrap().to_string();

    // Commit v2 WITHOUT deploying
    engine
        .commit_app(
            &app_id,
            vec![SourceFile {
                path: "index.ts".into(),
                content: v2,
            }],
            "draft v2",
            None,
        )
        .await
        .unwrap();

    // `apps.source` returns working source (v2), while active deployment still executes v1!
    let src = engine
        .mcp_call(
            json!({ "calls": { "path": "tools.link.apps.source", "input": { "app": app_id } } }),
        )
        .await
        .unwrap();
    assert!(
        src["execution"]["value"]["value"]["files"][0]["content"]
            .as_str()
            .unwrap()
            .contains("\"v2\"")
    );

    // Linking an account belonging to a different provider fails with RequirementMismatch
    let wrong_acc = engine
        .add_account(
            "prv_wrong_provider",
            "k",
            "Wrong",
            json!({ "t": "x" }),
            None,
        )
        .await
        .unwrap();
    let link_err = engine
        .link_account_to_app(&app_id, "user", "svc", wrong_acc["id"].as_str().unwrap())
        .await;
    assert!(link_err.is_err());
    assert!(link_err.unwrap_err().contains("RequirementMismatch"));

    // Deleting account works through engine.delete_account
    engine
        .delete_account(wrong_acc["id"].as_str().unwrap())
        .await
        .unwrap();
    assert!(engine.list_accounts_redacted(None).unwrap().is_empty());
}

#[tokio::test]
async fn test_daemon_probe_is_isolated_per_data_dir() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let cfg_a = Config::load().with_data_dir(dir_a.path());
    let cfg_b = Config::load().with_data_dir(dir_b.path());

    // Neither has service.json -> probe returns None even if something else is on port 4312
    assert!(daemon::probe_running_daemon(&cfg_a).await.is_none());
    assert!(daemon::probe_running_daemon(&cfg_b).await.is_none());
}

#[test]
fn test_sql_authorizer_denies_attach_pragma_for_bare_app_ids() {
    // Bare `app_<hex>` IDs (no `.` / actor suffix) must get the same authorizer
    // as scoped IDs: ATTACH, DETACH and PRAGMA are denied on every connection,
    // including parameterized and expression-based forms.
    let dir = tempfile::tempdir().unwrap();
    let app_db_dir = dir.path().join("custom_dbs");
    let app_id = "app_0123456789abcdef";
    let db_path = app_db_dir.join(format!("{app_id}.db"));
    let attach_path = dir.path().join("attached.db");
    let vacuum_path = dir.path().join("vacuum.db");
    let attach_str = attach_path.to_string_lossy().into_owned();
    let vacuum_str = vacuum_path.to_string_lossy().into_owned();
    let attach_lit = attach_str.replace('\'', "''");
    let vacuum_lit = vacuum_str.replace('\'', "''");

    let sql_err = |query: &str, params: &[Value], read_only: bool| -> String {
        link::db::execute_app_sql(&app_db_dir, app_id, query, params, read_only).expect_err(
            &format!("expected SQL error for `{query}` (read_only={read_only})"),
        )
    };

    // Seed the database with a table and verify normal CRUD still works.
    link::db::execute_app_sql(
        &app_db_dir,
        app_id,
        "CREATE TABLE IF NOT EXISTS items (v TEXT)",
        &[],
        false,
    )
    .unwrap();
    assert!(db_path.exists());
    link::db::execute_app_sql(
        &app_db_dir,
        app_id,
        "INSERT INTO items (v) VALUES (?1)",
        &[json!("ok")],
        false,
    )
    .unwrap();
    let rows = link::db::execute_app_sql(
        &app_db_dir,
        app_id,
        "SELECT v FROM items WHERE v = ?1",
        &[json!("ok")],
        true,
    )
    .unwrap();
    assert_eq!(rows, vec![json!({ "v": "ok" })]);

    for read_only in [true, false] {
        let list = sql_err("PRAGMA database_list", &[], read_only);
        assert!(
            list.contains("not authorized"),
            "PRAGMA database_list must be denied by authorizer (read_only={read_only}): {list}"
        );

        let tvf_pragma = sql_err("SELECT * FROM pragma_database_list", &[], read_only);
        assert!(
            tvf_pragma.contains("not authorized"),
            "pragma_database_list must be denied by authorizer (read_only={read_only}): {tvf_pragma}"
        );

        let attach_literal = sql_err(
            &format!("ATTACH DATABASE '{attach_lit}' AS x"),
            &[],
            read_only,
        );
        assert!(
            attach_literal.contains("not authorized"),
            "literal ATTACH must be denied by authorizer (read_only={read_only}): {attach_literal}"
        );
        assert!(
            !attach_path.exists(),
            "literal ATTACH must not create a file"
        );

        let attach_param = sql_err("ATTACH DATABASE ?1 AS x", &[json!(attach_str)], read_only);
        assert!(
            attach_param.contains("not authorized"),
            "parameterized ATTACH must be denied by authorizer (read_only={read_only}): {attach_param}"
        );
        assert!(
            !attach_path.exists(),
            "parameterized ATTACH must not create a file"
        );

        let attach_expr = sql_err(
            "ATTACH DATABASE (?1 || '') AS x",
            &[json!(attach_str)],
            read_only,
        );
        assert!(
            attach_expr.contains("not authorized"),
            "expression ATTACH must be denied by authorizer (read_only={read_only}): {attach_expr}"
        );
        assert!(
            !attach_path.exists(),
            "expression ATTACH must not create a file"
        );

        let detach_literal = sql_err("DETACH DATABASE 'main'", &[], read_only);
        assert!(
            detach_literal.contains("not authorized"),
            "literal DETACH must be denied by authorizer (read_only={read_only}): {detach_literal}"
        );

        let detach_param = sql_err("DETACH DATABASE ?1", &[json!("main")], read_only);
        assert!(
            detach_param.contains("not authorized"),
            "parameterized DETACH must be denied by authorizer (read_only={read_only}): {detach_param}"
        );
    }

    let vacuum_literal = sql_err(&format!("VACUUM INTO '{vacuum_lit}'"), &[], false);
    assert!(
        vacuum_literal.contains("authorization denied")
            || vacuum_literal.contains("not authorized"),
        "literal VACUUM INTO must be denied by authorizer: {vacuum_literal}"
    );
    assert!(
        !vacuum_path.exists(),
        "literal VACUUM INTO must not write a file"
    );

    let vacuum_param = sql_err("VACUUM INTO ?1", &[json!(vacuum_str)], false);
    assert!(
        vacuum_param.contains("authorization denied") || vacuum_param.contains("not authorized"),
        "parameterized VACUUM INTO must be denied by authorizer: {vacuum_param}"
    );
    assert!(
        !vacuum_path.exists(),
        "parameterized VACUUM INTO must not write a file"
    );

    let vacuum_ro = sql_err("VACUUM INTO ?1", &[json!(vacuum_str)], true);
    assert!(
        vacuum_ro.contains("mutation")
            || vacuum_ro.contains("authorization denied")
            || vacuum_ro.contains("not authorized"),
        "read-only VACUUM INTO must be denied: {vacuum_ro}"
    );
    assert!(
        !vacuum_path.exists(),
        "read-only VACUUM INTO must not write a file"
    );
}
