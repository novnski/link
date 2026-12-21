// Only the authenticated gateway decides which administration actions exist.
// Entering this view cannot select a principal, mint an elevated session or
// substitute the administrator's provider token for a user's account.
async function enterAdmin() {
  if (!data.library.admin) throw Error("Workspace administration required.");
  const dashboard = await library("admin");
  adminMode = true;
  adminData = dashboard;
  return root("Teams");
}
function exitAdmin() {
  adminMode = false;
  adminData = null;
  return root("Connections");
}
function groupRule(group, kind, target) {
  return (
    adminData.rules?.find(
      (r) =>
        r.principal === "group:" + group &&
        r.kind === kind &&
        r.target === target,
    )?.effect || "none"
  );
}
function teamLabel(mode) {
  return {
    none: "No grant",
    allow: "Allowed",
    ask: "Needs approval",
    deny: "Blocked",
  }[mode];
}
function changeView(body) {
  return library("team", body).then((preview) =>
    go("Team change", { change: body, preview }),
  );
}
const teamChoice = () =>
  chooseField(
    "Team",
    adminData.groups.map((g) => [g, g]),
  );
function memberName(member) {
  return member.subject;
}
function teamHeader(label, description, cta) {
  view.append(title(label, description, cta));
}
async function teamPage() {
  if (!adminMode || !data.library.admin || !adminData)
    throw Error("Check your current workspace permissions.");
  const { groups, members, owner, services, skills } = adminData;
  const people = members.filter((m) => m.role !== "owner" && !m.disabled);
  const team = page.team;
  switch (page.name) {
    case "Teams": {
      teamHeader(
        "Teams",
        "Manage access for groups of people.",
        primary("New team", () => go("New team"), "plus"),
      );
      const list = frame();
      for (const g of groups) {
        const n = people.filter((p) => p.groups.includes(g)).length;
        list.append(
          row("Teams", g, count(n, "member"), () => go("Team", { team: g }), {
            label: "Open team " + g,
          }),
        );
      }
      if (!groups.length)
        list.append(
          row(
            "Teams",
            "No teams yet",
            "Create a team to manage access together.",
          ),
        );
      view.append(list);
      return;
    }
    case "People": {
      teamHeader(
        "People",
        "Review membership, invitations and effective access.",
        primary("Add person", () => go("Add person"), "user-plus"),
      );
      view.append(
        frame(
          ...people.map((m) =>
            row(
              "People",
              memberName(m),
              m.groups.join(" · ") || "No team",
              () => go("Person", { member: m }),
              { label: "Open " + m.subject, tag: word(m.role) },
            ),
          ),
        ),
      );
      if (!people.length)
        view.append(note("No other members in this workspace."));
      return;
    }
    case "Add person":
    case "New team": {
      const person = page.name === "Add person";
      const [wrapper, field] = inputField(
        person ? "Member name" : "Team name",
        person ? "alex" : "operations",
      );
      view.append(
        h1(page.name),
        p("Use a short lowercase identifier. This does not send an email."),
        wrapper,
        actions(
          button("Cancel", back),
          primary("Review changes", () =>
            changeView(
              person
                ? { change: "person", member: field.value.trim() }
                : { change: "group", group: field.value.trim() },
            ),
          ),
        ),
      );
      field.focus();
      return;
    }
    case "Team": {
      view.append(
        h1(team),
        p(
          count(people.filter((m) => m.groups.includes(team)).length, "member"),
        ),
        section("Membership"),
      );
      for (const member of people) {
        const remove = member.groups.includes(team);
        const toggle = owner
          ? () =>
              changeView({
                change: remove ? "leave" : "join",
                member: member.subject,
                group: team,
              })
          : null;
        view.append(
          row("People", member.subject, word(member.role), toggle, {
            tag: remove ? "Remove" : "Add",
            label: (remove ? "Remove " : "Add ") + member.subject,
          }),
        );
      }
      if (!people.length)
        view.append(note("Add a person to the workspace first."));
      if (owner) {
        view.append(section("Services"));
        for (const svc of services)
          view.append(
            row(
              svc.brand,
              svc.label,
              count(svc.tools.length, "tool"),
              () => go("Permissions", { team, svc }),
              { label: "Permissions · " + svc.label },
            ),
          );
        view.append(section("Shared skills"));
        for (const s of skills) view.append(skillGrant(team, s));
      }
      return;
    }
    case "Person": {
      const m = page.member;
      view.append(
        h1(m.subject),
        facts(["Role", word(m.role)], ["Teams", m.groups.join(", ") || "None"]),
      );
      if (!owner) return;
      view.append(
        actions(
          primary("Preview access", async () =>
            go("Effective access", {
              member: m,
              access: await library("effective", { member: m.subject }),
            }),
          ),
          button("Invite", () => go("Invitation", { member: m })),
        ),
        section("Teams"),
      );
      for (const g of groups) {
        const remove = m.groups.includes(g);
        view.append(
          row(
            "Teams",
            g,
            "",
            () =>
              changeView({
                change: remove ? "leave" : "join",
                member: m.subject,
                group: g,
              }),
            {
              tag: remove ? "Remove" : "Add",
              label: (remove ? "Leave " : "Join ") + g,
            },
          ),
        );
      }
      return;
    }
    case "Effective access": {
      const { access: a } = page;
      view.append(
        h1("Access preview"),
        p(a.member),
        section("Granted services"),
      );
      for (const item of a.services) {
        view.append(
          row(
            "Connections",
            item.label,
            item.mode === "individual"
              ? "Individual sign-in"
              : item.mode === "shared"
                ? "Company account"
                : "Provider access required",
            null,
          ),
        );
        for (const t of item.tools)
          view.append(
            box(
              "line",
              span(pretty(t.name), "grow"),
              badge(
                teamLabel(t.effect),
                t.effect === "allow" ? "green" : "amber",
              ),
            ),
          );
      }
      if (!a.services.length) view.append(note("No services granted."));
      view.append(
        section("Skills"),
        p(a.skills.join(", ") || "No shared skills."),
        note(
          "These are organization grants. Device restrictions, profile limits and provider permissions still apply. Personal accounts and client files stay private.",
        ),
      );
      return;
    }
    case "Invitation": {
      view.append(
        h1("Invite " + page.member.subject),
        note(
          "Issue a one-time pairing code for a specific profile. Deliver the code privately.",
        ),
      );
      const profiles = adminData.legacyProfiles.filter((s) => s !== "default");
      if (!profiles.length) {
        view.append(
          p("Create a scoped profile in the operator terminal first."),
        );
        return;
      }
      const profile = chooseField(
        "Profile",
        profiles.map((p) => [p, p]),
      );
      view.append(
        section("Device profile"),
        profile,
        actions(
          primary("Create invitation", async () => {
            const { invite } = await library("invite", {
              member: page.member.subject,
              profile: profile.value,
            });
            const copy = button("Copy pairing code", async () => {
              await navigator.clipboard.writeText(invite);
              banner("Pairing code copied");
            });
            const secret = named(tag("input"), "Single-use pairing code");
            secret.type = "password";
            secret.readOnly = true;
            secret.value = invite;
            view.replaceChildren(
              p(
                "Expires in ten minutes. Use Add work access in the app or terminal, or accept the invitation on the sign-in page for one browser session.",
              ),
              tag("pre", data.server),
              secret,
              actions(copy, button("Done", dismiss)),
            );
            sheet.querySelector(".modalfoot")?.remove();
            setTimeout(() => {
              if (secret.isConnected) {
                secret.value = "";
                copy.disabled = true;
                secret.replaceWith(note("Invitation expired."));
              }
            }, 600000);
          }),
        ),
      );
      return;
    }
    case "Services":
      teamHeader(
        "Services",
        "Choose an account model and review permissions for each team.",
        data.connections
          ? primary("Add a service", () => go("Setup"), "plus")
          : null,
      );
      if (!services.length) view.append(note("No saved services available."));
      view.append(
        frame(
          ...services.map((s) =>
            row(
              s.brand,
              s.label,
              s.mode === "individual"
                ? "Individual sign-in"
                : s.mode === "shared"
                  ? "Company account · " + s.accountLabel
                  : "Check provider setup",
              () => go("Team access", { svc: s }),
              {
                label: "Access · " + s.label,
                tag: count(s.tools.length, "tool"),
              },
            ),
          ),
        ),
      );
      return;
    case "Team access": {
      const s = page.svc;
      view.append(
        h1("Service access"),
        hero(
          s.brand,
          s.label,
          s.mode === "individual"
            ? "Each employee signs in"
            : s.mode === "shared"
              ? "Company account · " + s.accountLabel
              : "Account type not set",
        ),
        actions(
          button("Account type", () => go("Provision account", { svc: s })),
        ),
        section("Access by team"),
      );
      for (const g of groups) {
        const total = s.tools.filter((t) =>
          ["allow", "ask"].includes(
            groupRule(g, "tool", t.path.replace(/^tools\./, "")),
          ),
        ).length;
        view.append(
          row(
            "Teams",
            g,
            count(total, "grant"),
            () => go("Permissions", { svc: s, team: g }),
            { label: "Permissions · " + g },
          ),
        );
      }
      view.append(
        note(
          "A team grant cannot sign someone into a provider. Shared identities need explicit provisioning.",
        ),
      );
      return;
    }
    case "Provision account": {
      const s = page.svc;
      const modes = s.oauth
        ? [
            ["individual", "Each employee signs in"],
            ["shared", "Provision a company account"],
          ]
        : [["shared", "Provision a company account"]];
      const select = chooseField("Account type", modes, s.mode),
        [account, label] = inputField(
          "Company account label",
          "Verified service identity",
          "text",
          s.accountLabel || "",
        );
      select.onchange = () => {
        account.hidden = select.value !== "shared";
      };
      select.onchange();
      view.append(
        h1("Account type"),
        p(s.label),
        select,
        account,
        note(
          "Only provision an identity intended for shared use. Each employee otherwise needs a separate sign-in. Review team permissions separately.",
        ),
        actions(
          button("Cancel", back),
          primary("Review changes", () =>
            changeView({
              change: "delivery",
              address: s.address,
              mode: select.value,
              label: label.value.trim(),
            }),
          ),
        ),
      );
      return;
    }
    case "Permissions": {
      const s = page.svc;
      view.append(
        h1("Tool permissions"),
        hero(s.brand, s.label, team),
        p(
          "Blocked wins across teams. An approval requirement applies even when another team allows the same tool.",
        ),
      );
      const controls = [];
      for (const t of s.tools) {
        const value = groupRule(team, "tool", t.path.replace(/^tools\./, ""));
        const picker = chooseField(
          t.name,
          ["none", "allow", "ask", "deny"].map((k) => [k, teamLabel(k)]),
          value,
        );
        controls.push([t, picker, value]);
        view.append(box("line", span(pretty(t.name), "grow"), picker));
      }
      if (!controls.length) {
        view.append(
          note(
            "Sign in and refresh the provider’s tool list before assigning access.",
          ),
        );
        return;
      }
      view.append(
        note(
          "No grant preserves access from other teams. Device profiles and provider rules may further restrict use.",
        ),
        actions(
          button("Cancel", back),
          primary("Review changes", async () => {
            const changes = controls.filter(
              ([, el, initial]) => el.value !== initial,
            );
            if (!changes.length)
              throw Error("Change a permission before reviewing.");
            const body = {
              change: "rules",
              group: team,
              address: s.address,
              tools: Object.fromEntries(
                controls.map(([t, el]) => [t.path, el.value]),
              ),
            };
            const preview = await library("team", body);
            return go("Team change", {
              change: body,
              preview,
              lines: changes.map(([t, el, initial]) => [
                pretty(t.name),
                teamLabel(initial) + " → " + teamLabel(el.value),
              ]),
            });
          }),
        ),
      );
      return;
    }
    case "Team change": {
      const { preview, change, lines } = page,
        impact = preview.impact;
      view.append(h1("Review changes"), p(preview.preview));
      if (lines) view.append(facts(...lines));
      if (impact)
        view.append(
          facts(
            ["Loses services", impact.lostServices.join(", ") || "None"],
            ["Loses skills", impact.lostSkills.join(", ") || "None"],
            ["Retains services", impact.retainedServices.join(", ") || "None"],
            ["Retains skills", impact.retainedSkills.join(", ") || "None"],
          ),
        );
      view.append(
        note(
          "Personal items stay private. Affected pending requests require fresh review.",
        ),
        actions(
          button("Go back", back),
          primary("Save changes", async () => {
            await library("team", { ...change, confirm: preview.confirm });
            await root(page.tab);
            feedback("Changes saved");
          }),
        ),
      );
      return;
    }
    case "Shared skills":
      teamHeader(
        "Shared skills",
        "Choose which instructions each team can use.",
        data.publish
          ? primary("New skill", () => go("New skill"), "plus")
          : null,
      );
      view.append(
        frame(
          ...skills.map((s) =>
            row(
              "Skills",
              s.name,
              s.description,
              () => go("Team skill", { skill: s }),
              { label: "Share " + s.name },
            ),
          ),
        ),
      );
      return;
    case "Team skill":
      view.append(
        h1(page.skill.name),
        p(page.skill.description),
        section("Share with teams"),
      );
      for (const g of groups) view.append(skillGrant(g, page.skill));
      view.append(note("Instructions do not grant tool permissions."));
      return;
    case "Review queue":
      return approvals();
    case "Team activity":
      return activity();
  }
}
function skillGrant(group, s) {
  const grant = groupRule(group, "skill", "standalone/" + s.name) !== "allow";
  const label = page.name === "Team" ? s.name : group;
  return row(
    "Skills",
    label,
    "",
    () => changeView({ change: "skill", group, name: s.name, grant }),
    {
      label: (grant ? "Share with " : "Remove from ") + label,
      tag: grant ? "Share" : "Remove",
    },
  );
}
