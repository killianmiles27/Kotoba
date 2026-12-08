#!/usr/bin/env node
/**
 * Focused QA for the custom caption strip and chat link activation.
 *
 * Captures dark + light shots of the titlebar and a rendered answer with
 * links, then asserts:
 *   - caption buttons fill the full 38px titlebar row (top/right/bottom flush)
 *   - an http(s) answer link is activated by the app, not by target="_blank"
 *   - the native activation receives only the sanitized URL
 *   - unsafe http(s) URLs (embedded credentials) never open anything
 *
 * Usage:
 *   node scripts/qa-window-links.mjs --round before --port 1420
 *   node scripts/qa-window-links.mjs --round after  --port 1420
 *
 * The Vite dev server must be running. The script writes screenshots to
 * qa/shots/<round>/ and checks to qa/kotoba-window-links-<round>.json.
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
const argValue = (name, fallback) => {
  const idx = args.indexOf(name);
  return idx >= 0 ? args[idx + 1] : fallback;
};
const round = argValue("--round", "before");
const port = Number(argValue("--port", 1420));

const SHOTS_DIR = path.join(REPO_ROOT, "qa", "shots", round);
const CHECKS_JSON = path.join(REPO_ROOT, "qa", `kotoba-window-links-${round}.json`);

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

const URL_UNDER_TEST = "https://example.com/path?q=1";
const UNSAFE_URL = "https://user:pass@example.com/private";
const THEMES = [
  { name: "light", mode: "light", colorScheme: "light" },
  { name: "dark", mode: "dark", colorScheme: "dark" },
];

await mkdir(SHOTS_DIR, { recursive: true });

const checks = [];
const shots = [];
const consoleErrors = [];
const pageErrors = [];

function record(name, ok, detail) {
  checks.push({ name, ok: Boolean(ok), detail });
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? ` — ${detail}` : ""}`);
}

async function dismissSetup(page) {
  const skip = page.getByRole("button", { name: /skip setup|close setup/i }).first();
  if (await skip.isVisible().catch(() => false)) {
    await skip.click();
    await page.waitForTimeout(500);
  }
}

async function seedAnswer(page) {
  // Let the first post-activation loadMessages() round-trip finish before
  // installing the fixture, otherwise it overwrites messages with [].
  await page.evaluate(async () => {
    const { useKotobaStore } = await import("/src/lib/store.ts");
    useKotobaStore.getState().setActiveConversation("mock-conv-1");
  });
  await page.waitForTimeout(500);
  await page.evaluate(async (urls) => {
    const { useKotobaStore } = await import("/src/lib/store.ts");
    const message = {
      id: "qa-link-message",
      conversation_id: "mock-conv-1",
      role: "assistant",
      content: [
        `Here is a [safe link](${urls.safe}) and an [unsafe credentialed link](${urls.unsafe}).`,
        "",
        "A second paragraph keeps the answer layout realistic.",
      ].join("\n"),
      thinking: null,
      tool_calls_json: null,
      created_at: new Date().toISOString(),
    };
    useKotobaStore.setState((state) => ({
      messagesByConversation: {
        ...state.messagesByConversation,
        "mock-conv-1": [message],
      },
    }));
  }, { safe: URL_UNDER_TEST, unsafe: UNSAFE_URL });
  await page.waitForSelector('[data-testid="chat-thread"] .kotoba-prose a', { timeout: 8000 });
}

async function installOpenSpy(page) {
  await page.evaluate(() => {
    window.__qaOpens = [];
    Object.defineProperty(window, "open", {
      configurable: true,
      writable: true,
      value: (...openArgs) => {
        window.__qaOpens.push(openArgs);
        return null;
      },
    });
  });
}

async function runChecks(page, theme) {
  const titlebar = await page.evaluate(() => {
    const header = document.querySelector('[data-testid="kotoba-titlebar"]');
    const close = document.querySelector('button[aria-label="Close window"]');
    const min = document.querySelector('button[aria-label="Minimize window"]');
    const max = document.querySelector('button[aria-label="Maximize window"]');
    const rect = (el) => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      return {
        top: r.top,
        right: r.right,
        bottom: r.bottom,
        left: r.left,
        width: r.width,
        height: r.height,
        backgroundColor: cs.backgroundColor,
      };
    };
    return {
      header: rect(header),
      close: rect(close),
      min: rect(min),
      max: rect(max),
      viewportWidth: window.innerWidth,
    };
  });

  const captionGap = (button) => {
    if (!button || !titlebar.header) return null;
    return {
      top: Number((button.top - titlebar.header.top).toFixed(2)),
      bottom: Number((titlebar.header.bottom - button.bottom).toFixed(2)),
      right: Number((titlebar.header.right - button.right).toFixed(2)),
      height: button.height,
    };
  };
  const closeGap = captionGap(titlebar.close);
  const gaps = [captionGap(titlebar.min), captionGap(titlebar.max), closeGap].filter(Boolean);
  const fillsRow =
    gaps.length === 3 &&
    gaps.every((gap) => Math.abs(gap.top) <= 0.5 && Math.abs(gap.bottom) <= 0.5) &&
    Math.abs(closeGap.right) <= 0.5;
  record(
    `[${theme}] caption buttons fill the 38px row`,
    fillsRow,
    JSON.stringify({ close: closeGap, buttons: gaps }),
  );

  await page.locator('button[aria-label="Close window"]').hover();
  await page.waitForTimeout(250);
  const hover = await page.evaluate(() => {
    const close = document.querySelector('button[aria-label="Close window"]');
    const header = document.querySelector('[data-testid="kotoba-titlebar"]');
    const c = close.getBoundingClientRect();
    const h = header.getBoundingClientRect();
    return {
      bg: getComputedStyle(close).backgroundColor,
      topGap: Number((c.top - h.top).toFixed(2)),
      bottomGap: Number((h.bottom - c.bottom).toFixed(2)),
      rightGap: Number((h.right - c.right).toFixed(2)),
    };
  });
  record(
    `[${theme}] close hover fill has no inset`,
    Math.abs(hover.topGap) <= 0.5 && Math.abs(hover.bottomGap) <= 0.5 && Math.abs(hover.rightGap) <= 0.5,
    JSON.stringify(hover),
  );

  // Capture the hovered red close button: the inset was the visible defect.
  const titlebarShot = path.join(SHOTS_DIR, `window-titlebar-${theme}.png`);
  await page.screenshot({
    path: titlebarShot,
    clip: { x: 0, y: 0, width: 1280, height: 46 },
    animations: "disabled",
  });
  shots.push(path.relative(REPO_ROOT, titlebarShot).replace(/\\/g, "/"));

  // Tight crop of the hovered close button so the former 1px top inset is
  // visible at review size.
  const closeShot = path.join(SHOTS_DIR, `window-caption-close-${theme}.png`);
  await page.screenshot({
    path: closeShot,
    clip: { x: 1040, y: 0, width: 240, height: 46 },
    animations: "disabled",
  });
  shots.push(path.relative(REPO_ROOT, closeShot).replace(/\\/g, "/"));

  await page.mouse.move(20, 700);
  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  });
  await page.waitForTimeout(200);

  const shellShot = path.join(SHOTS_DIR, `window-chat-links-${theme}.png`);
  await page.screenshot({ path: shellShot, animations: "disabled" });
  shots.push(path.relative(REPO_ROOT, shellShot).replace(/\\/g, "/"));

  const links = await page.evaluate(() => {
    return [...document.querySelectorAll('[data-testid="chat-thread"] .kotoba-prose a')].map((a) => {
      const r = a.getBoundingClientRect();
      return {
        text: (a.textContent || "").trim(),
        href: a.getAttribute("href"),
        target: a.getAttribute("target"),
        rel: a.getAttribute("rel"),
        visible: r.width > 0 && r.height > 0,
      };
    });
  });
  const safeLink = links.find((link) => link.href === "https://example.com/path?q=1");
  const unsafeLink = links.find((link) => link.text === "unsafe credentialed link");
  record(`[${theme}] safe answer link renders`, Boolean(safeLink?.visible), JSON.stringify(links));
  record(
    `[${theme}] safe answer link is not a target="_blank" window request`,
    Boolean(safeLink) && safeLink.target === null,
    JSON.stringify(safeLink),
  );

  await installOpenSpy(page);
  const popupsBefore = page.__qaPopupCount ?? 0;
  const link = page.getByRole("link", { name: "safe link", exact: true });
  await link.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  const focus = await link.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      visible: element.matches(":focus-visible"),
      width: Number.parseFloat(style.outlineWidth),
      style: style.outlineStyle,
    };
  });
  record(`[${theme}] keyboard focus on an answer link is visible`,
    focus.visible && focus.width >= 1 && focus.style !== "none",
    JSON.stringify(focus),
  );
  const focusShot = path.join(SHOTS_DIR, `window-link-focus-${theme}.png`);
  await page.screenshot({ path: focusShot, animations: "disabled" });
  shots.push(path.relative(REPO_ROOT, focusShot).replace(/\\/g, "/"));
  await page.keyboard.press("Enter");
  await page.waitForTimeout(350);
  const safeActivation = await page.evaluate(() => ({
    opens: window.__qaOpens.slice(),
    href: document.querySelector('[data-testid="chat-thread"] .kotoba-prose a')?.getAttribute("href"),
  }));
  const routed = safeActivation.opens.length === 1 && safeActivation.opens[0][0] === "https://example.com/path?q=1";
  record(
    `[${theme}] safe link activates through the app with the sanitized URL`,
    routed,
    JSON.stringify(safeActivation.opens),
  );
  record(
    `[${theme}] safe link opens exactly one window`,
    (page.__qaPopupCount ?? 0) - popupsBefore <= 1,
    `popups=${(page.__qaPopupCount ?? 0) - popupsBefore}`,
  );

  const unsafeBefore = page.__qaPopupCount ?? 0;
  await page.getByRole("link", { name: "unsafe credentialed link" }).click();
  await page.waitForTimeout(400);
  const unsafeResult = await page.evaluate(() => ({
    opens: window.__qaOpens.slice(),
  }));
  record(
    `[${theme}] unsafe credentialed link never opens`,
    unsafeResult.opens.length === safeActivation.opens.length &&
      (page.__qaPopupCount ?? 0) === unsafeBefore,
    JSON.stringify(unsafeResult),
  );

  // Simulate the Tauri bridge at click time so the native branch is exercised
  // without booting the desktop binary.
  await page.evaluate(() => {
    window.__qaInvokes = [];
    window.__TAURI_INTERNALS__ = {
      invoke: (cmd, args) => {
        window.__qaInvokes.push({ cmd, args });
        return Promise.resolve(null);
      },
    };
  });
  await page.getByRole("link", { name: "safe link" }).click();
  await page.waitForTimeout(300);
  const nativeSafe = await page.evaluate(() => window.__qaInvokes.slice());
  record(
    `[${theme}] safe link invokes the native external opener with the sanitized URL`,
    nativeSafe.length === 1 &&
      nativeSafe[0].cmd === "open_external_url" &&
      nativeSafe[0].args?.url === "https://example.com/path?q=1",
    JSON.stringify(nativeSafe),
  );

  await page.getByRole("link", { name: "unsafe credentialed link" }).click();
  await page.waitForTimeout(300);
  const nativeUnsafe = await page.evaluate(() => window.__qaInvokes.slice());
  record(
    `[${theme}] unsafe credentialed link never invokes the native opener`,
    nativeUnsafe.length === nativeSafe.length,
    JSON.stringify(nativeUnsafe),
  );
  await page.evaluate(() => {
    delete window.__TAURI_INTERNALS__;
    delete window.__qaInvokes;
  });

}

const browser = await chromium.launch({ executablePath, headless: true });
try {
  for (const theme of THEMES) {
    const context = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      colorScheme: theme.colorScheme,
      deviceScaleFactor: 1,
      reducedMotion: "reduce",
    });
    await context.addInitScript(() => {
      try {
        localStorage.setItem("kotoba:onboarding_done", "1");
      } catch {
        /* ignore */
      }
    });
    const page = await context.newPage();
    page.__qaPopupCount = 0;
    page.on("popup", () => {
      page.__qaPopupCount += 1;
    });
    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(`[${theme.name}] ${msg.text()}`);
    });
    page.on("pageerror", (err) => pageErrors.push(`[${theme.name}] ${err.message}`));

    await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "domcontentloaded", timeout: 20000 });
    await page.waitForTimeout(1200);
    await dismissSetup(page);
    await page.evaluate(async (mode) => {
      const { useKotobaStore } = await import("/src/lib/store.ts");
      await useKotobaStore.getState().setColorMode(mode);
    }, theme.mode);
    await page.waitForFunction((mode) => document.documentElement.dataset.colorMode === mode, theme.mode);
    await seedAnswer(page);
    await runChecks(page, theme.name);

    await context.close();
  }
} finally {
  await browser.close();
}

record("no console errors", consoleErrors.length === 0, JSON.stringify(consoleErrors));
record("no page errors", pageErrors.length === 0, JSON.stringify(pageErrors));

const failed = checks.filter((check) => !check.ok);
await writeFile(
  CHECKS_JSON,
  JSON.stringify({ round, port, generatedAt: new Date().toISOString(), checks, shots, consoleErrors, pageErrors }, null, 2),
  "utf8",
);
console.log(
  JSON.stringify(
    { round, checks: checks.length, failed: failed.length, shots: shots.length, checksFile: path.relative(REPO_ROOT, CHECKS_JSON) },
    null,
    2,
  ),
);
process.exit(failed.length === 0 ? 0 : 1);
