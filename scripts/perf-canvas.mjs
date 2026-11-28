#!/usr/bin/env node
/**
 * Independent before/after validation for the Saturn ASCII canvas.
 *
 * Serves two prebuilt dist dirs over loopback HTTP (no rebuild), loads each
 * in Playwright Chromium with a fixed 1440x900 viewport @DSF 1, and compares
 * the main canvas (`[data-testid="saturn-ascii-canvas"]`) at time 0 and at
 * controlled synthetic rAF phases. Reports SHA-256 of the canvas PNG
 * pixels plus a SHA-256 of the exact fillText/drawImage signature; the
 * exit gate is signature + canvas dims (pixel raster varies slightly
 * with font-arrival timing even for identical draw calls, so hashes are
 * informational rather than gating).
 * It also reports per-frame median draw (callback) time.
 *
 *   node scripts/perf-canvas.mjs [refDist] [candDist] [--frames N] [--json out.json]
 *
 * Defaults: ref = .qa/ralph/reference/dist, cand = dist. The app's browser
 * fallback already resolves to theme=apsis + asciiMode=on, so the Saturn
 * canvas mounts on the home view with no seeding. Static check uses
 * reduced-motion (single draw at t=0); the phased check uses no-preference
 * motion with a replaced rAF queue stepped at [0,150,300,600,1200,2400]ms
 * (past the 100ms idle gate) so every phase is deterministic across runs.
 */
import { createRequire } from "node:module";
import http from "node:http";
import { createHash } from "node:crypto";
import path from "node:path";
import { promises as fs } from "node:fs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright-core");

const args = process.argv.slice(2);
// Strip flag values (--json out, --frames N) from positional paths.
const positional = [];
for (let i = 0; i < args.length; i++) {
  const a = args[i];
  if (a === "--json" || a === "--frames") { i++; continue; }
  if (a.startsWith("--")) continue;
  positional.push(a);
}
const flag = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? (args[i + 1] ?? true) : undefined;
};
const REF = path.resolve(positional[0] ?? ".qa/ralph/reference/dist");
const CAND = path.resolve(positional[1] ?? "dist");
const FRAMES = Number(flag("--frames") ?? 6);
const JSON_OUT = flag("--json");
const PHASES_MS = [0, 150, 300, 600, 1200, 2400].slice(0, Math.max(1, FRAMES));
const VIEWPORT = { width: 1440, height: 900 };
const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".mjs": "text/javascript",
  ".css": "text/css",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
};

