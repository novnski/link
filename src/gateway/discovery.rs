//! Read-only metadata discovery followed by a separate, explicit commit.
//! No credentials are sent while probing a new destination.
use super::*;
use axum::{
    Json,
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::{OptionalExtension, params};
use std::time::Duration;
use url::Url;
pub(crate) const PROVIDERS: [(&str, &str, &str); 9] = [
    (
        "GitHub",
        "Find issues and read pull requests.",
        "https://api.githubcopilot.com/mcp/",
    ),
    (
        "Slack",
        "Read conversations and share updates.",
        "https://mcp.slack.com/mcp",
    ),
    (
        "Notion",
        "Find pages and work with documents.",
        "https://mcp.notion.com/mcp",
    ),
    (
        "Linear",
        "Look up tasks and share project updates.",
        "https://mcp.linear.app/mcp",
    ),
    (
        "Figma",
        "Inspect designs and components.",
        "https://mcp.figma.com/mcp",
    ),
    (
        "Vercel",
        "Inspect projects and deployments.",
        "https://mcp.vercel.com/",
    ),
    (
        "Sentry",
        "Check issues and events.",
        "https://mcp.sentry.dev/mcp",
    ),
    (
        "Cloudflare",
        "Manage authorized Cloudflare resources.",
        "https://mcp.cloudflare.com/mcp",
    ),
    (
        "Stripe",
        "Work with authorized Stripe resources.",
        "https://mcp.stripe.com/",
    ),
];

const LIMIT: usize = 1024 * 1024;

pub(crate) fn init(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS issuer_clients(
        issuer TEXT NOT NULL,redirect TEXT NOT NULL,client TEXT,PRIMARY KEY(issuer,redirect));",
    )
}

pub(crate) fn metadata_path(p: &str) -> bool {
    p == "/.well-known/oauth-client.json" || p.starts_with("/.well-known/oauth-client/")
}

pub(crate) async fn metadata(State(e): State<LinkEngine>, req: Request) -> Response {
    let Some(public) = e.config.public_origin.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = req.uri().path();
    let mut redirect = format!("{}/api/oauth/callback", public.base);
    if path != "/.well-known/oauth-client.json" {
        let Some(id) = path
            .strip_prefix("/.well-known/oauth-client/")
            .filter(|v| v.len() == 24 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        redirect.push('/');
        redirect.push_str(id)
    }
    Json(
        json!({"client_id":format!("{}{path}",public.base),"client_name":"Link",
        "redirect_uris":[redirect],"grant_types":["authorization_code","refresh_token"],
        "response_types":["code"],"token_endpoint_auth_method":"none"}),
    )
    .into_response()
}

async fn bounded(mut response: reqwest::Response) -> Result<Value> {
    if !response.status().is_success() {
        return Err("metadata_refused".into());
    }
    let mut bytes = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| "metadata_interrupted")? {
        if bytes.len() + part.len() > LIMIT {
            return Err("metadata_limit".into());
        }
        bytes.extend_from_slice(&part);
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid_metadata".into())
}
fn endpoint(raw: &str) -> Result<Url> {
    let u = Url::parse(raw).map_err(|_| "invalid_endpoint")?;
    if !access::safe_endpoint(&u)
        || u.query().is_some()
        || u.fragment().is_some()
        || raw.len() > 2048
    {
        return Err("use_a_public_https_url_without_credentials_or_query".into());
    }
    Ok(u)
}

fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing_{k}"))
}

fn challenge_field(header: &str, field: &str) -> Option<String> {
    let (scheme, params) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    params.split(',').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        if !k.trim().eq_ignore_ascii_case(field) {
            return None;
        }
        let raw = v.trim();
        let v = raw.strip_prefix('"')?.strip_suffix('"')?;
        (!v.is_empty() && !v.contains(['\\', '"'])).then(|| v.to_owned())
    })
}

fn check_review(input: &Value, summary: &Value) -> Result<()> {
    if let Some(reviewed) = input["reviewed"].as_str()
        && summary["reviewDigest"] != reviewed
    {
        return Err("Provider changed since preview".into());
    }
    Ok(())
}

enum Probe {
    Public(Vec<Value>),
    Authentication(String),
}
impl LinkEngine {
    async fn metadata_document(&self, locations: Vec<String>) -> Result<Value> {
        for location in locations {
            endpoint(&location)?;
            let resp = self
                .checked_http(&location)
                .await
                .map_err(|_| "metadata_destination_refused_use_private_setup")?
                .get(&location)
                .timeout(Duration::from_secs(6))
                .send()
                .await
                .map_err(|_| "metadata_unavailable")?;
            if matches!(resp.status().as_u16(), 404 | 410) {
                continue;
            }
            return bounded(resp).await;
        }
        Err("metadata_missing_use_connection_file".into())
    }

