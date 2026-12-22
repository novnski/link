//! Only trusted owner configuration chooses the issuer, client or secret.
//! Discovered endpoints are validated with the same origin policy as BYO.
use super::*;
use oauth2::basic::BasicTokenResponse;
use url::Url;

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("invalid_oauth_metadata".into())
}
fn same_origin(issuer: &str, target: &str) -> Result<()> {
    let target = Url::parse(target).map_err(|_| "invalid_endpoint")?;
    if !access::safe_endpoint(&target)
        || target.fragment().is_some()
        || target.origin() != Url::parse(issuer).map_err(|_| "invalid_issuer")?.origin()
    {
        return Err("invalid_oauth_endpoint".into());
    }
    Ok(())
}
impl Grant {
    pub fn setting(&self, key: &str) -> Option<&str> {
        self.options.get(key)?.as_str()
    }
    fn credentials(
        &self,
        mut req: reqwest::RequestBuilder,
        form: &mut BTreeMap<String, String>,
    ) -> Result<reqwest::RequestBuilder> {
        match self.setting("tokenEndpointAuthMethod").unwrap_or("none") {
            "none" => {
                form.insert("client_id".into(), self.client.clone());
            }
            "client_secret_post" => {
                form.insert("client_id".into(), self.client.clone());
                form.insert(
                    "client_secret".into(),
                    self.setting("clientSecret")
                        .ok_or("missing_client_secret")?
                        .into(),
                );
            }
            "client_secret_basic" => {
                req = req.basic_auth(
                    &self.client,
                    Some(
                        self.setting("clientSecret")
                            .ok_or("missing_client_secret")?,
                    ),
                );
            }
            _ => return Err("unsupported_client_authentication".into()),
        }
        Ok(req)
    }
}
impl LinkEngine {
    pub(super) async fn oauth_setup(&self, mut options: Value) -> Result<Value> {
        let issuer = text(&options, "issuer")?.to_owned();
        if let Some(meta) = options.get("metadataUrl").and_then(Value::as_str) {
            same_origin(&issuer, meta)?;
            let response = self
                .checked_http(meta)
                .await?
                .get(meta)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|_| "metadata_unavailable")?
                .error_for_status()
                .map_err(|_| "metadata_refused")?;
            let m = crate::outbound::read_json(response, 1024 * 1024)
                .await
                .map_err(|_| "invalid_oauth_metadata")?;
            if m["issuer"] != issuer {
                return Err("issuer_mismatch".into());
            }
            options["requireIssuer"] =
                json!(m["authorization_response_iss_parameter_supported"] == true);
            options["authorize"] = json!(text(&m, "authorization_endpoint")?);
            options["token"] = json!(text(&m, "token_endpoint")?);
            if !options["client"].is_string() {
                if m["client_id_metadata_document_supported"] == true {
                    let url = Url::parse(text(&options, "clientMetadataUrl")?)
                        .map_err(|_| "invalid_cimd")?;
                    if !access::safe_endpoint(&url) || url.fragment().is_some() {
                        return Err("invalid_cimd".into());
                    }
                    options["client"] = json!(url.as_str());
                } else if let Some(reg) = m["registration_endpoint"].as_str() {
                    same_origin(&issuer, reg)?;
                    let response = self
                        .checked_http(reg)
                        .await?
                        .post(reg)
                        .timeout(std::time::Duration::from_secs(10))
                        .json(&json!({
                            "client_name":"Link",
                            "redirect_uris":[options["redirect"]],
                            "token_endpoint_auth_method":"none"
                        }))
                        .send()
                        .await
                        .map_err(|_| "registration_unavailable")?
                        .error_for_status()
                        .map_err(|_| "registration_refused")?;
                    let data = crate::outbound::read_json(response, 1024 * 1024)
                        .await
                        .map_err(|_| "invalid_registration")?;
                    options["client"] = json!(text(&data, "client_id")?);
                } else {
                    return Err("register_a_public_client_with_the_loopback_redirect".into());
                }
            }
        }
        let g: Grant =
            serde_json::from_value(options.clone()).map_err(|_| "invalid_oauth_client")?;
        auth::validate_for(&g, Some(&self.config))?;
        if let Some(endpoint) = g.setting("revocationEndpoint") {
            same_origin(&g.issuer, endpoint)?
        }
        if !matches!(
            g.setting("tokenEndpointAuthMethod"),
            None | Some("none" | "client_secret_basic" | "client_secret_post")
        ) {
            return Err("unsupported_client_authentication".into());
        }
        if matches!(
            g.setting("tokenEndpointAuthMethod"),
            Some("client_secret_basic" | "client_secret_post")
        ) && g.setting("clientSecret").is_none_or(str::is_empty)
        {
            return Err("missing_client_secret".into());
        }
        Ok(options)
    }
    pub(super) async fn exchange(
        &self,
        g: &Grant,
        code: Option<(&str, &str)>,
    ) -> Result<BasicTokenResponse> {
        auth::validate_for(g, Some(&self.config))?;
        let mut form = BTreeMap::new();
        if let Some((code, proof)) = code {
            form.insert("grant_type".into(), "authorization_code".into());
            form.insert("code".into(), code.into());
            form.insert("redirect_uri".into(), g.redirect.clone());
            form.insert("code_verifier".into(), proof.into());
        } else {
            form.insert("grant_type".into(), "refresh_token".into());
            form.insert(
                "refresh_token".into(),
                g.refresh.clone().ok_or("sign_in_required")?,
            );
        }
        if let Some(resource) = &g.resource {
            form.insert("resource".into(), resource.clone());
        }
        let req = g.credentials(self.checked_http(&g.token).await?.post(&g.token), &mut form)?;
        let req = if g.setting("tokenRequestFormat") == Some("json") {
            req.json(&form)
        } else {
            req.form(&form)
        };
        let resp = req
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|_| "refresh_failed")?;
        let success = resp.status().is_success();
        let mut body = crate::outbound::read_json(resp, 1024 * 1024)
            .await
            .map_err(|_| "invalid_token_response")?;
        if !success || body["error"].is_string() {
            return Err(if body["error"] == "invalid_grant" {
                "sign_in_required"
            } else {
                "refresh_failed"
            }
            .into());
        }
        if let Some(path) = g.setting("tokenResponsePath") {
            let mut nested = &body;
            for segment in path.split('.') {
                nested = &nested[segment];
            }
            if nested.is_object() {
                body = nested.clone()
            } else {
                let token = nested.as_str().ok_or("missing_nested_token")?.to_owned();
                body["access_token"] = json!(token);
            }
        }
        if body["token_type"].is_null() {
            body["token_type"] = json!("Bearer")
        }
        serde_json::from_value(body).map_err(|_| "invalid_token_response".into())
    }
    pub(super) async fn revoke(&self, current: &Connection) -> Result<()> {
        let p = self.secret_for(current)?;
        let Some(g) = p.grant.as_ref() else {
            return Ok(());
        };
        let Some(endpoint) = g.setting("revocationEndpoint") else {
            return Ok(());
        };
        same_origin(&g.issuer, endpoint)?;
        let mut form = BTreeMap::new();
        form.insert(
            "token".into(),
            g.refresh
                .as_ref()
                .or_else(|| p.values.get("token"))
                .ok_or("no_token")?
                .clone(),
        );
        let req = g.credentials(self.checked_http(endpoint).await?.post(endpoint), &mut form)?;
        req.form(&form)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .map_err(|_| "revoke_failed")?
            .error_for_status()
            .map_err(|_| "revoke_refused")?;
        Ok(())
    }
    pub(crate) fn script_provider(
        &self,
        app: &str,
        requirement: &str,
    ) -> Result<Option<Connection>> {
        for c in self
            .connections()?
            .into_iter()
            .filter(|c| c.method.as_deref() == Some("oauth"))
        {
            let private = self.secret_for(&c)?;
            if private.config["scriptApp"] == app && private.config["requirement"] == requirement {
                return Ok(Some(c));
            }
        }
        Ok(None)
    }
    pub(super) async fn missing_scope(&self, target: &Connection, missing: &str) -> Result<Value> {
        let lock = self.gateway.auth.lock(&target.address);
        let _guard = lock.lock().await;
        self.revalidate()?;
        let mut c = self.latest(&target.address)?;
        if !self.can_refresh(&c) {
            return Ok(
                json!({"ok":false,"error":{"code":"insufficient_scope","scope":missing,
                "message":"Ask the account owner to review the required scopes."}}),
            );
        }
        let mut p = self.secret_for(&c)?;
        let g = p.grant.as_mut().ok_or("missing_grant")?;
        let mut scopes = g
            .scope
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>();
        scopes.extend(missing.split_whitespace().map(str::to_owned));
        g.scope = Some(scopes.into_iter().collect::<Vec<_>>().join(" "));
        c.reauth = true;
        self.update_saved(&mut c, Some(&p))?;
        self.gateway.auth.changed();
        Ok(
            json!({"ok":false,"error":{"code":"insufficient_scope","scope":missing,"address":c.address,"message":"Sign in again to request additional scopes, then retry the call."}}),
        )
    }
}
