// Only actions offered by the current catalog are shown. The gateway checks
// generation and account ownership again when the action runs.
function brandFor(s) {
  return (
    { github: "GitHub", slack: "Slack", linear: "Linear" }[s.integration] ||
    "Connections"
  );
}
function stateName(s) {
  if (s.reviewState === "quarantined") return "Quarantined";
  return (
    {
      expired: "Expired",
      sign_in_required: "Sign in needed",
      waiting_for_browser: "Awaiting sign-in",
      failed: "Needs attention",
      shared: "Shared",
      unavailable: "No login needed",
      local: "Local app",
      connected: "Connected",
      refreshing: "Refreshing",
      available: "Available",
      exchanging: "Completing sign-in",
    }[s.auth.state] || "Check status"
  );
}
function authHint(s) {
  if (s.reviewState === "quarantined")
    return "The gateway has paused this service for review.";
  if (["waiting_for_browser", "exchanging"].includes(s.auth.state))
    return "A browser sign-in is in progress.";
  if (!needsLogin(s) && s.tools.some((t) => t.changed))
    return "A tool definition changed. Review it with the gateway owner.";
  if (!s.auth.canRefresh)
    return "Check with the account owner to restore access.";
  if (s.auth.state === "expired")
    return "Your sign-in expired. Tools are paused.";
  return "Sign in again to restore access to this service.";
}
function needsLogin(s) {
  return ["sign_in_required", "failed", "expired"].includes(s.auth.state);
}
function needsAttention(s) {
  return (
    needsLogin(s) ||
    s.reviewState === "quarantined" ||
    s.tools.some((t) => t.changed) ||
    ["waiting_for_browser", "exchanging"].includes(s.auth.state)
  );
}
function policy(t) {
  return (
    { ask: "Ask every time", approve: "Always allow", block: "Blocked" }[
      t.policy
    ] || "Check policy"
  );
}
function toolName(t) {
  return pretty(t.name || t.path.split(".").at(-1));
}
function connections() {
  const intro = box("intro", h1("Connections"), box("grow"));
  if (data.connections)
    intro.append(primary("Add connection", () => go("Setup"), "plus"));
  const [field, input] = searchBox("Filter connections and tools");
  input.value = page.q || "";
  const btn = named(
    button(
      "Needs attention" +
        (data.servers.some(needsAttention)
          ? " · " + data.servers.filter(needsAttention).length
          : ""),
      () => {
        page.att = !page.att;
        page.address = null;
        draw();
      },
      "action",
      "filter",
    ),
    "Needs attention",
  );
  const body = box("");
  function clear() {
    page.q = "";
    page.att = false;
    page.address = null;
    input.value = "";
    draw();
    input.focus();
  }
  function draw() {
    const found = data.servers.filter(
      (s) =>
        (!page.att || needsAttention(s)) &&
        matches(
          page.q || "",
          s.label,
          s.address,
          s.account,
          ...s.tools.map((t) => t.name + " " + t.path),
        ),
    );
    const selected =
      found.find((s) => s.address === page.address) ||
      (mobile.matches ? null : found[0]);
    btn.setAttribute("aria-pressed", String(!!page.att));
    const choices = box("choicesList");
    body.replaceChildren();
    if (!found.length) {
      if (!data.servers.length)
        body.append(
          section("No visible connections"),
          note("Check the selected profile or ask the owner for access."),
        );
      else
        body.append(
          section(page.att ? "All clear" : "No matching connections"),
          button("Clear filters", clear),
        );
      return;
    }
    for (const s of found) {
      const status =
        stateName(s) +
        (needsAttention(s) ? "" : " · " + count(s.toolCount, "tool"));
      const item = row(
        brandFor(s),
        s.label,
        status,
        () => {
          if (mobile.matches)
            return go("Connections", {
              q: page.q,
              att: page.att,
              address: s.address,
            });
          page.address = s.address;
          draw();
          choicesFocus();
        },
        {
          active: s === selected,
          label: "Inspect " + s.label,
          dim: needsAttention(s) ? "warn" : "",
        },
      );
      item.setAttribute("aria-pressed", String(s === selected));
      choices.append(item);
    }
    body.append(box("entry", choices, selected ? inspector(selected) : null));
  }
  function choicesFocus() {
    body.querySelector(".choicesList .active")?.focus({ preventScroll: true });
  }
  input.oninput = () => {
    page.q = input.value;
    page.address = null;
    draw();
  };
  draw();
  if (mobile.matches && body.querySelector(".inspector")) {
    const heading = h1("Connections");
    heading.className = "sr";
    view.append(heading, body);
  } else
    view.append(
      intro,
      p("Choose a service to check its tools and access."),
      box("ltoolbar", field, btn),
      body,
    );
}
mobile.addEventListener("change", () => {
  if (page?.name === "Connections" && !busy) run(() => show(page));
});
function authActions(s, account = false) {
  const controls = actions();
  const perform = async (action) => {
    const res = await api(action, {
      address: s.address,
      generation: s.generation,
    });
    if (res.location) return providerStart(res.location);
    await snapshot();
    if (ended) return;
    await show(page);
    feedback(
      {
        renew: "Account refreshed",
        refresh: "Tools refreshed",
        cancel: "Sign-in canceled",
      }[action],
    );
  };
  const auth = s.auth;
  if (auth.canRefresh && auth.state === "waiting_for_browser")
    controls.append(button("Cancel sign-in", () => perform("cancel")));
  else if (
    auth.canRefresh &&
    auth.state !== "exchanging" &&
    (account || needsLogin(s))
  )
    controls.append(primary("Sign in again", () => perform("signin")));
  if (!account && s.capabilities.refresh)
    controls.append(button("Refresh tools", () => perform("refresh")));
  if (!account && auth.canRefresh)
    controls.append(
      button("Manage sign-in", () => go("Account", { address: s.address })),
    );
  if (account && auth.canRefreshSilently)
    controls.append(button("Refresh token", () => perform("renew")));
  return controls;
}
function inspector(s) {
  const state = span("", "live-state" + (needsAttention(s) ? " warn" : ""));
  state.append(tag("i", "", "dot"), stateName(s));
  const info = box(
    "inspector",
    box("intro", glyph(brandFor(s), "well"), tag("h2", s.label), state),
    facts(
      ["Account", s.account],
      ["Profile", data.profile],
      [
        "Last refresh",
        dateTime(s.auth.lastRefreshedAt || s.auth.lastVerifiedAt),
      ],
      ["Transport", s.transport?.toUpperCase()],
      ["Namespace", detailsOn ? s.address : null],
    ),
  );
  if (needsAttention(s)) info.append(note(authHint(s)));
  const controls = authActions(s);
  if (controls.childElementCount) info.append(controls);
  info.append(section("Tool access"));
  if (!s.tools.length)
    info.append(note("No tools are currently visible on this connection."));
  for (const t of s.tools) {
    info.append(
      row(
        null,
        toolName(t),
        t.changed ? "Definition changed" : "",
        () => go("Tool", { address: s.address, path: t.path }),
        {
          label: "Inspect " + t.name,
          tag: policy(t),
          tone: t.policy === "approve" ? "ok" : "warn",
        },
      ),
    );
  }
  if (!detailsOn)
    info.append(
      technical(
        "Connection details",
        { address: s.address, transport: s.transport },
        false,
      ),
    );
  return info;
}
function serviceDetails() {
  const s = data.servers.find((s) => s.address === page.address);
  if (s && page.name === "Account" && s.auth.canRefresh) {
    const a = s.auth;
    view.append(
      h1("Manage sign-in"),
      p(s.label + " · " + s.account),
      facts(
        ["Status", stateName(s)],
        ["Last verified", dateTime(a.lastVerifiedAt)],
        ["Last refresh", dateTime(a.lastRefreshedAt)],
        ["Token expires", a.expiresAt && dateTime(a.expiresAt)],
        ["Sign in before", a.pendingUntil && dateTime(a.pendingUntil)],
      ),
      authActions(s, true),
      note(
        "Refreshing renews your account with the provider. Signing in again opens a separate consent screen.",
      ),
    );
    return;
  }
  const t = s?.tools.find((t) => t.path === page.path);
  if (!t) {
    view.append(
      h1("Item unavailable"),
      p("Reload to check your current access."),
      button("Reload", reload),
    );
    return;
  }
  view.append(
    h1(toolName(t)),
    p(s.label + " · Tool access"),
    facts(
      ["Access", policy(t)],
      ["Account", s.account],
      ["Operation", t.kind],
      ["Source", t.override ? "Tool override" : "Inherited"],
      ["Definition", t.changed ? "Changed" : null],
      ["Tool path", tag("code", t.path)],
    ),
    note(
      "Access is read-only here. Manage tool policies in the Link app or terminal with the appropriate permissions.",
    ),
  );
}

