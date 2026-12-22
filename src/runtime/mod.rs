use crate::crypto::SecretHandleRegistry;
use crate::db::{Database, SourceFile, execute_app_sql};
use crate::ids::provider_id_from_normalized;
use crate::ts_strip::bundle_app_source;
use rquickjs::{Context, Function, Runtime, Value as JsValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const APPS_SDK_JS: &str = include_str!("apps_sdk.js");
const MAX_FETCH_RESPONSE_BYTES: usize = 8 * 1024 * 1024; // 8 MiB response body cap for <10MB target

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredTool {
    pub name: String,
    pub kind: String, // "query" | "mutation"
    pub description: String,
    pub input_schema: Value,
    pub output_schema: Option<Value>,
    pub has_approval: bool,
    pub approval_static: Option<Value>,
    pub annotations: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredRouter {
    pub path: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredProvider {
    pub requirement: String,
    pub scope: String, // "app" | "user"
    pub many: bool,
    pub provider_id: String,
    pub name: String,
    pub hosts: Vec<String>,
    pub methods: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSkill {
    pub name: String,
    pub description: String,
    pub content: String,
    pub files: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSchedule {
    pub name: String,
    pub scope: String,
    pub kind: String, // "cron" | "interval"
    pub spec: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppManifest {
    pub tools: Vec<DiscoveredTool>,
    pub routers: Vec<DiscoveredRouter>,
    pub providers: Vec<DiscoveredProvider>,
    pub skills: Vec<DiscoveredSkill>,
    pub schedules: Vec<DiscoveredSchedule>,
}

/// Evaluate a TypeScript/JavaScript app's source files in an ephemeral QuickJS runtime
/// to extract its full manifest (tools, routers, provider requirements, skills, schedules).
/// The QuickJS runtime is dropped immediately when this function returns -> 0 bytes idle RSS.
pub fn evaluate_app_source(
    files: &[SourceFile],
    memory_limit_bytes: usize,
) -> Result<AppManifest, String> {
    let bundled = bundle_app_source(files)?;
    let rt = Runtime::new().map_err(|e| format!("QuickJS runtime init failed: {e}"))?;
    rt.set_memory_limit(memory_limit_bytes);
    rt.set_max_stack_size(256 * 1024);
    let eval_deadline = Instant::now() + Duration::from_secs(10);
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= eval_deadline)));

    let ctx = Context::full(&rt).map_err(|e| format!("QuickJS context init failed: {e}"))?;
    let manifest_json: String = ctx.with(|ctx| -> Result<String, String> {
        eval_script::<()>(&ctx, APPS_SDK_JS, "apps_sdk.js")?;

        // Evaluate bundled app into global `__app_def`
        let assign_src = format!("globalThis.__app_def = {bundled};");
        eval_script::<()>(&ctx, &assign_src, "index.ts")?;

        let introspect_js = r#"
globalThis.__introspect_result = null;
globalThis.__introspect_error = null;

(async function() {
  const app = globalThis.__app_def;
  if (!app || app._kind !== "app") {
    throw new Error("Default export must be created with defineApp(requirements, definition)");
  }

  // Collect providers from requirements
  const providers = [];
  function collectScope(scopeName, scopeObj) {
    if (!scopeObj || !scopeObj.accounts) return;
    for (const [reqName, entry] of Object.entries(scopeObj.accounts)) {
      const many = entry && entry._kind === "provider_many";
      const prov = many ? entry.provider : entry;
      if (!prov || prov._kind !== "provider") continue;
      // Normalized definition excluding hosts & setup help (guide / clientGuide)
      const normMethods = {};
      for (const [mKey, mVal] of Object.entries(prov.auth || {})) {
        normMethods[mKey] = {
          kind: mVal._kind,
          label: mVal.label,
          scopes: mVal.scopes || undefined,
          fields: mVal.fields || undefined,
        };
      }
      providers.push({
        requirement: reqName,
        scope: scopeName,
        many,
        name: prov.name || reqName,
        hosts: Array.isArray(prov.hosts) ? prov.hosts : [],
        methods: prov.auth || {},
        normalizedForId: JSON.stringify({ name: prov.name || reqName, auth: normMethods }),
      });
    }
  }
  collectScope("app", app.requirements && app.requirements.app);
  collectScope("user", app.requirements && app.requirements.user);

  const stubCtx = { app: { accounts: {} }, user: { accounts: {} } };
  let def = app.definition;
  if (typeof def === "function") {
    def = await def(stubCtx);
  }
  def = def || {};

  // Flatten tools & routers using the full __collectTools engine (supports dynamicRouter, withApprovals, renameTools, accountRouter)
  const tools = [];
  const routers = [];
  const handlers = {};
  await __apps_sdk.__collectTools(def.tools, "", tools, routers, handlers, stubCtx);

  // Collect static or dynamic skills
  const skills = [];
  let rawSkills = def.skills;
  if (rawSkills && rawSkills._kind === "dynamic_skills" && typeof rawSkills.load === "function") {
    rawSkills = await rawSkills.load(stubCtx);
  }
  if (Array.isArray(rawSkills)) {
    for (const s of rawSkills) {
      if (!s || !s.name) continue;
      const filesMap = {};
      if (s.files && typeof s.files === "object") {
        for (const [fk, fv] of Object.entries(s.files)) {
          filesMap[fk] = String(fv);
        }
      }
      skills.push({
        name: String(s.name),
        description: String(s.description || ""),
        content: String(s.content || ""),
        files: filesMap,
      });
    }
  }

  // Collect schedules
  const schedules = [];
  if (def.schedules && typeof def.schedules === "object") {
    for (const [sName, sDef] of Object.entries(def.schedules)) {
      if (sDef && sDef._kind === "schedule") {
        schedules.push({
          name: sName,
          scope: sDef.scope || "app",
          kind: sDef.scheduleKind || "interval",
          spec: String(sDef.spec || "3600"),
        });
      }
    }
  }

  return JSON.stringify({ tools, routers, providers, skills, schedules });
})().then(
  (jsonStr) => { globalThis.__introspect_result = jsonStr; },
  (err) => { globalThis.__introspect_error = err && err.message ? String(err.message) : String(err); }
);
"#;
        eval_script::<()>(&ctx, introspect_js, "introspect.js")?;
        while ctx.execute_pending_job() {}

        let globals = ctx.globals();
        let err_val: JsValue = globals.get("__introspect_error").map_err(|e| e.to_string())?;
        if let Some(s) = err_val.as_string() {
            return Err(s.to_string().unwrap_or_else(|_| "Introspection error".to_string()));
        }
        let res_val: JsValue = globals.get("__introspect_result").map_err(|e| e.to_string())?;
        if let Some(s) = res_val.as_string() {
            return Ok(s.to_string().unwrap_or_else(|_| "{}".to_string()));
        }
        Err("App introspection did not settle (unresolved async promise or timeout)".to_string())
    })?;

    // Explicitly run GC, drop runtime, and ask OS allocator to reclaim freed pages
    rt.run_gc();
    drop(ctx);
    drop(rt);
    reclaim_allocator_memory();

    let raw: Value = serde_json::from_str(&manifest_json)
        .map_err(|e| format!("Failed to parse app manifest: {e}"))?;

    let tools: Vec<DiscoveredTool> =
        serde_json::from_value(raw["tools"].clone()).unwrap_or_default();
    let routers: Vec<DiscoveredRouter> =
        serde_json::from_value(raw["routers"].clone()).unwrap_or_default();
    let skills: Vec<DiscoveredSkill> =
        serde_json::from_value(raw["skills"].clone()).unwrap_or_default();
    let schedules: Vec<DiscoveredSchedule> =
        serde_json::from_value(raw["schedules"].clone()).unwrap_or_default();

    let mut providers = Vec::new();
    if let Some(arr) = raw["providers"].as_array() {
        for p in arr {
            let norm = p["normalizedForId"].as_str().unwrap_or("{}");
            let provider_id = provider_id_from_normalized(norm);
            providers.push(DiscoveredProvider {
                requirement: p["requirement"].as_str().unwrap_or_default().to_string(),
                scope: p["scope"].as_str().unwrap_or("user").to_string(),
                many: p["many"].as_bool().unwrap_or(false),
                provider_id,
                name: p["name"].as_str().unwrap_or_default().to_string(),
                hosts: p["hosts"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
                methods: p["methods"].clone(),
            });
        }
    }

    Ok(AppManifest {
        tools,
        routers,
        providers,
        skills,
        schedules,
    })
}

/// Runtime context supplied to an app tool execution.
pub struct AppToolContext {
    pub(crate) destinations: Option<std::collections::BTreeSet<String>>,
    pub(crate) metering: crate::limits::Network,
    pub access: Option<crate::engine::LinkEngine>,
    pub app_id: String,
    pub db: Database,
    pub app_db_dir: PathBuf,
    pub private_hosts: Vec<String>,
    pub tokio_handle: tokio::runtime::Handle,
    pub secrets: SecretHandleRegistry,
    pub app_accounts_json: Value,
    pub user_accounts_json: Value,
    pub mutation: bool,
    pub approval_approved: bool,
    pub elicitation_answer: Option<Value>,
}

#[derive(Debug, Clone)]
pub enum ToolExecOutcome {
    Completed(Value),
    ApprovalRequired {
        message: String,
    },
    InputRequired {
        message: String,
        requested_schema: Value,
    },
}

/// Execute a single tool (or schedule handler) inside an ephemeral QuickJS runtime.
pub fn execute_app_tool(
    files: &[SourceFile],
    tool_name: &str,
    input: Value,
    is_schedule: bool,
    app_ctx: Arc<AppToolContext>,
    memory_limit_bytes: usize,
) -> Result<ToolExecOutcome, String> {
    let bundled = bundle_app_source(files)?;
    let rt = Runtime::new().map_err(|e| format!("QuickJS runtime init failed: {e}"))?;
    rt.set_memory_limit(memory_limit_bytes);
    rt.set_max_stack_size(256 * 1024);
    let tool_deadline = Instant::now() + Duration::from_secs(60);
    let budget = app_ctx.metering.deadline();
    rt.set_interrupt_handler(Some(Box::new(move || {
        Instant::now() >= tool_deadline || budget.expired()
    })));

    let ctx = Context::full(&rt).map_err(|e| format!("QuickJS context init failed: {e}"))?;

    let result_json: String = ctx.with(|ctx| -> Result<String, String> {
        use std::sync::atomic::{AtomicBool,Ordering};
        // Compile the trusted runner before executing app code. Only Rust can
        // switch from read-only preparation to the returned invocation.
        let running=Arc::new(AtomicBool::new(false));
        let fetch_fn = {
            let ac = app_ctx.clone();
            let active=running.clone();
            Function::new(ctx.clone(), move |req_json: String| -> String {
                if ac.metering.deadline().expired(){return json!({"error":"outcome_unknown: deadline reached"}).to_string()}
                if ac.access.as_ref().is_some_and(|e|e.revalidate().is_err()) {return json!({"error":"Access changed"}).to_string()}
                let parsed: Value = match serde_json::from_str(&req_json) {
                    Ok(v) => v,
                    Err(e) => return json!({ "error": format!("Invalid fetch args: {e}") }).to_string(),
                };
                let url_raw = parsed["url"].as_str().unwrap_or_default();
                let method = parsed["method"].as_str().unwrap_or("GET").to_ascii_uppercase();
                if !active.load(Ordering::Acquire) && !matches!(method.as_str(),"GET"|"HEAD"){
                    return json!({"error":"HTTP writes are disabled before invocation"}).to_string();
                }
                if !ac.mutation && ac.access.as_ref().is_some_and(|e|e.operation_hosts.is_some()) && !matches!(method.as_str(),"GET"|"HEAD"){
                    return json!({"error":"A promoted read cannot issue a write","networkRefused":true}).to_string();
                }
                let headers_map = parsed["headers"].as_object();
                let body_raw = parsed["body"].as_str();

                // Parse URL to get host before resolving handles (handles might be in URL path/query)
                let parsed_url = match url::Url::parse(url_raw) {
                    Ok(u) => u,
                    Err(e) => return json!({ "error": format!("Invalid URL '{url_raw}': {e}") }).to_string(),
                };
                let target_host = match parsed_url.host_str() {
                    Some(h) => h.to_string(),
                    None => return json!({ "error": "URL has no host" }).to_string(),
                };

                if ac.destinations.as_ref().is_some_and(|hosts|!hosts.contains(&target_host.to_lowercase())){return json!({"error":"Destination outside reviewed package","networkRefused":true}).to_string()}

                // Resolve secret handles in URL, headers, and body with host enforcement

                let (resolved_url, u_used) =
                    match ac.secrets.resolve_url(&method, &target_host, url_raw) {
                        Ok(r) => r,
                        Err(e) => return json!({ "error": e, "networkRefused": true }).to_string(),
                    };


                // Re-parse resolved URL after substitution to prevent host-confusion via '@' or '/' inside secrets!
                if u_used {
                    match url::Url::parse(&resolved_url) {
                        Ok(re_url) if re_url.host_str() == Some(target_host.as_str()) => {}
                        _ => {
                            return json!({
                                "error": "NetworkRefused: secret substitution altered target URL host",
                                "networkRefused": true
                            })
                            .to_string();
                        }
                    }
                }

                let mut used_secret = u_used;
                let mut resolved_headers = Vec::new();
                if let Some(hm) = headers_map {
                    for (k, v) in hm {
                        if k.contains("__link_secret2_"){return json!({"networkRefused":true,"error":"NetworkRefused: credential in header name"}).to_string()}
                        let val_str = v.as_str().unwrap_or_default();
                        match ac
                            .secrets
                            .at_location(&method, &target_host,false,k,val_str)
                        {
                            Ok((rv, used)) => {
                                used_secret |= used;
                                if matches!(k.to_ascii_lowercase().as_str(),"host"|"proxy-authorization"|"transfer-encoding"|"content-length"|"connection"){return json!({"error":"NetworkRefused: reserved header","networkRefused":true}).to_string()}
                            resolved_headers.push((k.clone(), rv));
                            }
                            Err(e) => return json!({ "error": e, "networkRefused": true }).to_string(),
                        }
                    }
                }

                let resolved_body = if let Some(b) = body_raw {
                    match ac.secrets.resolve_for_host_checked(&method, &target_host, b) {
                        Ok((rb, used)) => {
                            used_secret |= used;
                            Some(rb)
                        }
                        Err(e) => return json!({ "error": e, "networkRefused": true }).to_string(),
                    }
                } else {
                    None
                };

                if used_secret && !url::Url::parse(&resolved_url).is_ok_and(|u|crate::gateway::access::safe_endpoint(&u)) {
                    return json!({"error":"NetworkRefused: credentials require HTTPS or loopback HTTP","networkRefused":true}).to_string();
                }
                if let Err(e)=ac.metering.next(){return json!({"error":e}).to_string()}
                let budget=ac.metering.deadline();
                let allowed=ac.private_hosts.clone();
                let secrets=ac.secrets.clone();
                // Inline code mode already runs under a Handle::block_on.
                // Keep network polling on the reactor and wait on this worker.
                let (tx,rx)=std::sync::mpsc::sync_channel(1);
                let worker=ac.tokio_handle.spawn(async move {
                    let res=async move {
                    let http=crate::outbound::client(&resolved_url,&allowed).await?;
                    let req_method = reqwest::Method::from_bytes(method.as_bytes())
                        .unwrap_or(reqwest::Method::GET);
                    let mut req = http.request(req_method, &resolved_url);
                    for (k, v) in resolved_headers {
                        req = req.header(&k, &v);
                    }
                    if let Some(b) = resolved_body {
                        req = req.body(b);
                    }
                    if budget.expired(){return Err("outcome_unknown: deadline reached".into())}
                    if let Some(left)=budget.remaining(){req=req.timeout(left.max(Duration::from_millis(1)))}
                    let mut resp=req.send().await.map_err(|e|if e.is_timeout(){"outcome_unknown: provider timeout".to_string()}else{e.to_string()})?;
                    if let Some(err)=crate::limits::feedback(&resp){return Err(err)}
                    if let Some(cl) = resp.content_length()
                        && cl as usize > MAX_FETCH_RESPONSE_BYTES
                    {
                        return Err(format!(
                            "Response body ({cl} bytes) exceeds 8 MiB limit"
                        ));
                    }
                    let status = resp.status().as_u16();
                    let mut resp_headers = serde_json::Map::new();
                    for (k, v) in resp.headers() {
                        if let Ok(vs) = v.to_str() {
                            resp_headers.insert(
                                k.as_str().to_ascii_lowercase(),
                                Value::String(secrets.redact_response(vs)),
                            );
                        }
                    }
                    let mut buf = Vec::new();
                    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                        if buf.len() + chunk.len() > MAX_FETCH_RESPONSE_BYTES {
                            return Err("Response body exceeds 8 MiB limit".to_string());
                        }
                        buf.extend_from_slice(&chunk);
                    }
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    let redacted_text = secrets.redact_response(&text);
                    Ok::<Value, String>(json!({
                        "status": status,
                        "ok": (200..300).contains(&status),
                        "headers": resp_headers,
                        "body": redacted_text,
                    }))
                    }.await;
                    let _=tx.send(res);
                });
                // A cancelled request must not pin a code-mode thread until
                // the provider's (potentially much longer) network timeout.
                let deadline=ac.metering.deadline();
                let response=loop {
                    match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(result)=>break result,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)=>break Err("HTTP worker stopped".into()),
                        Err(_) if deadline.expired()=>{
                            worker.abort();
                            break Err("outcome_unknown: deadline reached".into());
                        }
                        Err(_)=>continue,
                    }
                };
                match response {
                    Ok(v) => v.to_string(),
                    Err(e) => json!({ "networkRefused":e.starts_with("NetworkRefused"),"error": ac.secrets.scrub_output(&e) }).to_string(),
                }
            })
            .map_err(|e| e.to_string())?
        };

        let sql_fn = {
            let ac = app_ctx.clone();
            let active=running.clone();
            Function::new(ctx.clone(), move |req_json: String| -> String {
                if ac.metering.deadline().expired(){return json!({"error":"outcome_unknown: deadline reached"}).to_string()}
                if ac.access.as_ref().is_some_and(|e|e.revalidate().is_err()) {return json!({"error":"Access changed"}).to_string()}
                let parsed: Value = match serde_json::from_str(&req_json) {
                    Ok(v) => v,
                    Err(e) => return json!({ "error": e.to_string() }).to_string(),
                };
                let query = parsed["query"].as_str().unwrap_or_default();
                let params_arr = parsed["params"].as_array().cloned().unwrap_or_default();
                let read_only = !ac.mutation || !active.load(Ordering::Acquire);
                match execute_app_sql(&ac.app_db_dir, &ac.app_id, query, &params_arr, read_only) {
                    Ok(rows) => json!({ "rows": rows }).to_string(),
                    Err(e) => json!({ "error": e }).to_string(),
                }
            })
            .map_err(|e| e.to_string())?
        };

        let cache_fn = {
            let ac = app_ctx.clone();
            let active=running.clone();
            Function::new(ctx.clone(), move |req_json: String| -> String {
                if ac.metering.deadline().expired(){return json!({"error":"outcome_unknown: deadline reached"}).to_string()}
                if ac.access.as_ref().is_some_and(|e|e.revalidate().is_err()) {return json!({"error":"Access changed"}).to_string()}
                let parsed: Value = match serde_json::from_str(&req_json) {
                    Ok(v) => v,
                    Err(e) => return json!({ "error": e.to_string() }).to_string(),
                };
                let op = parsed["op"].as_str().unwrap_or_default();
                let key = parsed["key"].as_str().unwrap_or_default();
                if op!="get" && (!ac.mutation || !active.load(Ordering::Acquire)){
                    return json!({"error":"Cache writes require a running mutation or schedule"}).to_string();
                }
                match op {
                    "get" => match ac.db.cache_get(&ac.app_id, key) {
                        Ok(Some(v)) => json!({ "found": true, "value": v }).to_string(),
                        Ok(None) => json!({ "found": false }).to_string(),
                        Err(e) => json!({ "error": e.to_string() }).to_string(),
                    },
                    "set" => {
                        let ttl = parsed["ttlSeconds"].as_i64();
                        match ac.db.cache_set(&ac.app_id, key, &parsed["value"], ttl) {
                            Ok(()) => json!({ "ok": true }).to_string(),
                            Err(e) => json!({ "error": e.to_string() }).to_string(),
                        }
                    }
                    "delete" => match ac.db.cache_delete(&ac.app_id, key) {
                        Ok(()) => json!({ "ok": true }).to_string(),
                        Err(e) => json!({ "error": e.to_string() }).to_string(),
                    },
                    _ => json!({ "error": "unknown cache op" }).to_string(),
                }
            })
            .map_err(|e| e.to_string())?
        };

        eval_script::<()>(&ctx, APPS_SDK_JS, "apps_sdk.js")?;
        let runner_js = format!(
            r#"
((stringify, collectTools) => async function(app, __host_fetch, __host_sql, __host_cache) {{
  "use strict";
  function failure(err) {{
    if (err && err._elicit) return stringify({{
      kind: "elicit", message: String(err._elicit.message || "Input required"),
      requestedSchema: err._elicit.requestedSchema || {{ type: "object", properties: {{}} }},
    }});
    return stringify({{kind:"error", message: (err && err.stack) ? `${{err.name || "Error"}}: ${{err.message}}` : String(err)}});
  }}
  function invoke(run) {{
    return async () => {{
      try {{
        const value = await run();
        return stringify({{ kind: "completed", value: value === undefined ? null : value }});
      }} catch (err) {{ return failure(err); }}
    }};
  }}
  try {{
  const input = {input_json};
  const targetName = {target_name};
  const isSchedule = {is_schedule};
  const approvalApproved = {approval_approved};
  const elicitationAnswer = {elicitation_answer};
  let answerIndex=0;

  function makeFetch() {{
    return async function(url, init = {{}}) {{
      const method = (init && init.method) ? String(init.method) : "GET";
      const headers = {{}};
      if (init && init.headers) {{
        if (typeof init.headers.forEach === "function") {{
          init.headers.forEach((v, k) => {{ headers[k] = String(v); }});
        }} else {{
          for (const [k, v] of Object.entries(init.headers)) {{
            if (v !== undefined && v !== null) headers[k] = String(v);
          }}
        }}
      }}
      let body = null;
      if (init && init.body !== undefined && init.body !== null) {{
        body = typeof init.body === "string" ? init.body : stringify(init.body);
      }}
      const raw = __host_fetch(stringify({{ url: String(url), method, headers, body }}));
      const res = JSON.parse(raw);
      if (res.error) {{
        if (res.networkRefused) throw new __apps_sdk.NetworkRefused(res.error);
        throw new Error(res.error);
      }}
      return {{
        status: res.status,
        ok: res.ok,
        headers: {{
          get(name) {{ return res.headers[String(name).toLowerCase()] ?? null; }},
          entries() {{ return Object.entries(res.headers); }},
        }},
        async text() {{ return res.body; }},
        async json() {{ return JSON.parse(res.body); }},
      }};
    }};
  }}

  function makeSql() {{
    const exec = async (query, params = []) => {{
      const raw = __host_sql(stringify({{ query, params }}));
      const res = JSON.parse(raw);
      if (res.error) throw new Error(res.error);
      return res.rows || [];
    }};
    const fn = async function(strings, ...values) {{
      if (typeof strings === "string") return exec(strings, values[0] || []);
      let q = "";
      for (let i = 0; i < strings.length; i++) {{
        q += strings[i];
        if (i < values.length) q += "?";
      }}
      return exec(q, values);
    }};
    fn.query = exec;
    fn.exec = exec;
    return fn;
  }}

  const cache = {{
    async get(key, opts) {{
      const res = JSON.parse(__host_cache(stringify({{ op: "get", key: String(key) }})));
      if (res.found) return res.value;
      if (opts && typeof opts.load === "function") {{
        const val = await opts.load();
        await cache.set(key, val, opts.ttlSeconds);
        return val;
      }}
      return undefined;
    }},
    async set(key, value, ttlSeconds) {{
      const res = JSON.parse(__host_cache(stringify({{ op: "set", key: String(key), value, ttlSeconds }})));
      if (res.error) throw new Error(res.error);
    }},
    async delete(key) {{
      const res = JSON.parse(__host_cache(stringify({{ op: "delete", key: String(key) }})));
      if (res.error) throw new Error(res.error);
    }},
  }};

  const makeCtx = () => ({{
    fetch: makeFetch(),
    sql: makeSql(),
    cache,
    app: {{ accounts: {app_accounts} }},
    user: {{ accounts: {user_accounts} }},
    async elicit(req) {{
      if (Array.isArray(elicitationAnswer)) {{
        if (answerIndex < elicitationAnswer.length) return elicitationAnswer[answerIndex++];
      }} else if (elicitationAnswer !== null) return elicitationAnswer;
      const err = new Error("__LINK_ELICIT__");
      err._elicit = req;
      throw err;
    }},
    async emit(_event, _payload) {{ return {{ ok: true }}; }},
  }});

  // Also wire global fetch to host fetch for convenience
  globalThis.fetch = makeFetch();

  let def = app.definition;
  if (typeof def === "function") {{
    def = await def(makeCtx());
  }}
  def = def || {{}};

  if (isSchedule) {{
    const sch = def.schedules && def.schedules[targetName];
    if (!sch || typeof sch.run !== "function") {{
      throw new Error(`Schedule '${{targetName}}' not found`);
    }}
    return invoke(() => sch.run(makeCtx()));
  }}

  const outTools = [];
  const outRouters = [];
  const outHandlers = {{}};
  await collectTools(def.tools, "", outTools, outRouters, outHandlers, makeCtx());

  const op = outHandlers[targetName];
  if (!op || typeof op.run !== "function") {{
    throw new Error(`Tool '${{targetName}}' not found in app`);
  }}

  // Evaluate approval requirement if not yet approved
  if (op.approval && !approvalApproved) {{
    let decision = op.approval;
    if (typeof decision === "function") {{
      decision = await decision(makeCtx(), input);
    }}
    if (decision === true) {{
      return stringify({{ kind: "approval", message: `Approve call to ${{targetName}}?` }});
    }}
    if (typeof decision === "string") {{
      return stringify({{ kind: "approval", message: decision }});
    }}
    if (decision && typeof decision === "object") {{
      if (decision.required !== false && decision.approved !== true) {{
        return stringify({{
          kind: "approval",
          message: decision.message || decision.reason || `Approve call to ${{targetName}}?`,
        }});
      }}
    }}
  }}

  return invoke(() => op.run(makeCtx(), input));
  }} catch (err) {{ return failure(err); }}
}})(JSON.stringify, __apps_sdk.__collectTools)
"#,
            input_json = serde_json::to_string(&input).unwrap(),
            target_name = serde_json::to_string(tool_name).unwrap(),
            is_schedule = if is_schedule { "true" } else { "false" },
            approval_approved = if app_ctx.approval_approved { "true" } else { "false" },
            elicitation_answer = match &app_ctx.elicitation_answer {
                Some(v) => serde_json::to_string(v).unwrap(),
                None => "null".to_string(),
            },
            app_accounts = serde_json::to_string(&app_ctx.app_accounts_json).unwrap(),
            user_accounts = serde_json::to_string(&app_ctx.user_accounts_json).unwrap(),
        );

        let runner: Function = eval_script(&ctx, &runner_js, "runner.js")?;
        let app: JsValue = eval_script(&ctx, &bundled, "index.ts")?;
        let prepare: rquickjs::Promise = runner.call((app,fetch_fn,sql_fn,cache_fn)).map_err(|e|e.to_string())?;
        let prepared: JsValue = prepare.finish().map_err(|e|e.to_string())?;
        if let Some(invoke) = prepared.as_function() {
            running.store(true,Ordering::Release);
            let result: rquickjs::Promise = invoke.call(()).map_err(|e|e.to_string())?;
            result.finish().map_err(|e|e.to_string())
        } else {
            prepared.as_string().ok_or("Invalid preparation result")?.to_string().map_err(|e|e.to_string())
        }
    })?;

    rt.run_gc();
    drop(ctx);
    drop(rt);
    reclaim_allocator_memory();

    fn scrub(v: &mut Value, secrets: &SecretHandleRegistry) {
        match v {
            Value::String(s) => *s = secrets.scrub_output(s),
            Value::Array(a) => a.iter_mut().for_each(|v| scrub(v, secrets)),
            Value::Object(o) => {
                let old = std::mem::take(o);
                for (k, mut item) in old {
                    scrub(&mut item, secrets);
                    o.insert(secrets.scrub_output(&k), item);
                }
            }
            _ => {}
        }
    }
    let mut parsed: Value = serde_json::from_str(&result_json)
        .map_err(|e| format!("Invalid tool execution output: {e}"))?;
    let msg = |fallback: &str| {
        app_ctx
            .secrets
            .scrub_output(parsed["message"].as_str().unwrap_or(fallback))
    };
    match parsed["kind"].as_str() {
        Some("error") => Err(msg("Execution error")),
        Some("completed") if parsed.get("value").is_some() => {
            let mut data = parsed["value"].take();
            scrub(&mut data, &app_ctx.secrets);
            Ok(ToolExecOutcome::Completed(data))
        }
        Some("approval") => Ok(ToolExecOutcome::ApprovalRequired {
            message: msg("Approval required"),
        }),
        Some("elicit") => {
            let message = msg("Input required");
            let mut requested_schema = parsed["requestedSchema"].take();
            scrub(&mut requested_schema, &app_ctx.secrets);
            Ok(ToolExecOutcome::InputRequired {
                message,
                requested_schema,
            })
        }
        _ => Err("Invalid tool execution envelope".into()),
    }
}

/// Callback bridge for MCP `execute` code-mode programs.
pub trait CodeModeBridge: Send + Sync + 'static {
    fn cancelled(&self) -> bool {
        false
    }
    fn human_wait(&self) -> Duration {
        Duration::ZERO
    }
    fn search(&self, args: Value) -> Result<Value, String>;
    fn describe(&self, paths: Vec<String>) -> Result<Value, String>;
    fn call_tool(&self, path: &str, input: Value) -> Result<Value, String>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedToolCall {
    pub name: String,
    pub outcome: String, // "success" | "failure" | "interrupted" | "awaiting-approval"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeModeResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
    pub logs: Vec<String>,
    pub tool_calls: Vec<RecordedToolCall>,
}

/// Execute an agent's JavaScript program inside a sandboxed ephemeral QuickJS runtime
/// with `tools.<slug>.<tool>(input)`, `tools.search(...)`, `tools.search.describe(...)`,
/// and captured `console.log`. Enforces tool call limits and memory limits.
pub fn execute_code_mode(
    code: &str,
    bridge: Arc<dyn CodeModeBridge>,
    max_tool_calls: usize,
    memory_limit_bytes: usize,
    timeout_ms: u64,
) -> CodeModeResult {
    if code.chars().count() > 65_536 {
        return CodeModeResult {
            ok: false,
            value: None,
            error: Some(json!({
                "kind": "ExecutionFailure",
                "message": "Program source exceeds 65,536 characters limit"
            })),
            logs: Vec::new(),
            tool_calls: Vec::new(),
        };
    }

    #[derive(Default)]
    struct LogBuffer {
        entries: Vec<String>,
        bytes: usize,
        truncated: bool,
    }
    let logs = Arc::new(Mutex::new(LogBuffer::default()));
    let tool_calls = Arc::new(Mutex::new(Vec::<RecordedToolCall>::new()));
    let call_count = Arc::new(Mutex::new(0usize));

    let rt = match Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            return CodeModeResult {
                ok: false,
                value: None,
                error: Some(json!({ "kind": "ExecutionFailure", "message": e.to_string() })),
                logs: Vec::new(),
                tool_calls: Vec::new(),
            };
        }
    };
    rt.set_memory_limit(memory_limit_bytes);
    rt.set_max_stack_size(256 * 1024);

    // Wall time includes downstream I/O, but excludes actual human waits.
    let start = Instant::now();
    let expired = {
        let bridge = bridge.clone();
        move || {
            bridge.cancelled()
                || start.elapsed().saturating_sub(bridge.human_wait())
                    >= Duration::from_millis(timeout_ms)
        }
    };
    rt.set_interrupt_handler(Some(Box::new(expired.clone())));

    let ctx = match Context::full(&rt) {
        Ok(c) => c,
        Err(e) => {
            return CodeModeResult {
                ok: false,
                value: None,
                error: Some(json!({ "kind": "ExecutionFailure", "message": e.to_string() })),
                logs: Vec::new(),
                tool_calls: Vec::new(),
            };
        }
    };

    let outcome = ctx.with(|ctx| -> Result<Value, (String, String)> {
        let globals = ctx.globals();

        // Host console logger
        {
            let logs_ref = logs.clone();
            let log_fn = Function::new(ctx.clone(), move |msg: String| {
                const MARK: &str = "[logs truncated]";
                const TOTAL: usize = 64 * 1024;
                let Ok(mut g) = logs_ref.lock() else { return };
                if g.truncated { return }
                let available = (TOTAL - MARK.len()).saturating_sub(g.bytes);
                let n = msg.floor_char_boundary(4096.min(available));
                if g.entries.len() < 499 {
                    g.bytes += n;
                    if n == msg.len() {
                        g.entries.push(msg);
                        return;
                    }
                    if n > 0 { g.entries.push(msg[..n].to_owned()); }
                }
                g.entries.push(MARK.into());
                g.truncated = true;
            })
            .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
            globals
                .set("__cm_log", log_fn)
                .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
        }

        // Host search
        {
            let br = bridge.clone();
            let search_fn = Function::new(ctx.clone(), move |args_json: String| -> String {
                let args: Value = serde_json::from_str(&args_json).unwrap_or_else(|_| json!({}));
                match br.search(args) {
                    Ok(v) => json!({ "ok": true, "value": v }).to_string(),
                    Err(e) => json!({ "ok": false, "error": e }).to_string(),
                }
            })
            .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
            globals
                .set("__cm_search", search_fn)
                .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
        }

        // Host describe
        {
            let br = bridge.clone();
            let desc_fn = Function::new(ctx.clone(), move |args_json: String| -> String {
                let args: Value = serde_json::from_str(&args_json).unwrap_or_else(|_| json!({}));
                let paths: Vec<String> = args["paths"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                match br.describe(paths) {
                    Ok(v) => json!({ "ok": true, "value": v }).to_string(),
                    Err(e) => json!({ "ok": false, "error": e }).to_string(),
                }
            })
            .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
            globals
                .set("__cm_describe", desc_fn)
                .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
        }

        // Host tool call
        {
            let br = bridge.clone();
            let calls_ref = tool_calls.clone();
            let count_ref = call_count.clone();
            let stopped = expired.clone();
            let call_fn = Function::new(
                ctx.clone(),
                move |path: String, input_json: String| -> String {
                    {
                        let mut c = count_ref.lock().unwrap();
                        if *c >= max_tool_calls {
                            return json!({
                                "ok": false,
                                "kind": "ToolCallLimitExceeded",
                                "error": format!("Tool call limit of {max_tool_calls} exceeded")
                            })
                            .to_string();
                        }
                        *c += 1;
                    }

                    let input: Value =
                        serde_json::from_str(&input_json).unwrap_or_else(|_| json!({}));
                    let start = Instant::now();
                    if stopped() { return json!({"ok":false,"kind":"TimeoutExceeded","error":"Execution interrupted"}).to_string() }
                    let res = br.call_tool(&path, input);
                    let duration_ms = start.elapsed().as_millis() as u64;

                    match res {
                        Ok(val) => {
                            let is_mcp_err =
                                val.get("isError").and_then(|v| v.as_bool()) == Some(true);
                            calls_ref.lock().unwrap().push(RecordedToolCall {
                                name: path,
                                outcome: if is_mcp_err {
                                    "failure".to_string()
                                } else {
                                    "success".to_string()
                                },
                                duration_ms: Some(duration_ms),
                                reference: None,
                            });
                            json!({ "ok": true, "value": val }).to_string()
                        }
                        Err(e) => {
                            let outcome_str = if e.contains("interrupted") {
                                "interrupted"
                            } else {
                                "failure"
                            };
                            calls_ref.lock().unwrap().push(RecordedToolCall {
                                name: path,
                                outcome: outcome_str.to_string(),
                                duration_ms: Some(duration_ms),
                                reference: None,
                            });
                            let kind = if e.starts_with("UnknownTool:") {
                                "UnknownTool"
                            } else if e.starts_with("InvalidToolInput:") {
                                "InvalidToolInput"
                            } else {
                                "ToolFailure"
                            };
                            json!({ "ok": false, "kind": kind, "error": e }).to_string()
                        }
                    }
                },
            )
            .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
            globals
                .set("__cm_call", call_fn)
                .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
        }

        // Build sandboxed environment matching Executor's code-mode contract.
        // Captures host hooks inside an IIFE and deletes them from globalThis so user code cannot bypass `tools`.
        let sandbox_setup = r#"
const __link_sandbox = (function() {
  const _log = globalThis.__cm_log;
  const _search = globalThis.__cm_search;
  const _describe = globalThis.__cm_describe;
  const _call = globalThis.__cm_call;
  delete globalThis.__cm_log;
  delete globalThis.__cm_search;
  delete globalThis.__cm_describe;
  delete globalThis.__cm_call;

  function safeFormat(a) {
    if (typeof a === "string") return a;
    if (a === undefined) return "undefined";
    if (a instanceof Error) return `${a.name}: ${a.message}`;
    try { return JSON.stringify(a); } catch (_) { return String(a); }
  }

  const console = Object.freeze({
    log(...args) { _log(args.map(safeFormat).join(" ")); },
    warn(...args) { _log("[warn] " + args.map(safeFormat).join(" ")); },
    error(...args) { _log("[error] " + args.map(safeFormat).join(" ")); },
    info(...args) { _log(args.map(safeFormat).join(" ")); },
  });

  function __makeToolProxy(prefix) {
    const fn = async function(input = {}) {
      let serialized;
      try {
        serialized = JSON.stringify(input === undefined ? {} : input);
      } catch (e) {
        const err = new Error("InvalidToolInput: tool input is not JSON-serializable: " + e.message);
        err._kind = "InvalidToolInput";
        throw err;
      }
      const raw = _call(prefix, serialized);
      const res = JSON.parse(raw);
      if (!res.ok) {
        const err = new Error(res.error || "Tool call failed");
        err._kind = res.kind || "ToolFailure";
        throw err;
      }
      return res.value;
    };
    return new Proxy(fn, {
      get(_target, prop) {
        if (typeof prop !== "string") return undefined;
        if (prop === "then" || prop === "catch" || prop === "finally") return undefined;
        const next = prefix ? `${prefix}.${prop}` : prop;
        return __makeToolProxy(next);
      }
    });
  }

  const __searchFn = async function(opts = {}) {
    const raw = _search(JSON.stringify(opts || {}));
    const res = JSON.parse(raw);
    if (!res.ok) throw new Error(res.error || "Search failed");
    const page=res.value;
    page.hasMore=!!page.next;
    page.nextOffset=page.next?.offset??null;
    page.total=(opts.offset||0)+page.items.length+page.remaining;
    return page;
  };
  __searchFn.describe = async function(opts = {}) {
    const raw = _describe(JSON.stringify(opts || {}));
    const res = JSON.parse(raw);
    if (!res.ok) throw new Error(res.error || "Describe failed");
    return res.value;
  };

  const tools = new Proxy({}, {
    get(_target, prop) {
      if (prop === "search") return __searchFn;
      if (typeof prop !== "string") return undefined;
      if (prop==="describe") return {tool:async ({path})=>{
         const page=await __searchFn.describe({paths:[path]});
         return page.items[0]||{error:{code:"tool_not_found",suggestions:page.missing[0]?.matches||[]}};
      }};
      return __makeToolProxy(prop.startsWith("tools.")?prop:`tools.${prop}`);
    }
  });

  return { tools, console };
})();

globalThis.__cm_done = false;
globalThis.__cm_value = null;
globalThis.__cm_err = null;
globalThis.__cm_err_kind = null;
"#;

        eval_script::<()>(&ctx, sandbox_setup, "codemode_env.js")
            .map_err(|e| ("ExecutionFailure".to_string(), e))?;

        let wrapped = format!(
            "(async function(tools, console) {{\n{code}\n}})(__link_sandbox.tools, __link_sandbox.console).then(\n\
             (v) => {{\n\
               try {{\n\
                 const s = JSON.stringify(v === undefined ? null : v);\n\
                 globalThis.__cm_value = s === undefined ? 'null' : s;\n\
               }} catch (serErr) {{\n\
                 globalThis.__cm_err = 'Return value is not JSON-serializable: ' + (serErr && serErr.message ? serErr.message : String(serErr));\n\
                 globalThis.__cm_err_kind = 'InvalidDataValue';\n\
               }}\n\
               globalThis.__cm_done = true;\n\
             }},\n\
             (e) => {{\n\
               const msg = e && e.message ? String(e.message) : String(e);\n\
               globalThis.__cm_err = msg;\n\
               globalThis.__cm_err_kind = (e && e._kind) ? String(e._kind)\n\
                 : (msg.includes('interrupted') ? 'TimeoutExceeded'\n\
                 : (e && e.name === 'SyntaxError' ? 'ParseError' : 'ExecutionFailure'));\n\
               globalThis.__cm_done = true;\n\
             }}\n\
             );"
        );

        if let Err(e) = eval_script::<()>(&ctx, &wrapped, "program.js") {
            let kind = if e.contains("interrupted") {
                "TimeoutExceeded"
            } else if e.contains("SyntaxError") || e.contains("expecting") {
                "ParseError"
            } else {
                "ExecutionFailure"
            };
            return Err((kind.to_string(), e));
        }

        while !expired() && ctx.execute_pending_job() {}

        let done_val: bool = globals.get("__cm_done").unwrap_or(false);
        if !done_val || expired() {
            return Err((
                "TimeoutExceeded".to_string(),
                format!("Execution interrupted (timeout {timeout_ms}ms or unresolved promise)"),
            ));
        }

        let err_val: JsValue = globals
            .get("__cm_err")
            .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
        if let Some(s) = err_val.as_string() {
            let msg = s.to_string().unwrap_or_else(|_| "Execution error".to_string());
            let kind_val: JsValue = globals
                .get("__cm_err_kind")
                .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
            let kind = kind_val
                .as_string()
                .and_then(|ks| ks.to_string().ok())
                .unwrap_or_else(|| "ExecutionFailure".to_string());
            return Err((kind, msg));
        }

        let val: JsValue = globals
            .get("__cm_value")
            .map_err(|e| ("ExecutionFailure".to_string(), e.to_string()))?;
        if let Some(s) = val.as_string() {
            let txt = s.to_string().unwrap_or_else(|_| "null".to_string());
            let parsed: Value = serde_json::from_str(&txt).unwrap_or(Value::Null);
            return Ok(parsed);
        }

        Ok(Value::Null)
    });

    rt.run_gc();
    drop(ctx);
    drop(rt);
    reclaim_allocator_memory();

    let captured_logs = std::mem::take(&mut logs.lock().unwrap().entries);
    let captured_calls = tool_calls.lock().unwrap().clone();

    match outcome {
        Ok(val) => CodeModeResult {
            ok: true,
            value: Some(val),
            error: None,
            logs: captured_logs,
            tool_calls: captured_calls,
        },
        Err((kind, message)) => CodeModeResult {
            ok: false,
            value: None,
            error: Some(json!({
                "kind": kind,
                "message": message,
            })),
            logs: captured_logs,
            tool_calls: captured_calls,
        },
    }
}

