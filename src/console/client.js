// Static artwork. Never place gateway or provider data in SVG markup.
const icons = {
  Home: "M3 10 12 3l9 7v10a1 1 0 0 1-1 1h-5v-8H9v8H4a1 1 0 0 1-1-1z",
  Connections:
    "M9 14l6-6m-6 2-2 0a5 5 0 0 0-3 1l-1 1a5 5 0 0 0 7 7l3-3m2-2h2a5 5 0 0 0 3-1l1-1a5 5 0 0 0-7-7l-3 3",
  Skills: "M12 3 2 8l10 5 10-5zM2 12l10 5 10-5M2 16l10 5 10-5",
  Agents: "M12 3v4M4 8h16v12H4zM1 12v4m22-4v4M9 12v2m6-2v2m-5 3h4",
  Approvals:
    "M12 2 3.5 5.5v6.1c0 5 5.3 8.8 8.5 10.2 3.2-1.4 8.5-5.2 8.5-10.2V5.5zM8 12l3 3 5-6",
  Activity: "M2 12h5l3-8 4 16 3-8h5",
  Settings: "M5 5h16M3 12h16M5 19h16M8 2v6m8 1v6m-8 1v6",
  search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0m-2 5 6 6",
  right: "m9 6 6 6-6 6",
  back: "m15 6-6 6 6 6",
  updown: "m7 9 5-5 5 5M7 15l5 5 5-5",
  help: "M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M9 9a3 3 0 1 1 4 3c-1 .5-1 1-1 2m0 3v.05",
  tool: "m8 6-6 6 6 6m8-12 6 6-6 6",
  menu: "M3 4h18v16H3zM9 4v16",
  warning: "M12 3 1.5 21h21zM12 10v4m0 3v.2",
  check: "m4 12 5 5L20 6",
  plus: "M12 4v16M4 12h16",
  terminal: "m4 6 6 6-6 6m9-1h7",
  refresh: "M20 10a8 8 0 1 0-1 7m1-13v6h-6",
  arrow: "M4 12h16m-6-6 6 6-6 6",
  filter: "M3 6h18M6 12h12m-9 6h6",
  person: "M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0M4 21a8 7 0 1 1 16 0",
};
function icon(n, size = 18) {
  return (
    '<svg width="' +
    size +
    '" height="' +
    size +
    '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8" aria-hidden="true"><path d="' +
    (icons[n] || icons.right) +
    '"/></svg>'
  );
}
const gh =
  '<svg viewBox="0 0 24 24" width="23" height="23" fill="currentColor"><path d="M12 .8a11.4 11.4 0 0 0-3.6 22.2c.6.1.8-.25.8-.55v-2.1c-3.2.7-3.87-1.33-3.87-1.33-.52-1.33-1.27-1.69-1.27-1.69-1.04-.7.08-.7.08-.7 1.15.08 1.76 1.2 1.76 1.2 1.02 1.75 2.68 1.25 3.33.96.1-.74.4-1.25.73-1.53-2.55-.3-5.22-1.27-5.22-5.66 0-1.25.44-2.27 1.18-3.07-.12-.29-.51-1.45.11-3.03 0 0 .96-.3 3.14 1.17a10.9 10.9 0 0 1 5.72 0c2.18-1.47 3.14-1.17 3.14-1.17.62 1.58.23 2.74.11 3.03.74.8 1.18 1.82 1.18 3.07 0 4.4-2.69 5.35-5.24 5.63.42.36.78 1.06.78 2.13v3.09c0 .3.22.66.81.55A11.4 11.4 0 0 0 12 .8Z"/></svg>';
const slack =
  '<svg width="23" height="23" viewBox="0 0 24 24">' +
  ["#36C5F0", "#2EB67D", "#ECB22E", "#E01E5A"]
    .map(
      (c, i) =>
        '<g transform="rotate(' +
        i * 90 +
        ' 12 12)" fill="' +
        c +
        '"><rect x="1" y="6.7" width="10.4" height="4.7" rx="2.35"/><path d="M11.4 5.7H9a2.35 2.35 0 1 1 2.4-2.35z"/></g>',
    )
    .join("") +
  "</svg>";
const linear =
  '<svg width="22" height="22" viewBox="0 0 24 24" fill="#8593ff"><path d="M2 6a12 12 0 0 1 16 16zM1 8l15 15-3 .6L.4 11zm-.6 6 9.6 9.6a12 12 0 0 1-9.6-9.6"/></svg>';
icons.sun =
  "M17 12a5 5 0 1 1-10 0 5 5 0 0 1 10 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1";
