// Experimental single-writer rehearsal. No user-selected instance names.
// Only the Durable Object owns an authoritative checkpoint. A container disk
// is a disposable, generation-bound cache, never a recovery source.
import { DurableObject } from "cloudflare:workers";

interface Env {
  GATEWAY: DurableObjectNamespace<Gateway>;
  MODE: "local" | "isolated-staging";
  LAB_KEY: string;
  PROFILE_ID: string;
  INTERNAL: string;
  VAULT: string;
  OWNER: string;
  SEAL: string;
  LOCAL_BLUE?: string;
  LOCAL_GREEN?: string;
}
type Color = "blue" | "green";
type Job = {
  op: string;
  number?: number;
  confirm?: number;
  path?: string;
  body?: unknown;
  device?: string;
  origin: string;
};
type Output = {
  status: number;
  value: unknown;
  headers?: Record<string, string>;
};
type Meta = {
  seq: number;
  phase: "ready" | "uncertain" | "empty";
  color: Color;
  parts: number;
  written: number;
  bytes: number;
};
const encoder = new TextEncoder();
const MAX = 3 * 1024 * 1024;
const PART = 64 * 1024;
const fail = (code: string, status = 503): Output => ({
  status,
  value: { code },
});

async function limited(
  stream: ReadableStream<Uint8Array> | null,
  limit: number,
) {
  const reader = stream?.getReader();
  if (!reader) return "";
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let data = "",
    size = 0;
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return data + decoder.decode();
    size += value.byteLength;
    if (size > limit) {
      await reader.cancel();
      throw new Error("bound");
    }
    data += decoder.decode(value, { stream: true });
  }
}

function allowed(request: Request, secret: string) {
  const value = request.headers.get("x-link-lab") ?? "";
  if (!secret || secret.length !== 64 || !/^[a-f0-9]{64}$/.test(value))
    return false;
  return crypto.subtle.timingSafeEqual(
    encoder.encode(secret),
    encoder.encode(value),
  );
}

export default {
  async fetch(request: Request, env: Env) {
    const url = new URL(request.url);
    if (
      !allowed(request, env.LAB_KEY) ||
      (env.MODE !== "local" && url.protocol !== "https:")
    )
      return new Response(null, { status: 404 });
    const origin = env.MODE === "local" ? "https://stage.invalid" : url.origin;
    let item: Job;
    try {
      if (url.pathname === "/_lab" && request.method === "POST") {
        const p = JSON.parse(await limited(request.body, 4096));
        item = { origin, op: p.op, number: p.number, confirm: p.confirm };
        if (
          !/^(status|initialize|sleep|actual|wait|approve|rotate|read-grant|start-consent|finish-consent|revoke|reconcile|overlap|roll|kill-write|interrupt-commit|absent|incomplete|unavailable|stale)$/.test(
            item.op,
          )
        )
          return new Response(null, { status: 404 });
      } else if (
        (request.method === "GET" &&
          ["/health", "/v1/me"].includes(url.pathname)) ||
        (request.method === "POST" && url.pathname === "/mcp/worker")
      ) {
        const body =
          request.method === "POST"
            ? JSON.parse(await limited(request.body, 32768))
            : undefined;
        if (
          body &&
          (!["tools/list", "tools/call", "initialize", "ping"].includes(
            body.method,
          ) ||
            (body.method === "tools/call" &&
              (body.params?.name !== "call" ||
                !["tools.records.read", "tools.records.append"].includes(
                  body.params?.arguments?.calls?.path,
                ) ||
                body.params?.task)))
        ) {
          return new Response(null, { status: 405 });
        }
        item = {
          op: "route",
          origin,
          path: url.pathname,
          body,
          device:
            request.headers.get("authorization")?.replace(/^Bearer /, "") ?? "",
        };
      } else return new Response(null, { status: 404 });
      const out: Output = JSON.parse(
        await env.GATEWAY.getByName("installation-" + env.PROFILE_ID).operate(
          JSON.stringify(item),
        ),
      );
      return Response.json(out.value, {
        status: out.status,
        headers: { "cache-control": "no-store", ...out.headers },
      });
    } catch {
      return Response.json(
        { code: "stage-unavailable" },
        { status: 503, headers: { "cache-control": "no-store" } },
      );
    }
  },
} satisfies ExportedHandler<Env>;