async function serveDist(dir) {
  const server = http.createServer(async (req, res) => {
    try {
      const urlPath = decodeURIComponent(new URL(req.url, "http://x").pathname);
      let file = path.join(dir, urlPath === "/" ? "index.html" : urlPath);
      let body;
      try {
        body = await fs.readFile(file);
      } catch {
        body = await fs.readFile(path.join(dir, "index.html"));
        file = path.join(dir, "index.html");
      }
      res.writeHead(200, { "content-type": MIME[path.extname(file)] ?? "application/octet-stream" });
      res.end(body);
    } catch (e) {
      res.writeHead(500); res.end(String(e));
    }
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return { server, url: `http://127.0.0.1:${server.address().port}/` };
}

async function launchBrowser() {
  for (const channel of ["msedge", "chrome", undefined]) {
    try {
      return await chromium.launch({ channel, headless: true });
    } catch { /* try next */ }
  }
  throw new Error("No Playwright browser found (msedge/chrome/bundled chromium)");
}

const INSTRUMENT = () => {
  window.__sig = [];
  window.__dur = [];
  window.__fillTexts = 0;
  window.__drawImages = 0;
  const proto = CanvasRenderingContext2D.prototype;
  const ft = proto.fillText, di = proto.drawImage;
  proto.fillText = function (t, x, y) {
    window.__fillTexts++;
    window.__sig.push([this.fillStyle, String(t), Math.round(x * 10) / 10, Math.round(y * 10) / 10]);
    return ft.call(this, t, x, y);
  };
  proto.drawImage = function (...a) {
    window.__drawImages++;
    window.__sig.push(["drawImage", a[0]?.width ?? 0, a[0]?.height ?? 0]);
    return di.apply(this, a);
  };
  const q = [];
  let id = 0;
  window.requestAnimationFrame = (cb) => { const h = ++id; q.push({ h, cb }); return h; };
  window.cancelAnimationFrame = (h) => {
    const i = q.findIndex((e) => e.h === h);
    if (i >= 0) q.splice(i, 1);
  };
  window.__rafDepth = () => q.length;
  window.__step = (t) => {
    const batch = q.splice(0);
    for (const { cb } of batch) {
      const s = performance.now();
      cb(t);
      window.__dur.push(performance.now() - s);
    }
    return batch.length;
  };
  window.__snap = async () => {
    const canvas = document.querySelector('[data-testid="saturn-ascii-canvas"]');
    if (!canvas) return null;
    const sig = window.__sig;
    window.__sig = [];
    return {
      w: canvas.width, h: canvas.height,
      dataUrl: canvas.toDataURL("image/png"),
      sig: JSON.stringify(sig),
      fillTexts: window.__fillTexts, drawImages: window.__drawImages,
      durations: window.__dur,
    };
  };
};

const sha = (s) => createHash("sha256").update(s).digest("hex");
const median = (xs) => {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  return Math.round(s[Math.floor(s.length / 2)] * 1000) / 1000;
};

async function captureRun(browser, distDir, { reducedMotion, stepPhases }) {
  const { server, url } = await serveDist(distDir);
  const context = await browser.newContext({
    viewport: VIEWPORT,
    deviceScaleFactor: 1,
    colorScheme: "dark",
    reducedMotion,
  });
  const errors = [];
  const snaps = [];
  try {
    const page = await context.newPage();
    page.on("pageerror", (e) => errors.push(e.message));
    await page.addInitScript(INSTRUMENT);
    await page.goto(url, { waitUntil: "domcontentloaded", timeout: 30000 });
    const canvas = page.locator('[data-testid="saturn-ascii-canvas"]');
    try {
      await canvas.waitFor({ state: "attached", timeout: 30000 });
    } catch (e) {
      const testids = await page.evaluate(() => [...document.querySelectorAll("[data-testid]")].map((el) => el.getAttribute("data-testid")).slice(0, 30).join(","));
      console.error(`[${distDir}] canvas not mounted; pageErrors=${JSON.stringify(errors)} testids=${testids}`);
      throw e;
    }
    // Settle webfonts so canvas raster is deterministic across runs. Force
    // the canvas face in explicitly — fonts.ready alone can resolve before
    // the face was ever requested by a fillText.
    await page.evaluate(() => document.fonts.ready);
    await page.evaluate(() => document.fonts.load('500 11px "JetBrains Mono", monospace'));
    if (stepPhases) {
      // The onboarding modal sets data-modal-open=true which (by design)
      // stops the canvas rAF loop; clear it so stepped phases draw live.
      // polling:100 matters — Playwright's default 'raf' polling would hang
      // against our replaced rAF queue.
      await page.evaluate(() => { document.documentElement.dataset.modalOpen = "false"; });
      await page.waitForFunction(() => window.__rafDepth && window.__rafDepth() > 0, null, { timeout: 10000, polling: 100 });
      for (const t of PHASES_MS) {
        await page.evaluate((ts) => {
          window.__fillTexts = 0; window.__drawImages = 0;
          window.__step(ts);
        }, t);
        snaps.push({ phaseMs: t, snap: await page.evaluate(() => window.__snap()) });
      }
    } else {
      // Reduced-motion: component draws once at t=0 after its idle init.
      await page.waitForFunction(
        () => {
          const c = document.querySelector('[data-testid="saturn-ascii-canvas"]');
          return c && c.width > 0 && c.height > 0;
        },
        null, { timeout: 10000, polling: 100 });
      await page.waitForTimeout(400);
      await page.evaluate(() => document.fonts.ready);
      snaps.push({ phaseMs: 0, snap: await page.evaluate(() => window.__snap()) });
    }
    return { snaps, errors };
  } finally {
    await context.close();
    await new Promise((r) => server.close(r));
  }
}

function summarize(snaps) {
  return snaps.map(({ phaseMs, snap }) => ({
    phaseMs,
    dims: `${snap?.w}x${snap?.h}`,
    pixelHash: snap ? sha(snap.dataUrl).slice(0, 16) : null,
    sigHash: snap ? sha(snap.sig).slice(0, 16) : null,
    fillTexts: snap?.fillTexts ?? null,
    drawImages: snap?.drawImages ?? null,
  }));
}

const [refStatic, refPhased, candStatic, candPhased] = await (async () => {
  const browser = await launchBrowser();
  try {
    const rS = await captureRun(browser, REF, { reducedMotion: "reduce", stepPhases: false });
    const rP = await captureRun(browser, REF, { reducedMotion: "no-preference", stepPhases: true });
    const cS = await captureRun(browser, CAND, { reducedMotion: "reduce", stepPhases: false });
    const cP = await captureRun(browser, CAND, { reducedMotion: "no-preference", stepPhases: true });
    return [rS, rP, cS, cP];
  } finally {
    await browser.close();
  }
})();

const report = {
  refDir: REF, candDir: CAND, viewport: VIEWPORT,
  static: { ref: summarize(refStatic.snaps), cand: summarize(candStatic.snaps) },
  phased: { ref: summarize(refPhased.snaps), cand: summarize(candPhased.snaps) },
  medianFrameMs: {
    ref: median(refPhased.snaps[refPhased.snaps.length - 1]?.snap?.durations ?? []),
    cand: median(candPhased.snaps[candPhased.snaps.length - 1]?.snap?.durations ?? []),
  },
  pageErrors: { ref: [...refStatic.errors, ...refPhased.errors], cand: [...candStatic.errors, ...candPhased.errors] },
};
// The reduced-motion t0 pixel hash can differ by font-arrival timing
// (fallback vs real face raster), so the static gate is the exact
// draw-call signature; phased pixels are font-settled and exact.
report.equal = {
  staticPixel: report.static.ref[0]?.pixelHash === report.static.cand[0]?.pixelHash,
  staticSignature: report.static.ref[0]?.sigHash === report.static.cand[0]?.sigHash,
  dimsEqual: report.static.ref[0]?.dims === report.static.cand[0]?.dims &&
    report.phased.ref.every((s, i) => s.dims === report.phased.cand[i]?.dims),
  phasedPixel: report.phased.ref.every((s, i) => s.pixelHash === report.phased.cand[i]?.pixelHash),
  phasedSignature: report.phased.ref.every((s, i) => s.sigHash === report.phased.cand[i]?.sigHash),
};
report.equal.all = report.equal.staticSignature && report.equal.dimsEqual &&
  report.equal.phasedPixel && report.equal.phasedSignature;

console.log(JSON.stringify(report, null, 2));
if (JSON_OUT) await fs.writeFile(path.resolve(JSON_OUT), JSON.stringify(report, null, 2) + "\n");
process.exitCode = report.equal.all ? 0 : 1;
