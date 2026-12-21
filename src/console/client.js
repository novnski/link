(() => {
  "use strict";
  const get = (id) => document.getElementById(id);
  const view = get("view"),
    status = get("status"),
    csrf = document.querySelector('meta[name="link-csrf"]').content;
  const nav = [...document.querySelectorAll("nav a")];
  const drafts = new Map();
  let data,
    route,
    seq = 0,
    saving = false,
    ended = false;
  const tag = (name, text = "", cls = "") => {
    const n = document.createElement(name);
    if (cls) n.className = cls;
    if (text) n.textContent = text;
    return n;
  };
  const box = (cls, ...nodes) => {
    const n = tag("div", "", cls);
    n.append(...nodes);
    return n;
  };
  const note = (text) => tag("p", text, "muted");
  const link = (label, path) => {
    const a = tag("a", label);
    a.setAttribute("href", path);
    return a;
  };
  const button = (text, fn, cls = "") => {
    const b = tag("button", text, cls);
    b.type = "button";
    b.onclick = () => run(fn, b);
    return b;
  };
  const line = (title, subtitle) =>
    box("item", tag("b", title), tag("small", subtitle));
  function banner(text, error = false) {
    status.hidden = !text;
    status.className = error ? "error" : "";
    status.textContent = text;
  }
  function out(message) {
    ended = true;
    data = null;
    drafts.clear();
    document.querySelector("header").hidden = true;
    document.querySelector("footer").hidden = true;
    banner("");
    view.replaceChildren(
      tag("h1", message),
      note("Sign in to continue with this gateway."),
      link("Sign in", "/session"),
    );
  }
  async function api(action, input = {}) {
    const response = await fetch("/console/api", {
      method: "POST",
      cache: "no-store",
      headers: { "content-type": "application/json", "x-link-console": csrf },
      body: JSON.stringify({ ...input, action }),
    });
    if (response.status === 401) {
      out("Session ended");
      throw Error("expired");
    }
    if (response.status === 409) throw Error("conflict");
    if (response.status === 403)
      throw Error("Permission denied. Reload to check your access.");
    if (!response.ok)
      throw Error(
        "This operation could not finish. Check the input and current account before trying again.",
      );
    return response.json();
  }
  async function run(fn, b) {
    if (ended || b?.disabled) return;
    banner("");
    if (b) b.disabled = true;
    try {
      await fn();
    } catch (e) {
      if (ended) return;
      const offline = e instanceof TypeError;
      banner(
        offline
          ? "Check your connection. Your changes have not been retried."
          : e.message === "conflict"
            ? "This item changed. Reload and check before submitting."
            : e.message,
        true,
      );
      status.append(button("Reload", () => load(true)));
      status.scrollIntoView({ block: "nearest" });
    } finally {
      if (b) b.disabled = false;
    }
  }
  function heading(text, items = []) {
    return box("title", tag("h1", text), box("actions", ...items));
  }
  function empty(title, hint) {
    return box("empty", tag("h2", title), note(hint));
  }
  const access = { ask: "Ask first", approve: "Always run", block: "Blocked" };
  function state(s) {
    const labels = {
      expired: "Expired",
      sign_in_required: "Sign in required",
      waiting_for_browser: "Awaiting sign-in",
      failed: "Needs attention",
      shared: "Shared",
      unavailable: "No login needed",
      local: "Local app",
      connected: "Connected",
      refreshing: "Refreshing",
    };
    return tag(
      "span",
      labels[s] ?? "Check status",
      ["expired", "sign_in_required", "failed", "waiting_for_browser"].includes(
        s,
      )
        ? "state warn"
        : "state",
    );
  }
  const change = (hash) => {
    if (location.hash === "#" + hash) run(show);
    else location.hash = hash;
  };
  const key = (s) => encodeURIComponent(s);
  function listButton(label, item, action, selected = false) {
    const b = button("", action, "row");
    b.append(item);
    b.setAttribute("aria-label", label);
    b.setAttribute("aria-pressed", String(selected));
    return b;
  }
  async function submit(action, payload) {
    if (saving) return;
    saving = true;
    try {
      await api(action, payload);
      if (payload.name) drafts.delete(payload.name);
      view.replaceChildren(
        heading("Awaiting independent review"),
        note(
          "The server keeps the current version until a reviewer approves this request.",
        ),
        button("Return to " + route, () => change(route)),
      );
    } finally {
      saving = false;
    }
  }
  function connections(id) {
    const buttons = [];
    if (data.connections)
      buttons.push(
        button("Add connection", () => change("connections/add"), "primary"),
      );
    view.replaceChildren(heading("Connections", buttons));
    if (id === "add" && data.connections) {
      const form = tag("form", "", "pane");
      form.append(
        button("← Connections", () => change("connections"), "back"),
        tag("h2", "Add an MCP server"),
        note(
          "Review the endpoint and confirm the target before sending a request.",
        ),
      );
      const inputs = ["Short name", "MCP URL"].map((name, i) => {
        const label = tag("label", name),
          input = tag("input");
        input.type = i ? "url" : "text";
        input.required = true;
        input.autocomplete = "off";
        input.spellcheck = false;
        input.placeholder = i ? "https://example.org/mcp" : "reports";
        if (!i) input.pattern = "[a-z0-9][a-z0-9_-]*";
        label.append(input);
        form.append(label);
        return input;
      });
      const send = tag("button", "Submit for review", "primary");
      form.append(send);
      form.onsubmit = (ev) => {
        ev.preventDefault();
        run(
          () =>
            submit("add", {
              slug: inputs[0].value.trim(),
              url: inputs[1].value.trim(),
            }),
          send,
        );
      };
      view.replaceChildren(form);
      inputs[0].focus();
      return;
    }
    if (!data.servers.length) {
      view.append(
        empty(
          "No visible connections",
          "Check the selected profile or ask the owner for access.",
        ),
      );
      return;
    }
    const current =
      data.servers.find((s) => s.address === id) ?? data.servers[0];
    const rows = box("list"),
      details = box("pane");
    for (const s of data.servers) {
      const item = line(
        s.label,
        (s.transport || "MCP").toUpperCase() +
          " · " +
          s.toolCount +
          " " +
          (s.toolCount === 1 ? "tool" : "tools"),
      );
      item.append(state(s.auth.state));
      rows.append(
        listButton(
          "Inspect " + s.label,
          item,
          () => change("connections/" + key(s.address)),
          current === s,
        ),
      );
    }
    if (id)
      details.append(
        button("← Connections", () => change("connections"), "back"),
      );
    details.append(
      tag("h2", current.label),
      tag("code", current.address),
      note("Account · " + current.account),
      state(current.auth.state),
    );
    const controls = box("actions");
    const perform = async (action) => {
      const res = await api(action, {
        address: current.address,
        generation: current.generation,
      });
      if (res.location) {
        location.assign(res.location);
        return;
      }
      await load(true);
      banner(action === "renew" ? "Account refreshed" : "Tools refreshed");
    };
    if (current.auth.canRefresh) {
      controls.append(
        button("Sign in again", () => perform("signin"), "primary"),
      );
      if (current.auth.canRefreshSilently)
        controls.append(button("Refresh token", () => perform("renew")));
    }
    if (current.capabilities.refresh)
      controls.append(button("Refresh tools", () => perform("refresh")));
    if (controls.children.length) details.append(controls);
    details.append(tag("h3", "Tool access"));
    if (!current.tools.length)
      details.append(
        note("No tools are currently visible on this connection."),
      );
    for (const t of current.tools)
      details.append(
        box(
          "row",
          tag("code", t.name),
          tag("span", access[t.policy] ?? "Check policy", "muted"),
        ),
      );
    view.append(box("split" + (id ? " selected" : ""), rows, details));
  }
  function requests() {
    view.replaceChildren(
      heading("Requests", [button("Reload", () => load(true))]),
    );
    if (!data.review) {
      view.append(
        empty(
          "Review permission required",
          "Your current profile cannot review requests.",
        ),
      );
      return;
    }
    if (!data.requests.length) {
      view.append(
        empty(
          "No pending requests",
          "New approval requests and proposed changes appear here until they expire.",
        ),
      );
      return;
    }
    const list = box("requests");
    for (const [i, item] of data.requests.entries()) {
      const a = link("Review", item.path);
      a.setAttribute("aria-label", "Review request " + (i + 1));
      const until = new Date(item.expires).toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
      });
      list.append(
        box(
          "row",
          line(
            item.title,
            "Requested by " + item.subject + " · Expires " + until,
          ),
          box("actions", a),
        ),
      );
    }
    view.append(list);
  }
  async function skills(name, mark) {
    view.replaceChildren(heading("Skills"));
    if (!name) {
      if (!data.skills.length) {
        view.append(
          empty(
            "No shared skills",
            "The current profile has no visible standalone skills.",
          ),
        );
        return;
      }
      view.append(
        note("Saved on this gateway. Local copies update through skill sync."),
      );
      for (const s of data.skills)
        view.append(
          listButton(
            "Open " + s.name,
            line(s.name + " · v" + s.version, s.description),
            () => change("skills/" + key(s.name)),
          ),
        );
      return;
    }
    const head = await api("skill", { name });
    if (seq !== mark) return;
    const original = drafts.get(name) ?? head;
    const contents = box("editor"),
      actions = box("actions");
    contents.append(
      tag("h2", name),
      note(
        "Server version " +
          head.version +
          " · " +
          head.files +
          " files · " +
          (data.publish ? "Review required" : "Read only"),
      ),
    );
    const label = tag("label", "Skill instructions"),
      editor = tag("textarea");
    editor.value = original.text;
    editor.readOnly = !data.publish;
    editor.spellcheck = false;
    editor.id = "instructions";
    label.htmlFor = "instructions";
    const draft = box("draft", label, editor),
      previous = box("previous");
    const comparison = box("working", draft, previous);
    const compare = (record, stale) => {
      comparison.className = "compare";
      previous.replaceChildren(
        tag(
          "h3",
          (stale ? "Current server version " : "Previous version ") +
            record.version,
        ),
        tag("pre", record.text),
      );
      if (stale) {
        banner(
          "Version changed. Your draft is preserved. Check it against the latest server instructions.",
          true,
        );
        contents.querySelector("p").textContent =
          "Your draft began at version " +
          original.version +
          " · Server version " +
          record.version;
        previous.append(
          button("Use latest version", () => {
            drafts.delete(name);
            return show();
          }),
        );
      }
    };
    editor.oninput = () =>
      drafts.set(name, { ...original, text: editor.value });
    if (original.etag !== head.etag) compare(head, true);
    contents.append(comparison, actions);
    if (data.publish) {
      const publish = async (action) => {
        try {
          await submit(action, {
            name,
            expected: original.etag,
            text: editor.value,
          });
        } catch (e) {
          if (e.message !== "conflict") throw e;
          const latest = await api("skill", { name });
          if (mark === seq) compare(latest, true);
        }
      };
      actions.append(
        button("Submit for review", () => publish("edit"), "primary"),
      );
      if (head.version > 1)
        actions.append(
          button("Compare versions", async () =>
            compare(await api("compare", { name }), false),
          ),
        );
      actions.append(
        button(
          "Retire skill",
          () => {
            actions.replaceChildren(
              note("Remove this skill from the shared catalog after review?"),
              button("Cancel", show),
              button("Request retirement", () => publish("retire"), "danger"),
            );
          },
          "danger",
        ),
      );
    }
    view.replaceChildren(
      button("← Skills", () => change("skills"), "back"),
      contents,
    );
  }
  async function show() {
    const mark = ++seq;
    const [tab, id] = (location.hash.slice(1) || "connections").split("/");
    route = ["skills", "requests"].includes(tab) ? tab : "connections";
    for (const a of nav) {
      if (a.hash === "#" + route) a.setAttribute("aria-current", "page");
      else a.removeAttribute("aria-current");
    }
    const decoded = id ? decodeURIComponent(id) : "";
    if (route === "skills") await skills(decoded, mark);
    else if (route === "requests") requests();
    else connections(decoded);
    if (mark === seq && mark > 1 && !view.contains(document.activeElement))
      get("work").focus({ preventScroll: true });
  }
  async function load(redraw = false) {
    const s = await api("home");
    if (ended) return;
    data = s;
    get("host").textContent = new URL(s.server).host;
    get("account").textContent =
      s.subject + " / " + s.profile + " · Workspace " + s.workspace.slice(-6);
    get("details").textContent = "Workspace " + s.workspace + " on " + s.server;
    get("count").textContent = s.requests.length || "";
    nav[1].hidden = !s.review;
    if (redraw) await show();
  }
  document.querySelector(".skip").onclick = (event) => {
    event.preventDefault();
    get("work").focus();
  };
  get("logout").onclick = () =>
    run(async () => {
      await api("logout");
      out("Signed out");
    });
  window.addEventListener("hashchange", () =>
    run(async () => {
      await load();
      await show();
    }),
  );
  window.addEventListener("pageshow", (ev) => {
    if (ev.persisted) location.reload();
  });
  window.addEventListener("pagehide", () => {
    document.body.hidden = true;
  });
  run(() => load(true));
})();
