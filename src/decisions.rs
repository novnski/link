//! Direct requests can be resumed from a sealed checkpoint. A JavaScript
//! stack lives only in its worker, so store a marker for interrupted runs.
use super::*;
use rusqlite::params;

impl LinkEngine {
    pub(super) fn restore_decisions(&self) -> Result<(), String> {
        let db = self.db.lock();
        db.execute_batch("CREATE TABLE IF NOT EXISTS pending_decisions(
          id TEXT PRIMARY KEY, expires INTEGER NOT NULL, payload BLOB, claimed INTEGER NOT NULL DEFAULT 0);
          CREATE INDEX IF NOT EXISTS pending_expiry ON pending_decisions(expires);").map_err(|e|e.to_string())?;
        db.execute(
            "DELETE FROM pending_decisions WHERE expires<=?",
            [Utc::now().timestamp_millis()],
        )
        .map_err(|e| e.to_string())?;
        let mut query = db
            .prepare("SELECT id,payload,claimed FROM pending_decisions")
            .map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<Vec<u8>>>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, sealed, claimed) = row.map_err(|e| e.to_string())?;
            if claimed || sealed.is_none() {
                self.finished_requests
                    .lock()
                    .unwrap()
                    .insert(id, if claimed { "answered" } else { "ended" }.into());
            } else if let Some(sealed) = sealed {
                let raw = self
                    .vault
                    .decrypt(&format!("pending:{id}"), &sealed)
                    .map_err(|_| "Cannot decrypt pending decision")?;
                let mut req: PendingRequest =
                    serde_json::from_slice(&raw).map_err(|_| "Invalid pending decision")?;
                // Older checkpoints may have used the narrower preview filter.
                req.summary.input = preview(req.summary.input);
                if req.summary.request_id != id {
                    return Err("Invalid pending identity".into());
                }
                self.pending.lock().unwrap().insert(id, req);
            }
        }
        Ok(())
    }

    pub(super) fn remember(&self, id: String, req: PendingRequest) -> Result<(), String> {
        let sealed = if matches!(req.kind, PendingKind::DirectCall { .. }) {
            let raw = serde_json::to_vec(&req).map_err(|e| e.to_string())?;
            Some(
                self.vault
                    .encrypt(&format!("pending:{id}"), &raw)
                    .map_err(|_| "Cannot seal pending decision")?,
            )
        } else {
            None
        };
        let mut c = self.db.lock();
        let tx = c.transaction().map_err(|_| "Pending store unavailable")?;
        self.waiting(&tx, &id, &req.summary.target)?;
        tx.execute(
            "INSERT INTO pending_decisions(id,expires,payload) VALUES(?,?,?)",
            params![id, req.summary.expires_at, sealed],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|_| "Pending store unavailable")?;
        drop(c);
        self.pending.lock().unwrap().insert(id, req);
        Ok(())
    }

    pub(super) fn claim_decision(&self, id: &str) -> Result<bool, String> {
        self.db.lock().execute("UPDATE pending_decisions SET claimed=1,payload=NULL WHERE id=? AND claimed=0 AND expires>?",params![id,Utc::now().timestamp_millis()]).map(|n|n==1).map_err(|e|e.to_string())
    }
}
