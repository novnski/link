// Recognition is local. A mark never determines the endpoint or grants.
function markFor(raw) {
  try {
    const u = new URL(raw.includes("://") ? raw : "https://" + raw);
    if (u.protocol !== "https:" || u.username || u.password || u.port)
      return "generic";
    const host = u.hostname
      .toLowerCase()
      .replace(/\.$/, "")
      .replace(/^www\./, "");
    const path = u.pathname.slice(1).toLowerCase().split("/");
    for (const key of [
      host + "/" + path.slice(0, 2).join("/"),
      host + "/" + path[0],
      host,
    ]) {
      if (Object.hasOwn(brandIndex.hosts, key)) return brandIndex.hosts[key];
    }
    if (/^[a-z0-9-]+\.slack\.com$/.test(host)) return "slack";
  } catch {
    /* Keep typed text local until the user chooses discovery. */
  }
  return "generic";
}
const brandFor = (s) => s.brand || "generic";
const policy = (t) =>
  ({ ask: "Needs approval", approve: "Allowed", block: "Blocked" })[t.policy] ||
  "Check access";
const toolName = (t) => pretty(t.name || t.path.split(".").at(-1));
const needsLogin = (s) =>
  ["expired", "failed", "sign_in_required"].includes(s.auth.state);
const waiting = (s) =>
  ["waiting_for_browser", "exchanging", "refreshing"].includes(s.auth.state);
