// Layout checks on the current authorized console. Only dimensions, computed
// styles, and fixture screenshot names are returned. No DOM or account text.
import assert from "node:assert/strict";
import { join } from "node:path";
import { writeFileSync } from "node:fs";

export async function measure(page, folder) {
  const original = page.viewportSize();
  const report = [];
  const wait = async () =>
    page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise((r) =>
        requestAnimationFrame(() => requestAnimationFrame(r)),
      );
    });
  const picture = async (name) => {
    await page.mouse.move(0, 0);
    return page.screenshot({
      path: join(folder, name + ".png"),
      animations: "disabled",
    });
  };
  async function inspect() {
    await wait();
    return page.evaluate(() => {
      const one = (s) => document.querySelector(s);
      const list = (s) =>
        [...document.querySelectorAll(s)].filter((el) => el.clientWidth);
      const rect = (el) => el.getBoundingClientRect();
      const round = (n) => Math.round(n * 100) / 100;
      const maximum = (a) => round(Math.max(0, ...a));
      const cells = list(".gridrow.hdr span"),
        row = one(".gridrow.record");
      const tab = list(".nav a, .bottomnav a");
      const controls = list(
        ".tophead button,.titlearea .solid,.tools button,.tools .searchbox,.gridrow .op,.gridrow .more,.bottomnav button,.bottomnav a",
      );
      const collisions = controls.flatMap((a, i) =>
        controls.slice(i + 1).filter((b) => {
          if (a.contains(b) || b.contains(a)) return false;
          const x = rect(a),
            y = rect(b);
          return (
            Math.min(x.right, y.right) > Math.max(x.left, y.left) + 1 &&
            Math.min(x.bottom, y.bottom) > Math.max(x.top, y.top) + 1
          );
        }),
      );
      const center = (el) =>
        (rect(el).top +
          rect(el).bottom +
          parseFloat(getComputedStyle(el).borderTopWidth) -
          parseFloat(getComputedStyle(el).borderBottomWidth)) /
        2;
      const targetBounds = (el) => {
        const r = rect(el);
        if (!el.matches(".tophead .face,.gridrow .more,.ctitle .solid"))
          return [r.width, r.height];
        const extra = getComputedStyle(
          el,
          el.matches(".ctitle .solid") ? "::before" : "::after",
        );
        const outside = (x) => Math.max(0, -parseFloat(x) || 0);
        return [
          r.width + outside(extra.left) + outside(extra.right),
          r.height + outside(extra.top) + outside(extra.bottom),
        ];
      };
      const rgb = (value) => value.match(/[.\d]+/g).map(Number);
      const lum = ([r, g, b]) =>
        [r, g, b]
          .map((c) => c / 255)
          .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
          .reduce((v, c, i) => v + c * [0.2126, 0.7152, 0.0722][i], 0);
      const ratio = (a, b) => {
        const [x, y] = [lum(a), lum(b)].sort((x, y) => x - y);
        return round((y + 0.05) / (x + 0.05));
      };
      const search = getComputedStyle(one(".tools .searchbox"));
      const bg = rgb(search.backgroundColor);
      const borderPaint = rgb(search.borderColor);
      const opacity = borderPaint[3] ?? 1;
      const painted = borderPaint.map(
        (channel, i) => opacity * channel + (1 - opacity) * bg[i],
      );
      const main = rgb(getComputedStyle(document.body).backgroundColor);
      const surface = rgb(getComputedStyle(one(".frame")).backgroundColor);
      const focus = rgb(
        getComputedStyle(document.documentElement)
          .getPropertyValue("--focus")
          .trim()
          .replace(/^#(..)(..)(..)$/, (_, r, g, b) =>
            [r, g, b].map((h) => parseInt(h, 16)).join(","),
          ),
      );
      const border = getComputedStyle(one(".frame"));
      const nav = document.querySelector(".bottomnav");
      return {
        width: innerWidth,
        height: innerHeight,
        theme: document.documentElement.dataset.theme,
        fontLoaded: document.fonts.check("14px Geist"),
        boxes: Object.fromEntries(
          [
            ".tophead",
            ".nav",
            ".titlearea h1",
            ".titlearea .solid",
            ".tools .searchbox",
            ".frame",
            ".gridrow.hdr",
            ".gridrow.record",
            ".gridrow.record .badge, .gridrow.record .tile",
            ".bottomnav",
          ].map((key) => {
            const el = one(key);
            if (!el) return [key, null];
            const r = rect(el),
              styles = getComputedStyle(el);
            return [
              key,
              {
                box: [r.left, r.top, r.width, r.height].map(round),
                font: parseFloat(styles.fontSize),
                radius: parseFloat(styles.borderTopLeftRadius),
                border: parseFloat(styles.borderBottomWidth),
              },
            ];
          }),
        ),
        overflow: maximum(
          list(
            "html,#stage,.content,.webmain,.frame,.gridrow,.titlearea,.tophead,.bottomnav,.tools,.card,.modalbody,.modalfoot",
          ).map((el) => el.scrollWidth - el.clientWidth),
        ),
        collisions: collisions.length,
        minHitHeight: round(
          Math.min(...controls.map((e) => targetBounds(e)[1])),
        ),
        minHitWidth: round(
          Math.min(...controls.map((e) => targetBounds(e)[0])),
        ),
        fieldEdgeContrast: ratio(painted, main),
        focusContrast: ratio(focus, surface),
        textContrast: ratio(
          rgb(getComputedStyle(one(".titlearea p")).color),
          main,
        ),
        framePadding: round(rect(row.children[0]).left - rect(row).left),
        rowHeight: round(rect(row).height),
        tabStops: tab.map((el) => [
          round(rect(el).left),
          round(rect(el).width),
        ]),
        leftEdgeDifference: round(
          Math.abs(rect(one(".titlearea")).left - rect(one(".frame")).left),
        ),
        columnError: maximum(
          cells.map((el, i) =>
            Math.abs(rect(el).left - rect(row.children[i]).left),
          ),
        ),
        rowCenterError: maximum(
          [...row.children]
            .filter((el) => el.clientWidth)
            .map((el) => Math.abs(center(row) - center(el))),
        ),
        frameStroke: parseFloat(border.borderLeftWidth),
        radius: parseFloat(border.borderRadius),
        divider: parseFloat(getComputedStyle(row).borderBottomWidth),
        controlHeights: controls.map((el) => round(rect(el).height)),
        bottomEdge: round(
          nav.clientWidth ? Math.abs(innerHeight - rect(nav).bottom) : 0,
        ),
      };
    });
  }
  try {
    for (const width of [
      320, 360, 375, 390, 414, 640, 700, 701, 768, 820, 980, 1024, 1240, 1366,
      1536,
    ]) {
      await page.setViewportSize({ width, height: width < 701 ? 844 : 866 });
      const measurement = await inspect();
      report.push(measurement);
      assert.equal(measurement.overflow, 0, "Overflow at " + width);
      const minHit = width <= 700 ? 40 : 28;
      assert(
        measurement.minHitHeight >= minHit && measurement.minHitWidth >= minHit,
        "Touch size at " + width,
      );
      assert(
        measurement.fieldEdgeContrast >= 3 &&
          measurement.focusContrast >= 3 &&
          measurement.textContrast >= 4.5,
        "Contrast at " + width,
      );
      if ([320, 360, 768].includes(width))
        await picture("layout-" + measurement.theme + "-" + width);
      assert.equal(
        measurement.collisions,
        0,
        "Overlapping targets at " + width,
      );
      assert(
        measurement.columnError <= 1 &&
          measurement.rowCenterError <= 1 &&
          measurement.leftEdgeDifference <= 1,
        "Alignment at " + width,
      );
      assert(
        measurement.frameStroke === 1 &&
          measurement.divider === 1 &&
          measurement.bottomEdge <= 1 &&
          measurement.fontLoaded,
        "Stroke or font at " + width,
      );
      if ([390, 1366].includes(width)) {
        await picture("layout-" + measurement.theme + "-" + width);
        const filter = page.getByRole("button", {
          name: "Filter",
          exact: true,
        });
        await filter.focus();
        await page.keyboard.press("Tab");
        const ring = await page.evaluate(() => {
          const node = document.activeElement;
          const style = getComputedStyle(
            node,
            node.matches(".jump-row") ? "::after" : null,
          );
          return {
            visible: node.matches(":focus-visible"),
            stroke: parseFloat(style.outlineWidth),
            offset: parseFloat(style.outlineOffset),
            solid: style.outlineStyle === "solid",
          };
        });
        measurement.keyboardFocus = ring;
        assert(
          ring.visible && ring.solid && ring.stroke === 2 && ring.offset <= -2,
          "Inset keyboard focus at " + width,
        );
        await picture("focus-" + measurement.theme + "-" + width);
        for (const name of ["Clients", "Skills", "Connections"]) {
          await page
            .locator("nav:visible")
            .getByRole("link", { name, exact: true })
            .click();
          await page
            .locator("main:not([aria-busy]) h1")
            .filter({ hasText: name })
            .first()
            .waitFor();
          const active = await page.evaluate(() =>
            [...document.querySelectorAll(".nav a, .bottomnav a")]
              .filter((e) => e.clientWidth)
              .map((e) =>
                [
                  e.getBoundingClientRect().x,
                  e.getBoundingClientRect().width,
                ].map((n) => Math.round(n * 100) / 100),
              ),
          );
          assert.deepEqual(
            active,
            measurement.tabStops,
            "Tab width shifted at " + width,
          );
        }
      }
    }
    const mobile = report.find((v) => v.width === 390);
    await page.setViewportSize({ width: 390, height: 844 });
    const cdp = await page.context().newCDPSession(page);
    try {
      await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: 390,
        height: 844,
        deviceScaleFactor: 2,
        mobile: false,
      });
      await wait();
      mobile.devicePixelRatio = await page.evaluate(
        () => window.devicePixelRatio,
      );
      assert.equal(mobile.devicePixelRatio, 2);
      const retina = Buffer.from(
        (
          await cdp.send("Page.captureScreenshot", {
            format: "png",
            fromSurface: true,
          })
        ).data,
        "base64",
      );
      writeFileSync(join(folder, "retina-" + mobile.theme + ".png"), retina);
      mobile.retinaPixels = [retina.readUInt32BE(16), retina.readUInt32BE(20)];
      assert.deepEqual(mobile.retinaPixels, [780, 1688]);
      const doubled = await inspect();
      assert.equal(doubled.rowHeight, mobile.rowHeight);
      assert.deepEqual(doubled.tabStops, mobile.tabStops);
    } finally {
      await cdp.send("Emulation.clearDeviceMetricsOverride");
      await cdp.detach();
    }
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.setViewportSize({ width: 390, height: 416 });
    await wait();
    await page
      .getByRole("button", { name: "Add connection", exact: true })
      .tap();
    await page.getByLabel("MCP URL", { exact: true }).focus();
    await page
      .getByLabel("MCP URL", { exact: true })
      .fill("https://docs.google.com/spreadsheets/d/temporary");
    await page.getByText("Google Sheets", { exact: true }).first().waitFor();
    await page.getByLabel("Short name").focus();
    await wait();
    mobile.reducedMotion = await page.evaluate(
      () =>
        getComputedStyle(document.querySelector("#sheet")).animationName ===
        "none",
    );
    assert(mobile.reducedMotion, "Disabled motion");
    await picture("keyboard-" + report[0].theme);
    assert(
      await page.evaluate(() => {
        const r = document.activeElement.getBoundingClientRect(),
          sheet = document.querySelector("#sheet");
        return (
          r.bottom <=
            sheet.querySelector(".modalfoot").getBoundingClientRect().top + 1 &&
          r.top >=
            sheet.querySelector(".modalhead").getBoundingClientRect().bottom - 1
        );
      }),
      "Focused field obscured",
    );
    await page.getByRole("button", { name: "Close", exact: true }).click();
    await page.waitForSelector("dialog[open]", { state: "hidden" });
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await page.setViewportSize({ width: 1280, height: 900 });
    // Equivalent CSS layout width to a 640px viewport, plus user text-spacing overrides.
    await page.evaluate(() => {
      const sheet = document.styleSheets[0];
      sheet.insertRule("html{zoom:2}", sheet.cssRules.length);
      sheet.insertRule(
        "body * {line-height:1.5 !important; letter-spacing:.12em !important; word-spacing:.16em !important}",
        sheet.cssRules.length,
      );
    });
    await wait();
    await picture("large-text-" + report[0].theme);
    const fits = await page.evaluate(() =>
      [
        ...document.querySelectorAll(
          ".frame,.gridrow,.content,.tools,.webmain,.titlearea",
        ),
      ]
        .filter((e) => e.clientWidth)
        .every((e) => e.scrollWidth <= e.clientWidth + 1),
    );
    assert(fits, "Large-text layout");
    await page.evaluate(() => {
      const sheet = document.styleSheets[0];
      sheet.deleteRule(sheet.cssRules.length - 1);
      sheet.deleteRule(sheet.cssRules.length - 1);
    });
  } finally {
    if (report.length)
      writeFileSync(
        join(folder, "geometry-" + report[0].theme + ".json"),
        JSON.stringify(report, null, 2) + "\n",
      );
    await page.setViewportSize(original);
  }
  return report;
}
