// The only image sources are bundled marks. Responses, user-entered URLs
// and reported client names enter the document through text nodes.
const $ = (selector) => document.querySelector(selector);
const work = $("#work"),
  main = $("#view"),
  statusBar = $("#status"),
  sheet = $("#sheet"),
  palette = $(".palette");
const bottom = $(".bottomnav"),
  toolbar = $(".webhead");
let view = main,
  notice = statusBar,
  adminMode = false,
  adminData = null;
const csrf = $('meta[name="link-csrf"]').content;
const tabs = [
  "Home",
  "Connections",
  "Skills",
  "Clients",
  "Approvals",
  "Activity",
  "Settings",
];
const mainTabs = tabs.slice(1, 6),
  teamTabs = [
    "Teams",
    "People",
    "Services",
    "Shared skills",
    "Review queue",
    "Team activity",
  ];
const clientList = [
  ["codex", "Codex"],
  ["claudecode", "Claude Code"],
  ["cursor", "Cursor"],
  ["vscode", "VS Code"],
  ["claude", "Claude Desktop"],
  ["geminicli", "Gemini CLI"],
  ["antigravity", "Antigravity"],
  ["zed", "Zed"],
  ["windsurf", "Windsurf"],
  ["opencode", "OpenCode"],
];
const symbol = {
  Home: "house",
  Connections: "plug",
  Skills: "layers",
  Clients: "monitor",
  Approvals: "shield-check",
  Activity: "activity",
  Settings: "settings-2",
  Teams: "users-round",
  People: "user-round",
  Services: "plug",
  "Shared skills": "book-open",
  "Review queue": "shield-user",
  "Team activity": "activity",
  help: "circle-question-mark",
  back: "chevron-left",
  right: "chevron-right",
  arrow: "arrow-right",
  out: "log-out",
  person: "user-round",
  terminal: "square-terminal",
  refresh: "refresh-cw",
  tool: "code-xml",
  warning: "triangle-alert",
  filter: "list-filter",
  close: "x",
  updown: "chevrons-up-down",
  more: "ellipsis",
};
const drafts = new Map(),
  recent = [];
const mobile = matchMedia("(max-width:700px)");
const systemLight = matchMedia("(prefers-color-scheme: light)");
let data,
  page,
  deadline,
  ended = false,
  busy = false,
  addressChanged = false,
  sequence = 0,
  detailsOn = preference("details") === "on";
function preference(key, value) {
  // Only the theme and presentation preference persist between sessions.
  try {
    if (value != null) localStorage.setItem("link." + key, value);
    return localStorage.getItem("link." + key);
  } catch {
    return null;
  }
}
function appearance() {
  const theme = preference("theme");
  document.documentElement.dataset.theme =
    theme || (systemLight.matches ? "light" : "dark");
}
appearance();
systemLight.addEventListener("change", appearance);

function tag(name, text = "", cls = "") {
  const el = document.createElement(name);
  if (cls) el.className = cls;
  if (text != null) el.textContent = String(text);
  return el;
}
function group(name, cls, ...nodes) {
  const el = tag(name, "", cls);
  el.append(...nodes.filter((n) => n != null));
  return el;
}
const box = (cls, ...nodes) => group("div", cls, ...nodes);
const span = (text, cls = "") => tag("span", text, cls);
const p = (text, cls = "context") => tag("p", text, cls);
const note = (text) => p(text, "note");
const h1 = (text) => tag("h1", text);
const section = (text) => tag("h2", text, "grouptitle");
const actions = (...nodes) => box("actions", ...nodes);
const word = (s = "") => s.charAt(0).toUpperCase() + s.slice(1);
const count = (n, unit) => `${n} ${unit}${n === 1 ? "" : "s"}`;
const time = (ms) =>
  ms
    ? new Date(ms).toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
      })
    : "Unknown";
const dateTime = (ms) =>
  ms
    ? new Date(ms).toLocaleString([], {
        dateStyle: "medium",
        timeStyle: "short",
      })
    : "Unavailable";
const asText = (v) => (typeof v === "string" ? v : JSON.stringify(v, null, 2));
const pretty = (s) => word(s.replace(/[_-]+/g, " "));
const matches = (query, ...terms) => {
  const text = terms.join(" ").toLowerCase();
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .every((w) => text.includes(w));
};
function image(key, size = 16) {
  const shape = Object.hasOwn(symbol, key) ? symbol[key] : key;
  const el = tag("template");
  // Static, reviewed Lucide paths and Link wordmark. No server-supplied SVG.
  el.innerHTML =
    key === "Link"
      ? '<svg width="26" height="26" viewBox="0 0 32 32" fill="none"><rect width="32" height="32" rx="8" fill="var(--ink)"/><path d="M4 8h7l8 8m-15 0h24M4 24h7l8-8" stroke="var(--canvas)" stroke-width="3.3" stroke-linejoin="round"/></svg>'
      : '<svg class="ui" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75">' +
        (Object.hasOwn(icons, shape) ? icons[shape] : icons.server) +
        "</svg>";
  const svg = el.content.firstElementChild;
  svg.setAttribute("aria-hidden", "true");
  if (key !== "Link") {
    svg.setAttribute("width", size);
    svg.setAttribute("height", size);
  }
  return svg;
}
function glyph(key, cls = "") {
  if (Object.hasOwn(art, key)) {
    const img = tag("img", "", "logo");
    img.alt = "";
    img.draggable = false;
    img.width = img.height = cls === "big" ? 28 : 23;
    img.src = "data:image/png;base64," + art[key];
    return group("span", "badge " + cls, img);
  }
  return group("span", "tile " + cls, image(key, 18));
}
function title(text, subtitle, action) {
  return box(
    "titlearea" + (action ? " ctitle" : ""),
    box("grow", h1(text), subtitle ? p(subtitle) : null),
    action,
  );
}
function badge(text, tone = "") {
  return span(text, "pip " + tone);
}
function hero(key, title, subtitle) {
  return box(
    "detailhero",
    glyph(key, "big"),
    box("grow", tag("h2", title), tag("small", subtitle)),
  );
}
function inputField(label, placeholder = "", type = "text", value = "") {
  const input = named(tag(type === "textarea" ? "textarea" : "input"), label);
  if (type !== "textarea") input.type = type;
  input.placeholder = placeholder;
  input.value = value;
  input.autocomplete = "off";
  input.spellcheck = false;
  return [group("label", "field", span(label, "fieldname"), input), input];
}
function chooseField(label, choices, value) {
  const el = named(tag("select"), label);
  for (const [id, name] of choices) el.append(new Option(name, id));
  if (value != null) el.value = value;
  return el;
}
function frame(...items) {
  return box("frame", ...items);
}
const library = (action, payload = {}) =>
  api("library", { input: { ...payload, action } });
