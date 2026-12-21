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
      h1("Skills"),
      p("Reusable instructions shared through this gateway."),
    );
    if (!data.skills.length) {
      view.append(
        section("No shared skills"),
        note("The current profile has no visible standalone skills."),
      );
      return;
    }
    view.append(section("Team skills"));
    for (const s of data.skills)
      view.append(
        row(
          "Skills",
          s.name,
          s.description,
          () => go("Skill", { key: s.name }),
          { tag: "Version " + s.version, label: "Open " + s.name },
        ),
      );
    view.append(
      note(
        "Local copies update through skill sync. Check them with mlink skills status on your computer.",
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
        "Team skill · Version " +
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
          button("Request retirement", () => go("Retire", { key: name, head })),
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
      h1("Request retirement?"),
      p(
        "Remove " + name + " from the shared catalog after independent review?",
      ),
      facts(["Current version", head.version], ["Files", head.files]),
      note(
        "Copies already synced to other devices may remain until they sync again.",
      ),
      actions(
        button(
          "Submit retirement",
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
        "The current instructions stay in place until someone else approves this update.",
      ),
    );
    compare(draft.base, { ...draft.base, text: draft.text }, true);
    view.append(
      actions(
        primary("Submit for review", async () => {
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
        }),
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
            throw Error("Edit the instructions before requesting a review.");
          drafts.set(name, { base: head, text: editor.value });
          return go("Compare", { key: name, head });
        }),
        button("Go back", back),
      ),
    );
  }
}
