import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { access, mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "playwright-core";

const [distArg = "dist", exeArg = "src-tauri/target/debug/kotoba.exe"] = process.argv.slice(2);
if (distArg === "--help") {
  console.log("Usage: node scripts/perf-native.mjs [prebuilt frontend directory] [Tauri development executable]");
  process.exit(0);
}
const dist = path.resolve(distArg);
const exe = path.resolve(exeArg);
await Promise.all([access(path.join(dist, "index.html")), access(exe)]);
const reportRoot = path.resolve(".qa/ralph/native");
await mkdir(reportRoot, { recursive: true });
const runDir = await mkdtemp(path.join(reportRoot, "run-"));
const dbPath = path.join(runDir, "fixture.db");
const profile = path.join(runDir, "webview");
await mkdir(profile);
const testDefaultBrowser = process.env.KOTOBA_QA_DEFAULT_BROWSER === "1";
const localAiFixture = process.env.KOTOBA_QA_LOCAL_AI_APPDATA;
const externalLink = "http://127.0.0.1:1420/kotoba-link-qa";
let receivedBrowserRequest;
const browserRequest = new Promise((resolve) => { receivedBrowserRequest = resolve; });

const mimeTypes = {
  ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8", ".svg": "image/svg+xml", ".woff2": "font/woff2",
};

function serveBuild() {
  return createServer(async (request, response) => {
    try {
      const pathname = new URL(request.url, "http://localhost").pathname;
      if (testDefaultBrowser && pathname === "/kotoba-link-qa") {
        response.writeHead(200, { "Content-Type": "text/plain; charset=utf-8" });
        response.end("Kotoba default-browser smoke test.");
        receivedBrowserRequest(request.headers["user-agent"] ?? "");
        return;
      }
      const relative = pathname === "/" ? "/index.html" : decodeURIComponent(pathname);
      const file = path.resolve(dist, `.${relative}`);
      if (!file.startsWith(dist + path.sep)) throw new Error("Outside frontend directory");
      const body = await readFile(file);
      response.writeHead(200, { "Content-Type": mimeTypes[path.extname(file)] ?? "application/octet-stream" });
      response.end(body);
    } catch {
      response.writeHead(request.url === "/favicon.ico" ? 204 : 404).end();
    }
  });
}

async function listen(server, host, port) {
  server.listen({ host, port, ipv6Only: host === "::1" });
  await once(server, "listening");
  return server.address().port;
}

async function close(server) {
  await new Promise((resolve) => {
    server.close(resolve);
    server.closeAllConnections();
  });
}

async function waitForJson(url, app) {
  const deadline = Date.now() + 25_000;
  while (Date.now() < deadline) {
    if (app.exitCode !== null) throw new Error(`Tauri exited with code ${app.exitCode}`);
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(700) });
      if (response.ok) return await response.json();
    } catch {
      // These endpoints are created asynchronously by the isolated app.
    }
    await delay(100);
  }
  throw new Error(`Timed out waiting for ${url}`);
}

const ipv4 = serveBuild();
const ipv6 = serveBuild();
const qaSocket = createServer();
const cdpSocket = createServer();
let app;
let cdp;
const report = { dist, exe, runDir, checks: [], runtimeErrors: [] };

async function check(name, action) {
  const start = performance.now();
  await action();
  report.checks.push({ name, milliseconds: Math.round((performance.now() - start) * 10) / 10 });
}