function named(el, label) {
  el.setAttribute("aria-label", label);
  return el;
}
function link(label, href, cls = "") {
  const el = tag("a", label, cls);
  el.href = href;
  el.rel = "noreferrer";
  return el;
}
function button(label, fn, cls = "action", symbol) {
  const b = tag(
    "button",
    label,
    cls
      .replace("action primary", "solid")
      .replace("action danger", "danger")
      .replace(/\baction\b/, "btn")
      .replace(/\bround\b/, "quiet sq"),
  );
  b.type = "button";
  if (symbol) b.prepend(image(symbol, 15));
  b.onclick = () => run(fn, b);
  return b;
}
const primary = (label, fn, symbol) =>
  button(label, fn, "action primary", symbol);
function iconButton(label, symbol, fn, cls = "round") {
  const b = named(button("", fn, cls), label);
  b.title = label;
  b.append(image(symbol, 17));
  return b;
}
function row(key, title, subtitle, fn, opts = {}) {
  const r = fn ? button("", fn, "card row") : box("card row");
  if (opts.active) r.classList.add("active");
  if (opts.label) named(r, opts.label);
  if (key) r.append(glyph(key));
  if (opts.kind) r.append(span(opts.kind, "kind"));
  r.append(
    group(
      "span",
      "grow",
      tag("strong", title, "ell"),
      subtitle ? tag("small", subtitle, opts.dim || "") : null,
    ),
  );
  if (opts.tag)
    r.append(
      badge(
        opts.tag,
        opts.tone === "ok"
          ? "green"
          : opts.tone === "warn"
            ? "amber"
            : opts.tone || "",
      ),
    );
  if (fn) r.append(image("right", 15));
  return r;
}
function facts(...items) {
  const dl = tag("dl", "", "facts");
  for (const [k, v] of items) {
    if (v === null || v === undefined || v === "") continue;
    dl.append(
      box(
        "pair",
        tag("dt", k),
        group("dd", "", v instanceof Node ? v : asText(v)),
      ),
    );
  }
  return dl;
}
function technical(title, value, open = detailsOn) {
  const d = group(
    "details",
    "",
    tag("summary", title),
    tag("pre", asText(value)),
  );
  d.open = open;
  return d;
}
function banner(message, error = false) {
  notice.hidden = !message;
  notice.className = error ? "error" : "";
  notice.textContent = message || "";
  if (message) (sheet.open ? view : work).scrollTop = 0;
}
function feedback(message) {
  recent.unshift({ operation: message, timeMs: Date.now() });
  recent.splice(50);
  banner(message);
}
function out(message) {
  ended = true;
  clearTimeout(deadline);
  data = page = null;
  drafts.clear();
  recent.length = 0;
  palette.close();
  palette.replaceChildren();
  closeSheet();
  adminData = null;
  adminMode = false;
  for (const el of [toolbar, bottom]) {
    el.hidden = true;
    el.replaceChildren();
  }
  banner("");
  view.replaceChildren(
    box(
      "signin",
      box("wordmark", image("Link"), "Link"),
      h1(message),
      p("Sign in to continue with this gateway."),
      link("Sign in", "/session", "action primary"),
    ),
  );
  document.title = message + " · Link";
  work.focus();
}
function expiry() {
  clearTimeout(deadline);
  if (!data || ended) return;
  const left = data.sessionExpires - Date.now();
  if (left <= 0) out("Session ended");
  else deadline = setTimeout(expiry, Math.min(left, 30000));
}
async function request(url, method, body) {
  const headers = { "x-link-console": csrf };
  if (typeof body === "string") headers["content-type"] = "application/json";
  const resp = await fetch(url, {
    method,
    body,
    headers,
    cache: "no-store",
    mode: "same-origin",
    redirect: "error",
  });
  if (resp.status === 401) out("Session ended");
  if (ended) throw Error("Session ended");
  if (resp.status === 409) throw Error("conflict");
  if (resp.status === 410)
    throw Error(
      "This request is no longer available. Check its outcome in Activity.",
    );
  if (resp.status === 403)
    throw Error("Permission denied. Reload to check your current access.");
  if (resp.status === 503)
    throw Error(
      "The outcome is uncertain. Check the provider before retrying.",
    );
  if (
    !resp.ok ||
    !resp.headers.get("content-type")?.includes("application/json")
  )
    throw Error(
      "Could not complete this action. Check your input and current access.",
    );
  return resp.json();
}
const api = (action, input = {}) =>
  request("/console/api", "POST", JSON.stringify({ ...input, action }));
