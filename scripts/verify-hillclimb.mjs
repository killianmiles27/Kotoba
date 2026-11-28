#!/usr/bin/env node
/**
 * verify-hillclimb.mjs — Ralph Wiggum hillclimb QA harness for Kotoba/Apsis.
 *
 * Spawns a Vite dev server on port 4181, drives headless Edge (fallback
 * Chrome) via playwright-core (imported from ./node_modules/playwright-core),
 * dismisses onboarding if visible, and captures 1280x820 PNGs into
 * .qa/hillclimb/ for the 8 hillclimb shots:
 *   01-apsis-dark.png, 02-muse-dark.png, 03-muse-light.png,
 *   04-mistral-light.png (cat visible + typed draft), 05-mistral-dark.png,
 *   06-corporate-light.png, 07-corporate-dark.png, 08-settings-themes.png
 *
 * Measures settingsOpenMs, themeSwitchMs, telemetryBarPresent
 * (checking [data-testid='apsis-telemetry-bar'] count === 0), and
 * consoleErrors (ignoring favicon 404), prints a JSON summary to stdout,
 * and cleanly kills the Vite process tree on Windows (taskkill /PID /T /F)
 * so the script exits immediately without hanging.
 */

import { chromium } from "playwright-core";
import { spawn, execSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");
const PORT = 4181;
const BASE = `http://127.0.0.1:${PORT}`;
const SHOT_DIR = path.join(REPO_ROOT, ".qa", "hillclimb");
const WIDTH = 1280;
const HEIGHT = 820;

const SHOTS = [
  "01-apsis-dark.png",
  "02-muse-dark.png",
  "03-muse-light.png",
  "04-mistral-light.png",
  "05-mistral-dark.png",
  "06-corporate-light.png",
  "07-corporate-dark.png",
  "08-settings-themes.png",
];

const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
];
const CHROME_PATHS = [
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
];

function log(...args) {
  console.error(...args);
}

/** Kill the Vite process tree on Windows so the script exits immediately. */
function killProcessTree(pid) {
  if (!pid) return;
  if (process.platform === "win32") {
    try {
      execSync(`taskkill /PID ${pid} /T /F`, { stdio: "ignore" });
    } catch {
      /* process already gone */
    }
  } else {
    try {
      process.kill(pid, "SIGTERM");
    } catch {
      /* already gone */
    }
  }
}

async function waitForServer(url, timeoutMs = 60000) {
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url, { redirect: "manual" });
      if (res.ok || res.status === 304) return true;
    } catch (e) {
      lastErr = e;
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`Vite dev server did not become ready at ${url}: ${lastErr?.message ?? "timeout"}`);
}

async function launchBrowser() {
  const candidates = [
    ...EDGE_PATHS.map((p) => ({ kind: "msedge", path: p })),
    ...CHROME_PATHS.map((p) => ({ kind: "chrome", path: p })),
  ].filter((c) => existsSync(c.path));
  const args = ["--no-first-run", "--no-default-browser-check", "--disable-dev-shm-usage"];
  for (const c of candidates) {
    try {
      log(`[qa] launching ${c.kind} from ${c.path}`);
      const browser = await chromium.launch({ executablePath: c.path, headless: true, args });
      return { browser, kind: c.kind };
    } catch (e) {
      log(`[qa] failed to launch ${c.path}: ${e.message}`);
    }
  }
  log("[qa] no Edge/Chrome binary found, falling back to bundled chromium");
  const browser = await chromium.launch({ headless: true, args });
  return { browser, kind: "chromium" };
}

async function dismissOnboarding(page) {
  const modal = page.locator("[data-testid='onboarding-modal']");
  if ((await modal.count()) === 0) return;
  try {
    await modal.first().waitFor({ state: "visible", timeout: 2000 });
  } catch {
    return;
  }
  const closeBtn = page.locator("button[aria-label='Close setup']");
  if ((await closeBtn.count()) > 0) {
    await closeBtn.first().click({ timeout: 3000 }).catch(() => {});
  }
  await page.keyboard.press("Escape").catch(() => {});
  await page.waitForTimeout(400);
}

async function openSettings(page) {
  await dismissOnboarding(page);
  const btn = page.locator("button[aria-label='Open settings']");
  await btn.first().waitFor({ state: "visible", timeout: 10000 });
  const t0 = Date.now();
  await btn.first().click();
  await page.locator("[data-testid='provider-settings-modal']").first().waitFor({ state: "visible", timeout: 10000 });
  await page.waitForTimeout(350);
  return Date.now() - t0;
}

async function closeSettings(page) {
  await page.keyboard.press("Escape").catch(() => {});
  await page.waitForTimeout(350);
  await dismissOnboarding(page);
}

async function gotoThemesTab(page) {
  await page.locator("[data-testid='settings-tab-themes']").first().waitFor({ state: "visible", timeout: 10000 });
  await page.locator("[data-testid='settings-tab-themes']").first().click();
  await page.locator("[data-testid='settings-panel-themes']").first().waitFor({ state: "visible", timeout: 10000 });
  await page.waitForTimeout(350);
}

