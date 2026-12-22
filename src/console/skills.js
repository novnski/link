// Compare exact instruction text, including front matter, whitespace and the
// final newline. Limit the alignment table for unusually large instructions.
function changedBlocks(before, after) {
  const lines = (text) => text.match(/[^\n]*\n|[^\n]+$/g) || [];
  const a = lines(before),
    b = lines(after);
  let start = 0,
    end = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  while (
    a.length - end > start &&
    b.length - end > start &&
    a.at(-end - 1) === b.at(-end - 1)
  )
    end++;
  const x = a.slice(start, a.length - end),
    y = b.slice(start, b.length - end);
  const left = new Set(),
    right = new Set();
  if (x.length && y.length && (x.length + 1) * (y.length + 1) <= 250000) {
    const table = Array.from(
      { length: x.length + 1 },
      () => new Uint32Array(y.length + 1),
    );
    for (let i = x.length - 1; i >= 0; i--)
      for (let j = y.length - 1; j >= 0; j--)
        table[i][j] =
          x[i] === y[j]
            ? 1 + table[i + 1][j + 1]
            : Math.max(table[i + 1][j], table[i][j + 1]);
    let i = 0,
      j = 0;
    while (i < x.length && j < y.length) {
      if (x[i] === y[j]) {
        left.add(start + i++);
        right.add(start + j++);
      } else if (table[i + 1][j] >= table[i][j + 1]) i++;
      else j++;
    }
  }
  function blocks(lines, same, cls) {
    const content = tag("section");
    let text = "",
      marked = false;
    function flush() {
      if (text) content.append(marked ? span(text, cls) : text);
      text = "";
    }
    for (const [i, line] of lines.entries()) {
      const changed = i >= start && i < lines.length - end && !same.has(i);
      if (changed !== marked) flush();
      marked = changed;
      text += line;
    }
    flush();
    return content;
  }
  return [blocks(a, left, "del"), blocks(b, right, "add")];
}
function compare(before, after, draft = false) {
  // Collapse only identical metadata. Its exact text remains inspectable.
  const frontMatter = (text) =>
    text.match(/^---\r?\n[\s\S]*?\r?\n---(?:\r?\n|$)/)?.[0];
  const header = frontMatter(before.text);
  const skip =
    header && header === frontMatter(after.text) && !detailsOn
      ? header.length
      : 0;
  const [a, b] = changedBlocks(before.text.slice(skip), after.text.slice(skip));
  if (skip) for (const node of [a, b]) node.prepend(tag("b", before.name));
  const previous = "Previous · Version " + before.version;
  const current =
    "Current · Version " + (draft ? before.version : after.version);
  const list = (v) =>
    JSON.stringify(v.attachments.map((f) => [f.path, f.digest]).sort());
  const same = list(before) === list(after);
  view.append(
    section(draft ? "Review changes" : "Compare versions"),
    box(
      "compare",
      box("version", tag("h3", draft ? current : previous), a),
      box("version", tag("h3", draft ? "Your draft" : current), b),
    ),
  );
  view.append(
    note(
      (before.text === after.text
        ? "Instructions unchanged. "
        : "Highlighted text changed. ") +
        (same ? "Reference files unchanged." : "Reference files changed."),
    ),
  );
  if (skip) view.append(technical("Unchanged skill metadata", header, false));
  if (!same)
    view.append(
      technical(
        "Reference file changes",
        { previous: before.attachments, current: after.attachments },
        false,
      ),
    );
}
async function skills() {
  if (page.name === "Skills") {
    view.append(
      title(
        "Skills",
        "Reusable instructions for your agents.",
        data.publish
          ? primary("New skill", () => go("New skill"), "plus")
          : null,
      ),
    );
    if (data.publish && data.library.groups?.length) {
      view.append(
        actions(
          button(
            "Import a copy",
            () => go("Import a copy"),
            "action",
            "file-text",
          ),
        ),
      );
    }
    if (!data.skills.length) {
      view.append(
        box(
          "empty",
          glyph("file-text"),
          tag("h2", "No skills here"),
          p(
            data.publish
              ? "Write the steps you want an agent to follow."
              : "No shared instructions are visible on this profile.",
          ),
        ),
      );
    } else
      view.append(
        frame(
          ...data.skills.map((s) =>
            row(
              "file-text",
              s.name,
              s.description,
              () => go("Skill", { key: s.name }),
              { tag: "Version " + s.version, label: "Open " + s.name },
            ),
          ),
        ),
      );
    view.append(
      note(
        "Skills are available on demand. Tool access is set separately. Local copies update through skill sync.",
      ),
    );
    return;
  }
  const name = page.key;
  if (!data.skills.some((item) => item.name === name)) {
    view.append(h1("Skill unavailable"), p("Check your current access."));
    return;
  }
  if (page.name === "Skill") {
    const head = await api("skill", { name });
    let prior;
    if (head.version > 1 && data.publish) {
      try {
        prior = await api("compare", { name });
      } catch (e) {
        if (ended || e.message !== "conflict") throw e;
      }
    }
    view.append(
      h1(name),
      p(
        (data.library.shared
          ? "Team skill · Version "
          : "Personal skill · Version ") +
          head.version +
          " · " +
          count(head.files, "file"),
      ),
    );
    if (prior && prior.version + 1 === head.version) compare(prior, head);
    else view.append(section("Skill instructions"), tag("pre", head.text));
    if (data.publish)
      view.append(
        actions(
          primary("Edit instructions", () => go("Edit", { key: name, head })),
          button(
            data.library.shared ? "Request retirement" : "Retire skill",
            () => go("Retire", { key: name, head }),
          ),
          !data.library.shared
            ? button("Share a copy", () =>
                go("Share a copy", { key: name, head }),
              )
            : null,
        ),
      );
    if (drafts.has(name))
      view.append(
        note("Your draft is saved in this tab. Open the editor to continue."),
      );
    if (head.attachments.length)
      view.append(
        technical(
          "Reference files",
          head.attachments.map((a) => a.path).join("\n"),
          false,
        ),
      );
    return;
  }
  if (!data.publish) {
    view.append(h1("Publish access required"));
    return;
  }
  const head = page.head;
  if (page.name === "Retire") {
    view.append(
      h1(data.library.shared ? "Request retirement?" : "Retire skill?"),
      p(
        data.library.shared
          ? "Remove " +
              name +
              " from the shared catalog after independent review?"
          : "Remove " + name + " from this personal gateway immediately?",
      ),
      facts(["Current version", head.version], ["Files", head.files]),
      note(
        "Copies already synced to other devices may remain until they sync again.",
      ),
      actions(
        button(
          data.library.shared ? "Submit retirement" : "Retire skill",
          () => propose("retire", { name, expected: head.etag }),
          "action danger",
        ),
        button("Go back", back),
      ),
    );
    return;
  }
  const draft = drafts.get(name) || { base: head, text: head.text };
  if (page.name === "Compare") {
    view.append(
      h1("Review " + name),
      p(
        data.library.shared
          ? "The current instructions stay in place until someone else approves this update."
          : "Saving replaces the current instructions immediately.",
      ),
    );
    compare(draft.base, { ...draft.base, text: draft.text }, true);
    view.append(
      actions(
        primary(
          data.library.shared ? "Submit for review" : "Save changes",
          async () => {
            try {
              await propose("edit", {
                name,
                expected: draft.base.etag,
                text: draft.text,
              });
            } catch (e) {
              if (e.message !== "conflict" || page.name !== "Compare") throw e;
              const latest = await api("skill", { name });
              return show({ ...page.parent, head: latest });
            }
          },
        ),
        button("Go back", back),
      ),
    );
    return;
  }
  const conflict = draft.base.etag !== head.etag;
  const editor = tag("textarea");
  editor.id = "instructions";
  editor.value = draft.text;
  editor.spellcheck = false;
  editor.oninput = () =>
    drafts.set(name, { base: draft.base, text: editor.value });
  const label = tag("label", "Skill instructions");
  label.htmlFor = editor.id;
  const form = box(
    "panel",
    label,
    editor,
    note(
      "Drafts stay in this tab until you submit, sign out, reload or your session ends.",
    ),
  );
  view.append(
    h1("Edit " + name),
    p("Working from version " + draft.base.version),
  );
  if (conflict) {
    banner(
      "Version changed. Your draft is preserved. Compare it with the current instructions before continuing.",
      true,
    );
    const latest = box(
      "panel",
      tag("h2", "Current server version " + head.version, "group"),
      tag("pre", head.text),
      note(
        "Use latest version replaces your draft with the current server text.",
      ),
      actions(
        button("Use latest version", () => {
          drafts.delete(name);
          return show(page);
        }),
        button("Keep my draft", () => {
          drafts.set(name, { base: head, text: editor.value });
          return show(page);
        }),
      ),
    );
    view.append(box("compare conflict", form, latest));
  } else {
    view.append(
      form,
      actions(
        primary("Review changes", () => {
          if (editor.value === head.text)
            throw Error("Make a change to the instructions before continuing.");
          drafts.set(name, { base: head, text: editor.value });
          return go("Compare", { key: name, head });
        }),
        button("Go back", back),
      ),
    );
  }
}