icons.moon = "M21 14A9 9 0 0 1 10 3a9.4 9.4 0 1 0 11 11Z";
icons.out = "M10 4H4v16h6m-1-8h12m-5-5 5 5-5 5";
icons.more = "M4 5h16M4 12h16M4 19h16";
icons.close = "m6 6 12 12M18 6 6 18";
const mark =
  '<svg width="30" height="30" viewBox="0 0 40 40" aria-hidden="true"><rect width="40" height="40" rx="10" fill="currentColor"/><path d="M6 10h9l10 10M6 20h28M6 30h9l10-10" stroke="var(--bg)" stroke-width="4" fill="none" stroke-linejoin="round"/></svg>';

const $ = (selector) => document.querySelector(selector);
const work = $("#work"),
  view = $("#view"),
  notice = $("#status"),
  palette = $(".palette");
const sidebar = $(".side"),
  bottom = $(".webnav"),
  toolbar = $(".top");
const csrf = $('meta[name="link-csrf"]').content;
const tabs = [
  "Home",
  "Connections",
  "Skills",
  "Agents",
  "Approvals",
  "Activity",
  "Settings",
];
const mainTabs = ["Home", "Connections", "Skills", "Approvals"];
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
  document.body.classList.toggle(
    "light",
    theme ? theme === "light" : systemLight.matches,
  );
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
const section = (text) => tag("h2", text, "group");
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
function image(key, size = 18) {
  const template = tag("template");
  template.innerHTML =
    key === "GitHub"
      ? gh
      : key === "Slack"
        ? slack
        : key === "Linear"
          ? linear
          : key === "Link"
            ? mark
            : icon(Object.hasOwn(icons, key) ? key : "Connections", size);
  const svg = template.content.firstElementChild;
  svg.setAttribute("aria-hidden", "true");
  return svg;
}
function glyph(key, cls = "ico") {
  const app = ["GitHub", "Slack", "Linear"].includes(key);
  return group(
    "span",
    cls + (app ? " app" : "") + (key === "Slack" ? " white" : ""),
    image(key, 20),
  );
}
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
  const b = tag("button", label, cls);
  b.type = "button";
  if (symbol) b.prepend(image(symbol, 16));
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
  const r = fn ? button("", fn, "row") : box("row");
  if (opts.active) r.classList.add("active");
  if (opts.label) named(r, opts.label);
  if (key) r.append(glyph(key));
  if (opts.kind) r.append(span(opts.kind, "kind"));
  r.append(
    group(
      "span",
      "grow",
      tag("strong", title),
      subtitle ? tag("small", subtitle, opts.dim || "") : null,
    ),
  );
  if (opts.tag)
    r.append(
      span(opts.tag, "tag " + (opts.tone || "") + (opts.cta ? " cta" : "")),
    );
  if (fn)
    r.append(group("span", "arrow", image(opts.kind ? "arrow" : "right", 15)));
  return r;
}
function facts(...items) {
  const list = box("facts");
  for (const [key, value] of items) {
    if (value == null || value === "") continue;
    list.append(
      box(
        "",
        span(key, "label"),
        value instanceof Node ? value : span(asText(value), "value"),
      ),
    );
  }
  return list;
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
  if (message) work.scrollTop = 0;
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
  for (const el of [toolbar, sidebar, bottom]) {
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
    expiry();
  });
}
function workspace() {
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
  return tab !== "Approvals" || data.review;
}
function navLink(tab, small = false) {
  const active = tab === page.tab;
  const a = named(
    link("", "#" + tab.toLowerCase(), active ? "current" : ""),
    tab,
  );
  a.append(image(tab, small ? 20 : 18), tab);
  if (active) a.setAttribute("aria-current", "page");
  if (tab === "Approvals" && data.requests.length)
    a.append(span(data.requests.length, "badge"));
  else if (!small) a.append(span(tabs.indexOf(tab) + 1, "keyhint"));
  a.onclick = (e) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    run(() => root(tab));
  };
  return a;
}
function chrome() {
  const ws = workspace(),
    host = new URL(data.server).host;
  const selector = named(
    button("", () => go("Switch workspace"), "workspace"),
    "Workspace · " + ws,
  );
  selector.append(
    span(ws[0], "teamicon"),
    group("span", "grow", tag("b", ws), tag("small", "Team workspace")),
    image("updown", 15),
  );
  const gateway = named(
    button("", () => go("Gateway & session"), "statusline"),
    "Gateway & session",
  );
  gateway.append(tag("i", "", "dot"), span(host, "ellipsis"));
  const signOut = () => go("Sign out");
  const account = box(
    "account",
    span(data.subject.slice(0, 1).toUpperCase(), "avatar"),
    group(
      "span",
      "grow",
      tag("b", data.subject),
      tag("small", word(data.role) + " · " + data.profile),
    ),
    iconButton("Sign out", "out", signOut),
  );
  sidebar.replaceChildren(
    box("wordmark", image("Link"), "Link"),
    selector,
    box("cap", "Workspace"),
    ...tabs.slice(0, 4).map((t) => navLink(t)),
    box("cap", "Manage"),
    ...tabs
      .slice(4)
      .filter(allowed)
      .map((t) => navLink(t)),
    box("grow"),
    button("Help & shortcuts", () => go("Help & shortcuts"), "plain", "help"),
    gateway,
    account,
  );
  const more = button(
    "More",
    () => root("More"),
    mainTabs.includes(page.tab) ? "plain" : "current",
  );
  more.prepend(image("more", 20));
  bottom.replaceChildren(
    ...mainTabs.filter(allowed).map((t) => navLink(t, true)),
    more,
  );
  const brand = named(
    button("", () => go("Switch workspace"), "webbrand"),
    "Workspace · " + ws,
  );
  brand.append(image("Link"), span(ws + " ⌄"));
  const find = named(button("", search, "global"), "Find anything");
  find.append(
    image("search", 16),
    span("Find anything", "grow"),
    tag("kbd", /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘ K" : "Ctrl K"),
  );
  const theme = iconButton(
    "Switch appearance",
    document.body.classList.contains("light") ? "moon" : "sun",
    toggleTheme,
  );
  toolbar.replaceChildren(brand);
  if (page.parent)
    toolbar.append(iconButton("Back", "back", back, "round back"));
  toolbar.append(tag("b", page.tab, "titletext"), box("grow"), find, theme);
  if (data.review)
    toolbar.append(
      iconButton(
        "Open approvals",
        "Approvals",
        () => root("Approvals"),
        "round help",
      ),
    );
  for (const el of [toolbar, sidebar, bottom]) el.hidden = false;
}
function toggleTheme() {
  const light = document.body.classList.toggle("light");
  preference("theme", light ? "light" : "dark");
  chrome();
  if (page.name === "Settings") return show(page);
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
  const next = topPage(tab, options);
  const hash = "#" + next.tab.toLowerCase();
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
        : "Home");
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
        return show({ ...base, address: name, parent: base });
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
  work.scrollTop = 0;
  view.replaceChildren();
  const sectionRoot =
    page.name === page.tab && !page.address && page.parent?.name === "Home";
  if (page.parent && !sectionRoot)
    view.append(button("Back", back, "mobileback", "back"));
  if (!first) work.focus({ preventScroll: true });
  switch (page.name) {
    case "Home":
      return home();
    case "Connections":
      return connections();
    case "Account":
    case "Tool":
      return serviceDetails();
    case "Setup":
    case "Custom server":
    case "Agent profile":
    case "Test":
      return setup();
    case "Approvals":
      return approvals();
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
    case "Agents":
      view.append(
        h1("Agents"),
        p(
          data.role === "admin" || data.role === "owner"
            ? "Devices paired with this workspace."
            : "Your device and its current access profile.",
        ),
        section("Paired devices"),
      );
      for (const device of data.agents) {
        view.append(
          row(
            "Agents",
            device.name,
            device.subject + " · " + device.profile,
            () => go("Device", { device }),
            { tag: device.current ? "This device" : "Paired", tone: "ok" },
          ),
        );
      }
      if (!data.agents.length)
        view.append(note("No paired devices are visible."));
      view.append(
        note(
          "Open Agents in the Link app or terminal on the target computer to configure an agent.",
        ),
      );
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
      view.append(
        h1("More"),
        p(workspace() + " · " + data.subject),
        section("Workspace"),
      );
      for (const tab of ["Agents", "Activity", "Settings"])
        view.append(row(tab, tab, "", () => go(tab), { label: tab }));
      view.append(
        section("Account"),
        row("updown", "Workspaces", workspace(), () => go("Switch workspace"), {
          label: "Workspaces",
        }),
        row(
          "person",
          "Gateway & session",
          new URL(data.server).host,
          () => go("Gateway & session"),
          { label: "Gateway & session" },
        ),
        row("help", "Help & shortcuts", "", () => go("Help & shortcuts")),
        row("out", "Sign out", "", () => go("Sign out")),
      );
      return;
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
          ["Open a section", "1–7 in sidebar order"],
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
  const light = document.body.classList.contains("light");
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
    button("Home", () => root("Home")),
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
        () =>
          root("Connections", { address: s.address, parent: topPage("Home") }),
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
        "Choose a service, check your agent profile and run a read-only test.",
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
      () =>
        root("Connections", {
          address: s.address,
          parent: topPage("Connections"),
        }),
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
    add("Device", "Agents", d.name, d.subject + " · " + d.profile, () =>
      go("Device", { tab: "Agents", device: d }),
    );
  for (const tab of tabs.filter(allowed))
    add("Page", tab, tab, "", () => root(tab));
  if (data.connections)
    add("Action", "plus", "Add connection", "Service, agent and test", () =>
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
      span(item.querySelector(".tag")?.textContent || ""),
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
    if (page.name === "Connections" && !page.address && (page.q || page.att))
      return run(() => show({ ...page, q: "", att: false }));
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
