use super::*;
use rusqlite::{Connection as Sqlite, OptionalExtension, params};

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS gateway_connections(
 address TEXT PRIMARY KEY,
 app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
 public TEXT NOT NULL,
 sealed BLOB NOT NULL,
 generation INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS gateway_tools(
 path TEXT PRIMARY KEY,
 address TEXT NOT NULL REFERENCES gateway_connections(address) ON DELETE CASCADE,
 upstream TEXT NOT NULL, policy TEXT NOT NULL, description TEXT NOT NULL,
 kind TEXT NOT NULL, input TEXT NOT NULL, output TEXT,
 UNIQUE(address,upstream));
CREATE INDEX IF NOT EXISTS gateway_tools_by_address ON gateway_tools(address);
CREATE TABLE IF NOT EXISTS tool_ui(path TEXT PRIMARY KEY REFERENCES gateway_tools(path) ON DELETE CASCADE,meta TEXT NOT NULL,app_only INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS discoveries(address TEXT PRIMARY KEY REFERENCES gateway_connections(address) ON DELETE CASCADE, success TEXT,elapsed INTEGER,state TEXT);
CREATE TABLE IF NOT EXISTS tool_review(path TEXT PRIMARY KEY, address TEXT NOT NULL REFERENCES gateway_connections(address) ON DELETE CASCADE, approved TEXT NOT NULL, current TEXT NOT NULL, approved_schema_hash TEXT NOT NULL, current_hash TEXT NOT NULL);
-- A 0.3.0 gateway reopening this profile copies current into approved even
-- on repeat approval. Keep the stored spec when current is the empty sentinel.
CREATE TRIGGER IF NOT EXISTS keep_unchanged_tool_review
BEFORE UPDATE OF approved ON tool_review
WHEN OLD.current='' AND NEW.approved='' AND OLD.approved_schema_hash=OLD.current_hash
BEGIN
 SELECT RAISE(IGNORE);
END;
CREATE TABLE IF NOT EXISTS gateway_aliases(
 address TEXT NOT NULL REFERENCES gateway_connections(address) ON DELETE CASCADE,
 upstream TEXT NOT NULL, path TEXT NOT NULL UNIQUE, PRIMARY KEY(address,upstream));
CREATE TABLE IF NOT EXISTS native_catalog(app_id TEXT PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE,tools TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS gateway_access(
 target TEXT PRIMARY KEY, address TEXT NOT NULL REFERENCES gateway_connections(address) ON DELETE CASCADE,
 action TEXT NOT NULL CHECK(action IN ('approve','ask','block')));
CREATE VIEW IF NOT EXISTS effective_gateway_tools AS
 SELECT t.path,t.address,t.upstream,t.description,t.kind,t.input,t.output,
        coalesce(o.action,d.action,t.policy) AS policy,
        t.policy AS original, o.action AS override, d.action AS connection_policy
 FROM gateway_tools t LEFT JOIN gateway_access o ON o.target=t.path
 LEFT JOIN gateway_access d ON d.target=t.address;
CREATE TABLE IF NOT EXISTS gateway_policies(
 id TEXT PRIMARY KEY, policy TEXT NOT NULL,
 position NUMERIC GENERATED ALWAYS AS (json_extract(policy,'$.position')) VIRTUAL);
"#;

/// Old imports already saved the source position inside the policy. Project
/// it with numeric affinity so "10" follows "2", then repair cached decisions
/// in the same transaction. Explicit local overrides live in gateway_access.
pub(crate) fn initialize(db: &Sqlite) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)?;
    let has_position = || {
        db.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_xinfo('gateway_policies')
                            WHERE name='position')",
            [],
            |r| r.get::<_, bool>(0),
        )
    };
    if has_position()? {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    if !has_position()? {
        tx.execute_batch(
            "ALTER TABLE gateway_policies ADD COLUMN position NUMERIC
             GENERATED ALWAYS AS (json_extract(policy,'$.position')) VIRTUAL;",
        )?;
        let policies = ordered_policies(&tx)?;
        if !policies.is_empty() {
            let paths = {
                let mut stmt =
                    tx.prepare("SELECT path,policy FROM gateway_tools WHERE policy <> 'block'")?;
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (path, previous) in paths {
                let action = policy_for(&policies, &path, previous != "approve");
                if action != previous {
                    tx.execute(
                        "UPDATE gateway_tools SET policy=?1 WHERE path=?2",
                        params![action, path],
                    )?;
                }
            }
        }
    }
    tx.commit()
}

fn ordered_policies(db: &Sqlite) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare("SELECT policy FROM gateway_policies ORDER BY position,id")?;
    stmt.query_map([], |r| {
        let text = r.get::<_, String>(0)?;
        serde_json::from_str(&text).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })
    })?
    .collect()
}