async function run(fn, control) {
  if (ended || busy || control?.disabled) return;
  busy = true;
  banner("");
  work.setAttribute("aria-busy", "true");
  if (control) control.disabled = true;
  try {
    await fn();
  } catch (err) {
    if (ended) return;
    const message =
      err instanceof TypeError
        ? "Check your connection. Your changes have not been retried."
        : err.message === "conflict"
          ? "This item changed. Reload and review it again."
          : err.message;
    banner(message, true);
    notice.append(button("Reload", reload));
  } finally {
    if (control) control.disabled = false;
    work.removeAttribute("aria-busy");
    busy = false;
    if (addressChanged) followHistory();
  }
}
function snapshot() {
  return api("home").then((s) => {
    if (ended) return;
    // A revoked skill must not be reachable through a cached draft.
    for (const name of drafts.keys())
      if (!s.publish || !s.skills.some((k) => k.name === name))
        drafts.delete(name);
    data = s;
    if (!s.library.admin) {
      adminMode = false;
      adminData = null;
    }
    expiry();
  });
}
function workspace() {
  if (!data.library.shared) return "Personal";
  const host = new URL(data.server).hostname;
  return /^[a-z]/i.test(host) && host !== "localhost"
    ? word(host.split(".")[0])
    : "Team " + data.workspace.slice(-6);
}
function providerStart(url) {
  const u = new URL(url, location.origin);
  if (u.origin !== location.origin || !u.pathname.startsWith("/oauth/start/"))
    throw Error("This sign-in link is no longer available.");
  location.assign(u.href);
}
function allowed(tab) {
  if (teamTabs.includes(tab))
    return (
      data.library.admin &&
      adminMode &&
      (data.library.owner || ["People", "Teams"].includes(tab))
    );
  return tab !== "Approvals" || data.review;
}
function navLink(tab, small = false) {
  const active = tab === page.tab;
  const a = named(
    link(
      "",
      "#" + tab.toLowerCase().replaceAll(" ", "-"),
      (small ? "mnav" : "tab") + (active ? " on" : ""),
    ),
    tab,
  );
  const name = group("span", "nav-label", span(tab));
  name.dataset.measure = tab;
  a.append(image(tab), name);
  if (active) a.setAttribute("aria-current", "page");
  if (["Approvals", "Review queue"].includes(tab) && data.requests.length)
    a.append(span(data.requests.length, "count"));
  a.onclick = (e) => {
    if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    e.preventDefault();
    run(() => root(tab));
  };
  return a;
}
function chrome() {
  const links = (adminMode ? teamTabs : mainTabs).filter(allowed);
  const logo = button(
    "Link",
    () => root(adminMode ? "Teams" : "Connections"),
    "brand",
  );
  logo.prepend(image("Link"));
  const brand = box("cluster", logo);
  if (data.library.shared) {
    const identity = button(
      workspace() + (adminMode ? " Admin" : ""),
      () => go("Gateway & session"),
      "identityaction",
    );
    const label = identity.textContent;
    identity.title = label;
    const display = span(label, "ell");
    if (/^Team [0-9a-f]{6}$/.test(label)) {
      display.replaceChildren(
        span("Team ", "workspace-prefix"),
        label.slice(5),
      );
      named(identity, label);
    }
    identity.replaceChildren(display, image("updown", 13));
    brand.append(span("", "slash"), identity);
  }
  const find = named(button("", search, "btn jump"), "Find anything");
  find.append(
    image("search"),
    span("Find anything", "grow"),
    tag("kbd", /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘ K" : "Ctrl K"),
  );
  const profile = named(
    button(
      Array.from(data.subject).slice(0, 2).join("").toUpperCase(),
      () => go("My profile"),
      "face" + (adminMode ? " owner" : ""),
    ),
    "Your profile",
  );
  const nav = group("nav", "nav", ...links.map((t) => navLink(t)));
  named(nav, "Main");
  if (adminMode)
    nav.append(
      button("Exit admin", exitAdmin, "linkbtn exitadmin", "arrow-left"),
    );
  toolbar.replaceChildren(
    box(
      "tophead",
      brand,
      box(
        "cluster",
        find,
        iconButton(
          "Help and shortcuts",
          "help",
          () => go("Help & shortcuts"),
          "quiet sq helpicon",
        ),
        iconButton(
          "Switch appearance",
          document.documentElement.dataset.theme === "light" ? "moon" : "sun",
          toggleTheme,
          "quiet sq appearance",
        ),
        iconButton(
          "Settings",
          "Settings",
          () => root("Settings"),
          "quiet sq gear",
        ),
        profile,
      ),
    ),
    nav,
  );
  const more = button(
    "More",
    () => go("More"),
    "mnav" + (links.slice(0, 4).includes(page.tab) ? "" : " on"),
  );
  more.prepend(image("more", 20));
  bottom.replaceChildren(
    ...links.slice(0, 4).map((t) => navLink(t, true)),
    more,
  );
  toolbar.hidden = bottom.hidden = false;
}
function toggleTheme() {
  const next =
    document.documentElement.dataset.theme === "light" ? "dark" : "light";
  preference("theme", next);
  document.documentElement.dataset.theme = next;
  chrome();
  if (page.name === "Settings") return show(page);
}
function closeSheet() {
  if (sheet.open) sheet.close();
  sheet.replaceChildren();
  view = main;
  notice = statusBar;
}
function layer(page) {
  const isRoot =
    !page.parent ||
    (page.name === page.tab && page.parent.name === "Home") ||
    page.name === "Done";
  if (isRoot) {
    closeSheet();
    return;
  }
  const drawer = [
    "Service",
    "Skill",
    "Account",
    "Tool",
    "Edit",
    "Compare",
    "Review",
    "Team",
    "Person",
    "Team access",
    "Permissions",
    "Effective access",
  ].includes(page.name);
  sheet.className = drawer
    ? "drawer" +
      (["Compare", "Edit", "Skill"].includes(page.name) ? " compare-sheet" : "")
    : ["Setup", "Icons"].includes(page.name)
      ? "widebox"
      : "";
  sheet.setAttribute("aria-label", page.name);
  const head = box(
    "modalhead",
    iconButton("Back", "back", back, "quiet sq"),
    tag("h2", page.name),
    iconButton("Close", "close", dismiss, "quiet sq"),
  );
  notice = box("flash");
  notice.setAttribute("role", "status");
  notice.hidden = true;
  view = box("modalbody");
  sheet.replaceChildren(head, notice, view);
  if (!sheet.open) sheet.showModal();
  head.querySelector("button:last-child").focus({ preventScroll: true });
}
async function dismiss() {
  let target = page;
  while (
    target.parent &&
    !(target.name === target.tab && target.parent.name === "Home")
  )
    target = target.parent;
  if (target.name === "Home" && page.tab !== "Home") target = topPage(page.tab);
  history.replaceState(
    null,
    "",
    "#" + target.tab.toLowerCase().replaceAll(" ", "-"),
  );
  await show(target);
}
sheet.addEventListener("cancel", (e) => {
  e.preventDefault();
  run(back);
});
function finishSheet() {
  if (!sheet.open) return;
  const heading = view.querySelector(":scope > h1");
  if (heading) {
    const title = sheet.querySelector(".modalhead h2");
    heading.className = "sheettitle";
    title.replaceWith(heading);
    sheet.setAttribute("aria-label", heading.textContent);
  }
  const buttons = view.querySelector(":scope > .actions:last-child");
  if (buttons) {
    buttons.className = "modalfoot";
    sheet.append(buttons);
  }
}

// Only top-level names go into new history entries. Never store review URLs,
// form nonces, search queries, service endpoints or drafts in browser history.
function topPage(tab, options = {}) {
  if (!allowed(tab)) tab = "Home";
  return {
    name: tab,
    tab,
    parent: tab === "Home" ? null : { name: "Home", tab: "Home" },
    ...options,
  };
}
async function root(tab, options = {}) {
  await snapshot();
  if (ended) return;
  if (mainTabs.includes(tab)) adminMode = false;
  if (adminMode && teamTabs.includes(tab)) adminData = await library("admin");
  const next = topPage(tab, options);
  const hash = "#" + next.tab.toLowerCase().replaceAll(" ", "-");
  if (location.hash !== hash) history.pushState(null, "", hash);
  await show(next);
}
async function fromAddress() {
  await snapshot();
  if (ended) return;
  const [section, id] = location.hash.slice(1).split("/");
  const tab =
    tabs.find((t) => section === t.toLowerCase()) ||
    (section === "requests"
      ? "Approvals"
      : section === "more"
        ? "More"
        : "Connections");
  const base = topPage(tab);
  if (id) {
    let name;
    try {
      name = decodeURIComponent(id);
    } catch {
      return show(base);
    }
    if (tab === "Connections") {
      if (name === "add" && data.connections)
        return show({ name: "Setup", tab, parent: base });
      if (data.servers.some((s) => s.address === name))
        return show({ ...base, name: "Service", address: name, parent: base });
    }
    if (tab === "Skills" && data.skills.some((s) => s.name === name))
      return show({ name: "Skill", key: name, tab, parent: base });
  }
  return show(base);
}
function go(name, opts = {}) {
  if (
    name === page.name &&
    [
      "Switch workspace",
      "Gateway & session",
      "Help & shortcuts",
      "Sign out",
    ].includes(name)
  )
    return back();
  const next = {
    name,
    tab: tabs.includes(name) ? name : page.tab,
    parent: page,
    ...opts,
    step: ++sequence,
    pushed: true,
  };
  history.pushState({ step: next.step }, "", "#" + next.tab.toLowerCase());
  return show(next);
}
async function reload() {
  if (!page) return fromAddress();
  await snapshot();
  if (ended) return;
  if (adminMode && data.library.admin && teamTabs.includes(page.tab))
    adminData = await library("admin");
  return show(topPage(page.tab));
}
function back() {
  if (!page?.parent) return;
  if (page.pushed && history.state?.step === page.step) {
    history.back();
    return;
  }
  const to = page.parent;
  if (page.tab !== to.tab)
    history.replaceState(null, "", "#" + to.tab.toLowerCase());
  return show(to);
}
async function show(next) {
  if (ended) return;
  palette.close();
  const first = !page;
  page = allowed(next.tab) ? next : topPage("Home");
  page.step ??= ++sequence;
  if (history.state?.step !== page.step)
    history.replaceState({ step: page.step }, "");
  chrome();
  document.title = page.name + " · Link";
  work.dataset.page = page.name;
  banner("");
  const nextLayer =
    page.parent && !(page.name === page.tab && page.parent?.name === "Home");
  if (nextLayer && !main.querySelector("h1")) {
    view = main;
    if (page.tab === "Connections") connections();
    else main.replaceChildren(h1(page.tab));
  }
  layer(page);
  view.replaceChildren();
  if (!sheet.open) {
    work.scrollTop = 0;
    if (!first) work.focus({ preventScroll: true });
  }
  try {
    await renderPage();
  } finally {
    if (!ended) finishSheet();
  }
}
async function renderPage() {
  switch (page.name) {
    case "Home":
      return home();
    case "Connections":
      return connections();
    case "Setup":
    case "Custom server":
    case "Test":
    case "Connection saved":
    case "Connection test":
    case "Service":
    case "Account":
    case "Tool":
    case "Icons":
    case "Options":
    case "Filter":
    case "Tool permissions":
    case "Review access":
      return connectionPage();
    case "Clients":
    case "Any MCP client":
    case "Setup guides":
    case "Guide":
    case "Client activity":
      return clientsPage();
    case "Approvals":
      return approvals();
    case "New skill":
      return newSkill();
    case "Share a copy":
    case "Import a copy":
    case "Review copy":
      return skillCopy();
    case "Teams":
    case "People":
    case "Services":
    case "Shared skills":
    case "Team activity":
    case "Review queue":
    case "Team":
    case "Person":
    case "Team access":
    case "Permissions":
    case "Effective access":
    case "Team change":
    case "Provision account":
    case "Invitation":
    case "Team skill":
    case "New team":
    case "Add person":
      return teamPage();
    case "Review":
    case "Confirm":
      return review();
    case "Skills":
    case "Skill":
    case "Edit":
    case "Compare":
    case "Retire":
      return skills();
    case "Activity":
      return activity();
    case "Settings":
      return settings();
    case "Done":
      return done();
    case "Paired devices":
      view.append(
        h1("Paired devices"),
        p("Devices and profiles authorized on this gateway."),
      );
      for (const device of data.agents)
        view.append(
          row(
            "laptop",
            device.name,
            device.subject + " · " + device.profile,
            () => go("Device", { device }),
            { tag: device.current ? "This device" : "Paired" },
          ),
        );
      if (!data.agents.length) view.append(note("No devices visible."));
      return;
    case "Device": {
      const d = page.device;
      view.append(
        h1(d.name),
        p("Paired device"),
        facts(
          ["Member", d.subject],
          ["Profile", d.profile],
          ["Expires", dateTime(d.expiresAt * 1000)],
        ),
        note("Device access follows the profile and grants on this gateway."),
      );
      return;
    }
    case "More":
    case "My profile": {
      const links = (adminMode ? teamTabs : mainTabs).filter(allowed);
      view.append(h1(page.name), p(data.subject + " · " + workspace()));
      const list = frame();
      if (page.name === "More")
        for (const name of links.slice(4))
          list.append(row(name, name, "", () => go(name), { label: name }));
      if (data.library.shared)
        list.append(
          row(
            "laptop",
            "Paired devices",
            data.profile,
            () => go("Paired devices"),
            { label: "Paired devices" },
          ),
        );
      list.append(
        row("Settings", "Settings", "", () => go("Settings"), {
          label: "Settings",
        }),
        row("updown", "Switch workspace", "", () => go("Switch workspace")),
        row(
          "person",
          "Gateway & session",
          new URL(data.server).host,
          () => go("Gateway & session"),
          { label: "Gateway & session" },
        ),
        row("help", "Help & shortcuts", "", () => go("Help & shortcuts")),
      );
      if (data.library.admin)
        list.append(
          adminMode
            ? row("arrow-left", "Exit admin", "", exitAdmin)
            : row("shield-user", "Team administration", "", enterAdmin),
        );
      list.append(row("out", "Sign out", "", () => go("Sign out")));
      view.append(list);
      return;
    }
    case "Switch workspace":
      return switchWorkspace();
    case "Gateway & session":
      view.append(
        h1("Gateway & session"),
        p("Signed in to " + workspace()),
        facts(
          ["Gateway", data.server],
          ["Workspace", data.workspace],
          ["Signed in as", data.subject],
          ["Role", word(data.role)],
          ["Profile", data.profile],
          ["Session ends", dateTime(data.sessionExpires)],
        ),
        note(
          "To switch workspaces, sign in at the other gateway with a one-time code for that workspace.",
        ),
        actions(
          primary("Switch workspace", () => go("Switch workspace")),
          button("Check access", async () => {
            await snapshot();
            await show(page);
            banner("Access checked");
          }),
          button("Sign out", () => go("Sign out"), "action danger"),
        ),
      );
      return;
    case "Sign out":
      view.append(
        h1("Sign out of Link?"),
        p(
          "This ends your session on " +
            new URL(data.server).host +
            ". Your other devices stay connected.",
        ),
        drafts.size
          ? box(
              "quote",
              tag("b", "You have unsent changes"),
              p("Signing out discards your drafts in this tab."),
            )
          : note("You’ll need a new one-time code to sign in again."),
        actions(
          primary("Confirm sign out", async () => {
            await api("logout");
            out("Signed out");
          }),
          button("Go back", back),
        ),
      );
      return;
    case "Help & shortcuts":
      view.append(
        h1("Help & shortcuts"),
        p("Link · " + workspace()),
        facts(
          ["Find anything", "⌘ K, Ctrl K or /"],
          ["Open a section", "1 Overview · 2–7 Connections through Settings"],
          ["Move selection", "↑ or ↓"],
          ["Open selection", "Enter"],
          ["Go back", "Esc"],
          ["Shortcuts", "?"],
        ),
      );
      view.append(
        note(
          "Updates here affect the gateway. Check local skill copies with mlink skills status on your computer.",
        ),
        actions(
          link(
            "Setup and recovery guide",
            "https://github.com/novnski/link/blob/main/docs/operations.md",
            "action",
          ),
        ),
      );
  }
}
function switchWorkspace() {
  const form = tag("form", "", "panel"),
    label = tag("label", "Workspace address"),
    input = tag("input");
  input.type = "url";
  input.placeholder = "https://link.example.org";
  input.id = "workspace-address";
  input.required = true;
  input.autocomplete = "off";
  input.spellcheck = false;
  label.htmlFor = input.id;
  const confirm = box(""),
    check = tag("button", "Check address", "action primary");
  check.type = "submit";
  form.append(label, input, actions(check), confirm);
  input.oninput = () => {
    confirm.replaceChildren();
    banner("");
  };
  form.onsubmit = (e) => {
    e.preventDefault();
    run(() => {
      const target = new URL(input.value.trim());
      if (
        target.protocol !== "https:" ||
        target.username ||
        target.password ||
        target.pathname !== "/" ||
        target.search ||
        target.hash
      )
        throw Error(
          "Use the gateway’s HTTPS address without a path, credentials or a query.",
        );
      if (target.hostname === location.hostname)
        throw Error("Use a different hostname for another workspace.");
      // A user-confirmed navigation is the only request to the other host.
      // Keep the active session, drafts, and sign-in codes on their own origin.
      const visit = link(
        "Open workspace",
        target.origin + "/console",
        "action primary",
      );
      visit.target = "_blank";
      visit.rel = "noopener noreferrer";
      confirm.replaceChildren(
        box(
          "quote",
          tag("b", target.host),
          p("Verify this address before signing in. It opens in a new tab."),
        ),
        actions(visit),
      );
    }, check);
  };
  view.append(
    h1("Switch workspace"),
    p("Connections and permissions stay separate."),
    section("Current workspace"),
    row(
      "check",
      workspace(),
      new URL(data.server).host + " · " + data.subject,
      () => go("Gateway & session"),
      { active: true, tag: "Current", tone: "ok" },
    ),
    section("Another gateway"),
    form,
    note(
      "Open a trusted server and sign in there. This tab keeps its own session and drafts.",
    ),
  );
}
function settings() {
  const light = document.documentElement.dataset.theme === "light";
  const toggle = row(
    "tool",
    "Show technical details",
    "Include tool paths, provider metadata and policy sources.",
    () => {
      detailsOn = !detailsOn;
      preference("details", detailsOn ? "on" : "off");
      return show(page);
    },
    { tag: detailsOn ? "On" : "Off", label: "Show technical details" },
  );
  toggle.setAttribute("aria-pressed", String(detailsOn));
  view.append(
    h1("Settings"),
    p("Preferences for this browser."),
    section("Appearance"),
    row(
      light ? "moon" : "sun",
      "Appearance",
      "Switch between dark and light.",
      toggleTheme,
      { tag: light ? "Light" : "Dark" },
    ),
    toggle,
    section("Workspace"),
    row(
      "person",
      "Gateway & session",
      data.subject + " · " + data.profile,
      () => go("Gateway & session"),
    ),
    row("help", "Help & shortcuts", "", () => go("Help & shortcuts")),
  );
  view.append(technical("Artwork and font licenses", credits, false));
}
function done() {
  view.append(
    box("heroicon", image(page.warning ? "warning" : "check", 34)),
    h1(page.title),
    p(page.subtitle),
  );
  const buttons = actions();
  if (page.next)
    buttons.append(primary("Connect account", () => providerStart(page.next)));
  buttons.append(
    primary(
      page.tab === "Approvals" ? "View approvals" : "Return to " + page.tab,
      () => root(page.tab),
    ),
    button("Connections", () => root("Connections")),
  );
  view.append(buttons);
}
async function completed(title, subtitle, opts = {}) {
  const tab = page.tab;
  recent.unshift({ operation: title, timeMs: Date.now() });
  // A successful write must never become retryable just because a reload fails.
  await show({ name: "Done", tab, parent: null, title, subtitle, ...opts });
  await snapshot();
  if (!ended) chrome();
}
function home() {
  const alerts = [];
  if (data.requests.length > 1) {
    alerts.push(
      row(
        "Approvals",
        "Review " + count(data.requests.length, "request"),
        "Check what agents want to do before they run.",
        () => root("Approvals"),
        { tag: "Review", cta: true, active: true },
      ),
    );
  } else if (data.requests.length) {
    const req = data.requests[0];
    const title =
      req.category === "request"
        ? "Review a " + (req.service || "tool") + " request"
        : "Review " + req.title;
    alerts.push(
      row(
        req.service || "Approvals",
        title,
        req.subject + " · " + requestName(req),
        () => openReview(req),
        { tag: "Review", active: !alerts.length, cta: true },
      ),
    );
  }
  for (const s of data.servers.filter(needsAttention)) {
    const login = s.auth.canRefresh && needsLogin(s);
    alerts.push(
      row(
        brandFor(s),
        (login ? "Reconnect " : "Check ") + s.label,
        authHint(s),
        () => go("Service", { address: s.address, tab: "Connections" }),
        {
          tag: login ? "Sign in" : "Inspect",
          tone: "warn",
          active: !alerts.length,
          cta: true,
        },
      ),
    );
  }
  const start = data.connections && !data.servers.length;
  view.append(
    h1("Welcome" + (start ? "" : " back") + ", " + data.subject),
    p(
      alerts.length
        ? alerts.length === 1
          ? "One thing needs your attention."
          : (alerts.length === 2 ? "Two" : alerts.length) +
            " things need your attention."
        : start
          ? "Let’s connect your first service."
          : "Everything is up to date.",
    ),
  );
  if (alerts.length) view.append(section("Needs attention"), ...alerts);
  else if (start)
    view.append(
      section("Get started"),
      row(
        "plus",
        "Add your first connection",
        "Add a service and run a read-only test. Set up a client whenever you’re ready.",
        () => go("Setup", { tab: "Connections" }),
        { active: true, cta: true, tag: "Set up" },
      ),
    );
  else if (recent.length)
    view.append(
      section("Latest update"),
      row(
        "check",
        recent[0].operation,
        "Recorded at " + time(recent[0].timeMs),
        () => root("Activity"),
        { active: true, tag: "View", tone: "ok" },
      ),
    );
  else
    view.append(
      section("Workspace"),
      row(
        "check",
        "You’re all caught up",
        "No pending reviews or connections need your attention.",
        null,
        { tag: "Up to date", tone: "ok" },
      ),
    );
  view.append(
    section("What would you like to do?"),
    row(
      "Connections",
      data.connections ? "Manage connections" : "Browse connections",
      "Check which services your agents can use.",
      () => root("Connections"),
      { tag: count(data.servers.length, "service") },
    ),
    row(
      "Skills",
      "Browse skills",
      "Give agents reusable instructions.",
      () => root("Skills"),
      { tag: count(data.skills.length, "skill") },
    ),
    row(
      "Activity",
      "Check recent activity",
      data.audit
        ? "See what ran and who approved it."
        : "See what changed in this session.",
      () => root("Activity"),
    ),
  );
}
async function activity() {
  const events = data.audit ? (await api("activity")).events : recent;
  if (ended) return;
  view.append(
    box(
      "intro",
      h1("Activity"),
      box("grow"),
      button("Refresh", () => show(page), "action", "refresh"),
    ),
    p(
      data.audit
        ? "The 50 most recent workspace events in the last 90 days."
        : "Changes you made in this tab. Workspace history requires audit access.",
    ),
  );
  if (!events.length) {
    view.append(
      section("No recent activity"),
      note("New events will appear here."),
    );
    return;
  }
  view.append(section(data.audit ? "Workspace history" : "This session"));
  for (const e of events)
    view.append(
      row(
        "Activity",
        e.operation,
        [
          e.subject,
          e.reviewer && "Reviewed by " + e.reviewer,
          dateTime(e.timeMs),
        ]
          .filter(Boolean)
          .join(" · "),
        null,
        { tag: e.outcome },
      ),
    );
}

function searchBox(label, cls = "localfilter") {
  const input = named(tag("input"), label);
  input.type = "search";
  input.placeholder = label;
  input.autocomplete = "off";
  input.spellcheck = false;
  return [box(cls, image("search", 17), input), input];
}
function search() {
  const [field, input] = searchBox("Search", "search"),
    results = box("tight");
  input.placeholder = "Find anything";
  const close = iconButton("Close search", "close", () => palette.close());
  field.append(close);
  const entries = [];
  const add = (kind, key, title, hint, fn, keywords = "") =>
    entries.push({ kind, key, title, hint, fn, keywords });
  for (const req of data.requests)
    add(
      "Request",
      "Approvals",
      requestName(req),
      req.subject + " · " + (req.service || req.title),
      () => openReview(req),
    );
  for (const s of data.servers) {
    add(
      "Connection",
      brandFor(s),
      s.label,
      stateName(s),
      () => go("Service", { address: s.address, tab: "Connections" }),
      s.account + " " + s.address,
    );
    for (const t of s.tools)
      add(
        "Tool",
        "tool",
        toolName(t) + " · " + s.label,
        policy(t),
        () =>
          show({
            name: "Tool",
            tab: "Connections",
            address: s.address,
            path: t.path,
            parent: {
              ...topPage("Connections"),
              name: "Service",
              address: s.address,
              parent: topPage("Connections"),
            },
          }),
        t.path,
      );
  }
  for (const s of data.skills)
    add("Skill", "Skills", s.name, s.description, () =>
      go("Skill", { key: s.name, tab: "Skills" }),
    );
  for (const d of data.agents)
    add("Device", "Clients", d.name, d.subject + " · " + d.profile, () =>
      go("Device", { tab: "Clients", device: d }),
    );
  for (const tab of tabs.filter(allowed))
    add("Page", tab, tab, "", () => root(tab));
  if (data.connections)
    add("Action", "plus", "Add connection", "Discover and save a service", () =>
      go("Setup", { tab: "Connections" }),
    );
  add("Page", "updown", "Switch workspace", workspace(), () =>
    go("Switch workspace"),
  );
  add("Session", "person", "Gateway & session", data.subject, () =>
    go("Gateway & session"),
  );
  let selection = 0,
    rows = [];
  const hint = box("bar");
  hint.setAttribute("role", "status");
  function describe() {
    const item = rows[selection];
    hint.replaceChildren();
    if (!item) return;
    const kind = item.querySelector(".kind").textContent;
    const action =
      kind === "Request" ? "Review request" : "Open " + kind.toLowerCase();
    hint.append(
      tag("b", "↵ " + action),
      span(item.querySelector(".pip")?.textContent || ""),
    );
  }
  function update() {
    selection = 0;
    rows = [];
    for (const entry of entries) {
      if (
        !matches(
          input.value,
          entry.title,
          entry.kind,
          entry.hint,
          entry.keywords,
        )
      )
        continue;
      const r = row(
        entry.key,
        entry.title,
        "",
        () => {
          palette.close();
          return entry.fn();
        },
        { active: !rows.length, kind: entry.kind, tag: entry.hint },
      );
      rows.push(r);
      if (rows.length === 50) break;
    }
    results.replaceChildren(
      section(
        input.value
          ? rows.length === 50
            ? "First 50 matches"
            : rows.length === 1
              ? "1 match"
              : rows.length + " matches"
          : "In this workspace",
      ),
      ...rows,
    );
    if (!rows.length)
      results.append(note("Nothing found. Try a service, tool or skill name."));
    describe();
    results.append(hint);
    palette.scrollTop = 0;
  }
  input.oninput = update;
  input.onkeydown = (e) => {
    if (e.isComposing) return;
    if (e.key === "Escape") {
      e.preventDefault();
      palette.close();
      return;
    }
    if (!rows.length) return;
    if (e.key === "Enter") {
      e.preventDefault();
      rows[selection].click();
      return;
    }
    if (!["ArrowUp", "ArrowDown"].includes(e.key)) return;
    e.preventDefault();
    rows[selection].classList.remove("active");
    selection =
      (selection + (e.key === "ArrowUp" ? -1 : 1) + rows.length) % rows.length;
    rows[selection].classList.add("active");
    describe();
    rows[selection].scrollIntoView({ block: "nearest" });
  };
  palette.replaceChildren(field, results);
  update();
  palette.showModal();
  input.focus();
}
palette.addEventListener("close", () => {
  if (!palette.open) palette.replaceChildren();
});
palette.addEventListener("click", (e) => {
  const r = palette.getBoundingClientRect();
  if (
    e.target === palette &&
    (e.clientX < r.left ||
      e.clientX > r.right ||
      e.clientY < r.top ||
      e.clientY > r.bottom)
  )
    palette.close();
});
$(".skip").onclick = (e) => {
  e.preventDefault();
  work.focus();
};
document.addEventListener("keydown", (e) => {
  if (!page || ended || busy || e.defaultPrevented || e.isComposing || e.altKey)
    return;
  const modified = e.ctrlKey || e.metaKey,
    editing = e.target.matches("input,textarea,select,[contenteditable]");
  if (
    (modified && e.key.toLowerCase() === "k") ||
    (!modified && !editing && e.key === "/")
  ) {
    e.preventDefault();
    if (!palette.open) run(search);
    else palette.querySelector("input").focus();
    return;
  }
  if (modified || palette.open) return;
  if (e.key === "Escape") {
    e.preventDefault();
    if (page.name === "Connections" && !page.address && (page.q || page.filter))
      return run(() => show({ ...page, q: "", filter: null }));
    return run(back);
  }
  if (editing) return;
  if (e.key === "?") {
    e.preventDefault();
    run(() => go("Help & shortcuts"));
    return;
  }
  if (/^[1-7]$/.test(e.key)) {
    const tab = tabs[Number(e.key) - 1];
    if (allowed(tab)) {
      e.preventDefault();
      run(() => root(tab));
    }
    return;
  }
  if (e.key === "ArrowUp" || e.key === "ArrowDown") {
    const rows = [...view.querySelectorAll("button.row")].filter(
      (node) => node.getClientRects().length,
    );
    if (!rows.length) return;
    e.preventDefault();
    const active = rows.indexOf(document.activeElement);
    rows[
      (active +
        (e.key === "ArrowUp" ? (active < 0 ? 0 : -1) : 1) +
        rows.length) %
        rows.length
    ].focus();
  }
});
// Only an immediate in-memory ancestor may restore a drill-down. Forward,
// reload and completed actions always reopen a fresh top-level projection.
function followHistory() {
  if (busy) {
    addressChanged = true;
    return;
  }
  addressChanged = false;
  const prior = page?.parent;
  run(() =>
    prior && prior.step === history.state?.step ? show(prior) : fromAddress(),
  );
}
window.addEventListener("popstate", followHistory);
window.addEventListener("pageshow", (e) => {
  if (e.persisted) location.reload();
});
window.addEventListener("pagehide", () => {
  document.body.hidden = true;
});
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) expiry();
});
run(fromAddress);