    async fn probe(&self, url: &str) -> Result<Probe> {
        let mut modern = true;
        let mut method = "server/discover";
        let mut session = None;
        let mut tools = vec![];
        let mut cursors = std::collections::HashSet::new();
        let mut next = None;
        for id in 1..=68 {
            let mut packet = json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}});
            if let Some(cursor) = next.take() {
                packet["params"]["cursor"] = cursor
            }
            let mut req = self
                .checked_http(url)
                .await?
                .post(url)
                .timeout(Duration::from_secs(6))
                .header("accept", "application/json, text/event-stream");
            if modern {
                packet["params"]["_meta"] = crate::mcp::modern::meta();
                req = req.headers(crate::mcp::modern::headers(&packet)?)
            } else if method == "initialize" {
                packet["params"] = json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"link","version":env!("CARGO_PKG_VERSION")}})
            } else {
                if let Some(ref s) = session {
                    req = req.header("mcp-session-id", s)
                }
                req = req.header("mcp-protocol-version", "2025-11-25");
            }
            let resp = req
                .json(&packet)
                .send()
                .await
                .map_err(|_| "mcp_probe_failed")?;
            if resp.status() == StatusCode::UNAUTHORIZED {
                let header = resp
                    .headers()
                    .get_all("www-authenticate")
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .find(|v| v.to_ascii_lowercase().starts_with("bearer "))
                    .unwrap_or_default();
                return Ok(Probe::Authentication(header.to_owned()));
            }
            if method == "server/discover" && matches!(resp.status().as_u16(), 400 | 404 | 405) {
                modern = false;
                method = "initialize";
                continue;
            }
            if method == "initialize" {
                session = resp.headers().get("mcp-session-id").cloned()
            }
            let reply = sessions::response(resp, &json!(id)).await?;
            if reply["jsonrpc"] != "2.0" {
                return Err("invalid_mcp_reply".into());
            }
            let data = &reply["result"];
            if method == "server/discover" {
                if reply["error"]["code"] == -32601 || data == &json!({}) {
                    modern = false;
                    method = "initialize";
                    continue;
                }
                if !data["supportedVersions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == crate::mcp::modern::VERSION))
                    || !data["capabilities"].is_object()
                {
                    return Err("unsupported_mcp_server".into());
                }
            } else if method == "initialize" {
                if !data["protocolVersion"].as_str().is_some_and(|v| {
                    crate::mcp::protocol::SUPPORTED_PROTOCOL_VERSIONS[1..].contains(&v)
                }) || !data["capabilities"].is_object()
                {
                    return Err("invalid_legacy_init".into());
                }
                let mut notify = self
                    .checked_http(url)
                    .await?
                    .post(url)
                    .timeout(Duration::from_secs(6));
                if let Some(ref s) = session {
                    notify = notify.header("mcp-session-id", s)
                }
                notify
                    .json(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                    .send()
                    .await
                    .map_err(|_| "init_failed")?
                    .error_for_status()
                    .map_err(|_| "init_failed")?;
            } else {
                tools.extend(
                    data["tools"]
                        .as_array()
                        .ok_or("invalid_mcp_list")?
                        .iter()
                        .cloned(),
                );
                if tools.len() > 10000
                    || serde_json::to_vec(&tools).map_err(err)?.len() > 16 * LIMIT
                {
                    return Err("catalog_limit".into());
                }
                match data.get("nextCursor") {
                    None | Some(Value::Null) => return Ok(Probe::Public(tools)),
                    Some(Value::String(v)) if !v.is_empty() && cursors.insert(v.clone()) => {
                        next = Some(json!(v))
                    }
                    _ => return Err("invalid_cursor".into()),
                }
            }
            method = "tools/list";
        }
        Err("catalog_paging_limit".into())
    }

    async fn register_client(
        &self,
        issuer: &str,
        redirect: &str,
        registration: &str,
    ) -> Result<String> {
        if endpoint(registration)?.origin() != endpoint(issuer)?.origin() {
            return Err("unexpected_registration_host".into());
        }
        let http = self.checked_http(registration).await?;
        {
            let c = self.db.lock();
            let row: Option<Option<String>> = c
                .query_row(
                    "SELECT client FROM issuer_clients WHERE issuer=? AND redirect=?",
                    params![issuer, redirect],
                    |r| r.get(0),
                )
                .optional()
                .map_err(err)?;
            if let Some(existing) = row {
                return existing.ok_or("registration_outcome_unknown_use_existing_client".into());
            }
            c.execute(
                "INSERT INTO issuer_clients(issuer,redirect) VALUES(?,?)",
                params![issuer, redirect],
            )
            .map_err(err)?;
        }
        let answer=http.post(registration).timeout(Duration::from_secs(8)).json(&json!({"client_name":"Link","redirect_uris":[redirect],
            "token_endpoint_auth_method":"none","grant_types":["authorization_code","refresh_token"],"response_types":["code"]})).send().await.map_err(|_|"registration_outcome_unknown")?;
        if answer.status().is_client_error() {
            self.db
                .lock()
                .execute(
                    "DELETE FROM issuer_clients WHERE issuer=? AND redirect=? AND client IS NULL",
                    params![issuer, redirect],
                )
                .map_err(err)?;
            return Err("registration_declined".into());
        }
        let data = bounded(answer).await?;
        let id = text(&data, "client_id")?;
        if data["client_secret"].is_string() {
            return Err("use_private_registration_file".into());
        }
        self.db
            .lock()
            .execute(
                "UPDATE issuer_clients SET client=? WHERE issuer=? AND redirect=?",
                params![id, issuer, redirect],
            )
            .map_err(err)?;
        Ok(id.to_owned())
    }
}