async function applyTheme(page, themeId) {
  const btn = page.locator(`[data-testid='theme-apply-${themeId}']`).first();
  await btn.waitFor({ state: "visible", timeout: 10000 });
  const t0 = Date.now();
  await btn.click();
  await page.waitForFunction((id) => document.documentElement.dataset.theme === id, themeId, { timeout: 10000 });
  await page.waitForTimeout(400);
  return Date.now() - t0;
}

async function setMode(page, mode) {
  // The Appearance Mode segmented control is labelled Dark/Light (older
  // builds used Void/Daylight) — try both so the harness is robust.
  const labels = mode === "dark" ? ["Dark", "Void"] : ["Light", "Daylight"];
  const modal = page.locator("[data-testid='provider-settings-modal']");
  let btn = null;
  for (const label of labels) {
    const candidate = modal.getByRole("button", { name: label }).first();
    const ok = await candidate.waitFor({ state: "visible", timeout: 3000 }).then(() => true).catch(() => false);
    if (ok) { btn = candidate; break; }
    const alt = modal.locator("button").filter({ hasText: new RegExp(`^\\s*${label}\\s*$`) }).first();
    const altOk = await alt.waitFor({ state: "visible", timeout: 3000 }).then(() => true).catch(() => false);
    if (altOk) { btn = alt; break; }
  }
  if (!btn) {
    const inv = await page.evaluate(() => {
      const m = document.querySelector("[data-testid='provider-settings-modal']");
      const btns = m ? [...m.querySelectorAll("button")].map((b) => (b.textContent ?? "").trim().slice(0, 40)) : [];
      return {
        theme: document.documentElement.dataset.theme,
        colorMode: document.documentElement.dataset.colorMode,
        modalCount: document.querySelectorAll("[data-testid='provider-settings-modal']").length,
        buttons: btns,
      };
    }).catch((e) => ({ evalErr: String(e) }));
    throw new Error(`setMode(${mode}) found no Mode button: ${JSON.stringify(inv)}`);
  }
  const pressed = await btn.getAttribute("aria-pressed").catch(() => null);
  if (pressed !== "true") await btn.click();
  await page.waitForFunction((m) => document.documentElement.dataset.colorMode === m, mode, { timeout: 10000 });
  await page.waitForTimeout(400);
}

async function shot(page, name) {
  await dismissOnboarding(page);
  await page.waitForTimeout(350);
  const out = path.join(SHOT_DIR, name);
  await page.screenshot({ path: out, fullPage: false });
  log(`[qa] wrote .qa/hillclimb/${name}`);
}