pub(crate) fn read_policies(db: &Sqlite) -> Result<Vec<Value>> {
    ordered_policies(db).map_err(err)
}
fn matches(pattern: &str, path: &str) -> bool {
    let mut rest = path;
    let mut parts = pattern.split('*').peekable();
    let Some(prefix) = parts.next() else {
        return false;
    };
    if parts.peek().is_none() {
        return pattern == path;
    }
    let Some(s) = rest.strip_prefix(prefix) else {
        return false;
    };
    rest = s;
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        let Some((_, after)) = rest.split_once(part) else {
            return false;
        };
        rest = after;
    }
    true
}
pub(crate) fn policy_for(policies: &[Value], path: &str, needs: bool) -> &'static str {
    let full = crate::ids::tool_target(path);
    let short = format!(
        "{}.{}",
        full.split('.').next().unwrap_or(""),
        full.rsplit('.').next().unwrap_or("")
    );
    let mut choice = if needs { "ask" } else { "approve" };
    for p in policies {
        let pattern = crate::ids::tool_target(p["pattern"].as_str().unwrap_or(""));
        if !matches(pattern, full) && !matches(pattern, &short) {
            continue;
        }
        match p["action"].as_str() {
            Some("approve") => choice = "approve",
            Some("block" | "deny") => return "block",
            _ => choice = "ask",
        }
    }
    choice
}