impl LinkEngine {
    pub(crate) async fn discover_url(&self, input: &Value) -> Result<Value> {
        let url = text(input, "url")?;
        let uri = endpoint(url)?;
        let slug = text(input, "slug")?;
        let action = text(input, "action")?;
        if !matches!(action, "add" | "edit")
            || !crate::ids::validate_slug(slug)
            || matches!(
                slug,
                "link" | "executor" | "search" | "describe" | "prototype" | "constructor"
            )
        {
            return Err("unsupported_discovery_request".into());
        }
        let current = self.db.get_app(slug).map_err(err)?;
        if action == "add" && current.is_some()
            || action == "edit" && !current.as_ref().is_some_and(|a| a.kind == "saved-mcp")
        {
            return Err("check_existing_connection".into());
        }
        let preview = input["preview"] == true;
        let mut summary = json!({"preview":preview,"endpoint":url,"slug":slug});
        let probe = tokio::time::timeout(Duration::from_secs(20), self.probe(url))
            .await
            .map_err(|_| "discovery_timeout")??;
        let challenge = match probe {
            Probe::Public(tools) if input["authorize"] != true => {
                summary["toolCount"] = json!(tools.len());
                summary["needsSignIn"] = json!(false);
                let mut names = std::collections::HashSet::new();
                for t in &tools {
                    if !names.insert(text(t, "name")?)
                        || t.get("inputSchema").is_some_and(|s| !s.is_object())
                    {
                        return Err("invalid_catalog".into());
                    }
                }
                summary["tools"] = json!(tools.iter().map(|t| &t["name"]).collect::<Vec<_>>());
                summary["reviewDigest"] =
                    crate::proposals::catalog_summary(&tools)["digest"].clone();
                check_review(input, &summary)?;
                if !preview {
                    let applied=self.manage_staged(&json!({"action":action,"slug":slug,"config":{"transport":"http","endpoint":url,"label":input["label"]},"expected":input["expected"],"expectedId":input["expectedId"],"reviewed":input["reviewed"]}),Some(&tools)).await?;
                    summary["address"] = applied["address"].clone();
                    summary["generation"] = applied["generation"].clone();
                }
                return Ok(summary);
            }
            Probe::Public(_) => String::new(),
            Probe::Authentication(value) => value,
        };
        let origin = uri.origin().ascii_serialization();
        let resources = if let Some(advertised) = challenge_field(&challenge, "resource_metadata") {
            vec![advertised]
        } else {
            vec![
                format!(
                    "{origin}/.well-known/oauth-protected-resource{}",
                    uri.path()
                ),
                format!("{origin}/.well-known/oauth-protected-resource"),
            ]
        };
        let resource = self.metadata_document(resources).await?;
        if text(&resource, "resource")? != url {
            return Err("resource_binding_mismatch".into());
        }
        let issuers = resource["authorization_servers"]
            .as_array()
            .ok_or("missing_issuer")?;
        let configured = &input["registration"];
        let issuer = if let Some(override_issuer) = configured["issuer"].as_str() {
            if !issuers.iter().any(|v| v == override_issuer) {
                return Err("unrelated_registered_issuer".into());
            }
            override_issuer
        } else if issuers.len() == 1 {
            issuers[0].as_str().ok_or("invalid_issuer")?
        } else {
            return Err("select_issuer_in_registration_file".into());
        };
        let parsed = endpoint(issuer)?;
        let prefix = parsed.origin().ascii_serialization();
        let path = parsed.path().trim_end_matches('/');
        let mut urls = vec![
            format!("{prefix}/.well-known/oauth-authorization-server{path}"),
            format!("{prefix}/.well-known/openid-configuration{path}"),
        ];
        if !path.is_empty() {
            urls.push(format!("{prefix}{path}/.well-known/openid-configuration"))
        }
        let meta = self.metadata_document(urls).await?;
        if text(&meta, "issuer")? != issuer {
            return Err("issuer_mismatch".into());
        }
        if meta["code_challenge_methods_supported"]
            .as_array()
            .is_some_and(|a| !a.iter().any(|s| s == "S256"))
        {
            return Err("provider_requires_pkce_s256".into());
        }
        let iss = meta["authorization_response_iss_parameter_supported"] == true;
        let redirect = match &self.config.public_origin {
            Some(public) => auth::remote::redirect(&public.base, issuer, iss),
            None => format!("{}/api/oauth/callback", self.config.base_url()),
        };
        let mut oauth = json!({"issuer":issuer,"authorize":text(&meta,"authorization_endpoint")?,
            "token":text(&meta,"token_endpoint")?,"redirect":redirect,"resource":url,
            "requireIssuer":iss,"client":"preview","scope":challenge_field(&challenge,"scope")});
        let grant: Grant =
            serde_json::from_value(oauth.clone()).map_err(|_| "invalid_oauth_metadata")?;
        auth::validate_for(&grant, Some(&self.config))?;
        for addr in [&grant.authorize, &grant.token] {
            self.checked_http(addr)
                .await
                .map_err(|_| "authorization_destination_refused")?;
        }
        summary["issuer"] = json!(issuer);
        summary["redirect"] = json!(redirect);
        summary["needsSignIn"] = json!(true);
        summary["scope"] = oauth["scope"].clone();
        summary["reviewDigest"] = json!(crate::ids::sha256_hex(
            json!([meta, resource, url, oauth, issuer])
                .to_string()
                .as_bytes()
        ));
        check_review(input, &summary)?;
        let pending;
        if configured["client"].is_string() {
            if configured["issuer"] != issuer {
                return Err("client_registration_needs_issuer".into());
            }
            oauth["client"] = configured["client"].clone();
            for k in ["clientSecret", "tokenEndpointAuthMethod"] {
                if let Some(v) = configured.get(k) {
                    oauth[k] = v.clone()
                }
            }
            summary["registration"] = json!("pre-registered");
            pending = false;
        } else if let Some(public) = &self.config.public_origin
            && meta["client_id_metadata_document_supported"] == true
        {
            let path = if iss {
                "/.well-known/oauth-client.json".to_string()
            } else {
                format!(
                    "/.well-known/oauth-client/{}",
                    &crate::ids::sha256_hex(issuer.as_bytes())[..24]
                )
            };
            oauth["client"] = json!(format!("{}{path}", public.base));
            summary["registration"] = json!("cimd");
            pending = false;
        } else if let Some(reg) = meta["registration_endpoint"].as_str() {
            if endpoint(reg)?.origin() != parsed.origin() {
                return Err("registration_origin_mismatch".into());
            }
            self.checked_http(reg)
                .await
                .map_err(|_| "registration_destination_refused")?;
            summary["registration"] = json!("dynamic");
            pending = input["register"] != true || preview;
            if !pending {
                oauth["client"] = json!(self.register_client(issuer, &redirect, reg).await?)
            }
        } else {
            summary["registration"] = json!("manual");
            pending = true;
        }
        summary["needsRegistration"] = json!(pending);
        if pending {
            summary["next"] = json!(
                "Supply an issuer-bound --registration-file, or confirm supported dynamic registration using --register. No connection changed."
            )
        }
        if preview || pending {
            return Ok(summary);
        }
        let out = self
            .manage_staged(
                &json!({"action":action,"slug":slug,"expected":input["expected"],"expectedId":input["expectedId"],"reviewed":input["reviewed"],"config":{
            "transport":"http","endpoint":url,"oauth":oauth,"label":input["label"]}}),
                None,
            )
            .await?;
        summary["address"] = out["address"].clone();
        summary["generation"] = out["generation"].clone();
        if self.config.public_origin.is_some() {
            let saved = self.selected(&json!({"address":out["address"]}))?;
            let status = self.sign_in_link(&saved)?;
            summary["authUrl"] = status["authUrl"].clone();
        } else {
            summary["next"] = json!(format!("mlink auth refresh {slug} --browser"))
        }
        Ok(summary)
    }
}
