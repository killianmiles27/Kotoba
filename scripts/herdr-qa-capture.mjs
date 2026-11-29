#!/usr/bin/env node
/**
 * Full-app Herdr QA capture & free static checks for Kotoba.
 * Captures key views into qa/shots/<phase>/ and writes qa/static.json.
 * Usage: node scripts/herdr-qa-capture.mjs --phase before|after [--port 1426]
 */
import { createRequire } from "node:module";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright-core");

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");

const args = process.argv.slice(2);
const phaseIdx = args.indexOf("--phase");
const phase = phaseIdx >= 0 ? args[phaseIdx + 1] : "before";
const portIdx = args.indexOf("--port");
const port = portIdx >= 0 ? Number(args[portIdx + 1]) : 1426;

const SHOTS_DIR = path.join(REPO_ROOT, "qa", "shots", phase);
const STATIC_JSON = path.join(REPO_ROOT, "qa", "static.json");

const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
];

import { existsSync } from "node:fs";
const executablePath = EDGE_PATHS.find((p) => existsSync(p));
if (!executablePath) {
  console.error("No Edge/Chrome executable found");
  process.exit(2);
}

await mkdir(SHOTS_DIR, { recursive: true });

async function runStaticChecks(page, label) {
  return await page.evaluate((lbl) => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const horizScroll = document.documentElement.scrollWidth > vw + 2;
    const offscreen = [];
    const clipped = [];
    const badText = [];

    const badPatterns = [/\bundefined\b/i, /\bNaN\b/, /\bTODO\b/, /\blorem ipsum\b/i, /\bApsis\b/];

    const els = document.querySelectorAll("button, a, h1, h2, h3, p, span, label, input, select");
    for (const el of els) {
      const style = window.getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || parseFloat(style.opacity) === 0) continue;
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      if (r.right > vw + 4 && el.closest("[data-testid='provider-settings-modal'], [data-testid='onboarding-modal'], aside, header, main")) {
        // Ignore intentionally off-canvas hidden elements
        if (r.left < vw) {
          offscreen.push({ tag: el.tagName, text: (el.textContent || "").trim().slice(0, 40), right: Math.round(r.right), vw });
        }
      }
      // Check text overflow clipping on non-truncate elements
      if (
        el.scrollWidth > el.clientWidth + 4 &&
        style.overflowX === "hidden" &&
        style.textOverflow !== "ellipsis" &&
        el.tagName !== "INPUT" &&
        (el.textContent || "").trim().length > 0
      ) {
        clipped.push({
          tag: el.tagName,
          text: (el.textContent || "").trim().slice(0, 40),
          sw: Math.round(el.scrollWidth),
          cw: Math.round(el.clientWidth),
        });
      }
    }

    // Check visible leaf text nodes for placeholder/debug/legacy strings
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      const txt = (node.nodeValue || "").trim();
      if (!txt) continue;
      const parent = node.parentElement;
      if (!parent) continue;
      const st = window.getComputedStyle(parent);
      if (st.display === "none" || st.visibility === "hidden") continue;
      for (const pat of badPatterns) {
        if (pat.test(txt)) {
          // Allow .apsis-theme.json file extension mentions
          if (pat.source.includes("Apsis") && /\.apsis-theme\.json/i.test(txt)) continue;
          badText.push({ match: pat.source, text: txt.slice(0, 80) });
        }
      }
    }

    return {
      label: lbl,
      viewport: `${vw}x${vh}`,
      horizScroll,
      offscreen: offscreen.slice(0, 10),
      clipped: clipped.slice(0, 10),
      badText: badText.slice(0, 10),
    };
  }, label);
}

const browser = await chromium.launch({ executablePath, headless: true });
const consoleErrors = [];
const pageErrors = [];
const failedRequests = [];
const checks = [];
const shots = [];

