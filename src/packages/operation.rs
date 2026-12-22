//! Reusable code-mode programs. Only deliberately supplied source is shared.
//! Fixture data, captured inputs, logs and intermediate results are not packaged.
use super::*;
use crate::runtime::{CodeModeBridge, execute_code_mode};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

type Fields = BTreeMap<String, String>;
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Step {
    pub path: String,
    pub effect: String,
    accounts: BTreeSet<String>,
    pub destinations: BTreeSet<String>,
    #[serde(default)]
    pub(crate) deployment: String,
    #[serde(default)]
    schema: String,
    #[serde(default)]
    input_schema: Value,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Operation {
    source: String,
    input: Fields,
    output: Fields,
    calls: Vec<Step>,
    max_bytes: usize,
    #[serde(default)]
    service_backed: bool,
}
fn valid_fields(fields: &Fields) -> Result<String> {
    if fields.len() > 32 {
        return Err("Too many operation fields".into());
    }
    let mut js = vec![];
    for (field, ty) in fields {
        if field.is_empty()
            || field.len() > 64
            || !field.starts_with(|c: char| c.is_ascii_alphabetic())
            || !field
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || matches!(
                field.as_str(),
                "constructor" | "prototype" | "password" | "token" | "secret" | "apiKey"
            )
            || !matches!(ty.as_str(), "string" | "number" | "boolean")
        {
            return Err("Expected named scalar fields".into());
        }
        js.push(format!("{field}:{ty}()"))
    }
    Ok(format!("object({{{}}})", js.join(",")))
}

fn check_fields(fields: &Fields, value: &Value, strict: bool) -> Result<Value> {
    let map = value
        .as_object()
        .filter(|m| !strict || m.len() == fields.len())
        .ok_or("Invalid operation fields")?;
    let mut out = json!({});
    for (key, t) in fields {
        let v = map.get(key).ok_or("Missing operation field")?;
        if !match t.as_str() {
            "string" => v.is_string(),
            "boolean" => v.is_boolean(),
            "number" => v.is_number(),
            _ => false,
        } {
            return Err("Operation field type mismatch".into());
        }
        out[key] = v.clone();
    }
    Ok(out)
}

fn contains_example(v: &Value, src: &str) -> bool {
    match v {
        Value::Object(m) => m.values().any(|x| contains_example(x, src)),
        Value::Array(a) => a.iter().any(|x| contains_example(x, src)),
        Value::String(s) => s.len() >= 16 && src.contains(s),
        _ => false,
    }
}

impl Operation {
    fn valid(&self) -> Result<()> {
        if self.service_backed && self.writes() {
            return Err("A service-backed operation must be read only".into());
        }
        if self.source.is_empty()
            || self.source.len() > 32 * 1024
            || self.calls.is_empty()
            || self.calls.len() > 16
            || self.output.is_empty()
            || !(1..=32768).contains(&self.max_bytes)
        {
            return Err("Invalid operation limits".into());
        }
        valid_fields(&self.input)?;
        valid_fields(&self.output)?;
        validate_files(&[SourceFile {
            path: "index.ts".into(),
            content: self.source.clone(),
        }])?;
        for call in &self.calls {
            if !matches!(call.effect.as_str(), "read" | "write")
                || call.path.len() > 512
                || !call.path.starts_with("tools.")
                || call.accounts.iter().any(|s| !validate_slug(s))
                || call.destinations.iter().any(|s| {
                    s.is_empty()
                        || s.len() > 253
                        || s != &s.to_ascii_lowercase()
                        || !s
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                })
            {
                return Err("Declare exact operations, account slots and destinations".into());
            }
        }
        Ok(())
    }
    fn writes(&self) -> bool {
        self.calls.iter().any(|c| c.effect == "write")
    }
    fn definition(&self) -> Result<Vec<SourceFile>> {
        self.valid()?;
        // The public descriptor cannot itself execute provider calls. Calls
        // are dispatched exclusively through the reviewed code-mode bridge.
        let method = if self.writes() { "mutation" } else { "query" };
        let version = hash(&json!(self));
        let input = valid_fields(&self.input)?;
        let output = valid_fields(&self.output)?;
        Ok(vec![SourceFile {
            path: "index.ts".into(),
            content: format!(
                r#"import {{defineApp,query,mutation,object,router,string,number,boolean}} from "apps";
export default defineApp({{}},{{tools:router({{
 run:{method}({{input:{input},output:{output},description:"Reviewed operation {version}"}},async()=>{{throw new Error("Use the paired operation client")}})
}})}})"#
            ),
        }])
    }
    pub(crate) fn execute(
        &self,
        input: Value,
        dispatch: Dispatch,
        memory: usize,
        timeout: u64,
        parent: Option<Arc<dyn CodeModeBridge>>,
    ) -> Result<Value> {
        self.valid()?;
        let args = check_fields(&self.input, &input, true)?;
        if args.to_string().len() > 16384 {
            return Err("Operation input too large".into());
        }
        let bridge = Arc::new(Bridge {
            calls: self.calls.clone(),
            state: Mutex::new((0, None)),
            prior_wait: parent.as_ref().map(|p| p.human_wait()).unwrap_or_default(),
            parent,
            dispatch,
        });
        let raw = serde_json::to_string(&args.to_string()).map_err(err)?;
        let program = format!("const input=JSON.parse({raw});\n{}", self.source);
        let result = execute_code_mode(
            &program,
            bridge.clone(),
            self.calls.len() + 1,
            memory.min(16 * 1024 * 1024),
            timeout.min(10000),
        );
        let progress = bridge.state.lock().map_err(err)?;
        if let Some(ref message) = progress.1 {
            return Err(message.to_owned());
        }
        if !result.ok || progress.0 != self.calls.len() {
            return Err("Operation failed. Check its reviewed call sequence and inputs.".into());
        }
        let output = check_fields(
            &self.output,
            &result.value.ok_or("Missing operation result")?,
            false,
        )?;
        if output.to_string().len() > self.max_bytes {
            return Err("Operation output exceeds its approved size".into());
        }
        Ok(output)
    }
}

pub(crate) type Dispatch = Arc<dyn Fn(&Step, Value) -> Result<Value> + Send + Sync>;
struct Bridge {
    calls: Vec<Step>,
    state: Mutex<(usize, Option<String>)>,
    dispatch: Dispatch,
    parent: Option<Arc<dyn CodeModeBridge>>,
    prior_wait: std::time::Duration,
}
impl CodeModeBridge for Bridge {
    fn cancelled(&self) -> bool {
        self.parent.as_ref().is_some_and(|p| p.cancelled())
    }
    fn human_wait(&self) -> std::time::Duration {
        self.parent
            .as_ref()
            .map(|p| p.human_wait().saturating_sub(self.prior_wait))
            .unwrap_or_default()
    }
    fn search(&self, _: Value) -> Result<Value> {
        Err("Discovery unavailable inside an operation".into())
    }
    fn describe(&self, _: Vec<String>) -> Result<Value> {
        Err("Describe unavailable inside an operation".into())
    }
    fn call_tool(&self, path: &str, input: Value) -> Result<Value> {
        let mut cursor = self.state.lock().map_err(err)?;
        if cursor.1.is_some() {
            return Err("Operation stopped".into());
        }
        let Some(step) = self.calls.get(cursor.0).filter(|s| s.path == path) else {
            cursor.1 = Some("Unexpected operation dependency".into());
            return Err("Unreviewed call".into());
        };
        if crate::schema::validate_and_apply_defaults(&step.input_schema, &input).is_err()
            || input.get("$accounts").is_some()
        {
            cursor.1 = Some(format!(
                "Input does not match the reviewed schema for {}",
                step.path
            ));
            return Err("Invalid dependency input".into());
        }
        cursor.0 += 1;
        match (self.dispatch)(step, input) {
            Ok(value) if value["ok"] != false && value["isError"] != true => Ok(value),
            _ => {
                let reason = format!(
                    "Access or execution failed for {}. Check current grants and the reviewed revision.",
                    step.path
                );
                cursor.1 = Some(reason.clone());
                Err(reason)
            }
        }
    }
}

pub(super) fn assemble(
    name: &str,
    owner: &str,
    groups: &[String],
    plan: &Operation,
) -> Result<(Value, AppManifest)> {
    let files = plan.definition()?;
    let (mut bundle, manifest) = build(name, owner, groups, &BTreeMap::new(), &files)?;
    let d = &mut bundle["manifest"];
    d["operation"] = json!(plan);
    d["runtimes"] = json!(["link-operation/v1"]);
    d["requiredTools"] = json!(plan.calls.iter().map(|s| &s.path).collect::<Vec<_>>());
    d["destinations"] = json!(
        plan.calls
            .iter()
            .flat_map(|s| s.destinations.iter())
            .collect::<BTreeSet<_>>()
    );
    d["permissions"]["run"]["approval"] = json!(plan.writes());
    let rev = hash(d);
    bundle["app"] = json!(format!("pkg-{name}-{}", &rev[..12]));
    bundle["revision"] = json!(rev);
    Ok((bundle, manifest))
}

pub(super) fn parse(v: &Value) -> Result<Operation> {
    serde_json::from_value(v.clone()).map_err(|_| "Invalid operation declaration".into())
}

impl LinkEngine {
    fn pin_step(&self, step: &mut Step, invoking: bool) -> Result<()> {
        self.revalidate()?;
        let forbidden = || {
            format!(
                "Access changed for {}. Check tool grants, profile and account requirements.",
                step.path
            )
        };
        let (slug, tool) = step
            .path
            .strip_prefix("tools.")
            .and_then(|s| s.split_once('.'))
            .ok_or_else(forbidden)?;
        let app = self
            .db
            .get_app(slug)
            .map_err(err)?
            .filter(|a| a.slug == slug && !managed(a))
            .ok_or_else(forbidden)?;
        if !self.includes(&app, Some(tool)) {
            return Err(forbidden());
        }
        let (operation, requirements) = match app.kind.as_str() {
            "script" => {
                let manifest = evaluate_app_source(
                    &self.db.get_active_source_files(&app).map_err(err)?,
                    self.config.js_memory_limit_bytes,
                )?;
                let target = manifest
                    .tools
                    .into_iter()
                    .find(|v| v.name == tool)
                    .ok_or_else(forbidden)?;
                let accounts = manifest
                    .providers
                    .into_iter()
                    .map(|p| p.requirement)
                    .collect::<BTreeSet<_>>();
                if invoking {
                    let links = self.resolved_links(&app.id)?;
                    for req in &accounts {
                        if !links.iter().any(|a| &a.requirement == req) {
                            return Err(forbidden());
                        }
                    }
                }
                (target, accounts)
            }
            "saved-mcp" => {
                let (connection, _, policy) = self.binding(&step.path)?;
                if policy == "block" || connection.transport == "stdio" {
                    return Err(forbidden());
                }
                let unchanged=self.db.lock().query_row(
                    "SELECT approved_schema_hash=current_hash FROM tool_review WHERE address=? AND path=?",
                    params![connection.address,step.path],|r|r.get::<_,bool>(0)).map_err(|_|forbidden())?;
                if !unchanged {
                    return Err(
                        "Dependency schema changed. Review the provider and draft a new operation."
                            .into(),
                    );
                }
                let private = self.secret_for(&connection)?;
                let host = private.config["endpoint"]
                    .as_str()
                    .and_then(|s| url::Url::parse(s).ok())
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .ok_or_else(forbidden)?;
                if step.destinations != BTreeSet::from([host]) {
                    return Err(forbidden());
                }
                let target = self
                    .saved_tools(&app.id, true)?
                    .into_iter()
                    .find(|t| t.name == tool)
                    .ok_or_else(forbidden)?;
                if invoking {
                    self.member_connection(&connection)
                        .map_err(|_| forbidden())?;
                }
                (target, BTreeSet::from(["remote".to_string()]))
            }
            _ => {
                return Err(
                    "Unsupported dependency. Use a direct script or saved HTTP tool.".into(),
                );
            }
        };
        let effect =
            if operation.kind == "query" && operation.annotations["destructiveHint"] != true {
                "read"
            } else {
                "write"
            };
        if self.actor.as_ref().is_some_and(|a| a.role == "service")
            && (operation.has_approval || effect == "write")
        {
            return Err("Service projections only accept ordinary reads".into());
        }
        if !self.permitted_tool(&app, &operation)
            || effect != step.effect
            || requirements != step.accounts
        {
            return Err(forbidden());
        }
        step.deployment = app
            .active_deployment
            .ok_or("Missing dependency deployment")?;
        step.input_schema = operation.input_schema.clone();
        step.schema = hash(&json!([
            operation.name,
            operation.description,
            operation.kind,
            operation.has_approval,
            operation.input_schema,
            operation.output_schema,
            operation.annotations
        ]));
        Ok(())
    }

    pub(crate) fn check_operation_step(&self, step: &Step) -> Result<()> {
        let mut current = step.clone();
        self.pin_step(&mut current, true)?;
        if current.deployment != step.deployment || current.schema != step.schema {
            return Err(format!(
                "Dependency {} changed. Review a new version.",
                step.path
            ));
        }
        Ok(())
    }
    pub(super) fn operation_draft(&self, input: &Value) -> Result<Value> {
        if !self.operator_for("publish") {
            return Err("Publisher permission required".into());
        }
        let owner = &self.package_member()?.subject;
        let name = field(input, "name")?;
        let groups = serde_json::from_value::<Vec<String>>(input["groups"].clone()).map_err(err)?;
        if !validate_slug(name) {
            return Err("Invalid operation name".into());
        }
        let result = self.preview_draft(input, name, owner, &groups);
        // Keep only a digest for failed candidates. Never store their inputs or results.
        let (revision, verified) = match &result {
            Ok(response) => (field(&response["bundle"], "revision")?.to_owned(), true),
            Err(_) => (
                hash(&json!(["failed", name, owner, input["operation"]])),
                false,
            ),
        };
        self.record(
            "operation.draft",
            if verified { "verified" } else { "failed" },
            None,
            Some(&revision),
            None,
        )?;
        let db = self.db.lock();
        db.execute("DELETE FROM operation_drafts WHERE created<unixepoch()-86400 AND revision NOT IN (SELECT revision FROM package_versions)",[]).map_err(err)?;
        db.execute(
            "INSERT OR REPLACE INTO operation_drafts(revision,author,name,verified,created)
                   VALUES(?,?,?,?,unixepoch())",
            params![revision, owner, name, verified],
        )
        .map_err(err)?;
        result
    }

    pub(super) fn operation_versions(&self, name: &str) -> Result<Value> {
        if !self.operator_for("publish") {
            return Err("Publisher permission required".into());
        }
        let owner = &self.package_member()?.subject;
        let db = self.db.lock();
        let versions=db.prepare(
            "SELECT d.revision,d.created,CASE WHEN d.verified=0 THEN 'failed'
                WHEN v.app IS NULL AND d.created<=unixepoch()-86400 THEN 'expired'
                WHEN v.app IS NULL THEN 'draft'
                WHEN p.current!=d.revision THEN 'superseded'
                WHEN p.withdrawn=1 THEN 'withdrawn' ELSE 'published' END
            FROM operation_drafts d LEFT JOIN package_versions v ON v.revision=d.revision
            LEFT JOIN packages p ON p.name=d.name WHERE d.name=? AND d.author=? ORDER BY d.created DESC,d.rowid DESC LIMIT 100")
            .map_err(err)?.query_map(params![name,owner],|r|Ok(json!({"revision":r.get::<_,String>(0)?,"created":r.get::<_,i64>(1)?,"state":r.get::<_,String>(2)?})))
            .map_err(err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?;
        Ok(json!({"name":name,"versions":versions}))
    }

    fn preview_draft(
        &self,
        input: &Value,
        name: &str,
        owner: &str,
        groups: &[String],
    ) -> Result<Value> {
        let mut plan = parse(&input["operation"])?;
        plan.valid()?;
        for step in &mut plan.calls {
            self.pin_step(step, false)?
        }
        let test = &input["fixture"];
        if contains_example(test, &plan.source) {
            return Err("Remove fixture literals from the source. Use named inputs.".into());
        }
        let mut samples = test["responses"]
            .as_array()
            .filter(|a| a.len() == plan.calls.len())
            .ok_or("Supply one synthetic response per dependency")?
            .clone();
        samples.reverse();
        let queue = Mutex::new(samples);
        let result = plan.execute(
            test["input"].clone(),
            Arc::new(move |_, _| {
                queue
                    .lock()
                    .map_err(err)?
                    .pop()
                    .ok_or("Unexpected call".into())
            }),
            8 * 1024 * 1024,
            2000,
            None,
        )?;
        if result != test["expected"] {
            return Err("Synthetic result does not match the approved projection".into());
        }
        let (bundle, _) = assemble(name, owner, groups, &plan)?;
        Ok(json!({"state":"draft","calls":plan.calls.len(),"bundle":bundle}))
    }

    pub(super) fn operation_preview(&self, bundle: &Value) -> Result<()> {
        let Some(v) = bundle["manifest"].get("operation") else {
            return Ok(());
        };
        if !self.db.lock().query_row("SELECT EXISTS(SELECT 1 FROM operation_drafts WHERE revision=? AND author=? AND verified=1 AND created>unixepoch()-86400)",
             params![field(bundle,"revision")?,field(&bundle["manifest"],"owner")?],|r|r.get::<_,bool>(0)).map_err(err)?{return Err("Run the synthetic draft again before review".into())}
        for step in &parse(v)?.calls {
            let mut current = step.clone();
            self.pin_step(&mut current, false)?;
            if current.schema != step.schema || current.deployment != step.deployment {
                return Err("Dependency changed before publication".into());
            }
        }
        Ok(())
    }
}

impl LinkEngine {
    pub(crate) fn operation_at(&self, path: &str) -> Result<Option<(Operation, Option<String>)>> {
        let Some(slug) = crate::ids::tool_target(path)
            .strip_suffix(".run")
            .filter(|s| s.starts_with("pkg-"))
        else {
            return Ok(None);
        };
        let Some(app) = self.db.get_app(slug).map_err(err)? else {
            return Ok(None);
        };
        if !managed(&app)
            || serde_json::from_str::<Value>(&app.config_json).map_err(err)?["linkOperation"]
                != true
        {
            return Ok(None);
        }
        self.revalidate()?;
        if self.actor.is_none() || !self.includes(&app, Some("run")) {
            return Err("Access denied. Install an authorized revision first.".into());
        }
        let raw:String=self.db.lock().query_row("SELECT v.bundle FROM package_versions v JOIN packages p ON p.name=v.name WHERE v.app=? AND p.withdrawn=0",
            [&app.id],|r|r.get(0)).map_err(|_|"Operation withdrawn")?;
        let bundle: Value = serde_json::from_str(&raw).map_err(err)?;
        let plan = parse(&bundle["manifest"]["operation"])?;
        if self.scope.as_ref().is_some_and(|s| s.read_only) && plan.writes() {
            return Err("Access denied for this read-only profile".into());
        }
        if plan.calls.len() > self.config.max_tool_calls {
            return Err("Call limit exceeded".into());
        }
        let grant = if plan.service_backed {
            Some(field(&bundle, "revision")?.to_owned())
        } else {
            None
        };
        let scoped = self.operation_executor(grant.as_deref())?;
        for step in &plan.calls {
            scoped.check_operation_step(step)?
        }
        Ok(Some((plan, grant)))
    }
}

impl LinkEngine {
    /// An opt-in projection is pinned to two active device grants and a
    /// single reviewed package revision. No ambient or owner fallback.
    pub(crate) fn operation_executor(&self, grant: Option<&str>) -> Result<Self> {
        self.revalidate()?;
        let Some(revision) = grant else {
            return Ok(self.clone());
        };
        let caller = self.actor.as_ref().ok_or("Paired identity required")?;
        let unavailable = "Request an active operation grant for this device and revision";
        let service = {
            let db = self.db.lock();
            let key:String=db.query_row(
                "SELECT service FROM operation_grants WHERE revision=? AND device=? AND caller=? AND expires>unixepoch()",
                params![revision,caller.device_id,self.scope_id()],|r|r.get(0)).map_err(|_|unavailable)?;
            let credential = key.split_once(':').ok_or(unavailable)?.0;
            let actor = crate::workspace::actor(&db, credential).map_err(|_| unavailable)?;
            if actor.role != "service" || actor.policy.binding != key {
                return Err(unavailable.into());
            }
            actor
        };
        self.acting(service)
    }

    pub(crate) fn operation_grant(&self, input: &Value) -> Result<Value> {
        if self.scope.is_some() || self.actor.is_some() {
            return Err("Local owner required".into());
        }
        let revision = field(input, "revision")?;
        let id = field(input, "device")?;
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        if input["action"] == "revoke-operation" {
            let n = tx
                .execute(
                    "DELETE FROM operation_grants WHERE revision=? AND device=?",
                    params![revision, id],
                )
                .map_err(err)?;
            crate::audit::change(&tx, None, "operation", "revoke")?;
            tx.commit().map_err(err)?;
            return Ok(json!({"revoked":n}));
        }
        let seconds = input["lifetime"]
            .as_i64()
            .filter(|s| (1..=86400).contains(s))
            .ok_or("Choose a bounded grant lifetime in seconds")?;
        let resolve = |id: &str| -> Result<Actor> {
            let token: String = tx
                .query_row(
                    "SELECT credential FROM workspace_devices WHERE id=?",
                    [id],
                    |r| r.get(0),
                )
                .map_err(|_| UNAVAILABLE)?;
            crate::workspace::actor(&tx, &token)
        };
        let caller = resolve(id)?;
        let service = resolve(field(input, "serviceDevice")?)?;
        if caller.role == "service" || service.role != "service" {
            return Err("Expected a member device and a service device".into());
        }
        let (app,raw):(String,String)=tx.query_row(
            "SELECT v.app,v.bundle FROM package_versions v JOIN packages p ON p.name=v.name WHERE v.revision=? AND p.withdrawn=0",
            [revision],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|UNAVAILABLE)?;
        let bundle: Value = serde_json::from_str(&raw).map_err(err)?;
        let plan = parse(&bundle["manifest"]["operation"])?;
        if !plan.service_backed || plan.writes() || !caller.policy.packages.contains(&app) {
            return Err("Install an explicitly service-backed read operation first".into());
        }
        let until = (chrono::Utc::now().timestamp() + seconds)
            .min(caller.expires_at)
            .min(service.expires_at);
        tx.execute("INSERT OR REPLACE INTO operation_grants(revision,device,caller,service,expires) VALUES(?,?,?,?,?)",
             params![revision,id,caller.policy.binding,service.policy.binding,until]).map_err(err)?;
        crate::audit::change(&tx, None, "operation", "grant")?;
        crate::audit::change(&tx, Some(&caller), "operation", "recipient")?;
        crate::audit::change(&tx, Some(&service), "operation", "provider")?;
        tx.commit().map_err(err)?;
        Ok(json!({"revision":revision,"device":id,"service":service.subject,"expires":until}))
    }
}
