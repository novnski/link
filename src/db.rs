use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
}

pub type DbResult<T> = Result<T, DbError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub kind: String, // "script" | "mcp" | "openapi" | "graphql" | "builtin"
    pub active_deployment: Option<String>,
    pub head_commit: Option<String>,
    #[serde(skip_serializing, default)]
    pub config_json: String, // Connector config for mcp/openapi/graphql, or "{}"
    pub requirements_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitRecord {
    pub hash: String,
    pub app_id: String,
    pub parent: Option<String>,
    pub message: String,
    pub files_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentRecord {
    pub id: String,
    pub app_id: String,
    pub commit_hash: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub methods_json: String,
    pub hosts_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    pub id: String,
    pub provider_id: String,
    pub method: String,
    pub label: String,
    pub hosts_json: String,
    pub encrypted_credentials: Vec<u8>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountLinkRecord {
    pub app_id: String,
    pub scope: String, // "app" | "user"
    pub requirement: String,
    pub account_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallRecord {
    pub id: String,
    pub app_id: String,
    pub app_slug: String,
    pub tool: String,
    pub input_json: String,
    pub outcome: String, // "success" | "failure" | "awaiting-approval" | "interrupted"
    pub duration_ms: i64,
    pub error_message: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRecord {
    pub id: String,
    pub app_id: String,
    pub name: String,
    pub kind: String, // "cron" | "interval"
    pub spec: String, // cron expression or interval seconds
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub next_run_at: Option<String>,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        configure_low_memory_pragmas(&conn)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> DbResult<Self> {
        let conn = Connection::open_in_memory()?;
        configure_low_memory_pragmas(&conn)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("sqlite mutex poisoned")
    }

    pub fn shrink_memory(&self) {
        let conn = self.lock();
        let _ = conn.execute_batch("PRAGMA shrink_memory;");
    }

    // --- Apps ---

    pub fn list_apps(&self) -> DbResult<Vec<AppRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, slug, name, kind, active_deployment, head_commit, config_json, requirements_json, created_at, updated_at
             FROM apps ORDER BY CASE WHEN kind = 'builtin' THEN 0 ELSE 1 END, slug ASC",
        )?;
        let rows = stmt.query_map([], map_app_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_app(&self, id_or_slug: &str) -> DbResult<Option<AppRecord>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, slug, name, kind, active_deployment, head_commit, config_json, requirements_json, created_at, updated_at
             FROM apps WHERE id = ?1 OR slug = ?1 LIMIT 1",
            params![id_or_slug],
            map_app_row,
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn insert_app(&self, app: &AppRecord) -> DbResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO apps (id, slug, name, kind, active_deployment, head_commit, config_json, requirements_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                app.id,
                app.slug,
                app.name,
                app.kind,
                app.active_deployment,
                app.head_commit,
                app.config_json,
                app.requirements_json,
                app.created_at,
                app.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn update_app_state(
        &self,
        app_id: &str,
        head_commit: Option<&str>,
        active_deployment: Option<&str>,
        requirements_json: Option<&str>,
        config_json: Option<&str>,
    ) -> DbResult<()> {
        let conn = self.lock();
        let now = Utc::now().to_rfc3339();
        if let Some(c) = head_commit {
            conn.execute(
                "UPDATE apps SET head_commit = ?1, updated_at = ?2 WHERE id = ?3",
                params![c, now, app_id],
            )?;
        }
        if let Some(d) = active_deployment {
            conn.execute(
                "UPDATE apps SET active_deployment = ?1, updated_at = ?2 WHERE id = ?3",
                params![d, now, app_id],
            )?;
        }
        if let Some(req) = requirements_json {
            conn.execute(
                "UPDATE apps SET requirements_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![req, now, app_id],
            )?;
        }
        if let Some(cfg) = config_json {
            conn.execute(
                "UPDATE apps SET config_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![cfg, now, app_id],
            )?;
        }
        Ok(())
    }

    pub fn rename_app(&self, app_id: &str, name: &str, slug: &str) -> DbResult<()> {
        let conn = self.lock();
        let now = Utc::now().to_rfc3339();
        let changed = conn.execute(
            "UPDATE apps SET name = ?1, slug = ?2, updated_at = ?3 WHERE id = ?4",
            params![name, slug, now, app_id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(app_id.to_string()));
        }
        Ok(())
    }

    pub fn delete_app(&self, app_id: &str) -> DbResult<()> {
        let conn = self.lock();
        let changed = conn.execute("DELETE FROM apps WHERE id = ?1", params![app_id])?;
        if changed == 0 {
            return Err(DbError::NotFound(app_id.to_string()));
        }
        Ok(())
    }

    // --- Commits & Deployments ---

    pub fn insert_commit(&self, commit: &CommitRecord) -> DbResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT OR IGNORE INTO app_commits (hash, app_id, parent, message, files_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                commit.hash,
                commit.app_id,
                commit.parent,
                commit.message,
                commit.files_json,
                commit.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_commit(&self, app_id: &str, hash: &str) -> DbResult<Option<CommitRecord>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT hash, app_id, parent, message, files_json, created_at
             FROM app_commits WHERE app_id = ?1 AND hash = ?2",
            params![app_id, hash],
            |r| {
                Ok(CommitRecord {
                    hash: r.get(0)?,
                    app_id: r.get(1)?,
                    parent: r.get(2)?,
                    message: r.get(3)?,
                    files_json: r.get(4)?,
                    created_at: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn list_commits(&self, app_id: &str, limit: usize) -> DbResult<Vec<CommitRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT hash, app_id, parent, message, files_json, created_at
             FROM app_commits WHERE app_id = ?1 ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![app_id, limit as i64], |r| {
            Ok(CommitRecord {
                hash: r.get(0)?,
                app_id: r.get(1)?,
                parent: r.get(2)?,
                message: r.get(3)?,
                files_json: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn insert_deployment(&self, dep: &DeploymentRecord) -> DbResult<()> {
        Self::insert_deployment_on(&self.lock(), dep)
    }

    fn insert_deployment_on(conn: &Connection, dep: &DeploymentRecord) -> DbResult<()> {
        conn.execute(
            "INSERT INTO app_deployments (id, app_id, commit_hash, status, error, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                dep.id,
                dep.app_id,
                dep.commit_hash,
                dep.status,
                dep.error,
                dep.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_deployment(&self, dep_id: &str) -> DbResult<Option<DeploymentRecord>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, app_id, commit_hash, status, error, created_at
             FROM app_deployments WHERE id = ?1",
            params![dep_id],
            |r| {
                Ok(DeploymentRecord {
                    id: r.get(0)?,
                    app_id: r.get(1)?,
                    commit_hash: r.get(2)?,
                    status: r.get(3)?,
                    error: r.get(4)?,
                    created_at: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn list_deployments(&self, app_id: &str) -> DbResult<Vec<DeploymentRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, app_id, commit_hash, status, error, created_at
             FROM app_deployments WHERE app_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![app_id], |r| {
            Ok(DeploymentRecord {
                id: r.get(0)?,
                app_id: r.get(1)?,
                commit_hash: r.get(2)?,
                status: r.get(3)?,
                error: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_active_source_files(&self, app: &AppRecord) -> DbResult<Vec<SourceFile>> {
        let commit_hash = if let Some(dep_id) = &app.active_deployment {
            if let Some(dep) = self.get_deployment(dep_id)? {
                Some(dep.commit_hash)
            } else {
                app.head_commit.clone()
            }
        } else {
            app.head_commit.clone()
        };
        let Some(hash) = commit_hash else {
            return Ok(Vec::new());
        };
        let Some(commit) = self.get_commit(&app.id, &hash)? else {
            return Ok(Vec::new());
        };
        let files: Vec<SourceFile> = serde_json::from_str(&commit.files_json)?;
        Ok(files)
    }

    /// Return the app's working source files from `head_commit` (including uncommitted-to-deploy edits).
    pub fn get_head_source_files(&self, app: &AppRecord) -> DbResult<Vec<SourceFile>> {
        let Some(hash) = &app.head_commit else {
            return self.get_active_source_files(app);
        };
        let Some(commit) = self.get_commit(&app.id, hash)? else {
            return Ok(Vec::new());
        };
        let files: Vec<SourceFile> = serde_json::from_str(&commit.files_json)?;
        Ok(files)
    }

    pub fn list_apps_linked_to_account(&self, account_id: &str) -> DbResult<Vec<String>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT DISTINCT app_id FROM app_account_links WHERE account_id = ?1")?;
        let rows = stmt.query_map(params![account_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Publish the manifest and its active deployment as one SQLite change.
    /// Provider defaults belong to the profile and cannot be redefined by a later app.
    pub(crate) fn activate_deployment(
        &self,
        dep: &DeploymentRecord,
        manifest: &crate::runtime::AppManifest,
        create: bool,
    ) -> DbResult<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        if create {
            Self::insert_deployment_on(&tx, dep)?;
        }
        let now = Utc::now().to_rfc3339();
        for provider in &manifest.providers {
            Self::register_provider(
                &tx,
                &ProviderRecord {
                    id: provider.provider_id.clone(),
                    name: provider.name.clone(),
                    methods_json: provider.methods.to_string(),
                    hosts_json: serde_json::to_string(&provider.hosts)?,
                    created_at: now.clone(),
                },
            )?;
        }
        let names = manifest
            .schedules
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>();
        Self::prune_schedules_on(&tx, &dep.app_id, &names)?;
        let shared = crate::workspace::active(&tx)?;
        if shared {
            // Upserts preserve the prior enabled flag, including on redeploy.
            tx.execute(
                "UPDATE schedules SET enabled=0 WHERE app_id=?1 AND NOT EXISTS
                 (SELECT 1 FROM service_schedules WHERE schedule=schedules.id AND deployment=?2)",
                params![dep.app_id, dep.id],
            )?;
        }
        for s in &manifest.schedules {
            Self::write_schedule(
                &tx,
                &ScheduleRecord {
                    id: crate::ids::new_schedule_id(),
                    app_id: dep.app_id.clone(),
                    name: s.name.clone(),
                    kind: s.kind.clone(),
                    spec: s.spec.clone(),
                    enabled: !shared,
                    last_run_at: None,
                    next_run_at: Some(now.clone()),
                    last_status: None,
                    last_error: None,
                },
            )?;
        }
        let updated = tx.execute(
            "UPDATE apps SET active_deployment=?1, requirements_json=?2, updated_at=?3 WHERE id=?4",
            params![
                dep.id,
                serde_json::to_string(&manifest.providers)?,
                now,
                dep.app_id
            ],
        )?;
        if updated != 1 {
            return Err(DbError::NotFound(dep.app_id.clone()));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn prune_app_schedules(&self, app_id: &str, keep_names: &[String]) -> DbResult<()> {
        Self::prune_schedules_on(&self.lock(), app_id, keep_names)
    }

    fn prune_schedules_on(conn: &Connection, app_id: &str, keep_names: &[String]) -> DbResult<()> {
        if keep_names.is_empty() {
            conn.execute("DELETE FROM schedules WHERE app_id = ?1", params![app_id])?;
            return Ok(());
        }
        let existing: Vec<String> = {
            let mut stmt = conn.prepare("SELECT name FROM schedules WHERE app_id = ?1")?;
            let rows = stmt.query_map(params![app_id], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for name in existing {
            if !keep_names.iter().any(|k| k == &name) {
                conn.execute(
                    "DELETE FROM schedules WHERE app_id = ?1 AND name = ?2",
                    params![app_id, name],
                )?;
            }
        }
        Ok(())
    }

    // --- Providers & Accounts ---

    pub fn upsert_provider(&self, p: &ProviderRecord) -> DbResult<()> {
        Self::register_provider(&self.lock(), p)
    }

    fn register_provider(conn: &Connection, p: &ProviderRecord) -> DbResult<()> {
        conn.execute(
            "INSERT INTO providers (id, name, methods_json, hosts_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO NOTHING",
            params![p.id, p.name, p.methods_json, p.hosts_json, p.created_at],
        )?;
        Ok(())
    }

    pub fn get_provider(&self, id: &str) -> DbResult<Option<ProviderRecord>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, name, methods_json, hosts_json, created_at FROM providers WHERE id = ?1",
            params![id],
            |r| {
                Ok(ProviderRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    methods_json: r.get(2)?,
                    hosts_json: r.get(3)?,
                    created_at: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn list_providers(&self) -> DbResult<Vec<ProviderRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, methods_json, hosts_json, created_at FROM providers ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ProviderRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                methods_json: r.get(2)?,
                hosts_json: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn insert_account(&self, a: &AccountRecord) -> DbResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO accounts (id, provider_id, method, label, hosts_json, encrypted_credentials, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                a.id,
                a.provider_id,
                a.method,
                a.label,
                a.hosts_json,
                a.encrypted_credentials,
                a.created_at,
                a.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_account(&self, id: &str) -> DbResult<Option<AccountRecord>> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, provider_id, method, label, hosts_json, encrypted_credentials, created_at, updated_at
             FROM accounts WHERE id = ?1",
            params![id],
            map_account_row,
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn list_accounts(&self, provider_id: Option<&str>) -> DbResult<Vec<AccountRecord>> {
        let conn = self.lock();
        if let Some(pid) = provider_id {
            let mut stmt = conn.prepare(
                "SELECT id, provider_id, method, label, hosts_json, encrypted_credentials, created_at, updated_at
                 FROM accounts WHERE provider_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map(params![pid], map_account_row)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, provider_id, method, label, hosts_json, encrypted_credentials, created_at, updated_at
                 FROM accounts ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map([], map_account_row)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        }
    }

    pub fn delete_account(&self, id: &str) -> DbResult<()> {
        let conn = self.lock();
        let changed = conn.execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(DbError::NotFound(id.to_string()));
        }
        Ok(())
    }

    pub fn link_account(
        &self,
        app_id: &str,
        scope: &str,
        requirement: &str,
        account_id: &str,
        many: bool,
    ) -> DbResult<()> {
        let conn = self.lock();
        let now = Utc::now().to_rfc3339();
        if !many {
            conn.execute(
                "DELETE FROM app_account_links WHERE app_id = ?1 AND scope = ?2 AND requirement = ?3",
                params![app_id, scope, requirement],
            )?;
        }
        conn.execute(
            "INSERT OR REPLACE INTO app_account_links (app_id, scope, requirement, account_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![app_id, scope, requirement, account_id, now],
        )?;
        Ok(())
    }

    pub fn unlink_account(
        &self,
        app_id: &str,
        scope: &str,
        requirement: &str,
        account_id: &str,
    ) -> DbResult<()> {
        let conn = self.lock();
        conn.execute(
            "DELETE FROM app_account_links WHERE app_id = ?1 AND scope = ?2 AND requirement = ?3 AND account_id = ?4",
            params![app_id, scope, requirement, account_id],
        )?;
        Ok(())
    }

    pub fn list_account_links(&self, app_id: &str) -> DbResult<Vec<AccountLinkRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT app_id, scope, requirement, account_id, created_at
             FROM app_account_links WHERE app_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![app_id], |r| {
            Ok(AccountLinkRecord {
                app_id: r.get(0)?,
                scope: r.get(1)?,
                requirement: r.get(2)?,
                account_id: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    // --- App KV Cache (ctx.cache) ---

    pub fn cache_get(&self, app_id: &str, key: &str) -> DbResult<Option<Value>> {
        let conn = self.lock();
        let now = Utc::now().timestamp();
        let row: Option<(String, Option<i64>)> = conn
            .query_row(
                if app_id.contains('.'){"SELECT value_json, expires_at FROM workspace_cache WHERE app_id = ?1 AND key = ?2"}else{"SELECT value_json, expires_at FROM app_cache WHERE app_id = ?1 AND key = ?2"},
                params![app_id, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((_val, Some(exp))) if exp <= now => {
                let _ = conn.execute(
                    if app_id.contains('.') {
                        "DELETE FROM workspace_cache WHERE app_id = ?1 AND key = ?2"
                    } else {
                        "DELETE FROM app_cache WHERE app_id = ?1 AND key = ?2"
                    },
                    params![app_id, key],
                );
                Ok(None)
            }
            Some((val, _)) => Ok(Some(serde_json::from_str(&val)?)),
            None => Ok(None),
        }
    }

    pub fn cache_set(
        &self,
        app_id: &str,
        key: &str,
        value: &Value,
        ttl_secs: Option<i64>,
    ) -> DbResult<()> {
        let conn = self.lock();
        let expires_at = ttl_secs.map(|t| Utc::now().timestamp() + t);
        let json = serde_json::to_string(value)?;
        conn.execute(
            if app_id.contains('.'){"INSERT OR REPLACE INTO workspace_cache (app_id, key, value_json, expires_at) VALUES (?1, ?2, ?3, ?4)"}else{"INSERT OR REPLACE INTO app_cache (app_id, key, value_json, expires_at) VALUES (?1, ?2, ?3, ?4)"},
            params![app_id, key, json, expires_at],
        )?;
        Ok(())
    }

    pub fn cache_delete(&self, app_id: &str, key: &str) -> DbResult<()> {
        let conn = self.lock();
        conn.execute(
            if app_id.contains('.') {
                "DELETE FROM workspace_cache WHERE app_id = ?1 AND key = ?2"
            } else {
                "DELETE FROM app_cache WHERE app_id = ?1 AND key = ?2"
            },
            params![app_id, key],
        )?;
        Ok(())
    }

    // --- Tool Call Log ---

    pub fn record_tool_call(&self, rec: &ToolCallRecord) -> DbResult<()> {
        if std::env::var("LINK_ACTIVITY").as_deref() == Ok("off") {
            return Ok(());
        }
        let conn = self.lock();
        conn.execute(
            "INSERT INTO tool_calls (id, app_id, app_slug, tool, input_json, outcome, duration_ms, error_message, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                rec.id,
                rec.app_id,
                rec.app_slug,
                rec.tool,
                rec.input_json,
                rec.outcome,
                rec.duration_ms,
                rec.error_message,
                rec.created_at,
            ],
        )?;
        // Keep the log bounded (last 5,000 entries) so disk and memory stay tiny
        let _ = conn.execute(
            "DELETE FROM tool_calls WHERE id NOT IN (SELECT id FROM tool_calls ORDER BY created_at DESC LIMIT 5000)",
            [],
        );
        Ok(())
    }

    pub fn list_tool_calls(&self, limit: usize) -> DbResult<Vec<ToolCallRecord>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, app_id, app_slug, tool, input_json, outcome, duration_ms, error_message, created_at
             FROM tool_calls ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(ToolCallRecord {
                id: r.get(0)?,
                app_id: r.get(1)?,
                app_slug: r.get(2)?,
                tool: r.get(3)?,
                input_json: r.get(4)?,
                outcome: r.get(5)?,
                duration_ms: r.get(6)?,
                error_message: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    // --- Schedules ---

    pub fn upsert_schedule(&self, s: &ScheduleRecord) -> DbResult<()> {
        Self::write_schedule(&self.lock(), s)
    }

    fn write_schedule(conn: &Connection, s: &ScheduleRecord) -> DbResult<()> {
        conn.execute(
            "INSERT INTO schedules (id, app_id, name, kind, spec, enabled, last_run_at, next_run_at, last_status, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(app_id, name) DO UPDATE SET kind = excluded.kind, spec = excluded.spec, next_run_at = CASE WHEN schedules.kind != excluded.kind OR schedules.spec != excluded.spec
                 THEN excluded.next_run_at ELSE COALESCE(schedules.next_run_at, excluded.next_run_at) END",
            params![
                s.id,
                s.app_id,
                s.name,
                s.kind,
                s.spec,
                if s.enabled { 1 } else { 0 },
                s.last_run_at,
                s.next_run_at,
                s.last_status,
                s.last_error,
            ],
        )?;
        Ok(())
    }

    pub fn list_schedules(&self, app_id: Option<&str>) -> DbResult<Vec<ScheduleRecord>> {
        let conn = self.lock();
        let sql = if app_id.is_some() {
            "SELECT id, app_id, name, kind, spec, enabled, last_run_at, next_run_at, last_status, last_error FROM schedules WHERE app_id = ?1 ORDER BY name ASC"
        } else {
            "SELECT id, app_id, name, kind, spec, enabled, last_run_at, next_run_at, last_status, last_error FROM schedules ORDER BY app_id ASC, name ASC"
        };
        let mut stmt = conn.prepare(sql)?;
        let mapper = |r: &rusqlite::Row<'_>| {
            Ok(ScheduleRecord {
                id: r.get(0)?,
                app_id: r.get(1)?,
                name: r.get(2)?,
                kind: r.get(3)?,
                spec: r.get(4)?,
                enabled: r.get::<_, i64>(5)? != 0,
                last_run_at: r.get(6)?,
                next_run_at: r.get(7)?,
                last_status: r.get(8)?,
                last_error: r.get(9)?,
            })
        };
        let mut out = Vec::new();
        if let Some(aid) = app_id {
            for r in stmt.query_map(params![aid], mapper)? {
                out.push(r?);
            }
        } else {
            for r in stmt.query_map([], mapper)? {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn update_schedule_run(
        &self,
        id: &str,
        last_run_at: &str,
        next_run_at: Option<&str>,
        status: &str,
        error: Option<&str>,
    ) -> DbResult<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE schedules SET last_run_at = ?1, next_run_at = ?2, last_status = ?3, last_error = ?4 WHERE id = ?5",
            params![last_run_at, next_run_at, status, error, id],
        )?;
        Ok(())
    }

    pub fn set_schedule_enabled(&self, id: &str, enabled: bool) -> DbResult<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE schedules SET enabled = ?1 WHERE id = ?2",
            params![if enabled { 1 } else { 0 }, id],
        )?;
        Ok(())
    }
}

/// Configure SQLite for ultra-low memory footprint (128 KiB page cache, no mmap RSS bloat).
pub fn configure_low_memory_pragmas(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA cache_size = -128;
         PRAGMA mmap_size = 0;
         PRAGMA temp_store = FILE;
         PRAGMA wal_autocheckpoint = 100;
         PRAGMA busy_timeout = 5000;",
    )
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    crate::gateway::store::initialize(conn)?;
    crate::skill_registry::init(conn)?;
    crate::skill_catalog::init(conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS apps (
            id TEXT PRIMARY KEY,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'script',
            active_deployment TEXT,
            head_commit TEXT,
            config_json TEXT NOT NULL DEFAULT '{}',
            requirements_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS app_commits (
            hash TEXT NOT NULL,
            app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
            parent TEXT,
            message TEXT NOT NULL,
            files_json TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY (app_id, hash)
        );

        CREATE TABLE IF NOT EXISTS app_deployments (
            id TEXT PRIMARY KEY,
            app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
            commit_hash TEXT NOT NULL,
            status TEXT NOT NULL,
            error TEXT,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS providers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            methods_json TEXT NOT NULL DEFAULT '{}',
            hosts_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS accounts (
            id TEXT PRIMARY KEY,
            provider_id TEXT NOT NULL,
            method TEXT NOT NULL,
            label TEXT NOT NULL,
            hosts_json TEXT NOT NULL DEFAULT '[]',
            encrypted_credentials BLOB NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS app_account_links (
            app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
            scope TEXT NOT NULL,
            requirement TEXT NOT NULL,
            account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL,
            PRIMARY KEY (app_id, scope, requirement, account_id)
        );

        CREATE TABLE IF NOT EXISTS app_cache (
            app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
            key TEXT NOT NULL,
            value_json TEXT NOT NULL,
            expires_at INTEGER,
            PRIMARY KEY (app_id, key)
        );

        CREATE TABLE IF NOT EXISTS tool_calls (
            id TEXT PRIMARY KEY,
            app_id TEXT NOT NULL,
            app_slug TEXT NOT NULL,
            tool TEXT NOT NULL,
            input_json TEXT NOT NULL,
            outcome TEXT NOT NULL,
            duration_ms INTEGER NOT NULL,
            error_message TEXT,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_tool_calls_created ON tool_calls(created_at DESC);

        CREATE TABLE IF NOT EXISTS schedules (
            id TEXT PRIMARY KEY,
            app_id TEXT NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            spec TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            last_run_at TEXT,
            next_run_at TEXT,
            last_status TEXT,
            last_error TEXT,
            UNIQUE (app_id, name)
        );",
    )
}

fn map_app_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AppRecord> {
    Ok(AppRecord {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: r.get(2)?,
        kind: r.get(3)?,
        active_deployment: r.get(4)?,
        head_commit: r.get(5)?,
        config_json: r.get(6)?,
        requirements_json: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

fn map_account_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccountRecord> {
    Ok(AccountRecord {
        id: r.get(0)?,
        provider_id: r.get(1)?,
        method: r.get(2)?,
        label: r.get(3)?,
        hosts_json: r.get(4)?,
        encrypted_credentials: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

/// Execute a parameterized SQL query against an app's isolated SQLite database (`ctx.sql`).
/// Enforces native SQLite `PRAGMA query_only = ON` when `read_only` is true (unbypassable even with SQL comments).
pub fn execute_app_sql(
    app_db_dir: &Path,
    app_id: &str,
    query: &str,
    params_val: &[Value],
    read_only: bool,
) -> Result<Vec<Value>, String> {
    std::fs::create_dir_all(app_db_dir).map_err(|e| e.to_string())?;
    let _access = if app_db_dir.file_name().is_some_and(|n| n == "app_dbs") {
        Some(crate::backup::activity(
            app_db_dir.parent().ok_or("Missing profile directory")?,
        )?)
    } else {
        None
    };
    let db_file = app_db_dir.join(format!("{app_id}.db"));
    let conn = Connection::open(&db_file).map_err(|e| e.to_string())?;
    configure_low_memory_pragmas(&conn).map_err(|e| e.to_string())?;
    if read_only {
        conn.execute_batch("PRAGMA query_only = ON;")
            .map_err(|e| e.to_string())?;
    }

    {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        conn.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            // Parameterized or expression-based ATTACH/DETACH pass a NULL argument
            // to SQLite's authorizer, which rusqlite maps to AuthAction::Unknown.
            AuthAction::Attach { .. }
            | AuthAction::Detach { .. }
            | AuthAction::Pragma { .. }
            | AuthAction::Unknown { .. } => Authorization::Deny,
            _ => Authorization::Allow,
        }));
    }
    let sql_params: Vec<rusqlite::types::Value> = params_val
        .iter()
        .map(|v| match v {
            Value::Null => rusqlite::types::Value::Null,
            Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    rusqlite::types::Value::Integer(i)
                } else {
                    rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))
                }
            }
            Value::String(s) => rusqlite::types::Value::Text(s.clone()),
            other => rusqlite::types::Value::Text(other.to_string()),
        })
        .collect();

    let mut stmt = conn.prepare(query).map_err(|e| {
        if read_only && e.to_string().to_ascii_lowercase().contains("readonly") {
            "Queries cannot mutate app storage; use a mutation instead".to_string()
        } else {
            e.to_string()
        }
    })?;
    if read_only && !stmt.readonly() {
        return Err("Queries cannot mutate app storage; use a mutation instead".to_string());
    }
    let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();

    if col_names.is_empty() {
        stmt.execute(rusqlite::params_from_iter(sql_params.iter()))
            .map_err(|e| {
                if read_only {
                    format!("Queries cannot mutate app storage; use a mutation instead ({e})")
                } else {
                    e.to_string()
                }
            })?;
        return Ok(Vec::new());
    }

    let rows = stmt
        .query_map(rusqlite::params_from_iter(sql_params.iter()), |row| {
            let mut obj = serde_json::Map::new();
            for (i, name) in col_names.iter().enumerate() {
                let v = match row.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => Value::Null,
                    rusqlite::types::ValueRef::Integer(n) => Value::from(n),
                    rusqlite::types::ValueRef::Real(f) => Value::from(f),
                    rusqlite::types::ValueRef::Text(t) => {
                        Value::String(String::from_utf8_lossy(t).into_owned())
                    }
                    rusqlite::types::ValueRef::Blob(b) => Value::String(base64::Engine::encode(
                        &base64::engine::general_purpose::STANDARD,
                        b,
                    )),
                };
                obj.insert(name.clone(), v);
            }
            Ok(Value::Object(obj))
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}
