#!/usr/bin/env node
/**
 * Captures dark + light screenshots and runs free static QA checks
 * for all Work Harness v2 surfaces in Kotoba.
 */
import { createRequire } from "node:module";
import { existsSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright-core");

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");

const args = process.argv.slice(2);
const portIdx = args.indexOf("--port");
const port = portIdx >= 0 ? Number(args[portIdx + 1]) : 5177;

const OUT_DIR = path.join(REPO_ROOT, "qa", "harness-qa");
const SHOTS_DIR = path.join(OUT_DIR, "shots", "after");
const STATIC_JSON = path.join(OUT_DIR, "static.json");

const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
];

const executablePath = EDGE_PATHS.find((p) => existsSync(p));
if (!executablePath) {
  console.error("No Edge/Chrome executable found");
  process.exit(2);
}

await mkdir(SHOTS_DIR, { recursive: true });

const STATES = [
  { id: "shell", query: "" },
  { id: "inspector", query: "?harness=inspector" },
  { id: "stepper", query: "?harness=stepper" },
  { id: "diff", query: "?harness=diff" },
  { id: "claims", query: "?harness=claims" },
];

const VIEWPORTS = [
  { label: "1440", width: 1440, height: 900 },
  { label: "834", width: 834, height: 760 },
];

const THEMES = [
  { name: "light", colorScheme: "light", themeId: "wren" },
  { name: "dark", colorScheme: "dark", themeId: "wren" },
];

/**
 * Applies Wren editorial theme in light (#FDF9F0) or dark (#0D1426) mode.
 */
async function forceKotobaTheme(page, mode) {
  await page.evaluate((themeMode) => {
    const root = document.documentElement;
    root.dataset.themeMode = themeMode;
    root.dataset.colorMode = themeMode;
    root.dataset.theme = "wren";
    root.classList.remove("dark", "light");
    root.classList.add(themeMode);
    root.style.colorScheme = themeMode;
    try {
      window.localStorage.setItem("kotoba:theme", "wren");
      window.localStorage.setItem("kotoba:colorMode", themeMode);
      window.localStorage.setItem("kotoba:themeMode", themeMode);
    } catch {}
  }, mode);
}

async function runStaticChecks(page, label) {
  return await page.evaluate((lbl) => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const horizScroll = document.documentElement.scrollWidth > vw + 2;
    const clipped = [];
    const badText = [];
    const badPatterns = [/\bundefined\b/i, /\bNaN\b/, /\bTODO\b/, /\blorem ipsum\b/i];

    const els = document.querySelectorAll("button, a, h1, h2, h3, p, span, label");
    for (const el of els) {
      const style = window.getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || parseFloat(style.opacity) === 0) continue;
      const r = el.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      if (
        el.scrollWidth > el.clientWidth + 4 &&
        style.overflowX === "hidden" &&
        style.textOverflow !== "ellipsis" &&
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
          badText.push({ match: pat.source, text: txt.slice(0, 80) });
        }
      }
    }

    const badge = document.querySelector("[data-testid='harness-profile-badge']");
    const drawer = document.querySelector("[data-testid='work-harness-drawer']");

    return {
      label: lbl,
      viewport: `${vw}x${vh}`,
      horizScroll,
      clippedCount: clipped.length,
      clipped: clipped.slice(0, 8),
      badTextCount: badText.length,
      badText: badText.slice(0, 8),
      hasProfileBadge: Boolean(badge),
      hasDrawer: Boolean(drawer),
    };
  }, label);
}

const browser = await chromium.launch({ executablePath, headless: true });
const consoleErrors = [];
const pageErrors = [];
const failedRequests = [];
const checks = [];
const shots = [];
const themeBackgrounds = { dark: null, light: null };

try {
  for (const theme of THEMES) {
    for (const vp of VIEWPORTS) {
      const ctx = await browser.newContext({
        viewport: { width: vp.width, height: vp.height },
        colorScheme: theme.colorScheme,
        deviceScaleFactor: 1,
      });
      await ctx.addInitScript((themeName) => {
        try {
          window.localStorage.setItem("kotoba:theme", "apsis");
          window.localStorage.setItem("kotoba:colorMode", themeName);
          window.localStorage.setItem("kotoba:themeMode", themeName);
          window.localStorage.setItem("kotoba:onboarding_done", "1");
        } catch {}
      }, theme.name);

      const page = await ctx.newPage();
      page.on("console", (msg) => {
        if (msg.type() === "error") consoleErrors.push(`[${theme.name}/${vp.label}] ${msg.text()}`);
      });
      page.on("pageerror", (err) => {
        pageErrors.push(`[${theme.name}/${vp.label}] ${err.message}`);
      });
      page.on("requestfailed", (req) => {
        failedRequests.push(`[${theme.name}/${vp.label}] ${req.url()}`);
      });

      for (const st of STATES) {
        // Capture 1440 for all states, and 834 for shell + inspector + diff to stay under 12-16 shots
        if (vp.label === "834" && !["shell", "inspector", "diff"].includes(st.id)) continue;
        const url = `http://127.0.0.1:${port}/${st.query}`;
        await page.goto(url, { waitUntil: "domcontentloaded", timeout: 20000 });
        await page.waitForTimeout(700);
        // Let ThemeRuntime mount first; otherwise it overwrites the mode below.
        await page
          .waitForFunction(() => Boolean(document.documentElement.dataset.colorMode), null, { timeout: 10000 })
          .catch(() => {});
        await forceKotobaTheme(page, theme.name);
        await page.waitForTimeout(250);

        const bodyBg = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
        if (!themeBackgrounds[theme.name]) themeBackgrounds[theme.name] = bodyBg;

        const label = `${st.id}-${vp.label}-${theme.name}`;
        const outPath = path.join(SHOTS_DIR, `${label}.png`);
        await page.screenshot({ path: outPath });
        shots.push(path.relative(REPO_ROOT, outPath).replace(/\\/g, "/"));
        checks.push(await runStaticChecks(page, label));
      }

      await ctx.close();
    }
  }
} finally {
  await browser.close();
}

const darkBg = themeBackgrounds.dark;
const lightBg = themeBackgrounds.light;
if (!darkBg || !lightBg || darkBg === lightBg) {
  console.error(
    `[theme-check] FAIL: darkBg=${darkBg} lightBg=${lightBg}. Dark and light captures have the same body background; refusing to report a CLEAN QA result.`,
  );
  process.exit(1);
}
console.log(`[theme-check] darkBg=${darkBg} lightBg=${lightBg}`);

const totalIssues =
  consoleErrors.length +
  pageErrors.length +
  failedRequests.length +
  checks.filter((c) => c.horizScroll || c.clippedCount > 0 || c.badTextCount > 0).length;

const report = {
  generatedAt: new Date().toISOString(),
  status: totalIssues === 0 ? "CLEAN" : "ISSUES_FOUND",
  totalShots: shots.length,
  totalIssues,
  consoleErrors,
  pageErrors,
  failedRequests,
  checks,
  shots,
  themeBackgrounds: { dark: darkBg, light: lightBg },
};

await writeFile(STATIC_JSON, JSON.stringify(report, null, 2), "utf8");
console.log(JSON.stringify({ status: report.status, totalShots: shots.length, totalIssues, consoleErrors: consoleErrors.length, pageErrors: pageErrors.length }, null, 2));
process.exit(totalIssues === 0 ? 0 : 1);