fn eval_script<'js, T: rquickjs::FromJs<'js>>(
    ctx: &rquickjs::Ctx<'js>,
    code: &str,
    _filename: &str,
) -> Result<T, String> {
    ctx.eval::<T, _>(code).map_err(|e| {
        let caught = ctx.catch();
        if let Some(exc) = caught.as_exception() {
            let msg = exc.message().unwrap_or_default();
            let stack = exc.stack().unwrap_or_default();
            if !msg.is_empty() {
                if !stack.is_empty() {
                    return format!("{msg}\n{stack}");
                }
                return msg;
            }
        }
        format!("JS error: {e}")
    })
}

/// Ask the platform allocator to return freed QuickJS pages back to the OS kernel immediately.
pub fn reclaim_allocator_memory() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(
                zone: *mut libc::c_void,
                goal: libc::size_t,
            ) -> libc::size_t;
        }
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: libc::size_t) -> libc::c_int;
        }
        unsafe {
            malloc_trim(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_mode_does_not_refund_tool_time() {
        struct Slow(std::sync::atomic::AtomicUsize);
        impl CodeModeBridge for Slow {
            fn search(&self, _: Value) -> Result<Value, String> {
                unreachable!()
            }
            fn describe(&self, _: Vec<String>) -> Result<Value, String> {
                unreachable!()
            }
            fn call_tool(&self, _: &str, _: Value) -> Result<Value, String> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(100));
                Ok(Value::Null)
            }
        }
        let bridge = Arc::new(Slow(Default::default()));
        let result = execute_code_mode(
            "await tools.test.slow({}); await tools.test.next({});",
            bridge.clone(),
            5,
            16 * 1024 * 1024,
            50,
        );
        assert_eq!(bridge.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(result.error.unwrap()["kind"], "TimeoutExceeded");
    }

    #[test]
    fn evaluates_ts_app_manifest() {
        let files = vec![SourceFile {
            path: "index.ts".into(),
            content: r#"
import { defineApp, router, query, mutation, object, string } from "apps";

export default defineApp(
  {},
  {
    tools: router({
      greet: query(
        { description: "Greet someone by name", input: object({ name: string().default("world") }) },
        async (_ctx, { name }) => ({ message: `Hello, ${name}!` }),
      ),
      ping: mutation(
        { description: "Ping", input: object({}), approval: true },
        async () => ({ pong: true }),
      ),
    }),
  },
);
"#
            .into(),
        }];

        let manifest = evaluate_app_source(&files, 8 * 1024 * 1024).unwrap();
        assert_eq!(manifest.tools.len(), 2);
        assert_eq!(manifest.tools[0].name, "greet");
        assert_eq!(manifest.tools[0].kind, "query");
        assert_eq!(manifest.tools[1].name, "ping");
        assert!(manifest.tools[1].has_approval);
    }
}
