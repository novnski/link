// Control disposable browser contexts only. No URLs, credentials, DOM markup or
// raw Playwright failures are written to the journey log.
import { chromium } from "playwright-core";
import { createInterface } from "node:readline";
import { join } from "node:path";
import assert from "node:assert/strict";
const [base, issuer, folder] = process.argv.slice(2);
for (const u of [base, issuer]) assert.equal(new URL(u).hostname, "127.0.0.1");
const browser = await chromium.launch({ channel: "chrome", headless: true });
const pages = new Map();
const scrub = (text) =>
  text
    .replaceAll(/https?:\/\/[^ \n]+/g, "<gateway>")
    .replaceAll(/[0-9a-f]{20,}/g, "<id>")
    .replaceAll(/\/(?:approve|review|oauth\/start)\/[^ \n"]+/g, "/review/<id>");
const button = (p, name) => p.getByRole("button", { name, exact: true });
async function step({ who, op, arg }) {
  let p = pages.get(who);
  if (op === "login") {
    const context = await browser.newContext({
      ignoreHTTPSErrors: true,
      viewport:
        who === "publisher"
          ? { width: 1220, height: 780 }
          : { width: 390, height: 828 },
      hasTouch: who !== "publisher",
      colorScheme: who === "reader" ? "dark" : "light",
    });
    await context.route("**/*", (r) => {
      const url = new URL(r.request().url());
      if (![base, issuer].includes(url.origin)) return r.abort();
      return r.continue();
    });
    p = await context.newPage();
    p.setDefaultTimeout(5200);
    pages.set(who, p);
    await p.goto(base + "/session");
    await p.getByLabel("One-time code", { exact: false }).fill(arg);
    const [res] = await Promise.all([
      p.waitForResponse((r) => r.request().method() === "POST"),
      button(p, "Sign in").click(),
    ]);
    assert.equal(res.status(), 200);
    const headers = await res.allHeaders();
    assert.equal(headers["cache-control"], "no-store");
    assert(
      headers["set-cookie"].includes("HttpOnly") &&
        headers["set-cookie"].includes("Secure") &&
        headers["set-cookie"].includes("SameSite=Strict"),
    );
    await p.getByRole("link", { name: "Open console" }).click();
    await p
      .getByRole("heading", { name: "Connections", exact: true })
      .waitFor();
  } else if (op === "snapshot") {
    await p.evaluate(() => document.fonts.ready);
    const info = await p.evaluate(() => ({
      ok: document.documentElement.scrollWidth <= window.innerWidth + 1,
      wide: innerWidth,
      script: !!window.__unsafe,
    }));
    assert(info.ok && !info.script);
    await p.screenshot({ path: join(folder, arg + ".png"), fullPage: true });
    return scrub(await p.locator("body").ariaSnapshot()).slice(0, 3000);
  } else if (op === "click") {
    await button(p, arg).click();
  } else if (op === "heading") {
    await p.getByRole("heading", { name: arg, exact: true }).waitFor();
  } else if (op === "link") {
    await p.getByRole("link", { name: arg, exact: true }).click();
  } else if (op === "has") {
    await p.getByText(arg, { exact: false }).first().waitFor();
  } else if (op === "absent") {
    assert(!(await p.getByText(arg, { exact: false }).count()));
  } else if (op === "fill") {
    await p.getByLabel(arg[0], { exact: true }).fill(arg[1]);
  } else if (op === "text") {
    return await p.getByLabel(arg, { exact: true }).inputValue();
  } else if (op === "reload") {
    await p.goto(base + "/console");
    await p
      .getByRole("heading", { name: "Connections", exact: true })
      .waitFor();
  } else if (op === "resize")
    await p.setViewportSize({ width: arg, height: 740 });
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
        .find((s) => s.includes("console.mjs:"));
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
