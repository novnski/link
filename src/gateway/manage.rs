//! Owner-only connection lifecycle. Credentials are accepted in protected
//! configuration, never in command-line flags or public catalog rows.
use super::*;
use rusqlite::params;

fn value<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing_{key}"))
}

impl LinkEngine {
    pub async fn manage_connection(&self, args: &Value) -> Result<Value> {
        if args.get("url").is_some() {
            return self.discover_url(args).await;
        }
        self.manage_staged(args, None).await
    }
    pub(super) async fn manage_staged(
        &self,
        args: &Value,
        staged: Option<&[Value]>,
    ) -> Result<Value> {
        let op = value(args, "action")?;
        let input = &args["config"];
        let slug = value(args, "slug")?;
        if !crate::ids::validate_slug(slug)
            || matches!(
                slug,
                "link" | "executor" | "search" | "describe" | "prototype" | "constructor"
            )
        {
            return Err("invalid_slug".into());
        }
        let address = format!("tools.{slug}.user.default");
        let lock = self.gateway.auth.lock(&address);
        let _guard = lock.lock().await;
        let prior = self
            .connections()?
            .into_iter()
            .find(|c| c.address == address);
        if let Some(expected) = args["expected"].as_i64()
            && prior.as_ref().map(|c| c.generation) != Some(expected)
        {
            return Err("connection_changed".into());
        }
        let existing = self.db.get_app(slug).map_err(err)?;
        if let Some(id) = args["expectedId"].as_str()
            && existing.as_ref().is_none_or(|a| a.id != id)
        {
            return Err("connection_identity_changed".into());
        }
        let app_id = existing
            .as_ref()
            .map(|app| app.id.clone())
            .unwrap_or_else(crate::ids::new_app_id);
        if op == "review" {
            return self.review_isolated(
                &prior.ok_or("unknown_connection")?,
                &app_id,
                &args["confirm"],
            );
        }
        if op == "remove" {
            let current = prior.ok_or("unknown_connection")?;
            let count = self.connection_count(&address)?;
            if args["confirm"] != address {
                return Ok(
                    json!({"preview":true,"address":address,"tools":count,"confirm":address,"label":current.label}),
                );
            }
            let _ = self.revoke(&current).await;
            let mut db = self.db.lock();
            let tx = db.transaction().map_err(err)?;
            if tx
                .execute(
                    "DELETE FROM gateway_connections WHERE address=?1 AND generation=?2",
                    params![address, current.generation],
                )
                .map_err(err)?
                != 1
            {
                return Err("connection_changed".into());
            }
            tx.execute("DELETE FROM apps WHERE id=?1 AND kind='saved-mcp' AND NOT EXISTS(SELECT 1 FROM gateway_connections WHERE app_id=?1)",[&app_id]).map_err(err)?;
            tx.execute("DELETE FROM workspace_rules WHERE (kind='app' AND target=?1) OR (kind='connection' AND target=?2) OR (kind='tool' AND instr(target,?2||'.')=1) OR (kind='account' AND target='saved/'||?3)",params![slug,address.trim_start_matches("tools."),address]).map_err(err)?;
            tx.execute("UPDATE policy_versions SET revision=revision+1 WHERE device IN (SELECT id FROM workspace_devices WHERE profile IN (SELECT profile_id FROM profile_members WHERE target IN (?1,?2,'*')))",params![slug,address.trim_start_matches("tools.")]).map_err(err)?;
            crate::audit::change(&tx, self.actor.as_ref(), "connection", "remove")?;
            tx.commit().map_err(err)?;
            drop(db);
            self.gateway.auth.forget(&address);
            self.gateway.sessions.invalidate(&address);
            self.cancel_connection_requests(&app_id, "user.default.");
            self.gateway.auth.changed();
            return Ok(json!({"removed":address,"toolsRemoved":count}));
        }
        match op {
            "add" if existing.is_none() && prior.is_none() => {}
            "edit" if prior.is_some() => {}
            "add" => return Err("address_already_exists".into()),
            _ => return Err("unknown_connection".into()),
        }
        let transport = value(input, "transport")?;
        let mut config = input.clone();
        let values: BTreeMap<String, String> = serde_json::from_value(
            config
                .as_object_mut()
                .ok_or("invalid_config")?
                .remove("values")
                .unwrap_or(json!({})),
        )
        .map_err(|_| "invalid_credentials")?;
        let oauth = input.get("oauth").is_some();
        let mut method = json!({"slug":"managed","kind":"none"});
        match transport {
            "http" | "remote" => {
                let endpoint = value(input, "endpoint")?;
                let url = url::Url::parse(endpoint).map_err(|_| "invalid_endpoint")?;
                if !access::safe_endpoint(&url) || url.fragment().is_some() {
                    return Err("invalid_endpoint".into());
                }
                self.checked_http(endpoint)
                    .await
                    .map_err(|_| "invalid_endpoint")?;
                if oauth {
                    config["oauth"] = self.oauth_setup(input["oauth"].clone()).await?;
                    let g: Grant = serde_json::from_value(config["oauth"].clone())
                        .map_err(|_| "invalid_public_client")?;
                    auth::validate_for(&g, Some(&self.config))?;
                    if g.client.trim().is_empty()
                        || g.refresh.is_some()
                        || g.resource.as_deref() != Some(endpoint)
                        || (!auth::remote::matches(&g, &self.config)
                            && url::Url::parse(&g.redirect).ok().and_then(|u| u.port())
                                != Some(self.config.port))
                        || !values.is_empty()
                    {
                        return Err("invalid_oauth_binding".into());
                    }
                    method["kind"] = json!("oauth2");
                } else if let Some(placements) = input.get("placements") {
                    let list = placements
                        .as_array()
                        .filter(|l| !l.is_empty())
                        .ok_or("invalid_placements")?;
                    for item in list {
                        let key = value(item, "variable")?;
                        if values.get(key).is_none_or(String::is_empty) {
                            return Err("missing_credential_reference".into());
                        }
                        let name = value(item, "name")?;
                        match value(item, "carrier")? {
                            "header" => sessions::safe_header(
                                &mut reqwest::header::HeaderMap::new(),
                                name,
                                "placeholder",
                            )?,
                            "query" => {}
                            _ => return Err("invalid_placement".into()),
                        }
                    }
                    method = json!({"slug":"managed","kind":"apikey","placements":placements});
                }
                for (k, v) in input
                    .get("headers")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                {
                    sessions::safe_header(
                        &mut reqwest::header::HeaderMap::new(),
                        k,
                        v.as_str().ok_or("invalid_header")?,
                    )?;
                }
            }
            "stdio" if config["processScope"]["mode"] == "container" => {
                if input.as_object().is_none_or(|m| {
                    m.keys()
                        .any(|k| !matches!(k.as_str(), "transport" | "label" | "processScope"))
                }) {
                    return Err("isolated_provider_rejects_command_or_credentials".into());
                }
                isolated::validate(&config["processScope"], &self.config.data_dir)?;
            }
            "stdio" => {
                if self.requires_isolated_stdio() {
                    return Err("shared_stdio_requires_isolation".into());
                }
                let exe = std::path::Path::new(value(input, "command")?);
                if !exe.is_absolute() || !exe.is_file() || oauth {
                    return Err("invalid_stdio_command".into());
                }
                crate::process_scope::command(
                    value(input, "command")?,
                    &config["processScope"],
                    &self.config.data_dir,
                )?;
                if config["args"].is_null() {
                    config["args"] = json!([])
                }
                if !config["args"]
                    .as_array()
                    .is_some_and(|v| v.iter().all(Value::is_string))
                {
                    return Err("invalid_arguments".into());
                }
                if !values.is_empty() {
                    method = json!({"slug":"managed","kind":"stdio_env","vars":values.keys().collect::<Vec<_>>()});
                }
            }
            _ => return Err("unsupported_transport".into()),
        }
        if !values.is_empty() && method["kind"] == "none" {
            return Err("unbound_credentials".into());
        }
        config["authenticationTemplate"] = json!([method]);
        let label = input["label"].as_str().unwrap_or(slug).to_owned();
        let generation = prior.as_ref().map_or(0, |c| c.generation + 1);
        let c = Connection {
            address: address.clone(),
            integration: slug.into(),
            name: "default".into(),
            owner: "user".into(),
            label: label.clone(),
            transport: transport.into(),
            template: "managed".into(),
            provider: "local".into(),
            method: oauth.then(|| "oauth".into()),
            expires_at: None,
            renewable: false,
            reauth: oauth,
            receipt: json!({"processScope":if transport == "stdio" && config["processScope"]["mode"]=="container" {"Container"} else {crate::process_scope::badge(&config["processScope"])}}),
            generation,
        };
        let private = PrivateConnection {
            config,
            values,
            grant: None,
            helper: None,
        };
        let sealed = self
            .vault
            .encrypt(&address, &serde_json::to_vec(&private).map_err(err)?)
            .map_err(err)?;
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(err)?;
        let now = chrono::Utc::now().to_rfc3339();
        let public = serde_json::to_string(&c).map_err(err)?;
        if let Some(old) = prior {
            if tx.execute("UPDATE gateway_connections SET public=?,sealed=?,generation=? WHERE address=? AND generation=?",params![public,sealed,generation,address,old.generation]).map_err(err)?!=1{return Err("connection_changed".into())}
            tx.execute("DELETE FROM gateway_tools WHERE address=?", [&address])
                .map_err(err)?;
            tx.execute(
                "DELETE FROM gateway_access WHERE address=?1 AND (?2 OR action != 'block')",
                params![
                    address,
                    !args["reviewed"].is_string()
                        && transport != "stdio"
                        && old.transport != "stdio"
                ],
            )
            .map_err(err)?;
            tx.execute(
                "UPDATE apps SET name=?,updated_at=?,active_deployment=? WHERE id=?",
                params![label, now, crate::ids::new_deployment_id(), app_id],
            )
            .map_err(err)?;
        } else {
            tx.execute("INSERT INTO apps(id,slug,name,kind,active_deployment,created_at,updated_at) VALUES(?,?,?,'saved-mcp',?,?,?)",params![app_id,slug,label,crate::ids::new_deployment_id(),now,now]).map_err(err)?;
            tx.execute("INSERT INTO gateway_connections(address,app_id,public,sealed,generation) VALUES(?,?,?,?,?)",params![address,app_id,public,sealed,generation]).map_err(err)?;
        }
        crate::library::note_service(
            &tx,
            &c,
            &private.config,
            (op == "add").then(|| {
                self.audit
                    .added_by
                    .as_deref()
                    .unwrap_or_else(|| self.actor.as_ref().map_or("local", |a| a.subject.as_str()))
            }),
        )?;
        if op == "edit" {
            tx.execute("DELETE FROM employee_logins WHERE address=?", [&address])
                .map_err(err)?;
        }
        if let Some(tools) = staged {
            Self::replace_tools_in(&tx, &c, tools)?
        }
        crate::audit::change(&tx, self.actor.as_ref(), "connection", op)?;
        tx.commit().map_err(err)?;
        drop(db);
        self.gateway.auth.forget(&address);
        self.cancel_connection_requests(&app_id, "user.default.");
        self.gateway.sessions.invalidate(&address);
        self.gateway.auth.changed();
        Ok(
            json!({"address":address,"generation":generation,"needsSignIn":oauth,"next":if c.receipt["processScope"]=="Container"{"connection review"}else if oauth{"auth refresh --browser"}else{"refresh"}}),
        )
    }
}
