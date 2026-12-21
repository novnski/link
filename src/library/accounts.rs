//! A service identity is provisioned separately from team tool grants.
//! Employee credentials use fresh, private vault entries. The original
//! provider is used only for its public OAuth client configuration.
use super::*;
use crate::gateway::{Grant, PrivateConnection};

pub(crate) fn init(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS employee_logins(
            address TEXT NOT NULL REFERENCES service_delivery(address) ON DELETE CASCADE,
            subject TEXT NOT NULL REFERENCES workspace_subjects(id),
            slot TEXT UNIQUE NOT NULL REFERENCES gateway_connections(address) ON DELETE CASCADE,
            PRIMARY KEY(address,subject));
        CREATE TRIGGER IF NOT EXISTS employee_login_forget AFTER DELETE ON employee_logins
            BEGIN DELETE FROM gateway_connections WHERE address=old.slot; END;
        CREATE TRIGGER IF NOT EXISTS employee_login_disable AFTER UPDATE OF disabled ON workspace_subjects
            WHEN new.disabled=1 BEGIN DELETE FROM employee_logins WHERE subject=new.id; END;
        ")
}
fn storage(_: rusqlite::Error) -> String {
    "Provider identity unavailable".into()
}
impl LinkEngine {
    pub(crate) fn delivery(&self, c: &Connection) -> Result<Option<(String, Option<String>)>> {
        self.db
            .lock()
            .query_row(
                "SELECT mode,label FROM service_delivery WHERE address=?",
                [&c.address],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(storage)
    }
    pub(crate) fn individual(&self, c: &Connection) -> Result<bool> {
        if self.actor.is_none() || c.address.starts_with("member:") {
            return Ok(false);
        }
        Ok(self
            .delivery(c)?
            .is_some_and(|(mode, _)| mode == "individual"))
    }
    pub(crate) fn public_address(&self, c: &Connection) -> Result<String> {
        if !c.address.starts_with("member:") {
            return Ok(c.address.clone());
        }
        self.db
            .lock()
            .query_row(
                "SELECT address FROM employee_logins WHERE slot=?",
                [&c.address],
                |r| r.get(0),
            )
            .map_err(storage)
    }
    pub(crate) fn employee_state(&self, address: &str) -> Result<Connection> {
        let raw:String=self.db.lock().query_row("SELECT g.public FROM employee_logins e JOIN gateway_connections g ON g.address=e.slot WHERE e.slot=?",[address],|r|r.get(0)).map_err(storage)?;
        serde_json::from_str(&raw).map_err(|_| "Provider identity unavailable".into())
    }
    pub(crate) fn employee_connection(
        &self,
        c: &Connection,
        create: bool,
    ) -> Result<Option<Connection>> {
        if !self.individual(c)? {
            return Ok(None);
        }
        let actor = self.actor.as_ref().ok_or("Forbidden")?;
        self.revalidate()?;
        if !self.can_refresh(c) {
            return Err("Provider access required".into());
        }
        let slot: Option<String> = self
            .db
            .lock()
            .query_row(
                "SELECT slot FROM employee_logins WHERE address=? AND subject=?",
                params![c.address, actor.subject],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(address) = slot {
            return self.employee_state(&address).map(Some);
        }
        if !create {
            return Err("oauth_reauth_required".into());
        }
        let source = self.secret_for(c)?;
        if c.method.as_deref() != Some("oauth")
            || c.template != "managed"
            || self.config.public_origin.is_none()
        {
            return Err("Shared HTTPS OAuth setup required".into());
        }
        let mut grant: Grant = serde_json::from_value(source.config["oauth"].clone())
            .map_err(|_| "Missing OAuth configuration")?;
        if grant.refresh.is_some()
            || !crate::gateway::auth::remote::matches(&grant, &self.config)
            || grant.resource.as_deref() != source.config["endpoint"].as_str()
        {
            return Err("Configure the public callback for this provider first.".into());
        }
        // Keep the provider's OAuth client registration (including its
        // authentication method), never arbitrary configuration extras.
        grant.options.retain(|key, _| {
            matches!(
                key.as_str(),
                "tokenEndpointAuthMethod"
                    | "requireIssuer"
                    | "tokenRequestFormat"
                    | "tokenResponsePath"
                    | "scopeSeparator"
                    | "revocationEndpoint"
                    | "clientSecret"
            )
        });
        if !matches!(
            grant.setting("tokenEndpointAuthMethod"),
            Some("client_secret_basic" | "client_secret_post")
        ) {
            grant.options.remove("clientSecret");
        }
        // In particular no values, bearer, refresh token, helper, headers or
        // previous consent receipt can cross from an operator to a member.
        let private = PrivateConnection {
            config: json!({"endpoint":source.config["endpoint"],"transport":c.transport,
                "oauth":grant,"accountOwner":actor.subject,"authenticationTemplate":[{"slug":"managed","kind":"oauth2"}]}),
            values: Default::default(),
            grant: None,
            helper: None,
        };
        let mut entry = c.clone();
        entry.address = format!("member:{}", hex::encode(rand::random::<[u8; 16]>()));
        entry.receipt = json!({});
        entry.generation = 0;
        entry.reauth = true;
        entry.expires_at = None;
        entry.renewable = false;
        let sealed = self
            .vault
            .encrypt(
                &entry.address,
                &serde_json::to_vec(&private).map_err(|_| "Provider identity unavailable")?,
            )
            .map_err(|_| "Provider identity unavailable")?;
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(storage)?;
        let live = crate::workspace::actor(&tx, &actor.credential_id)?;
        if live.policy.binding!=actor.policy.binding ||
           !tx.query_row("SELECT EXISTS(SELECT 1 FROM service_delivery WHERE address=? AND mode='individual')",[&c.address],|r|r.get::<_,bool>(0)).map_err(storage)?{
            return Err("Sign-in permissions changed.".into())
        }
        if tx
            .execute(
                "INSERT INTO gateway_connections(address,app_id,public,sealed)
            SELECT ?,app_id,?,? FROM gateway_connections WHERE address=? AND generation=?",
                params![
                    entry.address,
                    json!(entry).to_string(),
                    sealed,
                    c.address,
                    c.generation
                ],
            )
            .map_err(storage)?
            != 1
        {
            return Err("Connection changed".into());
        }
        tx.execute(
            "INSERT INTO employee_logins(address,subject,slot) VALUES(?,?,?)",
            params![c.address, actor.subject, entry.address],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(Some(entry))
    }
}
/// Remove a lost employee binding in the same transaction as the rule change.
/// Disconnecting one device alone does not revoke another device's sign-in.
pub(crate) fn forget_ungranted(db: &rusqlite::Connection, subject: Option<&str>) -> Result<()> {
    let mut q = db
        .prepare("SELECT address,subject FROM employee_logins WHERE ?1 IS NULL OR subject=?1 ORDER BY subject")
        .map_err(storage)?;
    let items = q
        .query_map([subject], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    let mut previous = String::new();
    let mut grants = crate::policy::Policy::default();
    for (address, member) in items {
        if previous != member {
            grants = crate::policy::Policy::member(db, &member)?;
            previous.clone_from(&member);
        }
        if !grants.allows("account", &format!("saved/{address}")) {
            db.execute(
                "DELETE FROM employee_logins WHERE address=? AND subject=?",
                params![address, member],
            )
            .map_err(storage)?;
        }
    }
    Ok(())
}
