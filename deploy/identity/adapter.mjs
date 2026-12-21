// Single-process, transactionally consumed OAuth codes and refresh tokens.
// Keep the wrapping key outside the SQLite file and never restore stale grants.
import { DatabaseSync } from "node:sqlite";
import {
  createCipheriv,
  createDecipheriv,
  createHmac,
  randomBytes,
} from "node:crypto";
import { join } from "node:path";

const now = () => Math.floor(Date.now() / 1000);

export function database(directory, key) {
  const db = new DatabaseSync(join(directory, "authorizations.db"));
  db.exec(
    "PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
  );
  db.exec(
    "CREATE TABLE IF NOT EXISTS tokens(model TEXT,id TEXT,grant_key TEXT,uid TEXT,usercode TEXT,expires INTEGER,consumed INTEGER,body BLOB NOT NULL,PRIMARY KEY(model,id)); CREATE INDEX IF NOT EXISTS by_grant ON tokens(grant_key); CREATE INDEX IF NOT EXISTS by_expiry ON tokens(expires); CREATE TABLE IF NOT EXISTS pins(id TEXT PRIMARY KEY, expires INTEGER NOT NULL)",
  );
  const mac = (value) =>
    value
      ? createHmac("sha256", key)
          .update("identifier:" + value)
          .digest("hex")
      : null;
  function encode(model, id, obj) {
    const iv = randomBytes(12);
    const c = createCipheriv("aes-256-gcm", key, iv);
    c.setAAD(Buffer.from(model + ":" + id));
    const body = Buffer.concat([c.update(JSON.stringify(obj)), c.final()]);
    return Buffer.concat([iv, c.getAuthTag(), body]);
  }
  function decode(model, row) {
    if (!row) return;
    const data = Buffer.from(row.body);
    const d = createDecipheriv("aes-256-gcm", key, data.subarray(0, 12));
    d.setAAD(Buffer.from(model + ":" + row.id));
    d.setAuthTag(data.subarray(12, 28));
    const obj = JSON.parse(
      Buffer.concat([d.update(data.subarray(28)), d.final()]),
    );
    if (row.consumed) obj.consumed = row.consumed;
    return obj;
  }
  const grantable = new Set([
    "AccessToken",
    "RefreshToken",
    "AuthorizationCode",
    "DeviceCode",
    "BackchannelAuthenticationRequest",
  ]);
  class Adapter {
    constructor(model) {
      this.model = model;
    }
    async upsert(id, payload, ttl) {
      db.prepare("DELETE FROM tokens WHERE expires<=?").run(now());
      const hash = mac(id);
      db.prepare(
        "INSERT INTO tokens(model,id,grant_key,uid,usercode,expires,consumed,body) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(model,id) DO UPDATE SET grant_key=excluded.grant_key,uid=excluded.uid,usercode=excluded.usercode,expires=excluded.expires,body=excluded.body",
      ).run(
        this.model,
        hash,
        grantable.has(this.model) ? mac(payload.grantId) : null,
        mac(payload.uid),
        mac(payload.userCode),
        Number.isFinite(ttl) ? now() + ttl : null,
        payload.consumed ?? null,
        encode(this.model, hash, payload),
      );
    }
    get(column, id) {
      if (!id) return;
      return decode(
        this.model,
        db
          .prepare(
            "SELECT id,body,consumed FROM tokens WHERE model=? AND " +
              column +
              "=? AND (expires IS NULL OR expires>?)",
          )
          .get(this.model, mac(id), now()),
      );
    }
    async find(id) {
      return this.get("id", id);
    }
    async findByUid(id) {
      return this.get("uid", id);
    }
    async findByUserCode(id) {
      return this.get("usercode", id);
    }
    async consume(id) {
      const val = db
        .prepare(
          "UPDATE tokens SET consumed=? WHERE model=? AND id=? AND consumed IS NULL AND expires>?",
        )
        .run(now(), this.model, mac(id), now());
      if (val.changes !== 1) throw Error("Already used or expired");
    }
    async destroy(id) {
      db.prepare("DELETE FROM tokens WHERE model=? AND id=?").run(
        this.model,
        mac(id),
      );
    }
    async revokeByGrantId(id) {
      db.prepare("DELETE FROM tokens WHERE grant_key=?").run(mac(id));
    }
  }
  return {
    Adapter,
    login() {
      const pin = randomBytes(32).toString("base64url");
      db.prepare("DELETE FROM pins WHERE expires<=?").run(now());
      db.prepare("INSERT INTO pins VALUES(?,?)").run(mac(pin), now() + 120);
      return pin;
    },
    consume(pin) {
      if (!/^[A-Za-z0-9_-]{43}$/.test(pin)) return false;
      return (
        db
          .prepare("DELETE FROM pins WHERE id=? AND expires>?")
          .run(mac(pin), now()).changes === 1
      );
    },
  };
}
