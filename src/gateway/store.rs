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
CREATE TABLE IF NOT EXISTS gateway_policies(id TEXT PRIMARY KEY, policy TEXT NOT NULL);
"#;

pub(crate) fn read_policies(db: &Sqlite) -> Result<Vec<Value>> {
    let mut s = db
        .prepare("SELECT policy FROM gateway_policies ORDER BY id")
        .map_err(err)?;
    s.query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?
        .map(|p| serde_json::from_str(&p.map_err(err)?).map_err(err))
        .collect()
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
    let full = path.trim_start_matches("tools.");
    let short = format!(
        "{}.{}",
        full.split('.').next().unwrap_or(""),
        full.rsplit('.').next().unwrap_or("")
    );
    let mut choice = if needs { "ask" } else { "approve" };
    let mut ask = false;
    for p in policies {
        let pattern = p["pattern"]
            .as_str()
            .unwrap_or("")
            .trim_start_matches("tools.");
        if !matches(pattern, full) && !matches(pattern, &short) {
            continue;
        }
        match p["action"].as_str() {
            Some("approve") => choice = "approve",
            Some("block" | "deny") => return "block",
            _ => ask = true,
        }
    }
    if ask { "ask" } else { choice }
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
    Ok(())
}
impl LinkEngine {
    pub fn connections(&self) -> Result<Vec<Connection>> {
        let db = self.db.lock();
        let mut q = db
            .prepare("SELECT public FROM gateway_connections ORDER BY address")
            .map_err(err)?;
        q.query_map([], |r| r.get::<_, String>(0))
            .map_err(err)?
            .map(|s| serde_json::from_str(&s.map_err(err)?).map_err(err))
            .collect()
    }
    pub(super) fn secret_for(&self, c: &Connection) -> Result<PrivateConnection> {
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
    pub fn policies(&self) -> Result<Vec<Value>> {
        read_policies(&self.db.lock())
    }
    pub(super) fn binding(&self, path: &str) -> Result<(Connection, String, String)> {
        let row:(String,String,String)=self.db.lock().query_row("SELECT c.public,t.upstream,t.policy FROM gateway_tools t JOIN gateway_connections c ON c.address=t.address WHERE t.path=?1",[path],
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
        let db = self.db.lock();
        let mut s = db
            .prepare("SELECT path,kind,policy FROM gateway_tools WHERE address=?1 ORDER BY path")
            .map_err(err)?;
        s.query_map([address],|r|{
     let p:String=r.get(0)?;
     Ok(json!({"path":p,"address":p,"name":p.get(address.len()+1..).unwrap_or_default(),"kind":r.get::<_,String>(1)?,"policy":r.get::<_,String>(2)?}))
   }).map_err(err)?.collect::<rusqlite::Result<_>>().map_err(err)
    }
    pub(crate) fn saved_tools(&self, app: &str, detail: bool) -> Result<Vec<DiscoveredTool>> {
        let db = self.db.lock();
        let mut s=db.prepare("SELECT t.path,t.kind,t.description,CASE WHEN ?2 THEN t.input END, t.policy FROM gateway_tools t JOIN gateway_connections c ON c.address=t.address WHERE c.app_id=?1 ORDER BY t.path").map_err(err)?;
        s.query_map(params![app, detail], |r| {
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
                annotations: Value::Null,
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
    pub(super) fn replace_tools(&self, c: &Connection, tools: &[Value]) -> Result<()> {
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        let policies = read_policies(&tx)?;
        let old: BTreeMap<String, String> = {
            let mut q = tx
                .prepare("select upstream,path from gateway_tools where address=?1")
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
        for item in tools {
            let upstream = item["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("invalid_tool_name")?;
            let alias = old
                .get(upstream)
                .and_then(|p| p.get(c.address.len() + 1..))
                .map(str::to_string)
                .unwrap_or_else(|| upstream.replace(['-', '.'], "_"));
            let readonly = item["annotations"]["readOnlyHint"] == true;
            let input = item
                .get("inputSchema")
                .cloned()
                .unwrap_or(json!({"type":"object"}))
                .to_string();
            let output = item.get("outputSchema").map(Value::to_string);
            insert_tool(
                &tx,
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
        }
        tx.commit().map_err(err)
    }
}