const usable = (s) => s.tools.filter((t) => t.policy !== "block");
function stateName(s) {
  if (s.reviewState === "quarantined") return "Quarantined";
  if (waiting(s)) return "Signing in";
  if (s.auth.state === "expired") return "Sign-in expired";
  if (needsLogin(s)) return "Sign in required";
  if (s.tools.some((t) => t.changed)) return "Review changes";
  return usable(s).length ? "Ready" : "No tools";
}
const needsAttention = (s) => stateName(s) !== "Ready";
function accountName(s) {
  if (s.providerAccount) return s.providerAccount;
  if (s.accountMode === "individual" && needsLogin(s))
    return "Sign in required";
  if (s.auth.state === "local") return "Local app";
  if (s.auth.state === "unavailable") return "No sign-in needed";
  if (s.accountMode === "individual") return "Your provider account";
  if (s.auth.state === "shared") return "Workspace connection";
  return needsLogin(s) ? "Not connected" : "Identity unavailable";
}
function authHint(s) {
  if (s.reviewState === "quarantined")
    return "The host must review this isolated provider.";
  if (waiting(s)) return "Complete sign-in in your browser.";
  if (needsLogin(s))
    return s.auth.canRefresh
      ? "Sign in to use this provider again."
      : "Contact the account owner to reconnect.";
  if (s.tools.some((t) => t.changed))
    return "Review the updated definitions before running these tools.";
  if (!usable(s).length)
    return "Refresh the catalog or ask the owner to check access.";
  return "The current catalog is available.";
}
function status(s) {
  return group(
    "span",
    "status",
    tag("i", "", "dot " + (needsAttention(s) ? "wait" : "ok")),
    stateName(s),
  );
}
function serviceRow(s) {
  const detail = () => go("Service", { address: s.address });
  const b = named(button("", detail, "jump-row"), "Inspect " + s.label);
  const note =
    s.accountMode === "shared"
      ? "Company account"
      : needsLogin(s)
        ? stateName(s)
        : "";
  b.append(
    glyph(brandFor(s)),
    group(
      "span",
      "grow",
      tag("strong", s.label, "ell"),
      tag(
        "small",
        s.host || (data.library.shared ? "Team gateway" : "This gateway"),
        "ell subtitle",
      ),
      tag("small", accountName(s), "ell phoneonly"),
    ),
  );
  let next = status(s);
  if (needsAttention(s)) {
    const login = needsLogin(s) && s.auth.canRefresh;
    const label = login
      ? s.auth.state === "sign_in_required"
        ? "Sign in"
        : "Reconnect"
      : waiting(s)
        ? "Manage"
        : s.tools.some((t) => t.changed)
          ? "Review"
          : "Check";
    next = button(label, detail, "btn op", login ? "refresh" : "info");
  }
  return box(
    "gridrow record",
    box("cell", b),
    box(
      "cell account",
      span(accountName(s), "ell"),
      note
        ? tag("small", note, s.accountMode === "shared" ? "ell" : "ell amber")
        : null,
    ),
    box(
      "cell assigned muted",
      needsAttention(s) ? "—" : count(usable(s).length, "tool"),
    ),
    box("cell statecol", next),
    iconButton(
      "More actions for " + s.label,
      "more",
      () => go("Options", { address: s.address }),
      "quiet sq more",
    ),
  );
}
function starter() {
  const grid = box("startergrid");
  for (const s of data.templates.slice(0, 6)) {
    const b = named(
      button("", () => preset(s), "picker"),
      s.name,
    );
    b.append(glyph(markFor(s.url)), s.name, image("right", 15));
    grid.append(b);
  }
  view.append(
    box(
      "starter",
      box(
        "emblems",
        ...["github", "slack", "notion"].map((k) => glyph(k, "big")),
      ),
      h1("Connect your first app"),
      p("Add a service and test it here. You can connect a client later."),
      grid,
      box("or", span("or")),
      button("Paste an MCP address", () => go("Setup"), "btn", "link-2"),
      box(
        "starterhelp",
        button(
          "How does Link work?",
          () => go("Help & shortcuts"),
          "linkbtn",
          "help",
        ),
      ),
    ),
  );
}
function connections() {
  if (!data.servers.length && data.connections) return starter();
  const [field, input] = searchBox("Filter connections and tools", "searchbox");
  input.placeholder = "Search connections…";
  input.value = page.q || "";
  const filter = button(
    page.filter || "Filter",
    () => go("Filter"),
    "btn" + (page.filter ? " on" : ""),
    "filter",
  );
  const body = box("");
  function draw() {
    const items = data.servers.filter(
      (s) =>
        (!page.filter ||
          (page.filter === "Ready" ? !needsAttention(s) : needsAttention(s))) &&
        matches(
          input.value,
          s.label,
          s.host,
          s.address,
          accountName(s),
          s.tools.map((t) => t.name + " " + t.path).join(" "),
        ),
    );
    body.replaceChildren();
    if (!items.length) {
      const allGood = page.filter === "Needs attention" && !input.value;
      body.append(
        box(
          "empty",
          glyph("filter"),
          tag(
            "h2",
            allGood
              ? "All clear"
              : !data.servers.length
                ? "No visible connections"
                : "No matches",
          ),
          p(
            allGood
              ? "No service needs attention."
              : !data.servers.length
                ? "Ask your workspace owner about access."
                : "Try another app or clear the filters.",
          ),
          button("Clear filters", () => show({ ...page, q: "", filter: null })),
        ),
      );
      return;
    }
    const table = frame(
      box(
        "gridrow hdr",
        ...["Connection", "Account", "Tools", "Status", ""].map((k) => span(k)),
      ),
      ...items.map(serviceRow),
    );
    table.classList.add("table");
    body.append(
      table,
      box(
        "bottomline",
        span(count(items.length, "connection")),
        button(
          "Check access",
          async () => {
            await snapshot();
            if (!ended) {
              await show(page);
              banner("Access checked");
            }
          },
          "linkbtn",
          "refresh",
        ),
      ),
    );
  }
  input.oninput = () => {
    page.q = input.value;
    draw();
  };
  view.append(
    title(
      "Connections",
      "Connect services once. Use them from any compatible MCP client.",
      data.connections
        ? primary("Add connection", () => go("Setup"), "plus")
        : null,
    ),
    box("tools", field, filter),
    body,
  );
  draw();
}
async function performConnection(action, s) {
  const result = await api(action, {
    address: s.address,
    generation: s.generation,
  });
  if (result.location) return providerStart(result.location);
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
}
function authActions(s, account = false) {
  const controls = actions();
  const auth = s.auth,
    perform = (op) => () => performConnection(op, s);
  if (auth.canRefresh && auth.state === "waiting_for_browser")
    controls.append(button("Cancel sign-in", perform("cancel")));
  else if (auth.canRefresh && !waiting(s) && (account || needsLogin(s)))
    controls.append(primary("Sign in again", perform("signin"), "log-in"));
  if (!account && s.capabilities.refresh)
    controls.append(
      button("Refresh tools", perform("refresh"), "btn", "refresh"),
    );
  if (!account && auth.canRefresh)
    controls.append(
      button("Manage sign-in", () => go("Account", { address: s.address })),
    );
  if (account && auth.canRefreshSilently && !waiting(s))
    controls.append(button("Refresh token", perform("renew")));
  return controls;
}
async function probe(s) {
  const report = await library("probe", {
    address: s.address,
    generation: s.generation,
  });
  return go("Connection test", { address: s.address, report });
}
function toolRow(t, s) {
  const el = s
    ? named(
        button(
          "",
          () => go("Tool", { address: s.address, path: t.path }),
          "line tool-row",
        ),
        "Inspect " + t.name,
      )
    : box("line");
  el.append(
    span(toolName(t), "grow"),
    badge(
      policy(t),
      t.policy === "approve" ? "green" : t.policy === "ask" ? "amber" : "red",
    ),
  );
  if (s) el.append(image("right", 14));
  return el;
}
function serviceDetails(s) {
  const address = s.address;
  const inspector = box(
    "inspector",
    hero(
      brandFor(s),
      s.label,
      data.library.shared ? "Team workspace" : "Personal · Only you",
    ),
    facts(
      ["Runs as", accountName(s)],
      [
        "Access",
        s.accountMode === "shared"
          ? "Company account"
          : s.accountMode === "individual"
            ? "Individual sign-in"
            : data.library.shared
              ? data.profile
              : "Personal",
      ],
      ["Status", status(s)],
      [
        "Added by",
        s.addedBy === "local"
          ? data.library.owner
            ? "You"
            : "Gateway owner"
          : s.addedBy || "Not recorded",
      ],
    ),
  );
  if (needsAttention(s)) inspector.append(note(authHint(s)));
  const buttons = authActions(s);
  if (!needsLogin(s) && !waiting(s)) {
    buttons.prepend(
      button("Test connection", () => probe(s), "btn", "refresh"),
    );
    buttons.append(
      button("Use Link", () => go("Any MCP client"), "btn", "monitor"),
    );
  }
  inspector.append(buttons, section("Tool permissions"));
  if (s.tools.length) inspector.append(...s.tools.map((t) => toolRow(t, s)));
  else inspector.append(note("No tools visible yet."));
  inspector.append(
    technical("Technical details", {
      address: s.address,
      transport: s.transport,
      host: s.host,
      profile: data.profile,
      tools: s.tools.map((t) => t.path),
    }),
  );
  view.append(
    h1("Connection details"),
    inspector,
    actions(
      button("Options", () => go("Options", { address }), "btn", "more"),
      primary("Test access", () => go("Tool permissions", { address }), "play"),
    ),
  );
}
async function connectionPage() {
  const s = data.servers.find((s) => s.address === page.address);
  if (page.name === "Filter") {
    view.append(h1("Filter connections"));
    for (const filter of ["Everything", "Ready", "Needs attention"]) {
      const choice = button(
        filter,
        () => {
          page.parent.filter = filter === "Everything" ? null : filter;
          return back();
        },
        "listchoice",
        "filter",
      );
      choice.setAttribute(
        "aria-pressed",
        String((page.parent.filter || "Everything") === filter),
      );
      view.append(choice);
    }
    return;
  }
  if (page.name === "Icons") return iconList();
  if (["Setup", "Custom server", "Test"].includes(page.name)) return setup();
  if (!s) {
    view.append(
      h1("Connection unavailable"),
      p("Check the current workspace and access."),
      button("Reload", reload),
    );
    return;
  }
  const address = s.address;
  switch (page.name) {
    case "Service":
      return serviceDetails(s);
    case "Connection saved":
      view.append(
        h1("Connection saved"),
        hero(brandFor(s), s.label, accountName(s)),
        facts(["Status", status(s)], ["Available tools", usable(s).length]),
        p(
          "You can inspect and test this service now. Connect an MCP client whenever you need one.",
        ),
        actions(
          button("Done", dismiss),
          page.location
            ? primary("Sign in", () => providerStart(page.location), "log-in")
            : primary("Test connection", () => probe(s), "play"),
        ),
      );
      return;
    case "Connection test":
      view.append(
        h1("Connection test"),
        hero(brandFor(s), s.label, accountName(s)),
        facts(
          ["Discovery", badge("Passed", "green")],
          ["Run by", "Link’s built-in check"],
          ["External clients required", "None"],
        ),
        section(
          page.report.firstDiscovery ? "Discovered tools" : "Available tools",
        ),
        frame(...page.report.tools.map((t) => toolRow(t))),
        ...(page.report.firstDiscovery
          ? [
              note(
                "This list is a preview. Choose Refresh tools on the connection to save it.",
              ),
            ]
          : []),
        note(
          "This checks the tool list only. No tool was executed. This check does not count as client activity.",
        ),
        actions(
          button("Client setup", () => root("Clients")),
          button("View connection", () => go("Service", { address })),
          primary("Done", dismiss),
        ),
      );
      return;
    case "Account":
      if (!s.auth.canRefresh)
        throw Error("The account owner manages this sign-in.");
      view.append(
        h1("Manage sign-in"),
        hero(brandFor(s), s.label, accountName(s)),
        facts(
          ["Status", stateName(s)],
          ["Last verified", dateTime(s.auth.lastVerifiedAt)],
          ["Last refresh", dateTime(s.auth.lastRefreshedAt)],
          ["Token expires", s.auth.expiresAt && dateTime(s.auth.expiresAt)],
          [
            "Sign in before",
            s.auth.pendingUntil && dateTime(s.auth.pendingUntil),
          ],
        ),
        note(
          "Refreshing renews your account. Signing in again opens a consent screen.",
        ),
        authActions(s, true),
      );
      return;
    case "Options": {
      const options = frame(
        row("info", "Connection details", accountName(s), () =>
          go("Service", { address }),
        ),
      );
      if (!waiting(s) && !needsLogin(s))
        options.append(
          row(
            "play",
            "Test connection",
            "List permitted tools without running them.",
            () => probe(s),
            { label: "Test connection" },
          ),
        );
      if (data.library.owner && Number.isInteger(s.generation))
        options.append(
          row(
            "pencil",
            "Change icon",
            "Recognition and display only.",
            () =>
              go("Icons", {
                address,
                expected: { generation: s.generation, icon: s.icon ?? null },
              }),
            { label: "Change icon" },
          ),
        );
      if (s.auth.canRefresh)
        options.append(
          row("key-round", "Manage sign-in", "", () =>
            go("Account", { address }),
          ),
        );
      options.append(
        row("shield-check", "Tool permissions", "See effective access.", () =>
          go("Tool permissions", { address }),
        ),
      );
      view.append(h1(s.label), options);
      return;
    }
    case "Tool permissions":
      view.append(
        h1("Test access"),
        hero(brandFor(s), s.label, accountName(s)),
        p(
          "Choose a tool to see how Link handles the request. No action will run.",
        ),
        section("Effective rules"),
        ...s.tools.map((t) => toolRow(t, s)),
        note("Your provider and current profile may further restrict access."),
      );
      return;
    case "Tool": {
      const tool = s.tools.find((t) => t.path === page.path);
      if (!tool) {
        view.append(h1("Tool unavailable"));
        return;
      }
      view.append(
        h1(toolName(tool)),
        hero(brandFor(s), s.label, accountName(s)),
        facts(
          ["Access", policy(tool)],
          ["Operation", tool.kind],
          ["Source", tool.override ? "Tool override" : "Inherited"],
          ["Tool path", tag("code", tool.path)],
        ),
        note(
          tool.policy === "block"
            ? "This action is blocked."
            : tool.policy === "ask"
              ? "This tool requires an explicit review before it runs."
              : "Link checks the provider and profile on each request.",
        ),
      );
      if (
        !data.library.shared &&
        data.library.owner &&
        s.transport !== "script"
      ) {
        const select = chooseField(
          "Access",
          [
            ["approve", "Allowed"],
            ["ask", "Needs approval"],
            ["block", "Blocked"],
            ["inherit", "Inherit"],
          ],
          tool.override || "inherit",
        );
        view.append(
          section("Tool permissions"),
          select,
          actions(
            primary("Change access", () =>
              go("Review access", { address, tool, mode: select.value }),
            ),
          ),
        );
      }
      return;
    }
    case "Review access":
      view.append(
        h1("Review changes"),
        facts(
          ["Tool", page.tool.path],
          ["Current", policy(page.tool)],
          [
            "New",
            page.mode === "inherit" ? "Inherit" : policy({ policy: page.mode }),
          ],
        ),
        actions(
          button("Go back", back),
          primary("Save changes", async () => {
            await library("rule", {
              target: page.tool.path,
              mode: page.mode,
              expected: page.tool.override ?? null,
            });
            await snapshot();
            await show(page.parent);
            feedback("Access updated");
          }),
        ),
      );
      return;
  }
}

