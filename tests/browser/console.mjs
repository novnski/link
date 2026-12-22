// Control disposable browser contexts only. No URLs, credentials, DOM markup or
// raw Playwright failures are written to the journey log.
import { chromium } from "playwright-core";
import { measure } from "./geometry.mjs";
import { createInterface } from "node:readline";
import { join } from "node:path";
import assert from "node:assert/strict";
const [base, issuer, folder] = process.argv.slice(2);
for (const u of [base, issuer]) assert.equal(new URL(u).hostname, "127.0.0.1");
const browser = await chromium.launch({ channel: "chrome", headless: true });
const pages = new Map();
let testInstructions = "";
const failures = [];
const origins = new Set([base, issuer]);
const ready = async (p) =>
  p
    .locator("body:not(:has(#work[aria-busy])) :is(#work, #sheet) h1:visible")
    .first()
    .waitFor();
const scrub = (text) =>
  text
    .replaceAll(/https?:\/\/[^ \n]+/g, "<gateway>")
    .replaceAll(/[0-9a-f]{20,}/g, "<id>")
    .replaceAll(/\/(?:approve|review|oauth\/start)\/[^ \n"]+/g, "/review/<id>");
const surface = (p) => p.locator("dialog[open], body:not(:has(dialog[open]))");
const button = (p, name) =>
  surface(p).getByRole("button", { name, exact: true });
async function step({ who, op, arg }) {
  let p = pages.get(who);
  if (op === "invite-session") {
    const code = await p.getByLabel("Single-use pairing code").inputValue();
    assert(/^invite_[a-f0-9]+$/.test(code));
    await step({ who: "invited", op: "invitation", arg: code });
    assert.equal(
      await p.evaluate(
        async (raw) =>
          (
            await fetch("/session", {
              method: "POST",
              body: new URLSearchParams({ invite: raw }),
            })
          ).status,
        code,
      ),
      401,
    );
    assert.equal(
      await p.getByLabel("Single-use pairing code").getAttribute("type"),
      "password",
    );
    await button(p, "Done").click();
  } else if (op === "login" || op === "invitation") {
    const context = await browser.newContext({
      ignoreHTTPSErrors: true,
      viewport:
        who === "publisher"
          ? { width: 1220, height: 780 }
          : { width: 390, height: 828 },
      hasTouch: true,
      colorScheme: who === "reader" ? "dark" : "light",
    });
    await context.route("**/*", (r) => {
      const url = new URL(r.request().url());
      if (!origins.has(url.origin)) return r.abort();
      return r.continue();
    });
    p = await context.newPage();
    p.setDefaultTimeout(5200);
    if (who === "reviewer") await p.clock.install();
    p.on("pageerror", (error) => failures.push(error.name));
    p.on("console", (msg) => {
      if (
        msg.type() === "error" &&
        msg.text().includes("Content Security Policy")
      )
        failures.push("CSP");
    });
    pages.set(who, p);
    await p.goto(base + "/session");
    if (who === "reader" || who === "publisher") {
      await p.screenshot({ path: join(folder, "login-" + who + ".png") });
    }
    if (op === "invitation") {
      await p.getByText("Have an invitation?", { exact: true }).tap();
      const input = p.getByLabel("Invitation code");
      assert.equal(await input.getAttribute("type"), "password");
      await p.screenshot({ path: join(folder, "accept-invitation.png") });
      await input.fill(arg);
    } else await p.getByLabel("One-time code", { exact: false }).fill(arg);
    const [res] = await Promise.all([
      p.waitForResponse((r) => r.request().method() === "POST"),
      button(p, op === "invitation" ? "Accept invitation" : "Sign in").click(),
    ]);
    assert.equal(res.status(), 200);
    const headers = await res.allHeaders();
    assert.equal(headers["cache-control"], "no-store");
    if (op === "invitation") {
      const text = await res.text();
      assert(
        !text.includes(arg) &&
          !text.includes("device_") &&
          !p.url().includes(arg),
      );
    }
    assert(
      headers["set-cookie"].includes("HttpOnly") &&
        headers["set-cookie"].includes("Secure") &&
        headers["set-cookie"].includes("SameSite=Strict"),
    );
    await p.getByRole("link", { name: "Open console" }).click();
    await p
      .getByRole("heading", { name: /Connections|Connect your first app/ })
      .first()
      .waitFor();
  } else if (op === "geometry") {
    return measure(p, folder);
  } else if (op === "snapshot") {
    await ready(p);
    await p.evaluate(() => document.fonts.ready);
    assert.deepEqual(failures, []);
    assert.equal(
      await p.getByText("Preview only", { exact: false }).count(),
      0,
    );
    assert(
      await p.evaluate(() =>
        [
          ...document.querySelectorAll(
            ".webmain,.content,.card,.gridrow,.version,.inspector,.palette,.modalbody,.modalfoot",
          ),
        ].every((e) => e.scrollWidth <= e.clientWidth + 1),
      ),
    );
    const info = await p.evaluate(() => ({
      ok: document.documentElement.scrollWidth <= window.innerWidth + 1,
      wide: innerWidth,
      script: !!window.__unsafe,
    }));
    assert(info.ok && !info.script);
    assert.equal(await p.locator("img:not(.logo),[onerror]").count(), 0);
    assert(
      await p.evaluate(async () => {
        await Promise.all([...document.images].map((i) => i.decode()));
        return [...document.images].every(
          (i) =>
            i.src.startsWith("data:image/png;base64,") && i.naturalWidth > 0,
        );
      }),
    );
    const viewport = p.viewportSize();
    await p.mouse.move(viewport.width - 1, 0);
    await p.screenshot({
      path: join(folder, arg + ".png"),
      fullPage: true,
      animations: "disabled",
    });
    return scrub(await p.locator("body").ariaSnapshot()).slice(0, 3000);
  } else if (op === "browserBack") {
    await p.goBack();
    await ready(p);
  } else if (op === "key") {
    await p.keyboard.press(arg);
  } else if (op === "tap") {
    await button(p, arg).tap();
  } else if (op === "navigate") {
    const dest = p
      .locator("nav:visible")
      .getByRole("link", { name: arg, exact: true })
      .first();
    await dest.click();
    await ready(p);
  } else if (op === "workspace") {
    const origin = new URL(arg.host);
    assert.equal(origin.hostname, "localhost");
    assert.equal(origin.protocol, "https:");
    origins.add(origin.origin);
    const to = p.getByRole("link", { name: "Open workspace" });
    assert.equal(await to.getAttribute("href"), origin.origin + "/console");
    const [second] = await Promise.all([
      p.context().waitForEvent("page", { timeout: 5000 }),
      to.click(),
    ]);
    try {
      second.setDefaultTimeout(5000);
      const code = second.getByLabel("One-time code", { exact: false });
      await code.waitFor();
      assert.equal(new URL(second.url()).origin, origin.origin);
      assert(
        await second.evaluate(
          () => !document.referrer && window.opener === null,
        ),
      );
      await code.fill(arg.code);
      await button(second, "Sign in").click();
      await second.getByRole("link", { name: "Open console" }).click();
      await second
        .getByRole("heading", { name: "Connect your first app" })
        .waitFor();
      assert.equal(await second.getByText("Team notes").count(), 0);
      pages.set("personal", second);
      const personal = (op, arg) => step({ who: "personal", op, arg });
      await personal("absent", "Team administration");
      await personal("resize", 390);
      await personal("snapshot", "empty-390");
      await personal("resize", 1366);
      await personal("snapshot", "empty-1366");
      await personal("click", "Paste an MCP address");
      await personal("fill", ["MCP URL", issuer + "/public"]);
      await personal("fill", ["Short name", "personal"]);
      await personal("click", "Icon");
      await personal("fill", ["Find an icon", "github"]);
      await personal("click", "GitHub");
      await personal("click", "Continue");
      await personal("click", "Test connection");
      await personal("has", "Tool catalog");
      await personal("click", "Save connection");
      await personal("heading", "Connection saved");
      await personal("resize", 390);
      await personal("snapshot", "first-390");
      await personal("tap", "Test connection");
      await personal("has", "No tool was executed");
      await personal("snapshot", "probe-390");
      await personal("tap", "Done");
      await personal("navigate", "Clients");
      await personal("has", "No requests seen");
      await personal("tap", "Any MCP client");
      await personal("has", "mcpServers");
      await personal("has", '"local"');
      assert(!(await second.getByLabel("Saved pairing name").isVisible()));
      await personal("tap", "Streamable HTTP");
      await personal("has", origin.origin + "/mcp");
      await personal("tap", "Back");
      await personal("tap", "Setup guides");
      assert.equal(await second.locator("#sheet .guide").count(), 10);
      await personal("tap", "Back");
      await personal("navigate", "Skills");
      await personal("tap", "New skill");
      await personal("fill", ["Short name", "field-notes"]);
      await personal("fill", ["Description", "Summarize feedback"]);
      await personal("fill", ["Instructions", "Résumé du projet 🌐"]);
      await personal("tap", "Save skill");
      await personal("has", "Available on demand");
      await personal("tap", "Done");
      await personal("tap", "Open field-notes");
      await personal("has", "Résumé du projet 🌐");
      await personal("has", "Personal skill");
      await personal("tap", "Retire skill");
      await personal("has", "from this personal gateway immediately");
      await personal("tap", "Go back");
      await personal("tap", "Edit instructions");
      const editor = second.getByLabel("Skill instructions");
      await editor.fill((await editor.inputValue()) + "\nUpdated");
      await personal("tap", "Review changes");
      await personal(
        "has",
        "Saving replaces the current instructions immediately.",
      );
      await personal("tap", "Go back");
      await personal("tap", "Back");
      await personal("tap", "Share a copy");
      testInstructions = await second
        .getByLabel("Instructions to share")
        .inputValue();
      assert(
        testInstructions.includes("Résumé du projet 🌐") &&
          testInstructions.includes("field-notes"),
      );
      await personal("snapshot", "copy-personal-390");
      await personal("tap", "Back");
      await personal("tap", "Back");
      await personal("navigate", "Connections");
      await personal("snapshot", "personal-390");
      await personal("resize", 1366);
      await personal("snapshot", "personal-1366");
      await personal("private");
      await personal("validate");
    } catch (e) {
      await second
        .screenshot({
          path: join(folder, "personal-failed.png"),
          animations: "disabled",
        })
        .catch(() => {});
      throw e;
    } finally {
      await second.close();
      origins.delete(origin.origin);
    }
    assert.equal(new URL(p.url()).origin, base);
    await ready(p);
  } else if (op === "private") {
    const keys = await p.evaluate(() => [
      ...Object.keys(localStorage),
      ...Object.keys(sessionStorage),
    ]);
    assert(keys.every((k) => ["link.theme", "link.details"].includes(k)));
    const u = new URL(p.url());
    assert(
      u.pathname === "/console" &&
        !u.search &&
        (!u.hash || /^#[a-z]+$/.test(u.hash)),
    );
    assert(
      !(await p.locator('a[href*="/approve/"], a[href*="/review/"]').count()),
    );
  } else if (op === "paste-instructions") {
    assert(testInstructions.length);
    await p.getByLabel("SKILL.md", { exact: true }).fill(testInstructions);
  } else if (op === "layout") {
    if (arg === "detail") {
      assert.equal(await p.locator("#sheet .inspector:visible").count(), 1);
      assert.equal(
        await p.locator(".choicesList:visible, .ltoolbar:visible").count(),
        0,
      );
    } else if (arg === "mobile-setup") {
      assert.equal(await p.locator("#sheet .brandgrid:visible").count(), 1);
      assert.equal(await p.locator("#sheet .brandgrid button").count(), 10);
    } else if (arg === "top") {
      assert.equal(await button(p, "Back").count(), 0);
    }
  } else if (op === "select") {
    await p.getByLabel(arg[0], { exact: true }).selectOption(arg[1]);
  } else if (op === "gone") {
    await p
      .getByText(arg, { exact: false })
      .filter({ visible: true })
      .first()
      .waitFor({ state: "hidden" });
  } else if (op === "dialog") {
    await p.getByRole("dialog", { name: "Find anything" }).waitFor();
    assert(
      await p
        .getByRole("searchbox", { name: "Search" })
        .evaluate((e) => document.activeElement === e),
    );
  } else if (op === "validate") {
    assert.deepEqual(failures, []);
    assert(await p.evaluate(() => !window.__unsafe));
  } else if (op === "expired") {
    await p.clock.fastForward(16 * 60 * 1000);
    await p.getByRole("heading", { name: "Session ended" }).waitFor();
    assert(!(await p.locator("#instructions").count()));
  } else if (op === "click") {
    await button(p, arg).click();
  } else if (op === "heading") {
    await surface(p).getByRole("heading", { name: arg, exact: true }).waitFor();
  } else if (op === "link") {
    await p.getByRole("link", { name: arg, exact: true }).click();
  } else if (op === "has") {
    await p
      .getByText(arg, { exact: false })
      .filter({ visible: true })
      .first()
      .waitFor();
  } else if (op === "absent") {
    assert(!(await p.getByText(arg, { exact: false }).count()));
  } else if (op === "fill") {
    await p.getByLabel(arg[0], { exact: true }).fill(arg[1]);
  } else if (op === "text") {
    return await p.getByLabel(arg, { exact: true }).inputValue();
  } else if (op === "reload") {
    await p.goto(base + "/console");
    await p
      .getByRole("heading", { name: /Connections|Connect your first app/ })
      .first()
      .waitFor();
  } else if (op === "resize")
    await p.setViewportSize({
      width: arg,
      height: arg === 1366 ? 866 : arg === 390 ? 844 : arg === 1240 ? 794 : 740,
    });
  else if (op === "keyboard") {
    await p.keyboard.press("Tab");
    assert(
      await p.evaluate(
        () =>
          document.activeElement.tagName !== "BODY" &&
          document.activeElement.matches(":focus-visible"),
      ),
    );
    await p.keyboard.press("Enter");
    await p.getByRole("main").waitFor();
  } else if (op === "offline") {
    await p.context().setOffline(arg);
  } else if (op === "forge") {
    return await p.evaluate(
      async (b) =>
        (
          await fetch("/console/api", {
            method: "POST",
            headers: {
              "content-type": "application/json",
              "x-link-console": b.csrf
                ? document.querySelector('meta[name="link-csrf"]').content
                : "incorrect",
            },
            body: JSON.stringify(b),
          })
        ).status,
      arg,
    );
  } else if (op === "location") {
    return new URL(p.url()).pathname.split("/")[1];
  } else throw Error("unknown check");
  return true;
}
try {
  const lines = createInterface({ input: process.stdin });
  for await (const line of lines) {
    if (!line) continue;
    const request = JSON.parse(line);
    try {
      const result = await step(request);
      console.log(JSON.stringify({ ok: true, result }));
    } catch (error) {
      const src = error.stack
        ?.split("\n")
        .find((s) =>
          s.includes(
            request.op === "geometry" ? "geometry.mjs:" : "console.mjs:",
          ),
        );
      const code = String(error.name || "error")
        .replace(/[^a-zA-Z]/g, "")
        .slice(0, 40);
      const p = pages.get(request.who);
      if (p)
        await p
          .screenshot({ path: join(folder, "failure.png"), fullPage: true })
          .catch(() => {});
      console.log(
        JSON.stringify({ ok: false, code, line: src?.match(/mjs:(\d+)/)?.[1] }),
      );
    }
  }
} finally {
  await browser.close();
}
