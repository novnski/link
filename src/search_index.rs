//! A persistent index of public discovery metadata only. Keep schema bodies,
//! request arguments and query history out of the search database.
use crate::{engine::LinkEngine, runtime::DiscoveredTool};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::collections::HashMap;

fn words(raw: &str) -> String {
    let mut result = String::with_capacity(raw.len());
    let mut previous = false;
    for ch in raw.chars() {
        if ch.is_uppercase() && previous {
            result.push(' ')
        }
        if ch.is_alphanumeric() {
            result.extend(ch.to_lowercase())
        } else {
            result.push(' ')
        }
        previous = ch.is_lowercase() || ch.is_numeric();
    }
    result
}
fn fields(schema: &Value) -> String {
    let mut names = String::new();
    for (key, item) in schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        names.push_str(key);
        names.push(' ');
        if let Some(description) = item["description"].as_str() {
            names.extend(description.chars().take(256));
            names.push(' ');
        }
    }
    words(&names)
}

pub(crate) struct Document<'a> {
    pub path: &'a str,
    pub slug: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub input: &'a Value,
    pub accounts: &'a str,
}
pub(crate) fn insert(db: &Connection, doc: Document<'_>) -> rusqlite::Result<()> {
    db.prepare_cached("INSERT INTO tool_search_fts(path,tokens,app_slug,app_name,description,input_fields,account_labels) VALUES (?,?,?,?,?,?,?)")?.execute(
        params![doc.path,format!("{} {}",words(doc.path),doc.path),words(doc.slug),words(doc.name),words(doc.description),fields(doc.input),words(doc.accounts)])?;
    Ok(())
}

pub(crate) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("
        CREATE VIRTUAL TABLE IF NOT EXISTS tool_search_fts USING fts5(
          path UNINDEXED, tokens, app_slug, app_name, description, input_fields, account_labels,
          tokenize='porter unicode61', prefix='2 3');
        CREATE TRIGGER IF NOT EXISTS fts_tool_delete AFTER DELETE ON gateway_tools BEGIN
          DELETE FROM tool_search_fts WHERE path=old.path;
        END;
        CREATE TRIGGER IF NOT EXISTS fts_app_delete AFTER DELETE ON apps BEGIN
          DELETE FROM tool_search_fts WHERE substr(path,1,length(old.slug)+7)='tools.'||old.slug||'.';
        END;")
}

pub(crate) fn replace(
    db: &Connection,
    slug: &str,
    name: &str,
    labels: &str,
    tools: &[DiscoveredTool],
) -> rusqlite::Result<()> {
    let prefix = format!("tools.{slug}.");
    db.execute(
        "DELETE FROM tool_search_fts WHERE substr(path,1,length(?1))=?1",
        [&prefix],
    )?;
    for t in tools {
        insert(
            db,
            Document {
                path: &format!("{prefix}{}", t.name),
                slug,
                name,
                description: &t.description,
                input: &t.input_schema,
                accounts: labels,
            },
        )?;
    }
    Ok(())
}

impl LinkEngine {
    pub(crate) fn init_search(&self) -> Result<(), String> {
        let first = !self
            .db
            .lock()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='tool_search_fts')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| e.to_string())?;
        init(&self.db.lock()).map_err(|e| e.to_string())?;
        if !first {
            return Ok(());
        }
        for app in self.db.list_apps().map_err(|e| e.to_string())? {
            let tools = match app.kind.as_str() {
                "builtin" => crate::builtin::builtin_tools()
                    .into_iter()
                    .chain(crate::gateway::builtins())
                    .collect::<Vec<_>>(),
                "saved-mcp" => self.saved_tools(&app.id, true)?,
                _ => self.native_tools(&app)?.unwrap_or_default(),
            };
            let labels = self.account_labels_for_app(&app.id).join(" ");
            replace(&self.db.lock(), &app.slug, &app.name, &labels, &tools)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(crate) fn ranks(&self, query: &str) -> Result<HashMap<String, f64>, String> {
        let normalized = words(query);
        let mut terms = normalized
            .split_whitespace()
            .take(24)
            .filter(|s| s.len() <= 256)
            .map(|word| format!("\"{word}\""))
            .collect::<Vec<_>>();
        let Some(last) = terms.last_mut() else {
            return Ok(HashMap::new());
        };
        last.push('*');
        let db = self.db.lock();
        let mut stmt=db.prepare_cached("SELECT path, -bm25(tool_search_fts,0.0,10.0,5.0,5.0,3.0,1.5,1.0) FROM tool_search_fts WHERE tool_search_fts MATCH ?1").map_err(|e|e.to_string())?;
        let mut expression = terms.join(" AND ");
        if self.actor.is_some() {
            expression = format!("-account_labels : ({expression})");
        }
        stmt.query_map([expression], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<HashMap<_, _>>>()
            .map_err(|e| e.to_string())
    }
}
