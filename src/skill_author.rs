//! Conditional standalone skill changes. The publishing operator uses the
//! private API. MCP clients and delegated publishers can only stage a review.
use crate::{
    engine::LinkEngine,
    ids::sha256_hex,
    skill_catalog::Reader,
    skill_registry::{self as registry, Request},
};
use axum::{
    Extension, Json,
    extract::Query,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) fn tool() -> Value {
    json!({"name":"link_skill_proposal","description":"Propose a standalone skill import, deletion or rollback for independent approval. expected is the current ETag or * for create only.",
    "inputSchema":{"type":"object","required":["action","name","expected"],"additionalProperties":false,"properties":{
       "name":{"type":"string"},"action":{"type":"string","enum":["import","import-upstream","delete","rollback"]},"uri":{"type":"string","description":"A visible upstream skill URI for reviewed import"},"expected":{"type":"string"},
       "version":{"type":"integer"},"files":{"type":"array","items":{"type":"object","required":["path","data"],"properties":{"path":{"type":"string"},"data":{"type":"string","description":"Base64 bytes"}}}}}}})
}

pub(crate) fn expected(h: &HeaderMap) -> Option<String> {
    let a = h.get_all("if-match");
    let b = h.get_all("if-none-match");
    match (a.iter().count(), b.iter().count()) {
        (0, 1) if h["if-none-match"] == "*" => Some("*".into()),
        (1, 0) => h["if-match"]
            .to_str()
            .ok()?
            .strip_prefix('"')?
            .strip_suffix('"')
            .filter(|s| !s.contains(['"', ',']) && !s.is_empty() && *s != "*")
            .map(str::to_owned),
        _ => None,
    }
}