try {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const page = await ctx.newPage();

  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => pageErrors.push(String(err)));
  page.on("requestfailed", (req) => {
    const url = req.url();
    if (!url.includes("fonts.googleapis.com") && !url.includes("fonts.gstatic.com")) {
      failedRequests.push({ url, err: req.failure()?.errorText });
    }
  });

  await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "networkidle", timeout: 20000 });
  await page.waitForTimeout(800);

  // Dismiss onboarding if auto-opened so we capture Home cleanly first
  const onb = page.locator('[data-testid="onboarding-modal"]');
  if (await onb.isVisible().catch(() => false)) {
    const skip = onb.locator('button:has-text("Skip")').first();
    if (await skip.isVisible().catch(() => false)) {
      await skip.click();
      await page.waitForTimeout(400);
    }
  }

  async function snap(filename, label) {
    const out = path.join(SHOTS_DIR, filename);
    await page.screenshot({ path: out });
    shots.push(`qa/shots/${phase}/${filename}`);
    checks.push(await runStaticChecks(page, label));
    console.log(`captured ${filename}`);
  }

  // 1. Home Desk (1280x800)
  await snap("01-home-1280.png", "Home Desk (1280x800)");

  // 2. Projects view (with Skills & Folder Mount)
  const projBtn = page.locator('aside button:has-text("Projects")').first();
  if (await projBtn.isVisible().catch(() => false)) {
    await projBtn.click();
    await page.waitForTimeout(500);
    await snap("02-projects-1280.png", "Projects & Skills (1280x800)");
  }

  // 3. Artifacts view
  const artBtn = page.locator('aside button:has-text("Files")').first();
  if (await artBtn.isVisible().catch(() => false)) {
    await artBtn.click();
    await page.waitForTimeout(500);
    await snap("03-artifacts-1280.png", "Artifacts (1280x800)");
  }

  // Return to Home
  const newBtn = page.locator('aside button:has-text("New session")').first();
  if (await newBtn.isVisible().catch(() => false)) {
    await newBtn.click();
    await page.waitForTimeout(400);
  }

  // 4. Open Settings -> General
  await page.locator('button[aria-label="Open settings"]').first().click();
  await page.waitForSelector('[data-testid="provider-settings-modal"]', { timeout: 8000 });
  await page.waitForTimeout(500);

  const generalTab = page.locator('[data-testid="settings-tab-general"], button:has-text("General")').first();
  if (await generalTab.isVisible().catch(() => false)) {
    await generalTab.click();
    await page.waitForTimeout(400);
    await snap("04-settings-general.png", "Settings > General");
  }

  // 5. Settings -> AI Models
  const provTab = page.locator('[data-testid="settings-tab-providers"], button:has-text("AI Models")').first();
  if (await provTab.isVisible().catch(() => false)) {
    await provTab.click();
    await page.waitForTimeout(400);
    await snap("05-settings-models.png", "Settings > AI Models");
  }

  // 6. Settings -> Themes
  const themesTab = page.locator('[data-testid="settings-tab-themes"], button:has-text("Themes")').first();
  if (await themesTab.isVisible().catch(() => false)) {
    await themesTab.click();
    await page.waitForTimeout(500);
    await snap("06-settings-themes.png", "Settings > Themes");
  }

  // Apply Pinewood · Bandit (Raccoon) theme
  const raccoonApply = page.locator('[data-testid="theme-apply-raccoon"], [data-testid="theme-card-raccoon"] button:has-text("Apply")').first();
  if (await raccoonApply.isVisible().catch(() => false)) {
    await raccoonApply.click();
    await page.waitForTimeout(500);
  }

  // 7. Settings -> Permissions (Advanced)
  const autoTab = page.locator('[data-testid="settings-tab-autonomy"], button:has-text("Permissions")').first();
  if (await autoTab.isVisible().catch(() => false)) {
    await autoTab.click();
    await page.waitForTimeout(400);
    await snap("07-settings-permissions.png", "Settings > Permissions (Pinewood Light)");
  }

  // Close Settings -> capture Raccoon Home Desk (Light theme)
  await page.locator('button[aria-label="Close settings"], button[aria-label="Close provider settings"], button:has-text("Done")').first().click();
  await page.waitForTimeout(500);
  await snap("08-raccoon-home-1280.png", "Pinewood Bandit Raccoon Home (1280x800)");

  // 9. Narrow desktop viewport (900x680)
  await page.setViewportSize({ width: 900, height: 680 });
  await page.waitForTimeout(400);
  await snap("09-raccoon-home-900.png", "Pinewood Bandit Home (900x680)");

  // 10. Onboarding Modal (at 1280x800)
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.waitForTimeout(300);
  await page.locator('button[aria-label="Open settings"]').first().click();
  await page.waitForSelector('[data-testid="provider-settings-modal"]', { timeout: 8000 });
  await page.waitForTimeout(300);
  const provTab2 = page.locator('[data-testid="settings-tab-providers"], button:has-text("AI Models")').first();
  if (await provTab2.isVisible().catch(() => false)) await provTab2.click();
  await page.waitForTimeout(300);
  const addBtn = page.locator('button:has-text("Add provider")').first();
  if (await addBtn.isVisible().catch(() => false)) {
    await addBtn.click();
    await page.waitForSelector('[data-testid="onboarding-modal"]', { timeout: 8000 });
    await page.waitForTimeout(500);
    await snap("10-onboarding-step1.png", "Onboarding Step 1 (1280x800)");
  }

  const report = {
    phase,
    timestamp: new Date().toISOString(),
    shots,
    consoleErrors,
    pageErrors,
    failedRequests,
    checks,
  };
  await writeFile(STATIC_JSON, JSON.stringify(report, null, 2));

  const issues =
    consoleErrors.length +
    pageErrors.length +
    failedRequests.length +
    checks.reduce((acc, c) => acc + (c.horizScroll ? 1 : 0) + c.offscreen.length + c.clipped.length + c.badText.length, 0);

  console.log(JSON.stringify({ phase, shots: shots.length, consoleErrors: consoleErrors.length, pageErrors: pageErrors.length, failedRequests: failedRequests.length, issues }, null, 2));
  process.exitCode = issues > 0 ? 1 : 0;
} finally {
  await browser.close();
}