function newSkill() {
  if (!data.publish) throw Error("Publishing permission required.");
  if (page.saved) {
    view.append(
      h1("Skill saved"),
      hero("file-text", page.saved, "Available on demand"),
      p("Your instructions are ready. No external client is required."),
      actions(primary("Done", dismiss)),
    );
    return;
  }
  const [nf, name] = inputField("Short name", "release-notes"),
    [df, description] = inputField(
      "Description",
      "When should this skill be used?",
    ),
    [tf, text] = inputField("Instructions", "Write the steps…", "textarea");
  view.append(
    h1("New skill"),
    p("Give your agents reusable instructions."),
    nf,
    df,
    tf,
    note("A skill does not grant permission to use a service."),
    actions(
      button("Cancel", back),
      primary(
        data.library.shared ? "Submit for review" : "Save skill",
        async () => {
          const label = name.value.trim();
          if (!label || !description.value.trim() || !text.value.trim())
            throw Error("Complete the name, description and instructions.");
          const res = await library("write-skill", {
            name: label,
            description: description.value.trim(),
            text: text.value,
          });
          if (res.pending)
            return completed(
              "Awaiting independent review",
              "A different person must approve this skill before it’s published.",
            );
          await snapshot();
          return show({ ...page, saved: label });
        },
      ),
    ),
  );
  name.focus();
}