function clientsPage() {
  const events = data.library.seen;
  switch (page.name) {
    case "Clients": {
      const list = frame();
      for (const entry of events)
        list.append(
          row(
            entry.brand === "generic" ? "activity" : entry.brand,
            entry.name,
            entry.operation +
              " · " +
              entry.transport +
              (entry.reported ? " · Self-reported" : ""),
            () => go("Client activity", { entry }),
            { tag: time(entry.timeMs) },
          ),
        );
      if (!events.length)
        list.append(
          row(
            "clock-3",
            "No requests seen",
            "Details appear when an MCP client makes a request.",
          ),
        );
      view.append(
        title(
          "Clients",
          "Use Link from any compatible MCP client. Setup is optional.",
          primary("Setup guides", () => go("Setup guides"), "book-open"),
        ),
        frame(
          row(
            "terminal",
            "Any MCP client",
            "Launch Link over stdio or use its HTTP address.",
            () => go("Any MCP client"),
            { tag: "Manual setup", label: "Any MCP client" },
          ),
        ),
        section("Configured on this computer"),
        p(
          "The web console can’t inspect or change local client files. Open Link on the computer to review installed entries.",
        ),
        section("Recent client activity"),
        list,
        note(
          "A saved setup is separate from use. Client names are self-reported. Access comes from the authenticated identity and profile.",
        ),
      );
      if (data.library.shared) {
        view.append(section("Paired devices"));
        const devices = frame();
        for (const d of data.agents)
          devices.append(
            row(
              "laptop",
              d.name,
              d.subject + " · " + d.profile,
              () => go("Device", { device: d }),
              { tag: d.current ? "Current" : "Paired" },
            ),
          );
        view.append(devices);
      }
      return;
    }
    case "Client activity": {
      const e = page.entry;
      view.append(
        h1(e.name),
        p(
          e.reported
            ? "Self-reported client information"
            : "The client supplied no usable name.",
        ),
        facts(
          ["Request", e.operation],
          ["Version", e.version],
          ["Transport", e.transport],
          ["When", dateTime(e.timeMs)],
          ["Signed in as", e.subject || "Local"],
          ["Device", e.device],
          ["Profile", e.profile || "Default"],
        ),
        note("Client names and icons never grant access."),
      );
      return;
    }
    case "Setup guides": {
      const guides = frame();
      for (const [key, label] of clientList) {
        const r = row(
          key,
          label,
          "View setup instructions",
          () => go("Guide", { key, label }),
          { label },
        );
        r.classList.add("guide");
        guides.append(r);
      }
      view.append(
        h1("Connect a client"),
        p(
          "Choose a setup shortcut, or use the standard configuration for any compatible app.",
        ),
        section("Manual"),
        frame(
          row(
            "terminal",
            "Any MCP client",
            "stdio or Streamable HTTP",
            () => go("Any MCP client"),
            { label: "Any MCP client" },
          ),
        ),
        section("Setup shortcuts"),
        guides,
      );
      return;
    }
    case "Guide": {
      const key =
        page.key === "claude"
          ? "claude-desktop"
          : page.key === "claudecode"
            ? "claude-code"
            : page.key === "geminicli"
              ? "gemini"
              : page.key;
      const where = data.library.shared ? "NAME" : "local";
      view.append(
        h1("Set up " + page.label),
        hero(page.key, page.label, "Optional local setup"),
        p(
          data.library.shared
            ? "On the client computer, pair with this gateway and use your saved pairing name in place of NAME. Review the dry run before applying it."
            : "Use these commands on the gateway computer. For another computer, use manual HTTP setup with a scoped profile.",
        ),
        tag(
          "pre",
          "mlink connect --remote " +
            where +
            " --client " +
            key +
            " --dry-run\nmlink connect --remote " +
            where +
            " --client " +
            key,
        ),
        note(
          "Restart the client and ask it to list Link’s tools. No files on this computer are changed here.",
        ),
        actions(button("Manual setup", () => go("Any MCP client"))),
      );
      return;
    }
    case "Any MCP client": {
      const output = box(""),
        buttons = box("actions"),
        [field, name] = inputField("Saved pairing name", "e.g. work");
      const stdio = button("stdio", () => choose(false)),
        http = button("Streamable HTTP", () => choose(true));
      buttons.append(stdio, http);
      function choose(isHttp) {
        stdio.className = isHttp ? "btn" : "solid";
        http.className = isHttp ? "solid" : "btn";
        const profile = data.library.owner
          ? ""
          : "/" + encodeURIComponent(data.profile);
        const alias = !data.library.shared
          ? "local"
          : /^[a-z][a-z0-9_-]*$/.test(name.value) && name.value !== "local"
            ? name.value
            : "NAME";
        const text = isHttp
          ? data.server + "/mcp" + profile
          : asText({
              mcpServers: {
                link: { command: "mlink", args: ["--remote", alias, "mcp"] },
              },
            });
        field.hidden = isHttp || !data.library.shared;
        output.replaceChildren(
          tag("pre", text, "detailscopy"),
          note(
            isHttp
              ? "Use the secure authorization settings of your MCP client. Supply a scoped profile credential or a paired device credential. Keep tokens out of URLs."
              : data.library.shared
                ? "Use the exact pairing name saved on the computer running the client. The web console has no access to your local pairings."
                : "Use local only when the client runs on the gateway computer. Choose HTTP for another computer and use a scoped credential.",
          ),
        );
        if (data.library.owner && isHttp)
          output.append(
            note(
              "A private operator key is never accepted over the public endpoint. For a named MCP profile, append /PROFILE to the address and use that profile’s credential.",
            ),
          );
      }
      name.oninput = () => choose(false);
      choose(false);
      view.append(
        h1("Any MCP client"),
        p(
          "Point the client at Link. Access follows the profile and its grants.",
        ),
        buttons,
        field,
        output,
        actions(button("Setup shortcuts", () => go("Setup guides"))),
      );
      return;
    }
  }
}
