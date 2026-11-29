#!/usr/bin/env node
// QA Visual Pass — Kotoba UI screenshots + geometry audit
// Uses playwright-core with system Edge. Serves via Vite dev on :1425 (spawned by runner) or attaches to existing server.
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(__dirname, "..");
const OUT = path.join(REPO, ".qa", "visual-pass");
await mkdir(OUT, { recursive: true });

const URL = process.env.QA_URL || "http://localhost:1425/";
const EDGE = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";

const browser = await chromium.launch({
  executablePath: EDGE,
  headless: true,
  args: ["--no-sandbox", "--disable-dev-shm-usage", "--force-device-scale-factor=1"],
});

const report = { viewports: [], screens: [], geometry: {}, errors: [] };

async function auditGeometry(page, label) {
  const data = await page.evaluate(() => {
    function visible(el) {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== "hidden" && getComputedStyle(el).display !== "none";
    }
    function elDesc(el) {
      const id = el.getAttribute("data-testid") || el.id || "";
      const txt = (el.textContent || "").trim().replace(/\s+/g, " ").slice(0, 40);
      const aria = el.getAttribute("aria-label") || "";
      return `${el.tagName.toLowerCase()}${id ? "#" + id : ""} "${(aria || txt || "").slice(0, 40)}"`;
    }
    const overlaps = [];
    const overflows = [];
    const crushed = [];
    // sibling text/button overlap check: group visible buttons/spans/p/labels by parent
    const candidates = Array.from(document.querySelectorAll("button, a, h1, h2, h3, p, span, label, input, select"));
    // filter to visible leaves
    const vis = candidates.filter(visible);
    // overflow: element wider than viewport or parent horizontally
    for (const el of vis) {
      const r = el.getBoundingClientRect();
      if (r.right > window.innerWidth + 1.5 || r.left < -1.5) {
        overflows.push({ el: elDesc(el), rect: [Math.round(r.left), Math.round(r.top), Math.round(r.right), Math.round(r.bottom)], vw: window.innerWidth });
      }
      // crushed text: span/p/div with text but width <30px
      if ((el.tagName === "SPAN" || el.tagName === "P" || el.tagName === "DIV") && (el.textContent || "").trim().length > 3 && r.width < 30 && r.width > 0) {
        crushed.push({ el: elDesc(el), width: Math.round(r.width), height: Math.round(r.height) });
      }
    }
    // overlap between siblings: check pairs sharing same parent
    const byParent = new Map();
    for (const el of vis) {
      if (!el.parentElement) continue;
      const key = el.parentElement;
      if (!byParent.has(key)) byParent.set(key, []);
      byParent.get(key).push(el);
    }
    for (const [parent, kids] of byParent) {
      for (let i = 0; i < kids.length; i++) {
        for (let j = i + 1; j < kids.length; j++) {
          const a = kids[i].getBoundingClientRect();
          const b = kids[j].getBoundingClientRect();
          // ignore nested (one contains other) and zero area
          if (kids[i].contains(kids[j]) || kids[j].contains(kids[i])) continue;
          const ox = Math.min(a.right, b.right) - Math.max(a.left, b.left);
          const oy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
          if (ox > 2 && oy > 2) {
            overlaps.push({ a: elDesc(kids[i]), b: elDesc(kids[j]), ox: Math.round(ox), oy: Math.round(oy), aRect: [Math.round(a.left), Math.round(a.top)], bRect: [Math.round(b.left), Math.round(b.top)] });
          }
        }
      }
    }
    // Apsis leftover check
    const bodyText = document.body?.innerText || "";
    const apsisHits = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, null);
    let n;
    while ((n = walker.nextNode())) {
      const t = n.nodeValue || "";
      if (/\bApsis\b/.test(t)) {
        const parent = n.parentElement;
        // filter to visible parents
        if (parent && visible(parent)) apsisHits.push({ text: t.trim().slice(0, 80), tag: parent.tagName.toLowerCase(), testid: parent.getAttribute("data-testid") || "" });
      }
    }
    return { overlaps: overlaps.slice(0, 30), overflows: overflows.slice(0, 30), crushed: crushed.slice(0, 30), apsisHits: apsisHits.slice(0, 30), title: document.title, vw: window.innerWidth, vh: window.innerHeight };
  });
  report.geometry[label] = data;
  console.log(`[audit:${label}] overlaps=${data.overlaps.length} overflows=${data.overflows.length} crushed=${data.crushed.length} apsis=${data.apsisHits.length}`);
  if (data.overlaps.length) console.log(JSON.stringify(data.overlaps, null, 2));
  if (data.overflows.length) console.log(JSON.stringify(data.overflows, null, 2));
  if (data.crushed.length) console.log(JSON.stringify(data.crushed, null, 2));
  if (data.apsisHits.length) console.log(JSON.stringify(data.apsisHits, null, 2));
  return data;
}

