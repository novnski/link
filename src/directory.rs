//! Directory membership by pinned issuer and subject. No email matching,
//! implicit provisioning, owner promotion or bearer tokens from ID tokens.
use crate::{
    config::Config,
    engine::LinkEngine,
    ids::{sha256_hex, validate_slug},
};
use axum::{
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use openidconnect::{
    AdditionalClaims, AuthorizationCode, ClientId, ClientSecret, CsrfToken, IdToken, IssuerUrl,
    Nonce, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
    core::{
        CoreAuthenticationFlow, CoreClient, CoreGenderClaim, CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm, CoreProviderMetadata,
    },
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

type Result<T> = std::result::Result<T, String>;
const INVALID: &str = "Invalid or conflicting directory snapshot";
const FORBIDDEN: StatusCode = StatusCode::FORBIDDEN;
const OFFLINE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
fn store(_: rusqlite::Error) -> String {
    "Directory state unavailable".into()
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    issuer: String,
    client_id: String,
    secret: String,
    group_map: BTreeMap<String, String>,
    ca_file: Option<PathBuf>,
    max_age_seconds: i64,
}

pub(crate) struct Directory {
    config: Settings,
    fingerprint: String,
    client: reqwest::Client,
    slots: tokio::sync::Semaphore,
}

pub(crate) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS directory_members(
      subject TEXT PRIMARY KEY REFERENCES workspace_subjects(id),
      identity TEXT NOT NULL UNIQUE,profile TEXT NOT NULL, authority TEXT NOT NULL,
      seq INTEGER NOT NULL, managed_group TEXT,valid_until INTEGER NOT NULL DEFAULT 0);
      CREATE TRIGGER IF NOT EXISTS directory_policy_expiry AFTER UPDATE OF valid_until ON directory_members
      WHEN new.valid_until=0 OR old.valid_until<=unixepoch() BEGIN
         UPDATE policy_versions SET revision=revision+1 WHERE device IN
          (SELECT id FROM workspace_devices WHERE subject=new.subject);
      END;")
}

pub(crate) fn load(config: &Config) -> Result<Option<Directory>> {
    let Some(path) = std::env::var_os("LINK_DIRECTORY_FILE") else {
        return Ok(None);
    };
    let raw = crate::gateway::inbound::private_file(Path::new(&path))?;
    let s: Settings = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
    let issuer = url::Url::parse(&s.issuer).map_err(|_| INVALID)?;
    if config.public_origin.is_none()
        || issuer.scheme() != "https"
        || !issuer.username().is_empty()
        || issuer.password().is_some()
        || issuer.query().is_some()
        || issuer.fragment().is_some()
        || s.client_id.is_empty()
        || s.secret.len() < 24
        || !(2..=900).contains(&s.max_age_seconds)
        || s.group_map.is_empty()
        || s.group_map.iter().any(|(k, v)| {
            k.is_empty() || !validate_slug(v) || matches!(v.as_str(), "owner" | "admin" | "local")
        })
    {
        return Err(INVALID.into());
    }
    let mut builder = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4));
    if let Some(root) = &s.ca_file {
        builder = builder.add_root_certificate(
            reqwest::Certificate::from_pem(&std::fs::read(root).map_err(|_| INVALID)?)
                .map_err(|_| INVALID)?,
        );
    }
    let fingerprint = sha256_hex(
        json!([s.issuer, s.client_id, s.group_map, s.max_age_seconds])
            .to_string()
            .as_bytes(),
    );
    Ok(Some(Directory {
        config: s,
        fingerprint,
        client: builder.build().map_err(|_| INVALID)?,
        slots: tokio::sync::Semaphore::new(12),
    }))
}

pub(crate) fn startup(e: &LinkEngine) -> Result<()> {
    let current = e.gateway.directory.as_ref().map_or("", |d| &d.fingerprint);
    e.db.lock()
        .execute(
            "UPDATE directory_members SET valid_until=0 WHERE authority!=? AND valid_until!=0",
            [current],
        )
        .map_err(store)?;
    Ok(())
}

impl Directory {
    fn identity(&self, subject: &str) -> String {
        sha256_hex(json!([self.config.issuer, subject]).to_string().as_bytes())
    }
    // This adapter intentionally assigns a single team. Conflicting mappings
    // must be resolved in the directory before either permission set is used.
    fn mapped<'a>(&self, groups: impl Iterator<Item = &'a str>) -> Option<&str> {
        let selected = groups
            .filter_map(|name| self.config.group_map.get(name))
            .collect::<BTreeSet<_>>();
        if selected.len() != 1 {
            return None;
        }
        selected.first().map(|s| s.as_str())
    }
}

