#!/usr/bin/env node
/**
 * Kotoba / Apsis Real Wall-Clock Performance Benchmark
 *
 * Measures actual user-perceived latency (click/keydown -> next painted frame,
 * zero artificial sleeps inside timings) plus cold launch time, JS heap,
 * DOM node count, style/layout recalc durations via CDP, and Long Tasks (>50ms).
 */
import { createRequire } from "node:module";
import { spawn, execSync } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright-core");

const PORT = 4183;
// --preview: benchmark the production build (vite build + vite preview)
// instead of the dev server. Add --no-build to reuse an existing dist/.
const PREVIEW = process.argv.includes("--preview");
const SKIP_BUILD = process.argv.includes("--no-build");
const OUT_FILE = path.resolve(PREVIEW ? ".qa/perf-latest-preview.json" : ".qa/perf-latest.json");

function killTree(pid) {
  if (!pid) return;
  try {
    if (process.platform === "win32") {
      execSync(`taskkill /PID ${pid} /T /F`, { stdio: "ignore" });
    } else {
      process.kill(-pid, "SIGKILL");
    }
  } catch {
    // already exited
  }
}

async function startVite() {
  if (PREVIEW && !SKIP_BUILD) {
    execSync("npx vite build", { cwd: process.cwd(), stdio: "inherit" });
  }
  const viteArgs = [
    "vite",
    ...(PREVIEW ? ["preview"] : []),
    "--host",
    "127.0.0.1",
    "--port",
    String(PORT),
    "--strictPort",
  ];
  const proc = spawn(
    process.platform === "win32" ? "cmd.exe" : "npx",
    process.platform === "win32" ? ["/c", "npx", ...viteArgs] : viteArgs,
    { cwd: process.cwd(), stdio: ["ignore", "pipe", "pipe"] },
  );

  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("Vite startup timeout")), 20000);
    const onData = (buf) => {
      if (String(buf).includes(String(PORT))) {
        clearTimeout(timer);
        resolve();
      }
    };
    proc.stdout.on("data", onData);
    proc.stderr.on("data", onData);
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Vite exited early (${code})`));
    });
  });

  return proc;
}

let cdpSession = null;
async function getMetrics(cdp) {
  const { metrics } = await cdp.send("Performance.getMetrics");
  return Object.fromEntries(metrics.map((m) => [m.name, m.value]));
}

/** Step windows (in-page performance.now() ms) used to attribute Long Tasks. */
const steps = [];
/** Per-step breakdown: Playwright wall clock vs. in-page input->paint. */
const breakdown = {};

/**
 * Measures real click-to-paint latency (double rAF after DOM mutation).
 * `ms` includes Playwright IPC (evaluate + click + waitFor round trips);
 * `inPageMs` is measured entirely in the page: from the trusted input
 * event's timeStamp to the first task after the next frame was painted.
 */
async function measureAction(page, label, actionFn, verifySelector) {
  const m0 = cdpSession ? await getMetrics(cdpSession) : null;
  const t0 = await page.evaluate((sel) => {
    window.__inputPaint = null;
    window.__readyPaint = null;
    // In-page "target visible + painted" timestamp (no Playwright polling).
    if (sel) {
      const rec = { ts: null };
      window.__readyPaint = rec;
      const onReady = () => {
        requestAnimationFrame(() => {
          const ch = new MessageChannel();
          ch.port1.onmessage = () => {
            rec.ts = performance.now();
          };
          ch.port2.postMessage(0);
        });
      };
      const visible = () => {
        const el = document.querySelector(sel);
        return !!el && el.getClientRects().length > 0;
      };
      const mo = new MutationObserver(() => {
        if (window.__inputPaint && visible()) {
          mo.disconnect();
          onReady();
        }
      });
      mo.observe(document.documentElement, { subtree: true, childList: true, attributes: true });
    }
    return performance.now();
  }, verifySelector ?? null);
  await actionFn();
  if (verifySelector) {
    await page.locator(verifySelector).first().waitFor({ state: "visible", timeout: 8000 });
  }
  const paintMs = await page.evaluate(
    (start) =>
      new Promise((resolve) => {
        requestAnimationFrame(() => {
          requestAnimationFrame(() => {
            resolve(Math.round((performance.now() - start) * 10) / 10);
          });
        });
      }),
    t0,
  );
  // Let the in-page MessageChannel post-paint task land before reading.
  const { end, inPage, ready } = await page.evaluate(
    () =>
      new Promise((resolve) =>
        setTimeout(
          () =>
            resolve({
              end: performance.now(),
              inPage: window.__inputPaint,
              ready: window.__readyPaint,
            }),
          0,
        ),
      ),
  );
  const m1 = cdpSession ? await getMetrics(cdpSession) : null;
  steps.push({ label, start: t0, end });
  const inPageMs =
    inPage && inPage.paintTs != null ? Math.round((inPage.paintTs - inPage.inputTs) * 10) / 10 : null;
  const readyInPageMs =
    ready && ready.ts != null && inPage ? Math.round((ready.ts - inPage.inputTs) * 10) / 10 : null;
  const browserMs = readyInPageMs ?? inPageMs;
  const d = (k) => (m0 && m1 ? Math.round(((m1[k] ?? 0) - (m0[k] ?? 0)) * 1000 * 10) / 10 : null);
  breakdown[label] = {
    playwrightMs: paintMs,
    // first frame painted after the input event
    inPageMs,
    // verifySelector visible + painted (includes lazy chunk loads)
    readyInPageMs,
    ipcOverheadMs: browserMs == null ? null : Math.round((paintMs - browserMs) * 10) / 10,
    scriptMs: d("ScriptDuration"),
    recalcStyleMs: d("RecalcStyleDuration"),
    layoutMs: d("LayoutDuration"),
    recalcCount: m0 && m1 ? (m1.RecalcStyleCount ?? 0) - (m0.RecalcStyleCount ?? 0) : null,
  };
  return { label, ms: paintMs, inPageMs };
}

/** Labels a Long Task with the benchmark step whose window contains it. */
function attributeLongTask(task) {
  const s = steps.find((w) => task.startTime >= w.start - 1 && task.startTime <= w.end + 1);
  if (s) return s.label;
  const prev = [...steps].reverse().find((w) => w.end < task.startTime);
  const next = steps.find((w) => w.start > task.startTime);
  if (!prev) return next ? `setup(before ${next.label})` : "setup";
  return `between(${prev.label} -> ${next ? next.label : "end"})`;
}

let viteProc;
let browser;
try {
  viteProc = await startVite();

  for (const channel of ["msedge", "chrome"]) {
    try {
      browser = await chromium.launch({ channel, headless: true });
      break;
    } catch {
      // try next
    }
  }
  if (!browser) throw new Error("No msedge/chrome found");

  const context = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  await cdp.send("Performance.enable");
  cdpSession = cdp;

  const consoleErrors = [];
  page.on("pageerror", (e) => consoleErrors.push(`pageerror: ${e.message}`));
  page.on("console", (m) => {
    if (m.type() === "error" && !m.text().includes("favicon")) {
      consoleErrors.push(m.text());
    }
  });

  // Track Long Tasks (> 50ms) during the session + in-page input->paint.
  await page.addInitScript(() => {
    window.__longTasks = [];
    window.__inputPaint = null;
    const onInput = (e) => {
      if (!e.isTrusted) return;
      // Last input wins (keyboard.type fires many keydowns).
      const rec = { type: e.type, inputTs: e.timeStamp, paintTs: null };
      window.__inputPaint = rec;
      // rAF runs right before the frame's paint; a MessageChannel task posted
      // from it runs right after that paint is committed.
      requestAnimationFrame(() => {
        const ch = new MessageChannel();
        ch.port1.onmessage = () => {
          rec.paintTs = performance.now();
        };
        ch.port2.postMessage(0);
      });
    };
    window.addEventListener("click", onInput, true);
    window.addEventListener("keydown", onInput, true);
    if (typeof PerformanceObserver !== "undefined") {
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            window.__longTasks.push({
              name: entry.name,
              duration: Math.round(entry.duration * 10) / 10,
              startTime: Math.round(entry.startTime),
              // Raw (unrounded) start for step attribution.
              t: entry.startTime,
            });
          }
        }).observe({ type: "longtask", buffered: true });
      } catch {
        // unsupported
      }
    }
  });

  // 1. Cold launch timing (navigation -> shell visible & painted)
  const navStart = Date.now();
  await page.goto(`http://127.0.0.1:${PORT}/`, { waitUntil: "domcontentloaded" });
  await page.locator('[data-testid="kotoba-shell"]').waitFor({ state: "visible", timeout: 15000 });
  const coldLaunchMs = Date.now() - navStart;

  // Wait briefly for initial bootstrap settle
  await page.waitForTimeout(300);

  // Dismiss onboarding if auto-opened
  const skipBtn = page.locator('[data-testid="onboarding-modal"] button:has-text("Skip"), button[aria-label="Close onboarding"]').first();
  if (await skipBtn.isVisible().catch(() => false)) {
    await skipBtn.click();
    await page.waitForTimeout(150);
  }

  // Capture initial CDP metrics
  const getCdpMap = () => getMetrics(cdp);
  const cdpBefore = await getCdpMap();

  const timings = {};

  // 2. Navigation: Projects -> Artifacts -> New session (Home)
  timings.navProjectsMs = (
    await measureAction(
      page,
      "navProjects",
      () => page.locator('button:has-text("Projects")').first().click(),
    )
  ).ms;

  timings.navArtifactsMs = (
    await measureAction(
      page,
      "navArtifacts",
      () => page.locator('button:has-text("Artifacts")').first().click(),
    )
  ).ms;

  timings.navHomeMs = (
    await measureAction(
      page,
      "navHome",
      () => page.locator('[data-testid="new-chat-btn"]').click(),
      '[data-testid="composer-input"]',
    )
  ).ms;

  // 3. Sidebar collapse & expand
  timings.sidebarCollapseMs = (
    await measureAction(
      page,
      "sidebarCollapse",
      () => page.locator('button[aria-label="Collapse sidebar"]').click(),
    )
  ).ms;

  timings.sidebarExpandMs = (
    await measureAction(
      page,
      "sidebarExpand",
      () => page.locator('button[aria-label="Expand sidebar"]').click(),
      '[data-testid="kotoba-sidebar"]',
    )
  ).ms;

  // 4. Command Palette open & close
  timings.paletteOpenMs = (
    await measureAction(
      page,
      "paletteOpen",
      () => page.keyboard.press("Control+k"),
      '[data-testid="command-palette"]',
    )
  ).ms;
  await page.keyboard.press("Escape");
  await page.waitForTimeout(100);

  // 5. Settings Modal open + tab switches + theme switches (run twice: cold + warm)
  timings.settingsOpenColdMs = (
    await measureAction(
      page,
      "settingsOpenCold",
      () => page.locator('button[aria-label="Open settings"]').click(),
      '[data-testid="provider-settings-modal"]',
    )
  ).ms;

  timings.settingsTabThemesMs = (
    await measureAction(
      page,
      "settingsTabThemes",
      () => page.locator('[data-testid="settings-tab-themes"]').click(),
      '[data-testid="settings-panel-themes"]',
    )
  ).ms;

  timings.themeSwitchMuseMs = (
    await measureAction(
      page,
      "themeSwitchMuse",
      () => page.locator('[data-testid="theme-apply-muse"]').click(),
    )
  ).ms;

  timings.themeSwitchMistralMs = (
    await measureAction(
      page,
      "themeSwitchMistral",
      () => page.locator('[data-testid="theme-apply-mistral"]').click(),
    )
  ).ms;

  timings.themeSwitchCorporateMs = (
    await measureAction(
      page,
      "themeSwitchCorporate",
      () => page.locator('[data-testid="theme-apply-corporate"]').click(),
    )
  ).ms;

  timings.settingsTabMemoryMs = (
    await measureAction(
      page,
      "settingsTabMemory",
      () => page.locator('[data-testid="settings-tab-memory"]').click(),
      '[data-testid="settings-panel-memory"]',
    )
  ).ms;

  timings.settingsTabProvidersMs = (
    await measureAction(
      page,
      "settingsTabProviders",
      () => page.locator('[data-testid="settings-tab-providers"]').click(),
    )
  ).ms;

  await page.locator('button[aria-label="Close provider settings"]').click();
  await page.waitForTimeout(100);

  timings.settingsOpenWarmMs = (
    await measureAction(
      page,
      "settingsOpenWarm",
      () => page.locator('button[aria-label="Open settings"]').click(),
      '[data-testid="provider-settings-modal"]',
    )
  ).ms;
  await page.locator('button[aria-label="Close provider settings"]').click();
  await page.waitForTimeout(100);

  // 6. Composer typing latency (10 chars average per keystroke)
  const composer = page.locator('[data-testid="composer-input"]');
  await composer.click();
  const typeStart = await page.evaluate(() => performance.now());
  await page.keyboard.type("Hello world!", { delay: 0 });
  const typeTotalMs = await page.evaluate(
    (start) =>
      new Promise((resolve) =>
        requestAnimationFrame(() =>
          requestAnimationFrame(() => resolve(Math.round((performance.now() - start) * 10) / 10)),
        ),
      ),
    typeStart,
  );
  timings.composerType12CharsMs = typeTotalMs;
  steps.push({ label: "composerType12Chars", start: typeStart, end: await page.evaluate(() => performance.now()) });

  const cdpAfter = await getCdpMap();
  const longTasks = await page.evaluate(() => window.__longTasks ?? []);
  const domNodes = await page.evaluate(() => document.querySelectorAll("*").length);
  const loadedScriptCount = await page.evaluate(
    () => performance.getEntriesByType("resource").filter((r) => r.initiatorType === "script").length,
  );

  const report = {
    timestamp: new Date().toISOString(),
    coldLaunchMs,
    timings,
    cdpDelta: {
      scriptDurationMs: Math.round(((cdpAfter.ScriptDuration ?? 0) - (cdpBefore.ScriptDuration ?? 0)) * 1000 * 10) / 10,
      layoutDurationMs: Math.round(((cdpAfter.LayoutDuration ?? 0) - (cdpBefore.LayoutDuration ?? 0)) * 1000 * 10) / 10,
      recalcStyleDurationMs: Math.round(((cdpAfter.RecalcStyleDuration ?? 0) - (cdpBefore.RecalcStyleDuration ?? 0)) * 1000 * 10) / 10,
      layoutCount: (cdpAfter.LayoutCount ?? 0) - (cdpBefore.LayoutCount ?? 0),
      recalcStyleCount: (cdpAfter.RecalcStyleCount ?? 0) - (cdpBefore.RecalcStyleCount ?? 0),
      jsHeapUsedMB: Math.round(((cdpAfter.JSHeapUsedSize ?? 0) / (1024 * 1024)) * 10) / 10,
    },
    domNodes,
    loadedScriptCount,
    longTaskCount: longTasks.length,
    longTaskMaxMs: longTasks.reduce((m, t) => Math.max(m, t.duration), 0),
    longTasks: longTasks.slice(0, 12).map(({ t, ...rest }) => ({
      ...rest,
      step: attributeLongTask({ startTime: t ?? rest.startTime }),
    })),
    breakdown,
    mode: PREVIEW ? "preview" : "dev",
    consoleErrors,
  };

  await mkdir(path.dirname(OUT_FILE), { recursive: true });
  await writeFile(OUT_FILE, JSON.stringify(report, null, 2), "utf8");
  console.log(JSON.stringify(report, null, 2));
} finally {
  if (browser) await browser.close().catch(() => {});
  if (viteProc?.pid) killTree(viteProc.pid);
}