function preset(t) {
  let slug = t.slug,
    i = 2;
  while (data.servers.some((s) => s.integration === slug))
    slug = t.slug + "-" + i++;
  return go("Test", {
    service: { slug, url: t.url, name: t.name, icon: "auto" },
  });
}
function iconList() {
  const [search, input] = searchBox("Find an icon", "searchbox"),
    grid = box("brandgrid");
  const choose = async (id) => {
    if (page.address) {
      await library("icon", {
        address: page.address,
        icon: id,
        expected: page.expected,
      });
      await snapshot();
    } else page.parent.icon = id;
    return back();
  };
  function draw() {
    grid.replaceChildren();
    for (const [id, label] of Object.entries(brandIndex.names).sort((a, b) =>
      a[1].localeCompare(b[1]),
    )) {
      if (!matches(input.value, label)) continue;
      const b = named(
        button("", () => choose(id), "markbutton"),
        label,
      );
      b.append(glyph(id), label);
      grid.append(b);
    }
    if (!grid.childElementCount) grid.append(note("No matching icons"));
  }
  input.oninput = draw;
  draw();
  view.append(
    h1("Choose an icon"),
    search,
    actions(
      button("Automatic", () => choose("auto")),
      button("Generic", () => choose("generic")),
    ),
    box("iconset", grid),
    note("Icons are stored locally and have no effect on access."),
  );
  input.focus();
}
function setup() {
  if (!data.connections) throw Error("Connection management access required.");
  if (page.name !== "Test") {
    const [urlField, url] = inputField(
      "MCP URL",
      "https://…",
      "url",
      page.url || "",
    );
    const [slugField, slug] = inputField(
      "Short name",
      "reports",
      "text",
      page.slug || "",
    );
    const more = box(""),
      detector = box(""),
      popular = box("");
    const grid = box("brandgrid");
    for (const t of data.templates) {
      const b = named(
        button("", () => preset(t), "picker-service"),
        t.name,
      );
      b.append(glyph(markFor(t.url)), t.name);
      grid.append(b);
    }
    grid.append(
      named(
        button(
          "Custom server",
          () => {
            page.custom = true;
            draw();
            url.focus();
          },
          "picker-service",
          "server",
        ),
        "Custom server",
      ),
    );
    popular.append(section("Popular services"), grid);
    slug.oninput = () => {
      page.slug = slug.value;
    };
    url.oninput = () => {
      page.url = url.value;
      draw();
    };
    function draw() {
      const address = url.value.trim(),
        detected = markFor(address);
      const symbol = page.icon && page.icon !== "auto" ? page.icon : detected;
      popular.hidden = !!address || page.custom;
      more.hidden = !popular.hidden;
      detector.replaceChildren(
        glyph(symbol),
        box(
          "grow",
          tag("strong", brandIndex.names[detected] || "Custom MCP server"),
          tag("small", "Verify the server address."),
        ),
        button("Icon", () => go("Icons"), "btn", "pencil"),
      );
      detector.className = "detector";
      if (!page.slug) slug.value = detected === "generic" ? "" : detected;
    }
    more.append(
      detector,
      slugField,
      note(
        "Icons identify known hosts only. Enter an HTTPS MCP address without credentials, query or fragment.",
      ),
    );
    const proceed = primary("Continue", () => {
      let u;
      try {
        u = new URL(url.value.trim());
      } catch {
        throw Error("Enter a full MCP URL.");
      }
      const local =
        u.protocol === "http:" &&
        ["localhost", "127.0.0.1", "[::1]"].includes(u.hostname);
      if (
        (u.protocol !== "https:" && !local) ||
        u.username ||
        u.password ||
        u.search ||
        u.hash
      )
        throw Error("Enter an HTTPS address without credentials or a query.");
      if (!/^[a-z][a-z0-9_-]*$/.test(slug.value))
        throw Error("Choose a short lowercase name.");
      const name = brandIndex.names[markFor(u.href)] || slug.value;
      return go("Test", {
        service: {
          slug: slug.value,
          url: u.href,
          name,
          icon: page.icon || "auto",
        },
      });
    });
    view.append(
      h1("Add a connection"),
      p("Choose a service or paste its MCP server address."),
      urlField,
      more,
      popular,
      actions(button("Cancel", dismiss), proceed),
    );
    draw();
    url.focus();
    return;
  }
  const { service: s, result } = page;
  const branding = s.icon === "auto" ? markFor(s.url) : s.icon;
  view.append(
    h1("Connect " + s.name),
    box(
      "linkpath",
      glyph(branding, "big"),
      box("linking", tag("i"), tag("i"), tag("i")),
      image("Link"),
    ),
    box(
      "center",
      tag("h2", "Read-only test"),
      p("Check the provider before saving. No external client is required."),
    ),
    facts(["Server", s.url], ["Name", s.slug], ["Workspace", workspace()]),
  );
  if (!result) {
    view.append(
      note(
        "Link reads provider metadata or lists tools. It won’t run a tool or change any client files.",
      ),
      actions(
        button("Go back", back),
        primary(
          "Test connection",
          async () => {
            const result = await api("discover", { slug: s.slug, url: s.url });
            await show({ ...page, result });
          },
          "play",
        ),
      ),
    );
    return;
  }
  if (result.needsSignIn)
    view.append(
      section("Sign-in required"),
      facts(
        ["Issuer", result.issuer],
        ["Registration", result.registration],
        ["Scope", result.scope],
      ),
    );
  else
    view.append(
      section("Tool catalog"),
      box(
        "quote",
        tag("b", count(result.toolCount, "tool") + " available"),
        p(result.tools.join(", ")),
      ),
    );
  if (result.registration === "manual") {
    view.append(
      note("Ask an operator to configure a private registration file."),
    );
    return;
  }
  const register = tag("input");
  register.type = "checkbox";
  const submit = primary(
    data.library.shared ? "Submit for review" : "Save connection",
    async () => {
      const response = await api("add", {
        slug: s.slug,
        label: s.name,
        url: s.url,
        reviewed: result.reviewDigest,
        register: register.checked,
      });
      if (response.pending)
        return completed(
          "Awaiting independent review",
          "Another reviewer must approve this connection.",
        );
      if (!response.saved)
        throw Error("Check the current service before retrying.");
      // Leave the submit screen immediately. No retry of a successful write.
      const base = topPage("Connections");
      await show(base);
      await snapshot();
      if (s.icon !== "auto") {
        await library("icon", { address: response.address, icon: s.icon });
        await snapshot();
      }
      await show(base);
      return go("Connection saved", {
        address: response.address,
        location: response.location,
      });
    },
  );
  if (result.registration === "dynamic") {
    submit.disabled = true;
    register.onchange = () => {
      submit.disabled = !register.checked;
    };
    view.append(
      group(
        "label",
        "line",
        register,
        "Allow Link to register this provider client.",
      ),
    );
  }
  if (data.library.shared)
    view.append(
      note(
        "A different reviewer must approve this connection. Client setup remains optional.",
      ),
    );
  view.append(actions(button("Go back", back), submit));
}
