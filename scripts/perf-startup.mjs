import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { gzipSync } from "node:zlib";
import { chromium } from "playwright-core";

const [referenceDir, candidateDir = "dist", count = "6", fontDelay = "0"] = process.argv.slice(2);
const samples = Number(count);
const fontDelayMs = Number(fontDelay);
if (!referenceDir || !Number.isInteger(samples) || samples < 2 || !Number.isFinite(fontDelayMs) || fontDelayMs < 0) {
  throw new Error("Usage: node scripts/perf-startup.mjs <reference dist> [candidate dist] [samples per build] [simulated font stylesheet delay in ms]");
}

const contentTypes = new Map([
  [".html", "text/html; charset=utf-8"], [".js", "text/javascript; charset=utf-8"],
  [".css", "text/css; charset=utf-8"], [".svg", "image/svg+xml"],
  [".woff2", "font/woff2"], [".woff", "font/woff"], [".ttf", "font/ttf"],
]);

async function serve(directory) {
  const root = path.resolve(directory);
  const html = await readFile(path.join(root, "index.html"), "utf8");
  const scripts = [...html.matchAll(/(?:src|href)="\/?(assets\/[^"?]+\.js)"/g)].map(([, file]) => file);
  const startupFiles = await Promise.all([...new Set(scripts)].map(async (name) => {
    const source = await readFile(path.join(root, name));
    return { name, bytes: source.length, gzipBytes: gzipSync(source).length };
  }));
  const server = createServer(async (request, response) => {
    try {
      const { pathname } = new URL(request.url, "http://localhost");
      const file = path.resolve(root, pathname === "/" ? "index.html" : `.${decodeURIComponent(pathname)}`);
      if (!file.startsWith(root + path.sep)) throw new Error("Outside build directory");
      const body = await readFile(file);
      response.writeHead(200, {
        "Content-Type": contentTypes.get(path.extname(file)) ?? "application/octet-stream",
        "Cache-Control": "no-store",
      });
      response.end(body);
    } catch {
      if (request.url === "/favicon.ico") response.writeHead(204).end();
      else response.writeHead(404).end();
    }
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  return { server, origin: `http://127.0.0.1:${server.address().port}`, startupFiles };
}

async function measure(browser, origin) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  try {
    const page = await context.newPage();
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("response", (response) => {
      if (response.url().startsWith(`${origin}/`) && response.status() >= 400) {
        errors.push(`${response.status()} ${response.url()}`);
      }
    });
    // Keep both timing profiles independent of public CDN availability.
    await context.route("https://fonts.googleapis.com/**", async (route) => {
      if (fontDelayMs > 0) await delay(fontDelayMs);
      await route.fulfill({ contentType: "text/css", body: "" });
    });
    await page.addInitScript(() => {
      const shell = new MutationObserver(() => {
        if (!document.querySelector('[data-testid="kotoba-shell"]')) return;
        shell.disconnect();
        requestAnimationFrame(() => requestAnimationFrame(() => {
          performance.mark("kotoba-shell-painted");
        }));
      });
      shell.observe(document, { childList: true, subtree: true });
    });
    const cdp = await context.newCDPSession(page);
    await cdp.send("Performance.enable");
    await page.goto(origin, { waitUntil: "domcontentloaded" });
    await page.waitForFunction(() => performance.getEntriesByName("kotoba-shell-painted").length > 0);
    const timing = await page.evaluate(() => {
      const ready = performance.getEntriesByName("kotoba-shell-painted")[0].startTime;
      const resources = performance.getEntriesByType("resource");
      return {
        shellPaintMs: ready,
        firstContentfulPaintMs: performance.getEntriesByName("first-contentful-paint")[0]?.startTime ?? null,
        fontStylesheetLoadedBeforeShell: resources.some((entry) => new URL(entry.name).hostname === "fonts.googleapis.com"
          && entry.responseEnd <= ready),
        scriptsBeforeShell: resources.filter((entry) => new URL(entry.name).origin === location.origin
          && new URL(entry.name).pathname.endsWith(".js") && entry.responseEnd <= ready).map((entry) => ({
          path: new URL(entry.name).pathname,
          bytes: entry.decodedBodySize,
        })),
      };
    });
    const { metrics } = await cdp.send("Performance.getMetrics");
    if (fontDelayMs > 0) await page.waitForLoadState("load");
    return { ...timing, heapBytes: metrics.find(({ name }) => name === "JSHeapUsedSize")?.value, errors };
  } finally {
    await context.close();
  }
}

function summarize(build, runs) {
  const median = (key) => {
    const values = runs.map((run) => run[key]).filter(Number.isFinite).sort((a, b) => a - b);
    if (!values.length) return null;
    return (values[Math.floor((values.length - 1) / 2)] + values[Math.floor(values.length / 2)]) / 2;
  };
  return {
    startupJsBytes: build.startupFiles.reduce((sum, file) => sum + file.bytes, 0),
    startupJsGzipBytes: build.startupFiles.reduce((sum, file) => sum + file.gzipBytes, 0),
    medianShellPaintMs: median("shellPaintMs"),
    medianFirstContentfulPaintMs: median("firstContentfulPaintMs"),
    medianHeapBytes: median("heapBytes"),
    startupFiles: build.startupFiles,
    runs,
  };
}

const builds = {};
let browser;
try {
  builds.reference = await serve(referenceDir);
  builds.candidate = await serve(candidateDir);
  try {
    browser = await chromium.launch({ channel: "msedge", headless: true });
  } catch {
    browser = await chromium.launch({ channel: "chrome", headless: true });
  }
  const runs = { reference: [], candidate: [] };
  for (let index = 0; index < samples; index++) {
    const order = index % 2 === 0 ? ["reference", "candidate"] : ["candidate", "reference"];
    for (const key of order) runs[key].push(await measure(browser, builds[key].origin));
  }
  console.log(JSON.stringify({ fontDelayMs, reference: summarize(builds.reference, runs.reference), candidate: summarize(builds.candidate, runs.candidate) }, null, 2));
  if ([...runs.reference, ...runs.candidate].some((run) => run.errors.length)) process.exitCode = 1;
} finally {
  await browser?.close();
  await Promise.all(Object.values(builds).map(({ server }) => new Promise((resolve) => server.close(resolve))));
}