function setup() {
  if (!data.connections) {
    view.append(h1("Connection access required"));
    return;
  }
  const step = page.name === "Test" ? 3 : page.name === "Agent profile" ? 2 : 1;
  const flow = box("flow");
  ["Choose a service", "Pick an agent", "Test connection"].forEach(
    (label, i) => {
      if (i) flow.append(tag("i"));
      const em = group(
        "em",
        step === i + 1 ? "now" : "",
        span(i + 1, "step"),
        span(label, "step-label"),
      );
      em.setAttribute("aria-label", label);
      if (step === i + 1) em.setAttribute("aria-current", "step");
      flow.append(em);
    },
  );
  view.append(flow);
  const choose = (service) => go("Agent profile", { service });
  if (page.name === "Setup") {
    const choices = box("service-options");
    for (const s of data.templates)
      choices.append(
        row(s.name, s.name, s.description, () => choose(s), {
          active: !choices.childElementCount,
          label: s.name,
        }),
      );
    choices.append(
      row(
        "terminal",
        "Custom server",
        "Use an HTTPS MCP address.",
        () => go("Custom server"),
        { tag: "Advanced", label: "Custom server" },
      ),
    );
    view.append(
      h1(
        data.servers.length
          ? "Connect a service"
          : "Connect your first service",
      ),
      p("Choose what you want your agent to work with."),
      choices,
      note(
        "New connections require independent review. Set up local commands on the host.",
      ),
    );
    return;
  }
  if (page.name === "Custom server") {
    const form = tag("form", "", "panel");
    const fields = ["Short name", "MCP URL"].map((label, i) => {
      const field = tag("input");
      field.type = i ? "url" : "text";
      field.required = true;
      field.autocomplete = "off";
      field.spellcheck = false;
      field.id = i ? "url" : "slug";
      field.placeholder = i ? "https://example.org/mcp" : "reports";
      field.value = page[field.id] || "";
      if (!i) field.pattern = "[a-z0-9][a-z0-9_\\-]*";
      const l = tag("label", label);
      l.htmlFor = field.id;
      form.append(l, field);
      return field;
    });
    const send = tag("button", "Continue", "action primary");
    send.type = "submit";
    form.append(actions(send));
    form.onsubmit = (e) => {
      e.preventDefault();
      run(() => {
        const slug = fields[0].value.trim(),
          url = fields[1].value.trim();
        const address = new URL(url);
        const local =
          address.protocol === "http:" &&
          ["localhost", "127.0.0.1", "[::1]"].includes(address.hostname);
        if (
          (!local && address.protocol !== "https:") ||
          address.username ||
          address.password ||
          address.search ||
          address.hash
        )
          throw Error(
            "Enter an HTTPS server address without credentials, query or fragment.",
          );
        Object.assign(page, { slug, url });
        return choose({ slug, name: slug, url });
      }, send);
    };
    view.append(
      h1("Custom server"),
      p(
        "Use the server’s public MCP address. Keep credentials out of the URL.",
      ),
      form,
    );
    fields[0].focus();
    return;
  }
  const s = page.service;
  const active = data.agents.find((d) => d.current);
  if (page.name === "Agent profile") {
    view.append(
      h1("Check your agent profile"),
      p("This session can propose a connection for " + workspace() + "."),
      facts(
        ["Service", s.name],
        ["MCP URL", s.url],
        ["Profile", data.profile],
        ["Device", active?.name],
        ["Requested by", data.subject],
      ),
      note(
        "Your current profile is used for this request. Approval adds the service to the gateway. Agent setup and access grants are managed separately.",
      ),
      actions(
        primary("Use this profile", () => go("Test", { service: s })),
        button("Go back", back),
      ),
    );
    return;
  }
  const result = page.result;
  view.append(
    h1("Read-only test"),
    p("Check " + s.name + " before requesting access."),
    facts(["MCP URL", s.url], ["Profile", data.profile]),
  );
  if (!result) {
    view.append(
      note(
        "Link will read the provider’s metadata or list tools. This won’t run a tool or save a connection.",
      ),
      actions(
        primary("Test connection", async () => {
          const result = await api("discover", { slug: s.slug, url: s.url });
          return show({ ...page, result });
        }),
        button("Go back", back),
      ),
    );
    return;
  }
  view.append(
    section(result.needsSignIn ? "Sign-in required" : "Tool catalog"),
  );
  if (result.needsSignIn)
    view.append(
      facts(
        ["Issuer", result.issuer],
        ["Registration", result.registration],
        ["Scope", result.scope],
      ),
    );
  else
    view.append(
      box(
        "quote",
        tag("b", count(result.toolCount, "tool") + " available"),
        p(result.tools.join(", ")),
      ),
    );
  if (result.registration === "manual") {
    view.append(
      note(
        "The provider requires a registered client. Ask the owner to use a private registration file in the terminal.",
      ),
    );
    return;
  }
  const register = tag("input");
  register.type = "checkbox";
  const send = primary("Submit for review", () =>
    propose("add", {
      slug: s.slug,
      url: s.url,
      reviewed: result.reviewDigest,
      register: register.checked,
    }),
  );
  if (result.registration === "dynamic") {
    send.disabled = true;
    register.onchange = () => {
      send.disabled = !register.checked;
    };
    view.append(
      group(
        "label",
        "line",
        register,
        "Allow Link to register a client with this provider after approval.",
      ),
    );
  }
  view.append(
    note(
      "A different reviewer must approve this connection before it becomes available.",
    ),
    actions(send, button("Go back", back)),
  );
}