pub(crate) async fn publish(
    Extension(Reader(e)): Extension<Reader>,
    h: HeaderMap,
    Json(mut payload): Json<Value>,
) -> Response {
    if e.scope.is_some() && !e.operator_for("publish") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(tag) = expected(&h) else {
        return (
            StatusCode::PRECONDITION_REQUIRED,
            Json(json!({"error":{"message":"Use a quoted If-Match or If-None-Match: *"}})),
        )
            .into_response();
    };
    if !payload.is_object()
        || !matches!(
            payload["action"].as_str(),
            Some("import" | "delete" | "rollback")
        )
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(name) = payload["name"].as_str().map(str::to_owned) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    payload["expected"] = json!(tag);
    let result = if e.actor.is_some() {
        e.skill_proposal(payload)
    } else {
        match serde_json::from_value(payload) {
            Ok(req) => e.registry(req),
            Err(_) => Err("Invalid publication".into()),
        }
    };
    match result {
        Ok(v) => {
            let mut response = Json(v.clone()).into_response();
            if let Some(etag) = v["etag"].as_str() {
                response
                    .headers_mut()
                    .insert("etag", format!("\"{etag}\"").parse().unwrap());
            }
            response
        }
        Err(err) if err.starts_with("Conflict") || err == "Skill not found" => {
            let current = registry::record(&e.db.lock(), &name, None)
                .ok()
                .flatten()
                .map(|v| v["etag"].clone());
            (StatusCode::PRECONDITION_FAILED,Json(json!({"current":current,"error":{"message":"Version changed. Fetch history and compare before resubmitting."}}))).into_response()
        }
        Err(message) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{"message":message}})),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct History {
    name: String,
}
pub(crate) async fn history(
    Extension(Reader(e)): Extension<Reader>,
    Query(q): Query<History>,
) -> Response {
    if e.revalidate().is_err() || !e.visible_standalone(&q.name) && !e.operator_for("publish") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut owner = e.clone();
    owner.scope = None;
    owner.actor = None;
    match owner.registry(Request::History { name: q.name }) {
        Ok(mut v) => {
            if e.scope.is_some() {
                for row in v["versions"].as_array_mut().unwrap() {
                    row.as_object_mut().unwrap().retain(|k, _| {
                        matches!(
                            k.as_str(),
                            "etag" | "version" | "revision" | "deleted" | "created"
                        )
                    })
                }
            }
            Json(v).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

impl LinkEngine {
    fn skill_preview(&self, input: &Value) -> Result<Value, String> {
        let name = input["name"]
            .as_str()
            .filter(|n| registry::name_ok(n))
            .ok_or("Standalone name required")?;
        let expected = input["expected"]
            .as_str()
            .ok_or("Missing expected revision")?;
        let c = self.db.lock();
        let prior = registry::record(&c, name, None)?;
        if prior
            .as_ref()
            .and_then(|v| v["etag"].as_str())
            .unwrap_or("*")
            != expected
        {
            return Err("Conflict: reload the skill".into());
        }
        let previous = if prior.as_ref().is_some_and(|v| v["deleted"] == false) {
            Some(registry::show(&c, name, None)?)
        } else {
            None
        };
        let mut items = BTreeMap::new();
        if let Some(ref old) = previous {
            for file in old["files"].as_array().ok_or("Invalid skill")? {
                items.insert(
                    file["path"].as_str().unwrap().to_owned(),
                    json!({"before":file["digest"]}),
                );
            }
        }
        let req: Request =
            serde_json::from_value(input.clone()).map_err(|_| "Invalid publication")?;
        let tree = match req {
            Request::Import { files, .. } => Some(registry::validate(name, files)?),
            Request::Delete { .. } if previous.is_some() => None,
            Request::Rollback { version, .. } => {
                let v = registry::show(&c, name, Some(version))?;
                let mut entries = vec![];
                for file in v["files"].as_array().ok_or("Invalid version")? {
                    entries.push(registry::Upload {
                        path: file["path"].as_str().ok_or("Invalid file")?.to_owned(),
                        data: file["data"].as_str().ok_or("Invalid content")?.to_owned(),
                    })
                }
                Some(registry::validate(name, entries)?)
            }
            _ => return Err("Expected import, rollback or delete".into()),
        };
        if let Some(ref t) = tree {
            for (path, bytes) in &t.files {
                let info = items.entry(path.clone()).or_insert_with(|| json!({}));
                info["after"] = json!(format!("sha256:{}", sha256_hex(bytes)));
                info["bytes"] = json!(bytes.len());
                if info["before"] != info["after"] {
                    if let Ok(text) = std::str::from_utf8(bytes) {
                        if text.len() > 65536 {
                            return Err("Large text changes require direct private review".into());
                        }
                        info["reviewText"] = json!(text);
                    } else if path.starts_with("scripts/") {
                        return Err("Binary scripts require direct operator review".into());
                    }
                }
            }
        }
        let audience=c.prepare("SELECT principal FROM workspace_rules WHERE effect='allow' AND ((kind='skill' AND target=?) OR (kind='source' AND target='standalone')) ORDER BY principal")
            .map_err(|_|"Cannot preview audience")?.query_map([format!("standalone/{name}")],|r|r.get::<_,String>(0)).map_err(|_|"Cannot preview audience")?
            .collect::<rusqlite::Result<Vec<_>>>().map_err(|_|"Cannot preview audience")?;
        Ok(
            json!({"action":input["action"],"source":"standalone","name":name,"expected":expected,
            "owner":prior.as_ref().map_or("local",|v|v["owner"].as_str().unwrap_or("local")),
            "files":items,"potentialAudience":audience,
            "requestedTools":tree.as_ref().map(|t|&t.metadata["allowed-tools"]),"version":input["version"]}),
        )
    }

    pub(crate) fn skill_proposal(&self, input: Value) -> Result<Value, String> {
        self.skill_proposal_with_origin(input, None)
    }
    pub(crate) fn skill_proposal_with_origin(
        &self,
        input: Value,
        origin: Option<Value>,
    ) -> Result<Value, String> {
        self.queue_publication(input, origin, None)
    }
    pub(crate) fn propose_team_copy(&self, input: Value, team: &str) -> Result<Value, String> {
        self.queue_publication(input, None, Some(team))
    }
    fn queue_publication(
        &self,
        input: Value,
        origin: Option<Value>,
        team: Option<&str>,
    ) -> Result<Value, String> {
        if !self.operator_for("publish") {
            return Err("Publisher permission required".into());
        }
        if let Some(group) = team
            && !self
                .actor
                .as_ref()
                .is_some_and(|a| a.groups.iter().any(|g| g == group))
        {
            return Err("Only members of this team can share a copy.".into());
        }
        let mut preview = self.skill_preview(&input)?;
        if let Some(group) = team {
            if preview["expected"] != "*" || preview["potentialAudience"] != json!([]) {
                return Err("Conflict: this name already grants access. Choose a different skill name or review existing permissions.".into());
            }
            preview["teamCopy"] = json!(group);
        }
        if let Some(origin) = origin {
            preview["upstream"] = origin;
        }
        let digest = sha256_hex(json!([input, preview]).to_string().as_bytes());
        let data = json!({"kind":"publish","requester":self.scope_id(),"subject":self.actor.as_ref().map_or("local",|a|&a.subject),"input":input,"preview":preview,"digest":digest});
        self.record("proposal.publish", "pending", None, Some(&digest), None)?;
        Ok(
            json!({"status":"review-required","reviewUrl":self.capability("review",data)?,"digest":digest,"name":preview["name"]}),
        )
    }
    pub(crate) fn apply_skill(&self, d: &Value) -> Result<Value, String> {
        let mut reviewed = d["preview"].clone();
        if let Some(data) = reviewed.as_object_mut() {
            data.remove("upstream");
            data.remove("teamCopy");
        }
        if self.skill_preview(&d["input"])? != reviewed {
            return Err("Conflict: review outdated".into());
        }
        if let Some(group) = d["preview"]["teamCopy"].as_str() {
            return self.publish_team_copy(d, group);
        }
        let source = &d["preview"]["upstream"];
        let provenance = if source["kind"] == "git" {
            format!(
                "git:{}:{}",
                source["commit"].as_str().unwrap_or_default(),
                source["subdir"].as_str().unwrap_or_default()
            )
        } else if let Some(origin) = source["source"].as_str() {
            format!(
                "upstream:{origin}:{}",
                source["revision"].as_str().unwrap_or_default()
            )
        } else {
            "directory".into()
        };
        self.registry_source(
            serde_json::from_value(d["input"].clone()).map_err(|_| "Invalid proposal")?,
            &provenance,
        )
    }
}