pub(crate) struct ToolRow<'a> {
    pub name: &'a str,
    pub upstream: &'a str,
    pub description: &'a str,
    pub kind: &'a str,
    pub input: &'a str,
    pub output: Option<&'a str>,
    pub approval: bool,
}
pub(crate) fn insert_tool(
    db: &Sqlite,
    c: &Connection,
    t: ToolRow<'_>,
    policies: &[Value],
) -> Result<()> {
    let path = format!("{}.{}", c.address, t.name);
    let action = policy_for(policies, &path, t.approval);
    db.execute("INSERT INTO gateway_tools(path,address,upstream,policy,description,kind,input,output) VALUES (?,?,?,?,?,?,?,?)",
   params![path,c.address,t.upstream,action,t.description,t.kind,t.input,t.output]).map_err(err)?;
    let input: Value = serde_json::from_str(t.input).map_err(|_| "invalid_tool_schema")?;
    let spec=json!({"description":t.description,"inputSchema":input,"outputSchema":t.output.and_then(|s|serde_json::from_str::<Value>(s).ok())}).to_string();
    let hash = crate::ids::sha256_hex(spec.as_bytes());
    db.execute(
        "INSERT INTO tool_review(path,address,approved,current,approved_schema_hash,current_hash) VALUES(?1,?2,?3,'',?4,?4) ON CONFLICT(path) DO UPDATE SET current=CASE WHEN excluded.current_hash=tool_review.approved_schema_hash THEN '' ELSE excluded.approved END,current_hash=excluded.current_hash",
        params![path, c.address, spec, hash],
    )
    .map_err(err)?;
    crate::search_index::insert(
        db,
        crate::search_index::Document {
            path: &path,
            slug: &c.integration,
            name: &c.label,
            description: t.description,
            input: &input,
            accounts: &c.name,
        },
    )
    .map_err(err)?;
    Ok(())
}
impl LinkEngine {
    pub fn connections(&self) -> Result<Vec<Connection>> {
        let db = self.db.lock();
        let mut q = db
            .prepare("SELECT public FROM gateway_connections WHERE address NOT LIKE 'member:%' ORDER BY address")
            .map_err(err)?;
        q.query_map([], |r| r.get::<_, String>(0))
            .map_err(err)?
            .map(|s| serde_json::from_str(&s.map_err(err)?).map_err(err))
            .collect()
    }
    pub(crate) fn secret_for(&self, c: &Connection) -> Result<PrivateConnection> {
        let data: Vec<u8> = self
            .db
            .lock()
            .query_row(
                "SELECT sealed FROM gateway_connections WHERE address=?1 AND generation=?2",
                params![c.address, c.generation],
                |r| r.get(0),
            )
            .map_err(|_| "connection_changed")?;
        let plain = self
            .vault
            .decrypt(&c.address, &data)
            .map_err(|_| "credentials_unavailable")?;
        serde_json::from_slice(&plain).map_err(|_| "credentials_unavailable".into())
    }
    pub(super) fn update_saved(
        &self,
        c: &mut Connection,
        private: Option<&PrivateConnection>,
    ) -> Result<()> {
        let encrypted = private
            .map(|p| {
                self.vault
                    .encrypt(
                        &c.address,
                        &serde_json::to_vec(p).expect("serializable profile"),
                    )
                    .map_err(err)
            })
            .transpose()?;
        let previous = c.generation;
        c.generation += 1;
        let n=self.db.lock().execute("UPDATE gateway_connections SET public=?1,sealed=coalesce(?2,sealed),generation=?3 WHERE address=?4 AND generation=?5",
       params![serde_json::to_string(c).map_err(err)?,encrypted,c.generation,c.address,previous]).map_err(err)?;
        if n != 1 {
            return Err("connection_changed".into());
        }
        self.gateway.sessions.invalidate(&c.address);
        Ok(())
    }
    pub fn access_override(&self, target: &str) -> Result<Option<String>> {
        self.db
            .lock()
            .query_row(
                "SELECT action FROM gateway_access WHERE target=?1",
                [target],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }
    /// Only authenticated management clients can edit rules. Never expose a
    /// grant operation as a tool callable by a program under evaluation.
    pub fn set_access(&self, args: &Value) -> Result<Value> {
        let target = args["target"].as_str().ok_or("missing_target")?;
        let action = args["action"].as_str().ok_or("missing_action")?;
        if !matches!(action, "approve" | "ask" | "block" | "inherit") {
            return Err("invalid_action".into());
        }
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        let address:String=tx.query_row("SELECT address FROM gateway_connections WHERE address=?1 UNION ALL SELECT address FROM gateway_tools WHERE path=?1",[target],|r|r.get(0)).map_err(|_|"unknown_target")?;
        if let Some(expected) = args.get("expected") {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT action FROM gateway_access WHERE target=?1",
                    [target],
                    |r| r.get(0),
                )
                .optional()
                .map_err(err)?;
            if expected != &json!(existing) {
                return Err("access_changed_reload".into());
            }
        }
        if action == "inherit" {
            tx.execute("DELETE FROM gateway_access WHERE target=?1", [target])
                .map_err(err)?;
        } else {
            tx.execute("INSERT INTO gateway_access(target,address,action) VALUES (?,?,?) ON CONFLICT(target) DO UPDATE SET action=excluded.action",params![target,address,action]).map_err(err)?;
        }
        if action == "approve" {
            tx.execute(
                "UPDATE tool_review SET approved=current,current='',approved_schema_hash=current_hash WHERE path=? AND approved_schema_hash!=current_hash AND current!=''",
                [target],
            )
            .map_err(err)?;
        }
        crate::audit::change(&tx, self.actor.as_ref(), "access", action)?;
        tx.commit().map_err(err)?;
        drop(db);
        self.gateway.auth.changed();
        Ok(json!({"address":address,"target":target,"action":action}))
    }
    pub fn policies(&self) -> Result<Vec<Value>> {
        read_policies(&self.db.lock())
    }
    pub(crate) fn binding(&self, path: &str) -> Result<(Connection, String, String)> {
        let row:(String,String,String)=self.db.lock().query_row("SELECT c.public,t.upstream,t.policy FROM effective_gateway_tools t JOIN gateway_connections c ON c.address=t.address WHERE t.path=?1",[path],
     |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(err)?.ok_or("UnknownTool: no saved operation with that path")?;
        Ok((serde_json::from_str(&row.0).map_err(err)?, row.1, row.2))
    }
    pub(super) fn connection_count(&self, address: &str) -> Result<usize> {
        self.db
            .lock()
            .query_row(
                "SELECT count(*) FROM gateway_tools WHERE address=?1",
                [address],
                |r| r.get(0),
            )
            .map_err(err)
    }
    pub(super) fn connection_tools(&self, address: &str) -> Result<Vec<Value>> {
        Self::connection_tools_in(&self.db.lock(), address)
    }

    /// Test the first authenticated discovery against real aliases and policy.
    /// Only an explicit catalog refresh can commit these results.
    pub(crate) fn preview_first_catalog(
        &self,
        c: &Connection,
        tools: &[Value],
    ) -> Result<Vec<Value>> {
        if self.actor.is_some() || self.scope.is_some() {
            return Err("Operator action".into());
        }
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        let empty=tx.query_row("SELECT EXISTS(SELECT 1 FROM gateway_connections WHERE address=?1 AND generation=?2 AND NOT EXISTS(SELECT 1 FROM gateway_tools WHERE address=?1))",params![c.address,c.generation],|r|r.get::<_,bool>(0)).map_err(err)?;
        if !empty {
            return Err("Connection changed. Reload and try again.".into());
        }
        Self::replace_tools_in(&tx, c, tools)?;
        let preview = Self::connection_tools_in(&tx, &c.address)?;
        tx.rollback().map_err(err)?;
        Ok(preview)
    }

    fn connection_tools_in(db: &Sqlite, address: &str) -> Result<Vec<Value>> {
        let mut s=db.prepare("SELECT t.path,t.kind,t.policy,t.override,t.connection_policy,t.original,r.approved,r.current,r.approved_schema_hash,r.current_hash FROM effective_gateway_tools t LEFT JOIN tool_review r ON r.path=t.path WHERE t.address=?1 ORDER BY t.path").map_err(err)?;
        s.query_map([address],|r|{
            let p:String=r.get(0)?;
            let policy:String=r.get(2)?;
            let before=r.get::<_,Option<String>>(8)?;
            let after=r.get::<_,Option<String>>(9)?;
            let changed=before!=after&&policy!="block";
            let mut row=json!({"path":p,"address":p,"name":p.get(address.len()+1..).unwrap_or_default(),"kind":r.get::<_,String>(1)?,"policy":if changed{"ask"}else{&policy},"override":r.get::<_,Option<String>>(3)?,"inherited":r.get::<_,Option<String>>(4)?.unwrap_or(r.get::<_,String>(5)?),"changed":changed});
            if changed{
                row["previous"]=serde_json::from_str(&r.get::<_,String>(6)?).unwrap_or_default();
                row["current"]=serde_json::from_str(&r.get::<_,String>(7)?).unwrap_or_default();
            }
            Ok(row)
        }).map_err(err)?.collect::<rusqlite::Result<_>>().map_err(err)
    }
    fn map_saved_tool(r: &rusqlite::Row<'_>) -> rusqlite::Result<DiscoveredTool> {
        let path: String = r.get(0)?;
        let name = path.splitn(3, '.').nth(2).unwrap_or_default().to_owned();
        let input: Option<String> = r.get(3)?;
        Ok(DiscoveredTool {
            name,
            kind: r.get(1)?,
            description: r.get(2)?,
            input_schema: input
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null),
            output_schema: None,
            has_approval: r.get::<_, String>(4)? != "approve",
            approval_static: None,
            annotations: r
                .get::<_, Option<String>>(5)?
                .and_then(|m| serde_json::from_str(&m).ok())
                .unwrap_or_default(),
        })
    }
    pub(crate) fn saved_tools(&self, app: &str, detail: bool) -> Result<Vec<DiscoveredTool>> {
        let db = self.db.lock();
        let mut s=db.prepare("SELECT t.path,t.kind,t.description,CASE WHEN ?2 THEN t.input END, t.policy,(SELECT meta FROM tool_ui WHERE path=t.path) FROM effective_gateway_tools t JOIN gateway_connections c ON c.address=t.address WHERE c.app_id=?1 ORDER BY t.path").map_err(err)?;
        s.query_map(params![app, detail], Self::map_saved_tool)
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)
    }
    pub(crate) fn saved_tool(
        &self,
        app_id: &str,
        full_path: &str,
        detail: bool,
    ) -> Result<Option<DiscoveredTool>> {
        let db = self.db.lock();
        db.query_row(
            "SELECT t.path,t.kind,t.description,CASE WHEN ?3 THEN t.input END,t.policy,(SELECT meta FROM tool_ui WHERE path=t.path) FROM effective_gateway_tools t JOIN gateway_connections c ON c.address=t.address WHERE c.app_id=?1 AND t.path=?2",
            params![app_id, full_path, detail],
            Self::map_saved_tool,
        )
        .optional()
        .map_err(err)
    }
    pub(crate) fn saved_tool_paths(&self, app_id: &str) -> Result<Vec<(String, String, Value)>> {
        let db = self.db.lock();
        let mut s = db
            .prepare(
                "SELECT t.path,t.kind,(SELECT meta FROM tool_ui WHERE path=t.path) FROM effective_gateway_tools t JOIN gateway_connections c ON c.address=t.address WHERE c.app_id=?1 AND NOT EXISTS(SELECT 1 FROM tool_ui u WHERE u.path=t.path AND u.app_only=1) ORDER BY t.path",
            )
            .map_err(err)?;
        s.query_map([app_id], |r| {
            let path: String = r.get(0)?;
            let name = path.splitn(3, '.').nth(2).unwrap_or_default().to_owned();
            let annotations = r
                .get::<_, Option<String>>(2)?
                .and_then(|m| serde_json::from_str(&m).ok())
                .unwrap_or_default();
            Ok((name, r.get(1)?, annotations))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)
    }
    pub(crate) fn saved_ui_tools(&self, app_id: &str) -> Result<Vec<DiscoveredTool>> {
        let db = self.db.lock();
        let mut s = db
            .prepare(
                "SELECT t.path,t.kind,t.description,t.policy,u.meta FROM tool_ui u JOIN effective_gateway_tools t ON t.path=u.path JOIN gateway_connections c ON c.address=t.address WHERE c.app_id=?1 ORDER BY t.path",
            )
            .map_err(err)?;
        s.query_map([app_id], |r| {
            let path: String = r.get(0)?;
            let name = path.splitn(3, '.').nth(2).unwrap_or_default().to_owned();
            Ok(DiscoveredTool {
                name,
                kind: r.get(1)?,
                description: r.get(2)?,
                input_schema: Value::Null,
                output_schema: None,
                has_approval: r.get::<_, String>(3)? != "approve",
                approval_static: None,
                annotations: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
            })
        })
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)
    }
    pub(crate) fn saved_input(&self, path: &str) -> Option<Value> {
        let text: String = self
            .db
            .lock()
            .query_row(
                "SELECT input FROM gateway_tools WHERE path=?1",
                [path],
                |r| r.get(0),
            )
            .ok()?;
        serde_json::from_str(&text).ok()
    }
    pub(crate) fn replace_tools(&self, c: &Connection, tools: &[Value]) -> Result<()> {
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        Self::replace_tools_in(&tx, c, tools)?;
        tx.commit().map_err(err)
    }

    pub(super) fn replace_tools_in(
        tx: &rusqlite::Transaction<'_>,
        c: &Connection,
        tools: &[Value],
    ) -> Result<()> {
        let policies = read_policies(tx)?;
        tx.execute("INSERT OR IGNORE INTO gateway_aliases SELECT address,upstream,path FROM gateway_tools WHERE address=?",[&c.address]).map_err(err)?;
        let old: BTreeMap<String, String> = {
            let mut q = tx
                .prepare("select upstream,path from gateway_aliases where address=?1")
                .map_err(err)?;
            q.query_map([&c.address], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(err)?
        };
        if tools.is_empty() && !old.is_empty() {
            return Err("empty_catalog_previous_preserved".into());
        }
        tx.execute("DELETE FROM gateway_tools WHERE address=?1", [&c.address])
            .map_err(err)?;
        let mut sorted = tools.iter().collect::<Vec<_>>();
        sorted.sort_by_key(|v| v["name"].as_str().unwrap_or(""));
        let mut seen = std::collections::HashSet::new();
        let mut reserved = old
            .values()
            .cloned()
            .collect::<std::collections::HashSet<_>>();
        for item in sorted {
            if item.get("inputSchema").is_some_and(|s| !s.is_object())
                || item
                    .get("annotations")
                    .is_some_and(|v| !v.is_object() && !v.is_null())
            {
                return Err("invalid_discovery_schema".into());
            }
            let upstream = item["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("invalid_tool_name")?;
            if !seen.insert(upstream) {
                return Err("duplicate_upstream_tool".into());
            }
            let alias = if let Some(path) = old.get(upstream) {
                path[c.address.len() + 1..].to_string()
            } else {
                let seed = upstream.replace(['-', '.'], "_");
                let mut alias = seed.clone();
                let mut i = 1;
                while !reserved.insert(format!("{}.{alias}", c.address)) {
                    i += 1;
                    alias = format!("{seed}_{i}");
                }
                tx.execute(
                    "INSERT INTO gateway_aliases(address,upstream,path) VALUES(?,?,?)",
                    params![c.address, upstream, format!("{}.{alias}", c.address)],
                )
                .map_err(err)?;
                alias
            };
            let readonly = provider_kind(item) == "query";
            let input = item
                .get("inputSchema")
                .cloned()
                .unwrap_or(json!({"type":"object"}))
                .to_string();
            let output = item.get("outputSchema").map(Value::to_string);
            insert_tool(
                tx,
                c,
                ToolRow {
                    name: &alias,
                    upstream,
                    description: item["description"].as_str().unwrap_or(upstream),
                    kind: if readonly { "query" } else { "mutation" },
                    input: &input,
                    output: output.as_deref(),
                    approval: !readonly,
                },
                &policies,
            )?;
            if item["_meta"]["ui"].is_object() {
                let data = json!({"_meta":item["_meta"]});
                tx.execute(
                    "INSERT INTO tool_ui VALUES(?,?,?)",
                    params![
                        format!("{}.{alias}", c.address),
                        data.to_string(),
                        crate::mcp::extensions::app_only(&data)
                    ],
                )
                .map_err(err)?;
            }
        }
        tx.execute("DELETE FROM gateway_access WHERE address=?1 AND target<>?1 AND NOT EXISTS(SELECT 1 FROM gateway_tools WHERE path=target)",[&c.address]).map_err(err)?;
        Ok(())
    }
}

/// A bounded search projection. No arguments, results, private configuration
/// or approval decisions are cached. Read schemas only for returned rows.
pub(crate) struct Index {
    version: i64,
    revision: String,
    by_app: BTreeMap<String, Arc<Vec<DiscoveredTool>>>,
    bytes: usize,
}
impl LinkEngine {
    pub(crate) fn search_saved(&self, app: &str) -> Result<Arc<Vec<DiscoveredTool>>> {
        let db = self.db.lock();
        let version = db
            .query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .map_err(err)?;
        let revision = self.gateway.auth.revision.borrow().clone();
        let mut cache = self
            .gateway
            .search
            .lock()
            .map_err(|_| "Search cache unavailable")?;
        if cache
            .as_ref()
            .is_some_and(|i| i.revision != revision || i.version != version)
        {
            *cache = None;
        }
        let index = cache.get_or_insert_with(|| Index {
            version,
            revision,
            by_app: BTreeMap::new(),
            bytes: 0,
        });
        if let Some(rows) = index.by_app.get(app) {
            return Ok(rows.clone());
        }
        let mut statement = db
            .prepare_cached(
                "SELECT t.path,t.kind,t.description,
                (SELECT group_concat(key,' ') FROM json_each(t.input,'$.properties'))
             FROM gateway_connections c JOIN gateway_tools t ON t.address=c.address
             WHERE c.app_id=?1 AND NOT EXISTS(SELECT 1 FROM tool_ui u WHERE u.path=t.path AND u.app_only=1) ORDER BY t.path",
            )
            .map_err(err)?;
        let mut size = app.len() + 128;
        let tools = statement
            .query_map([app], |row| {
                let path: String = row.get(0)?;
                let name = path.splitn(3, '.').nth(2).unwrap_or_default().to_owned();
                let kind: String = row.get(1)?;
                let description: String = row.get(2)?;
                let props = row
                    .get::<_, Option<String>>(3)?
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                size += std::mem::size_of::<DiscoveredTool>() * 2
                    + name.len()
                    + kind.len()
                    + description.len()
                    + props.len()
                    + 64;
                Ok(DiscoveredTool {
                    name,
                    kind,
                    description,
                    input_schema: Value::Null,
                    output_schema: None,
                    has_approval: false,
                    approval_static: None,
                    annotations: Value::String(props),
                })
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        let tools = Arc::new(tools);
        if index.bytes + size <= 768 * 1024 {
            index.bytes += size;
            index.by_app.insert(app.to_owned(), tools.clone());
        }
        Ok(tools)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_slug_does_not_broaden_a_policy() {
        let rules = [json!({"pattern":"tools.tools.*","action":"block"})];
        assert_eq!(
            policy_for(&rules, "tools.tools.user.default.read", false),
            "block"
        );
        assert_eq!(
            policy_for(&rules, "tools.mail.user.default.read", false),
            "approve"
        );
        let rules = [json!({"pattern":"tools.tools.read","action":"ask"})];
        assert_eq!(
            policy_for(&rules, "tools.tools.user.default.read", false),
            "ask"
        );
    }

    #[tokio::test]
    async fn saved_point_queries_and_describe_preserve_visibility_and_scope() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine =
            LinkEngine::open_in_memory(crate::config::Config::load().with_data_dir(dir.path()))
                .unwrap();
        let addr = "tools.demo.user.default";
        let conn = Connection {
            address: addr.into(),
            integration: "demo".into(),
            name: "default".into(),
            owner: "user".into(),
            label: "Demo".into(),
            transport: "http".into(),
            template: String::new(),
            provider: "demo".into(),
            method: None,
            expires_at: None,
            renewable: false,
            reauth: false,
            receipt: Value::Null,
            generation: 0,
        };
        let now = chrono::Utc::now().to_rfc3339();
        let app = crate::db::AppRecord {
            id: "app_demo".into(),
            slug: "demo".into(),
            name: "Demo".into(),
            kind: "saved-mcp".into(),
            active_deployment: None,
            head_commit: None,
            config_json: "{}".into(),
            requirements_json: "{}".into(),
            created_at: now.clone(),
            updated_at: now,
        };
        engine.db.insert_app(&app).unwrap();
        {
            let db = engine.db.lock();
            db.execute(
                "INSERT INTO gateway_connections(address,app_id,public,sealed,generation) VALUES(?1,?2,?3,?4,0)",
                params![addr, app.id, serde_json::to_string(&conn).unwrap(), Vec::<u8>::new()],
            )
            .unwrap();
        }
        engine
            .replace_tools(
                &conn,
                &[
                    json!({
                        "name": "list_items",
                        "description": "Read items",
                        "inputSchema": {"type":"object","properties":{"q":{"type":"string"}}},
                        "annotations": {"readOnlyHint": true}
                    }),
                    json!({
                        "name": "delete_item",
                        "description": "Delete item",
                        "inputSchema": {"type":"object","properties":{"id":{"type":"string"}}},
                        "annotations": {"readOnlyHint": true, "destructiveHint": true}
                    }),
                    json!({
                        "name": "ui_panel",
                        "description": "UI helper",
                        "inputSchema": {"type":"object"},
                        "annotations": {"readOnlyHint": true},
                        "_meta": {"ui": {"resourceUri": "ui://demo/panel", "visibility": ["app"]}}
                    }),
                ],
            )
            .unwrap();
        // Store destructiveHint in tool_ui metadata to verify metadata guard on read-only checks.
        {
            let db = engine.db.lock();
            db.execute(
                "INSERT OR REPLACE INTO tool_ui(path,meta,app_only) VALUES(?1,?2,0)",
                params![
                    format!("{addr}.delete_item"),
                    json!({"destructiveHint": true}).to_string()
                ],
            )
            .unwrap();
        }

        let slim = engine
            .saved_tool(&app.id, &format!("{addr}.list_items"), false)
            .unwrap()
            .unwrap();
        assert_eq!(slim.input_schema, Value::Null);
        let full = engine
            .saved_tool(&app.id, &format!("{addr}.list_items"), true)
            .unwrap()
            .unwrap();
        assert_eq!(full.input_schema["properties"]["q"]["type"], "string");
        assert!(
            engine
                .saved_tool(&app.id, &format!("{addr}.nonexistent"), true)
                .unwrap()
                .is_none()
        );

        let ui = engine.saved_ui_tools(&app.id).unwrap();
        let ui_names: Vec<_> = ui.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            ui_names,
            vec!["user.default.delete_item", "user.default.ui_panel"]
        );
        assert!(ui.iter().all(|t| t.input_schema == Value::Null));

        let paths = engine.saved_tool_paths(&app.id).unwrap();
        assert!(!paths.iter().any(|(n, _, _)| n.ends_with(".ui_panel")));
        assert!(paths.iter().any(|(n, _, _)| n.ends_with(".list_items")));

        let desc = engine
            .mcp_describe(vec![
                format!("{addr}.list_items"),
                format!("{addr}.list_item_typo"),
                format!("{addr}.ui_panel"),
            ])
            .await
            .unwrap();
        assert_eq!(desc["items"].as_array().unwrap().len(), 1);
        assert_eq!(desc["items"][0]["path"], format!("{addr}.list_items"));
        let missing = desc["missing"].as_array().unwrap();
        assert_eq!(missing.len(), 2);
        assert!(
            missing[0]["matches"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{addr}.list_items")))
        );

        // Read-only profile rejects destructiveHint tool and excludes it from typo matches.
        engine.scope = Some(crate::profiles::Scope {
            id: "ro".into(),
            slug: "ro".into(),
            allow: vec!["demo".into()],
            allow_skills: None,
            read_only: true,
            ..Default::default()
        });
        assert!(
            engine
                .check_profile(&app, "user.default.delete_item", false)
                .await
                .is_err()
        );
        assert!(
            engine
                .check_profile(&app, "user.default.list_items", false)
                .await
                .is_ok()
        );
        let ro_desc = engine
            .mcp_describe(vec![format!("{addr}.delete_item")])
            .await
            .unwrap();
        assert!(ro_desc["items"].as_array().unwrap().is_empty());
        assert!(
            !ro_desc["missing"][0]["matches"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{addr}.delete_item")))
        );
    }

    #[tokio::test]
    async fn tool_review_dedup_guards_both_approval_paths_and_legacy_rows() {
        let dir = tempfile::tempdir().unwrap();
        let engine =
            LinkEngine::open_in_memory(crate::config::Config::load().with_data_dir(dir.path()))
                .unwrap();
        let addr = "tools.demo.user.default";
        let path = format!("{addr}.list_items");
        let conn = Connection {
            address: addr.into(),
            integration: "demo".into(),
            name: "default".into(),
            owner: "user".into(),
            label: "Demo".into(),
            transport: "http".into(),
            template: String::new(),
            provider: "demo".into(),
            method: None,
            expires_at: None,
            renewable: false,
            reauth: false,
            receipt: Value::Null,
            generation: 0,
        };
        let now = chrono::Utc::now().to_rfc3339();
        let app = crate::db::AppRecord {
            id: "app_review".into(),
            slug: "demo".into(),
            name: "Demo".into(),
            kind: "saved-mcp".into(),
            active_deployment: None,
            head_commit: None,
            config_json: "{}".into(),
            requirements_json: "{}".into(),
            created_at: now.clone(),
            updated_at: now,
        };
        engine.db.insert_app(&app).unwrap();
        {
            let db = engine.db.lock();
            db.execute(
                "INSERT INTO gateway_connections(address,app_id,public,sealed,generation) VALUES(?1,?2,?3,?4,0)",
                params![addr, app.id, serde_json::to_string(&conn).unwrap(), Vec::<u8>::new()],
            )
            .unwrap();
        }
        let tool_def = |desc: &str| {
            vec![json!({
                "name": "list_items",
                "description": desc,
                "inputSchema": {"type":"object","properties":{"q":{"type":"string"}}},
                "annotations": {"readOnlyHint": true}
            })]
        };
        let review_row = |e: &LinkEngine| -> (String, String, String, String) {
            e.db.lock()
                .query_row(
                    "SELECT approved,current,approved_schema_hash,current_hash FROM tool_review WHERE path=?1",
                    [&path],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap()
        };

        // 1. Initial insert stores approved=spec1, current="".
        engine.replace_tools(&conn, &tool_def("v1")).unwrap();
        let (approved1, current1, h1a, h1b) = review_row(&engine);
        assert!(approved1.contains("\"v1\""));
        assert!(current1.is_empty());
        assert_eq!(h1a, h1b);

        // 2. Repeat set_access("approve") on unchanged tool preserves approved and keeps current="".
        engine
            .set_access(&json!({"target": path, "action": "approve"}))
            .unwrap();
        engine
            .set_access(&json!({"target": path, "action": "approve"}))
            .unwrap();
        let (approved2, current2, _, _) = review_row(&engine);
        assert_eq!(approved2, approved1);
        assert!(current2.is_empty());

        // 3. Schema drift sets current=spec2, changed=true, previous=spec1 (non-null).
        engine.replace_tools(&conn, &tool_def("v2")).unwrap();
        let tools = engine.connection_tools(addr).unwrap();
        assert_eq!(tools[0]["changed"], true);
        assert_eq!(tools[0]["previous"]["description"], "v1");
        assert_eq!(tools[0]["current"]["description"], "v2");

        // 4. Revert back to spec1 clears current="" and changed=false.
        engine.replace_tools(&conn, &tool_def("v1")).unwrap();
        let (_, current_rev, _, _) = review_row(&engine);
        assert!(current_rev.is_empty());
        assert_eq!(engine.connection_tools(addr).unwrap()[0]["changed"], false);

        // 5. Drift to spec2 + set_access("approve") promotes approved=spec2 and clears current="".
        engine.replace_tools(&conn, &tool_def("v2")).unwrap();
        engine
            .set_access(&json!({"target": path, "action": "approve"}))
            .unwrap();
        let (approved_v2, current_v2, _, _) = review_row(&engine);
        assert!(approved_v2.contains("\"v2\""));
        assert!(current_v2.is_empty());

        // 6. Drift to spec3 + explicit execution approval (invoke_saved path) promotes approved=spec3 and clears current="".
        engine.replace_tools(&conn, &tool_def("v3")).unwrap();
        let _ = engine
            .invoke_saved("demo", "user.default.list_items", json!({}), true, true)
            .await;
        let (approved_v3, current_v3, h3a, h3b) = review_row(&engine);
        assert!(approved_v3.contains("\"v3\""));
        assert!(current_v3.is_empty());
        assert_eq!(h3a, h3b);
        // Subsequent drift to spec4 reports non-null previous=v3.
        engine.replace_tools(&conn, &tool_def("v4")).unwrap();
        let drifted4 = engine.connection_tools(addr).unwrap();
        assert_eq!(drifted4[0]["changed"], true);
        assert_eq!(drifted4[0]["previous"]["description"], "v3");
        assert_eq!(drifted4[0]["current"]["description"], "v4");

        // 7. Legacy pre-upgrade row (approved == current == spec4) survives repeat-approve and deduplicates on refresh.
        engine
            .set_access(&json!({"target": path, "action": "approve"}))
            .unwrap();
        let (spec4, _, h4, _) = review_row(&engine);
        engine
            .db
            .lock()
            .execute(
                "UPDATE tool_review SET current=approved, current_hash=approved_schema_hash WHERE path=?1",
                [&path],
            )
            .unwrap();
        engine
            .set_access(&json!({"target": path, "action": "approve"}))
            .unwrap();
        let (after_legacy_approve, _, _, _) = review_row(&engine);
        assert_eq!(after_legacy_approve, spec4);
        engine.replace_tools(&conn, &tool_def("v4")).unwrap();
        let (after_legacy_refresh, cur_legacy_refresh, ha, hb) = review_row(&engine);
        assert_eq!(after_legacy_refresh, spec4);
        assert!(cur_legacy_refresh.is_empty());
        assert_eq!(ha, h4);
        assert_eq!(hb, h4);
    }
}