async function shot(page, name) {
  const p = path.join(OUT, name);
  await page.screenshot({ path: p, fullPage: false });
  console.log("saved", p);
  return p;
}

async function waitShell(page) {
  await page.waitForSelector('[data-testid="kotoba-shell"]', { timeout: 20000 });
  await page.waitForTimeout(900);
}

async function closeOnboardingIfOpen(page) {
  const modal = page.locator('[data-testid="onboarding-modal"]');
  if (await modal.count() > 0 && await modal.first().isVisible().catch(() => false)) {
    // click Skip setup
    const skip = page.locator('button:has-text("Skip setup")').first();
    if (await skip.count() > 0) {
      await skip.click().catch(() => {});
      await page.waitForTimeout(500);
    } else {
      // close X
      await page.locator('[data-testid="onboarding-modal"] button[aria-label="Close setup"]').first().click().catch(() => {});
      await page.waitForTimeout(500);
    }
  }
}

async function openSettings(page) {
  // Prefer gear button
  const gear = page.locator('button[aria-label="Open settings"]');
  if (await gear.count() > 0 && await gear.first().isVisible().catch(() => false)) {
    await gear.first().click();
  } else {
    // fallback: telemetry linked/offline button
    await page.locator('[data-testid="apsis-telemetry-bar"] button').first().click();
  }
  await page.waitForSelector('[data-testid="provider-settings-modal"]', { timeout: 8000 });
  await page.waitForTimeout(700);
}

async function closeSettings(page) {
  const close = page.locator('button[aria-label="Close provider settings"]');
  if (await close.count() > 0) {
    await close.first().click();
    await page.waitForTimeout(500);
  } else {
    await page.keyboard.press("Escape");
    await page.waitForTimeout(500);
  }
}