try {
  await listen(ipv4, "127.0.0.1", 1420);
  await listen(ipv6, "::1", 1420);
  const qaPort = await listen(qaSocket, "127.0.0.1", 0);
  const cdpPort = await listen(cdpSocket, "127.0.0.1", 0);
  await Promise.all([close(qaSocket), close(cdpSocket)]);
  const qaUrl = `http://127.0.0.1:${qaPort}`;
  const cdpUrl = `http://127.0.0.1:${cdpPort}`;
  const start = performance.now();
  app = spawn(exe, [], {
    windowsHide: true,
    stdio: "ignore",
    env: {
      ...process.env,
      APP_QA_MODE: "1",
      APP_QA_DB_PATH: dbPath,
      APP_QA_PORT: String(qaPort),
      ...(localAiFixture ? { LOCALAPPDATA: path.resolve(localAiFixture) } : {}),
      WEBVIEW2_USER_DATA_FOLDER: profile,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: [
        `--remote-debugging-port=${cdpPort}`,
        "--host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE localhost\"",
      ].join(" "),
    },
  });
  await once(app, "spawn");
  const [health] = await Promise.all([waitForJson(`${qaUrl}/health`, app), waitForJson(`${cdpUrl}/json/version`, app)]);
  assert.equal(health.mode, "qa");
  await access(dbPath);
  await access(path.join(profile, "EBWebView"));
  cdp = await chromium.connectOverCDP(cdpUrl);
  const context = cdp.contexts()[0];
  await context.route("https://fonts.googleapis.com/**", (route) =>
    route.fulfill({ body: "", contentType: "text/css" }));
  const page = context.pages()[0] ?? await context.waitForEvent("page", { timeout: 10_000 });
  page.setDefaultTimeout(12_000);
  page.on("pageerror", (error) => report.runtimeErrors.push(error.message));
  await page.getByTestId("kotoba-shell").waitFor();
  report.firstShellMs = Math.round(performance.now() - start);

  await check("Seed isolated native app", async () => {
    const response = await fetch(`${qaUrl}/seed`, { method: "POST", signal: AbortSignal.timeout(5_000) });
    assert.equal(response.ok, true);
    await page.evaluate(async () => {
      const invoke = window.__TAURI_INTERNALS__.invoke;
      const [servers, jobs] = await Promise.all([invoke("list_mcp_servers"), invoke("list_scheduled_tasks")]);
      for (const server of servers) await invoke("set_mcp_server_enabled", { id: server.id, enabled: false });
      for (const job of jobs) await invoke("set_scheduled_task_enabled", { id: job.id, enabled: false });
    });
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.getByRole("button", { name: /Q3 launch outline/i }).first().waitFor();
  });
  await check("Open command palette and restore focus", async () => {
    const trigger = page.getByRole("button", { name: "Search workspace", exact: true });
    // WebView2 can consume Ctrl+K before it reaches the page. The production
    // browser workflow suite exercises that shortcut with real key presses.
    await trigger.click();
    const palette = page.getByTestId("command-palette");
    await palette.waitFor();
    await page.waitForFunction(() =>
      document.querySelector('[data-testid="command-palette"]')?.contains(document.activeElement));
    await page.keyboard.press("Escape");
    await palette.waitFor({ state: "hidden" });
    await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Search workspace");
  });
  await check("Keep the native window in sync with the app color mode", async () => {
    await page.getByRole("button", { name: "Open settings", exact: true }).click();
    const settings = page.getByTestId("provider-settings-modal");
    await settings.waitFor();
    await settings.getByTestId("settings-tab-general").click();
    for (const [mode, label] of [["light", "Light"], ["dark", "Dark"]]) {
      await settings.getByRole("button", { name: label, exact: true }).click();
      await page.waitForFunction(async (expected) => {
        const root = document.documentElement;
        if (root.dataset.colorMode !== expected || root.style.colorScheme !== expected) return false;
        const theme = await window.__TAURI_INTERNALS__.invoke("plugin:window|theme", { label: "main" });
        return theme === expected;
      }, mode, { timeout: 5_000 });
    }
    await settings.getByRole("button", { name: "Close provider settings", exact: true }).click();
  });

  await check("Maximize and restore the native window", async () => {
    await page.getByRole("button", { name: "Maximize window", exact: true }).click();
    await page.getByRole("button", { name: "Restore window", exact: true }).click();
    await page.getByRole("button", { name: "Maximize window", exact: true }).waitFor();
  });
  for (const [name, studio, content] of [
    [/Sleep & Study.*Report/i, "docs-studio", "University students chronically under-sleep"],
    [/Sleep Facts.*Deck/i, "slides-studio", "Sleep Facts"],
    [/Experiment Tracker/i, "sheets-studio", "Cohort Data"],
    [/Infographic.*Deep Sleep/i, "design-studio", null],
    [/Memory Consolidation Map/i, "whiteboard-studio", null],
  ]) {
    await check(`Open and close ${studio} with the native fixture`, async () => {
      await page.getByRole("button", { name: "Files", exact: true }).click();
      await page.getByRole("button", { name }).first().click();
      const pane = page.getByTestId(studio);
      await pane.waitFor();
      if (content) await pane.getByText(content, { exact: false }).locator("visible=true").first().waitFor();
      await pane.getByRole("button", { name: "Close studio pane", exact: true }).click();
      await pane.waitFor({ state: "hidden" });
    });
  }
  await check("Stream a deterministic response through the Rust provider", async () => {
    await page.getByTestId("new-chat-btn").click();
    const composer = page.getByTestId("composer-input");
    await composer.fill(testDefaultBrowser
      ? `Local performance fixture [Open browser test](${externalLink})`
      : "Local performance fixture");
    await composer.press("Enter");
    await page.getByText("Mock Studio Response", { exact: true }).first().waitFor();
    await page.getByText(/Local performance fixture.*mock always replies/i).first().waitFor();
  });
  if (testDefaultBrowser) {
    await check("Open a chat answer link in the Windows default browser", async () => {
      const link = page.getByTestId("chat-thread").locator(".kotoba-prose")
        .getByRole("link", { name: "Open browser test", exact: true }).last();
      await link.click();
      const userAgent = await Promise.race([
        browserRequest,
        delay(10_000).then(() => { throw new Error("The default browser did not request the QA URL"); }),
      ]);
      assert.match(userAgent, /Firefox|Edg\/|Chrome\/|Safari\//);
      assert.doesNotMatch(userAgent, /WebView2|\bwv\b/i);
      report.defaultBrowserUserAgent = userAgent;
      assert.equal(new URL(page.url()).origin, "http://localhost:1420");
    });
  }
  if (localAiFixture) {
    await check("Adopt the cached Strata runtime and generate on the real GPU", async () => {
      try {
        const status = await page.evaluate(async () => {
          const invoke = window.__TAURI_INTERNALS__.invoke;
          await invoke("setup_local_ai");
          return invoke("start_local_ai");
        });
        assert.equal(status.installed, true);
        assert.equal(status.generation_ready, true);
        assert.equal(status.runtime_version, "0.1.77");
        report.localAi = {
          runtimeVersion: status.runtime_version,
          generationReady: status.generation_ready,
          cudaVariant: status.cuda_variant,
        };
      } finally {
        await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("stop_local_ai"));
      }
    });
  }
  assert.deepEqual(report.runtimeErrors, []);
} catch (error) {
  report.error = String(error);
  process.exitCode = 1;
} finally {
  await cdp?.close().catch(() => {});
  if (app?.pid && app.exitCode === null) {
    app.kill();
    await Promise.race([once(app, "exit"), delay(2_000)]).catch(() => {});
  }
  await Promise.all([ipv4, ipv6, qaSocket, cdpSocket].map(close));
  await writeFile(path.join(runDir, "report.json"), JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report, null, 2));
}