fn apply_group(db: &Connection, member: &str, group: Option<&str>) -> Result<()> {
    db.execute(
        "DELETE FROM workspace_membership WHERE subject=?1 AND (team!=?2 OR ?2 IS NULL)",
        params![member, group],
    )
    .map_err(store)?;
    if let Some(group) = group {
        db.execute(
            "INSERT OR IGNORE INTO workspace_membership(subject,team) VALUES(?,?)",
            params![member, group],
        )
        .map_err(store)?;
    }
    crate::library::forget_ungranted(db, Some(member))
}

impl LinkEngine {
    pub(crate) fn directory_control(&self, v: Value) -> Result<Value> {
        if self.actor.is_some() || self.scope.is_some() || !self.shared() {
            return Err("Local workspace operator required".into());
        }
        let d = self
            .gateway
            .directory
            .as_ref()
            .ok_or("Directory sign-in is off")?;
        let member = v["member"]
            .as_str()
            .filter(|m| validate_slug(m) && *m != "local")
            .ok_or(INVALID)?;
        let profile = v["profile"].as_str().ok_or(INVALID)?;
        let op = v["action"].as_str().ok_or(INVALID)?;
        let u = &v["user"];
        if u["schemas"] != json!(["urn:ietf:params:scim:schemas:core:2.0:User"])
            || v.get("role").is_some()
        {
            return Err(INVALID.into());
        }
        let subject = u["externalId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 255)
            .ok_or(INVALID)?;
        let identity = d.identity(subject);
        let version = u["meta"]["version"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|v| *v > 0)
            .ok_or(INVALID)?;
        let active = u["active"].as_bool().ok_or(INVALID)?;
        let group = if active {
            let groups = u["groups"].as_array().ok_or(INVALID)?;
            if groups.iter().any(|g| !g["value"].is_string()) {
                return Err(INVALID.into());
            }
            Some(
                d.mapped(groups.iter().filter_map(|g| g["value"].as_str()))
                    .ok_or(INVALID)?,
            )
        } else {
            None
        };
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(store)?;
        let (profile_id, settings): (String, String) = tx
            .query_row(
                "SELECT id,settings FROM profiles WHERE slug=?",
                [profile],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| INVALID)?;
        let existing: Option<i64> = tx
            .query_row(
                "SELECT seq FROM directory_members WHERE subject=? AND identity=? AND profile=?",
                params![member, identity, profile_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(store)?;
        if op == "invite" && active {
            let collision = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM workspace_subjects WHERE id=?1)
                 OR EXISTS(SELECT 1 FROM directory_members WHERE identity=?2)",
                    params![member, identity],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(store)?;
            if collision {
                return Err(INVALID.into());
            }
        } else {
            let member_active=tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_subjects WHERE id=? AND disabled=0 AND role='member')",
                [member],|r|r.get::<_,bool>(0)
            ).map_err(store)?;
            if op != "sync" || existing.is_none_or(|prev| version <= prev) || !member_active {
                return Err(INVALID.into());
            }
        }
        if let Some(grp) = group
            && !tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM workspace_groups WHERE name=?)",
                    [grp],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(store)?
        {
            return Err("Create the mapped workspace group first".into());
        }
        let rules = tx
            .prepare(
                "SELECT principal,kind,target,effect FROM workspace_rules
                WHERE principal IN (?,?) ORDER BY principal,kind,target",
            )
            .map_err(store)?
            .query_map(
                params![
                    format!("member:{member}"),
                    group.map(|g| format!("group:{g}"))
                ],
                |r| {
                    Ok(json!({
                        "principal":r.get::<_,String>(0)?,
                        "kind":r.get::<_,String>(1)?,
                        "target":r.get::<_,String>(2)?,
                        "effect":r.get::<_,String>(3)?
                    }))
                },
            )
            .map_err(store)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(store)?;
        let revision = sha256_hex(
            json!([
                op,
                member,
                profile_id,
                settings,
                identity,
                version,
                existing,
                d.fingerprint,
                group,
                rules
            ])
            .to_string()
            .as_bytes(),
        );
        let mut result = json!({
            "member":member, "role":"member", "active":active, "preview":true,
            "groups":group.into_iter().collect::<Vec<_>>(), "rules":rules,
            "profile":profile,"scope":serde_json::from_str::<Value>(&settings).map_err(|_|INVALID)?,
            "revision":revision
        });
        if v["confirm"].is_null() {
            return Ok(result);
        }
        if v["confirm"] != revision {
            return Err("Directory preview changed".into());
        }
        let reason = if op == "invite" {
            tx.execute(
                "INSERT INTO workspace_subjects(id,role) VALUES(?,'member')",
                [member],
            )
            .map_err(store)?;
            tx.execute("INSERT INTO directory_members(subject,identity,profile,authority,seq) VALUES(?,?,?,?,?)",params![member,identity,profile_id,d.fingerprint,version]).map_err(store)?;
            "invite"
        } else {
            apply_group(&tx, member, group)?;
            tx.execute("UPDATE directory_members SET seq=?,authority=?,managed_group=?,valid_until=CASE WHEN ? THEN valid_until ELSE 0 END WHERE subject=?",params![version,d.fingerprint,group,active,member]).map_err(store)?;
            if !active {
                tx.execute(
                    "UPDATE workspace_subjects SET disabled=1 WHERE id=?",
                    [member],
                )
                .map_err(store)?;
                tx.execute("DELETE FROM workspace_invites WHERE subject=?", [member])
                    .map_err(store)?;
                tx.execute(
                    "UPDATE workspace_devices SET revoked=1 WHERE subject=?",
                    [member],
                )
                .map_err(store)?;
                "scim-disable"
            } else {
                "scim-reconcile"
            }
        };
        crate::audit::change(&tx, None, "directory", reason)?;
        tx.commit().map_err(store)?;
        result["preview"] = json!(false);
        Ok(result)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Groups {
    #[serde(default)]
    groups: Vec<String>,
}
impl AdditionalClaims for Groups {}
type SignedIdentity =
    IdToken<Groups, CoreGenderClaim, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm>;

fn bound_user(
    e: &LinkEngine,
    d: &Directory,
    sub: &str,
    groups: &[String],
    expires: i64,
) -> Result<String> {
    let mut db = e.db.lock();
    let tx = db.transaction().map_err(store)?;
    let (member,profile,pin):(String,String,Option<String>)=tx.query_row(
      "SELECT m.subject,m.profile,m.managed_group FROM directory_members m JOIN workspace_subjects s ON s.id=m.subject
       JOIN profiles p ON p.id=m.profile WHERE m.identity=? AND m.authority=? AND s.role='member' AND s.disabled=0",
      params![d.identity(sub),d.fingerprint],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|INVALID)?;
    let mapped = d
        .mapped(groups.iter().map(String::as_str))
        .filter(|name| pin.as_deref().is_none_or(|v| v == *name));
    apply_group(&tx, &member, mapped)?;
    tx.execute(
        "UPDATE directory_members SET valid_until=? WHERE subject=?",
        params![if mapped.is_some() { expires } else { 0 }, member],
    )
    .map_err(store)?;
    if mapped.is_none() {
        crate::audit::change(&tx, None, "directory", "oidc-groups-refused")?;
        tx.commit().map_err(store)?;
        return Err(INVALID.into());
    }
    // A short-lived browser identity participates in ordinary device and
    // policy revalidation. There is no corresponding bearer to disclose.
    let random = || hex::encode(rand::random::<[u8; 24]>());
    let credential = format!("sso_{}", random());
    tx.execute("DELETE FROM workspace_devices WHERE subject=? AND substr(credential,1,4)='sso_' AND (revoked=1 OR expires<=unixepoch())",[&member]).map_err(store)?;
    tx.execute("INSERT INTO workspace_devices(id,subject,name,profile,credential,digest,expires) VALUES(?,?,'single-sign-on',?,?,?,?)",
      params![format!("dev_{}",random()),member,profile,credential,sha256_hex(random().as_bytes()),expires]).map_err(store)?;
    let actor = crate::workspace::actor(&tx, &credential)?;
    crate::audit::change(&tx, Some(&actor), "directory", "oidc-login")?;
    tx.commit().map_err(store)?;
    Ok(actor.policy.binding)
}

pub(crate) async fn browser(e: &LinkEngine, req: Request) -> Response {
    if req.method() != "GET" {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(d) = &e.gateway.directory else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if req.uri().path() == "/sso/account" {
        let Ok((viewer, _)) = e.browser_user(req.headers()) else {
            return FORBIDDEN.into_response();
        };
        let Some(a) = viewer.actor else {
            return FORBIDDEN.into_response();
        };
        return crate::web::page(format!(
            "<h1>Signed in as {}</h1><p>Profile {}</p><p>Team {}</p><p>Return to your request. To refresh membership, <a href=\"/sso/start\">sign in again</a>.</p>",
            crate::web::escape(&a.subject),
            crate::web::escape(&a.profile),
            crate::web::escape(&a.groups.join(", "))
        ));
    }
    let Some(_slot) = d.slots.try_acquire().ok() else {
        return OFFLINE.into_response();
    };
    let callback = req.uri().path() == "/sso/callback";
    let query = req.uri().query().unwrap_or_default().to_owned();
    let cookie = req
        .headers()
        .get("cookie")
        .and_then(|h| h.to_str().ok())
        .and_then(|c| {
            c.split(';')
                .find_map(|p| p.trim().strip_prefix("__Host-link_directory="))
        })
        .unwrap_or_default()
        .to_string();
    drop(req);
    let mut response = match login(e, d, callback, &query, &cookie).await {
        Ok(r) => r,
        Err(status) => status.into_response(),
    };
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert("referrer-policy", "no-referrer".parse().unwrap());
    response
}

async fn login(
    e: &LinkEngine,
    d: &Directory,
    callback: bool,
    query: &str,
    cookie: &str,
) -> std::result::Result<Response, StatusCode> {
    let config = &d.config;
    let returning = if callback {
        let mut fields = BTreeMap::new();
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            if fields.insert(k.into_owned(), v.into_owned()).is_some() {
                return Err(FORBIDDEN);
            }
        }
        if fields.contains_key("error") || fields.get("iss").is_some_and(|v| v != &config.issuer) {
            return Err(FORBIDDEN);
        }
        let state = fields.get("state").ok_or(FORBIDDEN)?;
        let path = format!("/directory/{state}");
        let (_, saved) = e.pending_page(&path).ok_or(FORBIDDEN)?;
        if cookie.is_empty()
            || saved["browser"] != sha256_hex(cookie.as_bytes())
            || saved["authority"] != d.fingerprint
            || !e.claim_page(&path)
        {
            return Err(FORBIDDEN);
        }
        Some((saved, fields.remove("code").ok_or(FORBIDDEN)?))
    } else {
        None
    };

    // A new validated key set for each sign-in also covers rotation between
    // authorization and callback. Neither discovery nor token requests redirect.
    let meta = CoreProviderMetadata::discover_async(
        IssuerUrl::new(config.issuer.clone()).map_err(|_| OFFLINE)?,
        &d.client,
    )
    .await
    .map_err(|_| OFFLINE)?;
    let redirect = RedirectUrl::new(format!(
        "{}/sso/callback",
        e.external_base().map_err(|_| OFFLINE)?
    ))
    .map_err(|_| OFFLINE)?;
    if meta.authorization_endpoint().url().scheme() != "https" {
        return Err(OFFLINE);
    }
    let client = CoreClient::from_provider_metadata(
        meta,
        ClientId::new(config.client_id.clone()),
        Some(ClientSecret::new(config.secret.clone())),
    )
    .set_redirect_uri(redirect);
    let Some((saved, code)) = returning else {
        let (challenge, proof) = PkceCodeChallenge::new_random_sha256();
        let nonce = Nonce::new_random();
        let browser = hex::encode(rand::random::<[u8; 32]>());
        let state=e.handle("directory",json!({"authority":d.fingerprint,"proof":proof.secret(),"oidcNonce":nonce.secret(),"browser":sha256_hex(browser.as_bytes())}),300_000).map_err(|_|OFFLINE)?;
        let (to, _, _) = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                || CsrfToken::new(state),
                || nonce,
            )
            .add_scope(Scope::new("groups".into()))
            .set_pkce_challenge(challenge)
            .url();
        let mut r = Redirect::to(to.as_str()).into_response();
        r.headers_mut().insert("set-cookie",format!("__Host-link_directory={browser}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=300").parse().map_err(|_|OFFLINE)?);
        return Ok(r);
    };
    let reply = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|_| OFFLINE)?
        .set_pkce_verifier(PkceCodeVerifier::new(
            saved["proof"].as_str().ok_or(FORBIDDEN)?.to_owned(),
        ))
        .request_async(&d.client)
        .await
        .map_err(|_| FORBIDDEN)?;
    let token: SignedIdentity = reply
        .id_token()
        .ok_or(FORBIDDEN)?
        .to_string()
        .parse()
        .map_err(|_| FORBIDDEN)?;
    let verifier = client
        .id_token_verifier()
        .set_allowed_algs([CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256]);
    let claims = token
        .claims(
            &verifier,
            &Nonce::new(saved["oidcNonce"].as_str().ok_or(FORBIDDEN)?.to_owned()),
        )
        .map_err(|_| FORBIDDEN)?;
    let issued = claims.issue_time().timestamp();
    let expires = claims
        .expiration()
        .timestamp()
        .min(now() + config.max_age_seconds);
    if claims.audiences().len() != 1
        || claims
            .authorized_party()
            .is_some_and(|a| a.as_str() != config.client_id)
        || issued > now() + 30
        || issued < now() - 300
        || expires <= now()
    {
        return Err(FORBIDDEN);
    }
    let bind = bound_user(
        e,
        d,
        claims.subject().as_str(),
        &claims.additional_claims().groups,
        expires,
    )
    .map_err(|_| FORBIDDEN)?;
    Ok(crate::browser::session(
        e,
        &bind,
        expires - now(),
        Some("/sso/account"),
    ))
}