try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const page = await context.newPage();
  page.on("console", m => { if (m.type() === "error") report.errors.push(m.text()); });
  page.on("pageerror", e => report.errors.push(String(e)));

  console.log("goto", URL);
  await page.goto(URL, { waitUntil: "networkidle", timeout: 30000 });
  await waitShell(page);
  // Dismiss auto onboarding for home capture
  await closeOnboardingIfOpen(page);
  await page.screenshot({ path: path.join(OUT, "01-home.png"), fullPage: false });
  console.log("saved 01-home.png");
  report.screens.push("01-home.png");
  await auditGeometry(page, "01-home-1280");

  // Also 1024x700 home check
  await page.setViewportSize({ width: 1024, height: 700 });
  await page.waitForTimeout(600);
  await page.screenshot({ path: path.join(OUT, "01-home-1024.png"), fullPage: false });
  console.log("saved 01-home-1024.png");
  report.screens.push("01-home-1024.png");
  await auditGeometry(page, "01-home-1024");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.waitForTimeout(500);

  // 02 settings providers
  await openSettings(page);
  await page.screenshot({ path: path.join(OUT, "02-settings-providers.png"), fullPage: false });
  console.log("saved 02-settings-providers.png");
  report.screens.push("02-settings-providers.png");
  await auditGeometry(page, "02-settings-providers-1280");

  await page.setViewportSize({ width: 1024, height: 700 });
  await page.waitForTimeout(700);
  await page.screenshot({ path: path.join(OUT, "02-settings-providers-1024.png"), fullPage: false });
  console.log("saved 02-settings-providers-1024.png");
  report.screens.push("02-settings-providers-1024.png");
  await auditGeometry(page, "02-settings-providers-1024");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.waitForTimeout(500);

  // 03 themes tab
  await page.locator('[data-testid="settings-tab-themes"]').click();
  await page.waitForTimeout(900);
  await page.screenshot({ path: path.join(OUT, "03-settings-themes.png"), fullPage: false });
  console.log("saved 03-settings-themes.png");
  report.screens.push("03-settings-themes.png");
  await auditGeometry(page, "03-settings-themes-1280");
  // verify Pinewood card exists
  const pineCount = await page.locator('[data-testid="theme-card-raccoon"]').count();
  console.log("theme-card-raccoon count:", pineCount);
  report.pinewoodCardFound = pineCount > 0;

  // 04 activate Pinewood Bandit
  const apply = page.locator('[data-testid="theme-apply-raccoon"]');
  if (await apply.count() > 0) {
    await apply.click();
    await page.waitForTimeout(1000);
  } else {
    console.log("WARN: theme-apply-raccoon not found");
    report.errors.push("theme-apply-raccoon missing");
    // try alternative selector
    const alt = page.locator('button:has-text("Apply skin")').first();
    if (await alt.count() > 0) { await alt.click(); await page.waitForTimeout(1000); }
  }
  await closeSettings(page);
  await page.waitForTimeout(900);
  await page.screenshot({ path: path.join(OUT, "04-raccoon-theme.png"), fullPage: false });
  console.log("saved 04-raccoon-theme.png");
  report.screens.push("04-raccoon-theme.png");
  await auditGeometry(page, "04-raccoon-1280");
  const raccoonVisible = await page.locator('[data-testid="raccoon-pet"]').count();
  console.log("raccoon-pet count:", raccoonVisible);
  report.raccoonFound = raccoonVisible > 0;
  // also 1024 check for raccoon
  await page.setViewportSize({ width: 1024, height: 700 });
  await page.waitForTimeout(600);
  await page.screenshot({ path: path.join(OUT, "04-raccoon-theme-1024.png"), fullPage: false });
  console.log("saved 04-raccoon-theme-1024.png");
  report.screens.push("04-raccoon-theme-1024.png");
  await auditGeometry(page, "04-raccoon-1024");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.waitForTimeout(500);

  // 05 onboarding via Add provider
  await openSettings(page);
  // click Add provider in rail (first match)
  const addBtn = page.locator('[data-testid="provider-settings-modal"] button:has-text("Add provider")').first();
  if (await addBtn.count() > 0) {
    await addBtn.click();
  } else {
    // fallback: any Add button
    await page.locator('[data-testid="provider-settings-modal"] button').filter({ hasText: "Add" }).first().click();
  }
  await page.waitForSelector('[data-testid="onboarding-modal"]', { timeout: 8000 });
  await page.waitForTimeout(800);
  await page.screenshot({ path: path.join(OUT, "05-onboarding.png"), fullPage: false });
  console.log("saved 05-onboarding.png");
  report.screens.push("05-onboarding.png");
  await auditGeometry(page, "05-onboarding-1280");
  // also 1024
  await page.setViewportSize({ width: 1024, height: 700 });
  await page.waitForTimeout(600);
  await page.screenshot({ path: path.join(OUT, "05-onboarding-1024.png"), fullPage: false });
  console.log("saved 05-onboarding-1024.png");
  report.screens.push("05-onboarding-1024.png");
  await auditGeometry(page, "05-onboarding-1024");

  await context.close();
} catch (e) {
  console.error(e);
  report.errors.push(String(e));
} finally {
  await browser.close();
  await writeFile(path.join(OUT, "geometry-report.json"), JSON.stringify(report, null, 2));
  console.log("report written");
}