async function main() {
  await mkdir(SHOT_DIR, { recursive: true });

  // Spawn Vite dev server on port 4181.
  const viteBin = path.join(REPO_ROOT, "node_modules", "vite", "bin", "vite.js");
  const vite = spawn(
    process.execPath,
    [viteBin, "--port", String(PORT), "--host", "127.0.0.1", "--strictPort"],
    { cwd: REPO_ROOT, stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
  );
  const vitePid = vite.pid ?? null;
  vite.stdout.on("data", (d) => process.stderr.write(`[vite] ${d}`));
  vite.stderr.on("data", (d) => process.stderr.write(`[vite-err] ${d}`));
  log(`[qa] spawned vite on port ${PORT} (pid ${vitePid})`);

  // Ensure immediate exit (no hanging handles) even on signals.
  let exiting = false;
  const forceExit = (code) => {
    if (exiting) return;
    exiting = true;
    killProcessTree(vitePid);
    process.exit(code);
  };
  process.on("SIGINT", () => forceExit(130));
  process.on("SIGTERM", () => forceExit(143));

  let browser = null;
  let summary = null;
  let exitCode = 0;
  let settingsOpenMs = null;
  let themeSwitchMs = null;
  let browserKind = "unknown";
  let catInfo = { visible: false, mood: null, count: 0 };
  const consoleErrors = [];

  try {
    await waitForServer(BASE);
    log("[qa] vite ready");

    const launched = await launchBrowser();
    browser = launched.browser;
    browserKind = launched.kind;

    const ctx = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: 1 });
    const page = await ctx.newPage();

    // Console errors, ignoring favicon 404.
    page.on("console", (msg) => {
      if (msg.type() !== "error") return;
      const text = msg.text() || "";
      const loc = msg.location()?.url || "";
      if (/favicon/i.test(text) || /favicon/i.test(loc)) return;
      if (/404/.test(text) && /favicon/i.test(loc)) return;
      consoleErrors.push(text);
    });
    page.on("pageerror", (err) => {
      const text = String(err?.message ?? err);
      if (/favicon/i.test(text)) return;
      consoleErrors.push(text);
    });

    await page.goto(BASE, { waitUntil: "domcontentloaded", timeout: 30000 });
    await page.locator("[data-testid='kotoba-shell']").first().waitFor({ state: "visible", timeout: 20000 }).catch(() => {});
    await page.waitForTimeout(1200);
    await dismissOnboarding(page);

    // Helper: switch theme+mode via the real Settings UI.
    async function setThemeAndMode(themeId, mode) {
      const openMs = await openSettings(page);
      if (settingsOpenMs === null) settingsOpenMs = openMs;
      await gotoThemesTab(page);
      const ms = await applyTheme(page, themeId);
      if (themeSwitchMs === null) themeSwitchMs = ms;
      await setMode(page, mode);
      await closeSettings(page);
      await page.waitForTimeout(300);
    }

    // 01 — apsis dark (fresh mock bootstrap is apsis/dark via "sumi" → apsis).
    await setThemeAndMode("apsis", "dark");
    await shot(page, SHOTS[0]);

    // 02 — muse dark.
    await setThemeAndMode("muse", "dark");
    await shot(page, SHOTS[1]);

    // 03 — muse light.
    await setThemeAndMode("muse", "light");
    await shot(page, SHOTS[2]);

    // 04 — mistral light with cat visible + typed draft.
    await setThemeAndMode("mistral", "light");
    const composer = page.locator("[data-testid='composer-input']").first();
    await composer.waitFor({ state: "visible", timeout: 10000 });
    await composer.click().catch(() => {});
    await composer.fill("Bonjour! Draft a sunset invite for Le Chat…").catch(async () => {
      await composer.pressSequentially("Bonjour! Draft a sunset invite for Le Chat…", { delay: 10 }).catch(() => {});
    });
    await page.waitForTimeout(600);
    const cat = page.locator("[data-testid='mistral-chonk-cat']").first();
    const catCount = await page.locator("[data-testid='mistral-chonk-cat']").count();
    const catVisible = catCount > 0 ? await cat.isVisible().catch(() => false) : false;
    const catMood = catCount > 0 ? await cat.getAttribute("data-mood").catch(() => null) : null;
    catInfo = { visible: catVisible, mood: catMood, count: catCount };
    log(`[qa] 04 mistral cat visible=${catVisible} mood=${catMood}`);
    await shot(page, SHOTS[3]);

    // 05 — mistral dark.
    await setThemeAndMode("mistral", "dark");
    await shot(page, SHOTS[4]);

    // 06 — corporate light.
    await setThemeAndMode("corporate", "light");
    await shot(page, SHOTS[5]);

    // 07 — corporate dark.
    await setThemeAndMode("corporate", "dark");
    await shot(page, SHOTS[6]);

    // 08 — settings open on themes tab.
    const openMs08 = await openSettings(page);
    if (settingsOpenMs === null) settingsOpenMs = openMs08;
    await gotoThemesTab(page);
    await shot(page, SHOTS[7]);
    await closeSettings(page);

    // Telemetry bar check: count === 0 means absent.
    const telemetryBarCount = await page.locator("[data-testid='apsis-telemetry-bar']").count();
    const telemetryBarPresent = telemetryBarCount > 0;
    const telemetryBarAbsent = telemetryBarCount === 0;

    const uniqueErrors = [...new Set(consoleErrors)];
    summary = {
      port: PORT,
      url: BASE,
      viewport: { width: WIDTH, height: HEIGHT },
      browser: browserKind,
      screenshots: SHOTS,
      settingsOpenMs,
      themeSwitchMs,
      telemetryBarCount,
      telemetryBarPresent,
      telemetryBarAbsent,
      consoleErrors: uniqueErrors,
      consoleErrorCount: uniqueErrors.length,
      cat: catInfo,
      ok: catInfo.visible && catInfo.mood === "typing" && telemetryBarAbsent,
    };
  } catch (e) {
    exitCode = 1;
    const uniqueErrors = [...new Set(consoleErrors)];
    summary = {
      port: PORT,
      url: BASE,
      viewport: { width: WIDTH, height: HEIGHT },
      browser: browserKind,
      screenshots: SHOTS,
      settingsOpenMs,
      themeSwitchMs,
      telemetryBarCount: null,
      telemetryBarPresent: null,
      telemetryBarAbsent: null,
      consoleErrors: uniqueErrors,
      consoleErrorCount: uniqueErrors.length,
      cat: catInfo,
      error: e?.message ?? String(e),
      ok: false,
    };
    log(`[qa] error: ${e?.stack ?? e}`);
  } finally {
    try {
      await browser?.close();
    } catch {
      /* ignore */
    }
    // Cleanly kill the Vite process tree on Windows so the script exits
    // immediately without hanging.
    killProcessTree(vitePid);
    if (summary) {
      try {
        await writeFile(path.join(SHOT_DIR, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`, "utf8");
      } catch {
        /* ignore */
      }
      console.log(JSON.stringify(summary, null, 2));
    }
    process.exit(exitCode);
  }
}

await main();