// Transfers between web workspaces always use an explicit user copy and
// paste. No origin can read a second gateway, device or clipboard.
function skillCopy() {
  if (!data.publish) throw Error("Publishing permission required.");
  if (page.name === "Share a copy") {
    if (data.library.shared || !page.head)
      throw Error("Select a personal skill.");
    const [field, text] = inputField(
      "Instructions to share",
      "",
      "textarea",
      page.head.text,
    );
    text.readOnly = true;
    view.append(
      h1("Share a copy"),
      p(
        "Check these instructions for private information. Attachments stay here.",
      ),
      field,
      note(
        "In your work tab open Skills, choose Import a copy and paste this text. Your original stays private.",
      ),
      actions(
        button("Back to skill", back),
        primary("Copy instructions", async () => {
          text.select();
          try {
            await navigator.clipboard.writeText(text.value);
            banner("Instructions copied");
          } catch {
            banner("Use your device’s Copy command with this selection.");
          }
        }),
      ),
    );
    return;
  }
  const teams = data.library.groups;
  if (!teams?.length) throw Error("Select a team workspace.");
  if (page.name === "Review copy") {
    const { name, text, team } = page.copy;
    view.append(
      h1("Review copy"),
      facts(["New skill", name], ["Workspace", workspace()], ["Team", team]),
      tag("pre", text),
      note(
        "Only SKILL.md will be submitted. The workspace owner will review the text and team access. This cannot overwrite an existing skill.",
      ),
      actions(
        button("Go back", back),
        primary("Submit for review", async () => {
          const result = await library("share-instructions", page.copy);
          if (!result.pending)
            throw Error(
              "Review unavailable. Check the queue before trying again.",
            );
          return completed(
            "Awaiting independent review",
            "The workspace owner must approve this copy before the team can read it.",
          );
        }),
      ),
    );
    return;
  }
  const [nf, name] = inputField(
    "Short name",
    "release-notes",
    "text",
    page.copy?.name || "",
  );
  const [tf, text] = inputField(
    "SKILL.md",
    "Paste the full file including the name and description.",
    "textarea",
    page.copy?.text || "",
  );
  const team = chooseField(
    "Share with",
    teams.map((g) => [g, g]),
    page.copy?.team,
  );
  view.append(
    h1("Import a copy"),
    p(
      "Share instructions with a team on this gateway. Personal attachments and tool permissions stay separate.",
    ),
    nf,
    tf,
    group("label", "field", span("Share with", "fieldname"), team),
    actions(
      button("Cancel", back),
      primary("Review copy", () => {
        if (
          !name.value.trim() ||
          !text.value.trim() ||
          !teams.includes(team.value)
        )
          throw Error("Enter the skill name, instructions and team.");
        page.copy = {
          name: name.value.trim(),
          text: text.value,
          team: team.value,
        };
        return go("Review copy", { copy: page.copy });
      }),
    ),
  );
  name.focus();
}