export class Gateway extends DurableObject<Env> {
  private busy = false;
  private readonly db: SqlStorage;
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.db = ctx.storage.sql;
    this.db.exec(
      "CREATE TABLE IF NOT EXISTS head(id INTEGER PRIMARY KEY CHECK(id=1),seq INTEGER,phase TEXT,color TEXT,parts INTEGER,written INTEGER,bytes INTEGER)",
    );
    this.db.exec(
      "CREATE TABLE IF NOT EXISTS chunks(part INTEGER PRIMARY KEY, seq INTEGER NOT NULL, data BLOB NOT NULL)",
    );
    this.db.exec("INSERT OR IGNORE INTO head VALUES(1,0,'empty','blue',0,0,0)");
  }
  private head(): Meta {
    return this.db
      .exec<Meta>(
        "SELECT seq,phase,color,parts,written,bytes FROM head WHERE id=1",
      )
      .one();
  }
  private async key() {
    if (!/^[a-f0-9]{64}$/.test(this.env.SEAL))
      throw new Error("Missing seal key");
    const raw = Uint8Array.from(this.env.SEAL.match(/../g)!, (s) =>
      parseInt(s, 16),
    );
    return crypto.subtle.importKey("raw", raw, "AES-GCM", false, [
      "encrypt",
      "decrypt",
    ]);
  }
  private aad(sequence: number) {
    return encoder.encode(
      ["link-stage-v1", this.env.PROFILE_ID, sequence].join("/"),
    );
  }
  private async seal(raw: string, seq: number) {
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const cipher = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv, additionalData: this.aad(seq) },
      await this.key(),
      encoder.encode(raw),
    );
    const out = new Uint8Array(12 + cipher.byteLength);
    out.set(iv);
    out.set(new Uint8Array(cipher), 12);
    return out;
  }
  private async restore(head: Meta, fault: string) {
    if (fault === "unavailable") throw new Error("storage-unavailable");
    if (
      !head.parts ||
      head.bytes < 29 ||
      head.bytes > MAX ||
      head.parts !== Math.ceil(head.bytes / PART)
    )
      throw new Error("invalid-inventory");
    const chunks = this.db
      .exec<{
        part: number;
        seq: number;
        data: ArrayBuffer;
      }>("SELECT part,seq,data FROM chunks ORDER BY part")
      .toArray();
    if (fault === "absent") chunks.length = 0;
    if (fault === "incomplete") chunks.pop();
    if (chunks.length !== head.parts) throw new Error("incomplete");
    const record = new Uint8Array(head.bytes);
    let offset = 0;
    for (const chunk of chunks) {
      if (chunk.seq !== head.seq || chunk.part * PART !== offset)
        throw new Error("wrong-sequence");
      record.set(new Uint8Array(chunk.data), offset);
      offset += chunk.data.byteLength;
    }
    if (offset !== head.bytes) throw new Error("wrong-length");
    const data = await crypto.subtle.decrypt(
      {
        name: "AES-GCM",
        iv: record.slice(0, 12),
        additionalData: this.aad(head.seq + (fault === "stale" ? 1 : 0)),
      },
      await this.key(),
      record.slice(12),
    );
    return new TextDecoder().decode(data);
  }
  private save(current: Meta, data: Uint8Array) {
    const seq = current.seq + 1;
    const parts = Math.ceil(data.length / PART);
    if (data.length > MAX || data.length < 29)
      throw new Error("checkpoint-size");
    this.ctx.storage.transactionSync(() => {
      const row = this.head();
      if (
        row.phase !== "uncertain" ||
        row.seq !== current.seq ||
        row.color !== current.color
      )
        throw new Error("fenced");
      this.db.exec("DELETE FROM chunks");
      for (let i = 0; i < parts; i++)
        this.db.exec(
          "INSERT INTO chunks VALUES (?,?,?)",
          i,
          seq,
          data.slice(i * PART, (i + 1) * PART).buffer,
        );
      this.db.exec(
        "UPDATE head SET seq=?,phase='ready',parts=?,written=written+?,bytes=? WHERE id=1",
        seq,
        parts,
        parts,
        data.length,
      );
    });
  }
  private local(color: Color) {
    const endpoint =
      color === "blue" ? this.env.LOCAL_BLUE : this.env.LOCAL_GREEN;
    if (
      this.env.MODE !== "local" ||
      !endpoint ||
      !/^http:\/\/127\.0\.0\.1:[0-9]{4,5}$/.test(endpoint)
    )
      throw new Error("invalid-local");
    return endpoint;
  }
  private async stop(color: Color) {
    if (this.env.MODE === "local") {
      const response = await fetch(this.local(color) + "/exchange", {
        method: "POST",
        headers: { "x-internal": this.env.INTERNAL },
        body: JSON.stringify({ op: "sleep" }),
      });
      if (!response.ok) throw new Error("local-stop");
      await response.arrayBuffer();
    } else {
      const c = this.ctx.container;
      if (!c) throw new Error("no-application");
      if (c.running) await c.destroy();
    }
  }
  private async reach(color: Color) {
    if (this.env.MODE === "local") {
      const base = this.local(color);
      for (let i = 0; i < 60; i++) {
        try {
          const ready = await fetch(base + "/ready", {
            signal: AbortSignal.timeout(2000),
          });
          if (
            ready.ok &&
            (await ready.json<{ color: string }>()).color === color
          )
            return (req: RequestInit) => fetch(base + "/exchange", req);
          await ready.body?.cancel();
        } catch {
          // On emulated processors Python can take a few seconds to load.
        }
        await new Promise((resolve) => setTimeout(resolve, 250));
      }
      throw new Error("local-start");
    }
    const c = this.ctx.container;
    if (!c || !c.images[color]) throw new Error("missing-image");
    if (c.running) {
      const existing = await c.inspect();
      if (existing && existing.labels.color !== color) await c.destroy();
    }
    if (!c.running)
      c.start({
        image: c.images[color],
        instance: "lite",
        enableInternet: false,
        labels: { color },
        env: {
          LINK_LAB_ID: this.env.PROFILE_ID,
          LINK_LAB_INTERNAL: this.env.INTERNAL,
          LINK_LAB_VAULT: this.env.VAULT,
          LINK_LAB_OWNER: this.env.OWNER,
        },
      });
    await c.setInactivityTimeout(45000);
    const port = c.getTcpPort(8080);
    for (let i = 0; i < 100; i++) {
      try {
        const ready = await port.fetch("http://container/ready", {
          signal: AbortSignal.timeout(3000),
        });
        if (
          ready.ok &&
          (await ready.json<{ color: string }>()).color === color
        ) {
          return (req: RequestInit) =>
            port.fetch("http://container/exchange", req);
        }
        await ready.body?.cancel();
      } catch {
        /* Only the read-only readiness probe may be retried. */
      }
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
    throw new Error("cold-start");
  }
  async operate(encoded: string): Promise<string> {
    if (this.busy) return JSON.stringify(fail("writer-busy", 409));
    this.busy = true;
    try {
      return JSON.stringify(await this.exclusive(JSON.parse(encoded)));
    } finally {
      this.busy = false;
    }
  }
  private async exclusive(item: Job): Promise<Output> {
    const state = this.head();
    if (item.op === "status")
      return {
        status: 200,
        value: {
          phase: state.phase,
          sequence: state.seq,
          chunkWrites: state.written,
          bytes: state.bytes,
          color: state.color,
        },
      };
    if (item.op === "sleep" || item.op === "roll") {
      await this.stop(state.color);
      if (item.op === "roll" && state.phase === "ready")
        this.db.exec("UPDATE head SET color='green' WHERE id=1");
      return { status: 200, value: { stopped: true } };
    }
    if (item.op === "initialize" && state.phase !== "empty")
      return fail("already-enrolled", 409);
    if (state.phase === "empty" && item.op !== "initialize")
      return fail("missing-initial-enrollment");
    if (
      item.op === "reconcile" &&
      (state.phase !== "uncertain" || !state.seq || item.confirm !== state.seq)
    )
      return fail("confirmation-mismatch", 409);
    if (state.phase === "uncertain" && item.op !== "reconcile")
      return fail("reconciliation-required");
    let checkpoint = "";
    if (state.seq) {
      try {
        checkpoint = await this.restore(state, item.op);
      } catch {
        return fail("checkpoint-unavailable");
      }
    }
    if (item.op === "reconcile") await this.stop(state.color);
    let send;
    try {
      send = await this.reach(state.color);
    } catch {
      return fail("container-not-ready");
    }
    // Persist the intent before allowing the only writer to start an operation.
    // If an isolate or container disappears, the next caller sees uncertainty.
    this.db.exec("UPDATE head SET phase='uncertain' WHERE id=1");
    await this.ctx.storage.sync();
    try {
      const response = await send({
        method: "POST",
        headers: {
          "x-internal": this.env.INTERNAL,
          "content-type": "application/json",
        },
        body: JSON.stringify({
          ...item,
          color: state.color,
          sequence: state.seq,
          checkpoint,
        }),
        signal: AbortSignal.timeout(30000),
      });
      const body = JSON.parse(await limited(response.body, MAX + 512 * 1024));
      if (!response.ok) {
        if (
          typeof body.code === "string" &&
          /^controller-[a-zA-Z-]{1,32}$/.test(body.code)
        )
          return fail(body.code);
        return fail("controller-unavailable");
      }
      if (item.op === "kill-write" && body.killed) {
        await this.stop(state.color);
        return fail("unconfirmed-write");
      }
      if (
        body.color !== state.color ||
        body.sequence !== state.seq + 1 ||
        typeof body.checkpoint !== "string" ||
        !Number.isInteger(body.status)
      )
        throw new Error("fenced");
      const then = Date.now();
      const sealed = await this.seal(body.checkpoint, body.sequence);
      if (item.op === "interrupt-commit") {
        await this.stop(state.color);
        return fail("interrupted-checkpoint");
      }
      this.save(state, sealed);
      await this.ctx.storage.sync();
      return {
        status: body.status,
        value: body.value,
        headers: {
          "X-Link-Sequence": String(body.sequence),
          "X-Link-Cold": body.cold ? "yes" : "no",
          "X-Link-Checkpoint-Ms": String(Date.now() - then),
          "X-Link-Memory-KiB": String(body.rss),
        },
      };
    } catch {
      return fail("unconfirmed-transition");
    }
  }
}
