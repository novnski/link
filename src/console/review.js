// The URL, nonce and decision stay in memory. Approvals and proposed changes
// are still submitted to the original one-use endpoints, including on mobile.
function requestName(req) {
  if (req.category !== "request") return req.title;
  const action = pretty(req.title.split(".").at(-1));
  if (req.service === "GitHub" && /^create (an )?issue$/i.test(action))
    return "Create a GitHub issue";
  return req.service ? action + " · " + req.service : action;
}
function approvals() {
  view.append(
    box(
      "intro",
      h1("Approvals"),
      box("grow"),
      iconButton("Reload", "refresh", reload),
    ),
    p("Review what each agent wants to do before it runs."),
  );
  if (!data.requests.length) {
    view.append(
      section("No pending approvals"),
      note("New requests and proposed changes appear here until they expire."),
    );
    return;
  }
  view.append(section("Waiting for you"));
  for (const [i, req] of data.requests.entries()) {
    const desc =
      detailsOn && req.category === "request"
        ? req.subject + " · " + req.title
        : req.subject;
    const item = row(
      req.service || "Approvals",
      requestName(req),
      desc,
      () => openReview(req),
      {
        label: "Review request " + (i + 1),
        tag: "Review",
        cta: true,
        active: !i,
      },
    );
    item
      .querySelector("small")
      .append(span("Expires at " + time(req.expires), "timeLeft"));
    view.append(item);
  }
}
async function openReview(req) {
  if (
    !data.review ||
    !data.requests.includes(req) ||
    !/^\/(review|approve)\/[-a-zA-Z0-9_]+$/.test(req.path)
  )
    throw Error("Reload to check this request.");
  if (req.category === "workflow") {
    location.assign(req.path);
    return;
  }
  const preview = await request(req.path, "GET");
  if (!preview.csrf)
    throw Error("Request unavailable. Reload to check its status.");
  return go("Review", { tab: "Approvals", req, preview });
}
const decisions = {
  accept: [
    "Allow this request once?",
    "Confirm once",
    "The agent can run this request once with the current account.",
  ],
  session: [
    "Allow for this session?",
    "Confirm for session",
    "Further matching requests can run under this session approval.",
  ],
  cancel: [
    "Cancel this request?",
    "Cancel request",
    "The agent will receive a cancellation.",
  ],
  decline: [
    "Decline this request?",
    "Decline request",
    "The requested action won’t run.",
  ],
  approve: [
    "Apply this change?",
    "Confirm change",
    "The gateway will apply the reviewed change to this workspace.",
  ],
};
function review() {
  const { req, preview: d } = page;
  const proposal = req.category === "proposal";
  if (!data.review || req.expires <= Date.now()) {
    view.append(
      h1("Request ended"),
      note("This request is no longer available."),
      button("View approvals", () => root("Approvals")),
    );
    return;
  }
  view.append(
    box("crumb", "Approvals　/　", tag("b", "Expires at " + time(req.expires))),
  );
  if (page.name === "Confirm") {
    const [title, confirm, hint] = decisions[page.action];
    view.append(
      h1(title),
      p(hint),
      box(
        "quote",
        tag("b", requestName(req)),
        p("Requested by " + d.subject),
        p(proposal ? changeTitle(d.preview) : d.target),
      ),
    );
    if (page.content)
      view.append(technical("Your response", page.content, true));
    view.append(actions(primary(confirm, decide), button("Go back", back)));
    return;
  }
  const title = proposal ? changeTitle(d.preview) : requestName(req);
  view.append(
    h1(title),
    p(
      d.device
        ? d.subject + " requested this through " + d.device + "."
        : "Requested by " + d.subject,
    ),
  );
  function confirm(action) {
    const extra = { req, preview: d, action };
    if (page.response != null && ["accept", "session"].includes(action)) {
      let response;
      try {
        response = JSON.parse(page.response);
      } catch {
        throw Error("Enter a valid JSON response.");
      }
      if (!response || typeof response !== "object" || Array.isArray(response))
        throw Error("Enter a JSON object with the requested fields.");
      extra.content = JSON.stringify(response);
    }
    return go("Confirm", extra);
  }
  if (proposal) {
    changePreview(d.preview);
    view.append(
      actions(
        primary("Apply this change", () => confirm("approve")),
        button("Decline", () => confirm("decline")),
      ),
    );
  } else {
    const input = d.input || {};
    const quote = typeof input.title === "string";
    const fields = [["Accounts", d.accounts?.join(", ")]];
    for (const [key, v] of Object.entries(input)) {
      if (
        quote &&
        (key === "title" || (key === "body" && typeof v === "string"))
      )
        continue;
      fields.push([pretty(key), v === null ? "null" : asText(v)]);
    }
    if (fields.length === 1 && !fields[0][1])
      fields.push(["Service", req.service || d.target]);
    view.append(facts(...fields));
    if (quote)
      view.append(
        box(
          "quote",
          tag("b", input.title),
          p(typeof input.body === "string" ? input.body : ""),
        ),
      );
    if (d.status === "input-required") {
      const input = tag("textarea");
      input.spellcheck = false;
      input.value = page.response ?? "{}";
      page.response = input.value;
      input.oninput = () => {
        page.response = input.value;
      };
      view.append(
        technical("Requested fields", d.schema, true),
        group("label", "panel", "JSON response", input),
      );
    } else
      view.append(
        box(
          "warn line",
          image("warning", 16),
          input.visibility === "public"
            ? "The requester marked this content as public."
            : d.message ||
                "Approval lets the tool run with its current permissions.",
        ),
      );
    const more = box(
      "panel",
      facts(
        ["Tool path", d.target],
        ["Message", d.message],
        ["Expires", dateTime(req.expires)],
      ),
      technical("Request data", d.input, true),
      section("Other decisions"),
      actions(
        button("Allow for session", () => confirm("session")),
        button("Cancel request", () => confirm("cancel"), "action danger"),
      ),
    );
    more.hidden = true;
    more.id = "request-details";
    const inspect = button("Tool details", () => {
      more.hidden = !more.hidden;
      inspect.setAttribute("aria-expanded", String(!more.hidden));
      if (!more.hidden) more.scrollIntoView({ block: "nearest" });
    });
    inspect.setAttribute("aria-controls", more.id);
    inspect.setAttribute("aria-expanded", "false");
    view.append(
      actions(
        primary("Allow once", () => confirm("accept")),
        button("Decline", () => confirm("decline")),
        inspect,
      ),
      more,
    );
  }
  view.append(note("You’ll confirm your decision on the next screen."));
}
function changeTitle(change) {
  const action = {
    import: "Publish",
    delete: "Retire",
    rollback: "Restore",
    refresh: "Refresh",
    remove: "Remove",
    add: "Connect",
    edit: "Update",
  }[change.action];
  return (
    (action || "Review") + " " + (change.name || change.slug || "this change")
  );
}
function changePreview(v) {
  const discovery = v.discovery;
  view.append(
    facts(
      ["Action", pretty(v.action || "review")],
      ["Service", v.slug],
      ["New label", v.nextLabel],
      ["Endpoint", discovery?.endpoint],
      ["Issuer", discovery?.issuer],
      ["Registration", discovery?.registration],
      ["Skill", v.name],
      ["Owner", v.owner],
      ["Version", v.version],
      [
        "Team access",
        v.teamCopy
          ? "Grant access to " + v.teamCopy + " when this copy is published"
          : null,
      ],
      ["Potential audience", v.potentialAudience?.join(", ")],
      ["Requested tools", v.requestedTools],
    ),
  );
  if (discovery)
    view.append(
      box(
        "quote",
        tag(
          "b",
          discovery.needsSignIn ? "Provider sign-in required" : "Tool catalog",
        ),
        p(discovery.tools?.join(", ") || "The provider will request sign-in."),
      ),
    );
  if (v.files) {
    view.append(section("Files"));
    for (const [name, file] of Object.entries(v.files)) {
      const effect = !file.after
        ? "Removed"
        : !file.before
          ? "Added"
          : file.before === file.after
            ? "Unchanged"
            : "Changed";
      view.append(row("Skills", name, effect, null));
      if (file.reviewText != null) view.append(tag("pre", file.reviewText));
    }
  }
  view.append(
    technical("Full change details", v, detailsOn || (!v.files && !discovery)),
  );
}
async function decide() {
  const { req, preview, content, action } = page;
  const form = new URLSearchParams({ csrf: preview.csrf, action });
  if (content) form.set("content", content);
  const result = await request(req.path, "POST", form);
  if (result.applied)
    return completed(
      "Change applied",
      "The reviewed change was applied to this workspace.",
      { next: result.next },
    );
  if (result.declined)
    return completed("Change declined", "The proposed change wasn’t applied.");
  if (!result.recorded)
    throw Error("Check the outcome in Activity before retrying.");
  return completed(
    "Decision recorded",
    result.failed
      ? "The provider action failed. Check its outcome before trying again."
      : {
          accept: "Allowed once.",
          session: "Allowed for this session.",
          cancel: "The request was canceled.",
          decline: "The request was declined.",
        }[action],
    { warning: result.failed },
  );
}
async function propose(action, input) {
  const res = await api(action, input);
  if (res.version) {
    if (input.name) drafts.delete(input.name);
    return completed(
      action === "retire" ? "Skill retired" : "Skill saved",
      "Updated on this personal gateway.",
    );
  }
  if (!res.pending) throw Error("Check your proposal in Activity.");
  if (input.name) drafts.delete(input.name);
  return completed(
    "Awaiting independent review",
    "A different reviewer must approve this request. Your workspace stays unchanged until then.",
  );
}
