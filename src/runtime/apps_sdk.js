// Embedded 1:1 Executor `apps` SDK for QuickJS in Link.
// Provides defineApp, defineProvider, secrets, oauth2, router, dynamicRouter,
// accountRouter, query, mutation, schema DSL, approvals, placements, schedules, webhooks, decodeJson.

globalThis.__apps_sdk = (function () {
  class SchemaNode {
    constructor(def) {
      this._isSchema = true;
      this._def = def;
      this._optional = false;
      this._hasDefault = false;
      this._defaultVal = undefined;
      this._exposure = null; // null | "plain" | "raw"
      this._title = def.title;
      this._description = def.description;
    }

    optional() {
      const next = this._clone();
      next._optional = true;
      return next;
    }

    default(value) {
      const next = this._clone();
      next._optional = true;
      next._hasDefault = true;
      next._defaultVal = value;
      return next;
    }

    describe(text) {
      const next = this._clone();
      next._description = text;
      return next;
    }

    _clone() {
      const c = new SchemaNode({ ...this._def });
      c._optional = this._optional;
      c._hasDefault = this._hasDefault;
      c._defaultVal = this._defaultVal;
      c._exposure = this._exposure;
      c._title = this._title;
      c._description = this._description;
      if (this.fields) c.fields = this.fields;
      return c;
    }

    toJsonSchema() {
      const d = this._def;
      let out = {};
      switch (d.kind) {
        case "string":
          out.type = "string";
          if (d.minLength !== undefined) out.minLength = d.minLength;
          if (d.maxLength !== undefined) out.maxLength = d.maxLength;
          if (d.pattern !== undefined) out.pattern = d.pattern;
          if (d.format !== undefined) out.format = d.format;
          if (d.enum !== undefined) out.enum = d.enum;
          break;
        case "number":
          out.type = d.integer ? "integer" : "number";
          if (d.minimum !== undefined) out.minimum = d.minimum;
          if (d.maximum !== undefined) out.maximum = d.maximum;
          break;
        case "boolean":
          out.type = "boolean";
          break;
        case "literal":
          out.const = d.value;
          break;
        case "array":
          out.type = "array";
          out.items = d.item ? toJsonSchema(d.item) : {};
          if (d.minItems !== undefined) out.minItems = d.minItems;
          if (d.maxItems !== undefined) out.maxItems = d.maxItems;
          break;
        case "record":
          out.type = "object";
          out.additionalProperties = d.value ? toJsonSchema(d.value) : true;
          break;
        case "object": {
          out.type = "object";
          const props = {};
          const req = [];
          for (const [k, v] of Object.entries(d.fields || {})) {
            props[k] = toJsonSchema(v);
            if (!(v instanceof SchemaNode && v._optional)) {
              req.push(k);
            }
          }
          out.properties = props;
          if (req.length > 0) out.required = req;
          break;
        }
        case "json":
          out = {};
          break;
        case "jsonSchema":
          out = { ...(d.schema || {}) };
          break;
        default:
          out = {};
      }
      if (this._title) out.title = this._title;
      if (this._description) out.description = this._description;
      if (this._hasDefault) out.default = this._defaultVal;
      return out;
    }
  }

  function toJsonSchema(s) {
    if (!s) return { type: "object", properties: {} };
    if (s instanceof SchemaNode || (s && s._isSchema && typeof s.toJsonSchema === "function")) {
      return s.toJsonSchema();
    }
    if (typeof s === "object" && (s.type || s.properties || s.anyOf || s.oneOf)) {
      return s;
    }
    return {};
  }

  function string(opts = {}) {
    return new SchemaNode({ kind: "string", ...opts });
  }
  function number(opts = {}) {
    return new SchemaNode({ kind: "number", ...opts });
  }
  function boolean(opts = {}) {
    return new SchemaNode({ kind: "boolean", ...opts });
  }
  function literal(value) {
    return new SchemaNode({ kind: "literal", value });
  }
  function array(item, opts = {}) {
    return new SchemaNode({ kind: "array", item, ...opts });
  }
  function record(keyOrVal, maybeVal) {
    const value = maybeVal !== undefined ? maybeVal : keyOrVal;
    return new SchemaNode({ kind: "record", value });
  }
  function object(fields = {}, opts = {}) {
    const node = new SchemaNode({ kind: "object", fields, ...opts });
    node.fields = fields;
    return node;
  }
  function json(opts = {}) {
    return new SchemaNode({ kind: "json", ...opts });
  }
  function jsonSchema(schema) {
    return new SchemaNode({ kind: "jsonSchema", schema });
  }
  function plain(schema) {
    const next = schema._clone ? schema._clone() : new SchemaNode({ kind: "string" });
    next._exposure = "plain";
    return next;
  }
  function raw(schema) {
    const next = schema._clone ? schema._clone() : new SchemaNode({ kind: "string" });
    next._exposure = "raw";
    return next;
  }

  // Credential placements
  function bearer(val) {
    return { _placement: "header", name: "Authorization", value: `Bearer ${val}` };
  }
  function basic(user, pass) {
    return { _placement: "basic", user, pass };
  }
  function base64(val) {
    return { _placement: "base64", value: val };
  }
  function header(name, value) {
    return { _placement: "header", name, value };
  }
  function t(strings, ...vals) {
    return strings.reduce((acc, s, i) => acc + s + (i < vals.length ? String(vals[i]) : ""), "");
  }

  // Providers & auth methods
  const OAuth2AccessToken = object({ access_token: string() });

  function secrets(options) {
    const fieldExposures = {};
    if (options && options.fields && options.fields.fields) {
      for (const [k, v] of Object.entries(options.fields.fields)) {
        if (v && v._exposure) fieldExposures[k] = v._exposure;
      }
    }
    return {
      _kind: "secrets",
      label: options.label || "API Key",
      guide: options.guide,
      fields: toJsonSchema(options.fields),
      exposure: fieldExposures,
    };
  }

  function oauth2(options) {
    return {
      _kind: "oauth2",
      label: options.label || "OAuth 2.0",
      authorizationUrl: options.authorizationUrl,
      tokenUrl: options.tokenUrl,
      scopes: options.scopes || [],
      clientGuide: options.clientGuide,
      fields: toJsonSchema(options.response || OAuth2AccessToken),
    };
  }

  function defineProvider(options) {
    const prov = {
      _kind: "provider",
      name: options.name,
      hosts: options.hosts || [],
      auth: options.auth || {},
      check: options.check,
      health: options.health,
      many() {
        return { _kind: "provider_many", provider: prov };
      },
    };
    return prov;
  }

  // Operations: query (dual overload: operation OR credential query placement) & mutation
  function query(first, second) {
    if (typeof first === "string") {
      return { _placement: "query", name: first, value: second };
    }
    const opts = first || {};
    return {
      _kind: "operation",
      opKind: "query",
      description: opts.description || "",
      input: toJsonSchema(opts.input),
      output: opts.output ? toJsonSchema(opts.output) : null,
      approval: opts.approval || null,
      annotations: opts.annotations || { readOnlyHint: true, destructiveHint: false },
      run: second,
    };
  }

  function mutation(opts, run) {
    const o = opts || {};
    return {
      _kind: "operation",
      opKind: "mutation",
      description: o.description || "",
      input: toJsonSchema(o.input),
      output: o.output ? toJsonSchema(o.output) : null,
      approval: o.approval || null,
      annotations: o.annotations || { readOnlyHint: false, destructiveHint: true },
      run,
    };
  }

  function withApproval(approval, op) {
    return { ...op, approval };
  }

  function toolAnnotations(annotations, op) {
    return { ...op, annotations: { ...(op.annotations || {}), ...annotations } };
  }

  // Routers
  function router(children, options = {}) {
    return {
      _kind: "router",
      children: children || {},
      title: options.title,
      description: options.description,
      instructions: options.instructions,
      tags: options.tags,
    };
  }

  function dynamicRouter(load, options = {}) {
    return {
      _kind: "dynamic_router",
      load,
      title: options.title,
      description: options.description,
      instructions: options.instructions,
    };
  }

  function accountRouter(requirement, build, options = {}) {
    return {
      _kind: "account_router",
      requirement,
      build,
      title: options.title,
      description: options.description,
    };
  }

  function withApprovals(r, policy) {
    return { ...r, _approvalPolicy: policy };
  }

  function renameTools(r, mapFn) {
    return { ...r, _renameTools: mapFn };
  }

  // Schedules, events, workflows, skills
  function appCron(spec, run) {
    return { _kind: "schedule", scope: "app", scheduleKind: "cron", spec, run };
  }
  function appInterval(seconds, run) {
    return { _kind: "schedule", scope: "app", scheduleKind: "interval", spec: String(seconds), run };
  }
  function userCron(spec, run) {
    return { _kind: "schedule", scope: "user", scheduleKind: "cron", spec, run };
  }
  function userInterval(seconds, run) {
    return { _kind: "schedule", scope: "user", scheduleKind: "interval", spec: String(seconds), run };
  }
  function event(opts) {
    return { _kind: "event", ...opts };
  }
  function workflow(opts, run) {
    return { _kind: "workflow", ...opts, run };
  }
  function dynamicSkills(load) {
    return { _kind: "dynamic_skills", load };
  }

  // Errors & HTTP helpers
  class ProviderError extends Error {
    constructor(message) { super(message); this.name = "ProviderError"; }
  }
  class NetworkRefused extends Error {
    constructor(message) { super(message); this.name = "NetworkRefused"; }
  }
  class ResponseStatusError extends Error {
    constructor(status, body) {
      super(`HTTP ${status}: ${typeof body === "string" ? body.slice(0, 300) : ""}`);
      this.name = "ResponseStatusError";
      this.status = status;
    }
  }
  class ResponseDecodeError extends Error {
    constructor(message = "Failed to decode JSON response") {
      super(message);
      this.name = "ResponseDecodeError";
    }
  }
  class ValidationError extends Error {
    constructor(message) { super(message); this.name = "ValidationError"; }
  }
  class NonRetryableError extends Error {
    constructor(message) { super(message); this.name = "NonRetryableError"; }
  }
  class NotImplemented extends Error {
    constructor(message = "Not implemented") { super(message); this.name = "NotImplemented"; }
  }

  async function decodeJson(response, _schema) {
    if (!response) throw new ResponseDecodeError("Empty response");
    if (response.status >= 400) {
      let body = "";
      try { body = await response.text(); } catch (_) {}
      throw new ResponseStatusError(response.status, body);
    }
    try {
      return await response.json();
    } catch (e) {
      throw new ResponseDecodeError(String(e));
    }
  }

  function defineApp(requirements, definition) {
    return {
      _kind: "app",
      requirements: requirements || {},
      definition,
    };
  }

  // Helper to flatten a router tree into tool metadata and handlers
  async function __collectTools(node, prefix, outTools, outRouters, outHandlers, ctx) {
    if (!node) return;
    if (typeof node === "function") {
      node = await node(ctx);
    }
    if (!node) return;

    if (node._kind === "dynamic_router" && typeof node.load === "function") {
      const loaded = await node.load(ctx);
      await __collectTools(loaded, prefix, outTools, outRouters, outHandlers, ctx);
      return;
    }

    if (node._kind === "operation") {
      outTools.push({
        name: prefix,
        kind: node.opKind || "query",
        description: node.description || "",
        inputSchema: node.input || { type: "object", properties: {} },
        outputSchema: node.output || null,
        hasApproval: Boolean(node.approval),
        approvalStatic: typeof node.approval === "object" || typeof node.approval === "boolean" || typeof node.approval === "string"
          ? node.approval
          : null,
        annotations: node.annotations || {},
      });
      outHandlers[prefix] = node;
      return;
    }

    if (node._kind === "router") {
      if (node.title || node.description || node.instructions) {
        outRouters.push({
          path: prefix,
          title: node.title || null,
          description: node.description || null,
          instructions: node.instructions || null,
        });
      }
      const children = node.children || {};
      for (const [key, child] of Object.entries(children)) {
        const nextPrefix = prefix ? `${prefix}.${key}` : key;
        await __collectTools(child, nextPrefix, outTools, outRouters, outHandlers, ctx);
      }
      return;
    }

    // Plain object map of operations/routers
    if (typeof node === "object" && !Array.isArray(node)) {
      for (const [key, child] of Object.entries(node)) {
        if (key.startsWith("_")) continue;
        const nextPrefix = prefix ? `${prefix}.${key}` : key;
        await __collectTools(child, nextPrefix, outTools, outRouters, outHandlers, ctx);
      }
    }
  }

  return {
    defineApp,
    defineProvider,
    secrets,
    oauth2,
    OAuth2AccessToken,
    router,
    dynamicRouter,
    accountRouter,
    withApprovals,
    renameTools,
    query,
    mutation,
    withApproval,
    toolAnnotations,
    object,
    string,
    number,
    boolean,
    array,
    record,
    literal,
    json,
    jsonSchema,
    plain,
    raw,
    bearer,
    basic,
    base64,
    header,
    t,
    decodeJson,
    appCron,
    appInterval,
    userCron,
    userInterval,
    event,
    workflow,
    dynamicSkills,
    ProviderError,
    NetworkRefused,
    ResponseStatusError,
    ResponseDecodeError,
    ValidationError,
    NonRetryableError,
    NotImplemented,
    __collectTools,
  };
})();
