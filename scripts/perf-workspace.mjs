#!/usr/bin/env node
/**
 * perf-workspace.mjs — Deterministic Playwright large-workspace A/B for Kotoba.
 *
 * Compares the previous production build (reference) against the current
 * production build (candidate) with a deterministic seeded workspace of
 * N conversations (default 5000), driving the real UI in headless
 * Edge/Chrome with a mock Tauri IPC layer (no real API keys, no backend,
 * no network; byte-identical fixture data on every run).
 *
 * Covered user-facing flows (wall-clock per sample, medians across samples
 * with alternating build order like scripts/perf-startup.mjs):
 *   - sidebar startup: navigation -> shell + sidebar + composer painted,
 *     seeded sidebar ready, heap, DOM size, long tasks
 *   - scroll: sidebar list scrolled to middle, bottom and top (in-page
 *     scrollTop -> double-rAF paint), target rows confirmed in viewport
 *   - search: Ctrl+K palette open -> palette input focused -> typed unique
 *     token query -> search hit for the last conversation confirmed
 *   - selection: click a mid-list conversation row -> aria-current set and
 *     list_messages observed in the mock IPC log
 *   - pin: hover a recent row and click "Pin <title>" -> row moves into
 *     the Pinned section and update_conversation(pinned:true) observed
 *   - key focus: keyboard-focus a list row (document.activeElement plus
 *     focus-within pin-container opacity), Tab traversal onto its Pin
 *     button, and palette input auto-focus on open
 *
 * Mock Tauri: mirrors scripts/perf-feature-flows.mjs (kotobaMockTauriInit).
 * The workspace variant seeds `conversations` as a deterministic 1-indexed
 * zero-padded list ("Workspace chat 0001"..N) with #0001 pinned and a
 * unique "zztarget" suffix on the last title, so search/selection/pin
 * targets never collide. Both builds see identical fixtures.
 *
 * Serving: each build is served as static files from its dist directory
 * (same shape as scripts/perf-startup.mjs) — no Vite, no build step, so
 * the harness reads only the two dist dirs and is not perturbed by
 * concurrent edits under src/. External https traffic (Google Fonts) is
 * emptied/aborted for deterministic offline runs.
 *
 * Usage:
 *   node scripts/perf-workspace.mjs [referenceDir] [candidateDir]
 *     [--samples N] [--conversations N] [--viewport WxH] [--out path]
 *     [--help]
 *
 * Defaults: reference=.qa/ralph/reference/dist, candidate=dist,
 * samples=3, conversations=5000, viewport=1280x820,
 * out=.qa/perf-workspace-latest.json.
 *
 * Browser: portable local discovery (Edge/Chrome executable search, then
 * channel launch, then bundled chromium) — same pattern as
 * scripts/perf-feature-flows.mjs / scripts/verify-hillclimb.mjs.
 *
 * Reports: full JSON (config, per-build medians plus every run, and
 * candidate-minus-reference median deltas) written to --out; compact
 * medians printed to stdout. Exit code 0 when every run verifies, 1
 * otherwise. Reference-vs-reference runs (same dir twice) are the safe
 * validation mode before a candidate comparison is authorized.
 */
import { createServer } from "node:http";
import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { gzipSync } from "node:zlib";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright-core");

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");
const DEFAULT_REFERENCE = path.join(REPO_ROOT, ".qa", "ralph", "reference", "dist");
const DEFAULT_CANDIDATE = path.join(REPO_ROOT, "dist");
const DEFAULT_OUT = path.join(REPO_ROOT, ".qa", "perf-workspace-latest.json");
const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
];
const CHROME_PATHS = [
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
];
const SEARCH_TOKEN = "zztarget";

function printHelp() {
  console.log(`perf-workspace — deterministic Playwright large-workspace A/B (mock Tauri IPC)

Usage:
  node scripts/perf-workspace.mjs [referenceDir] [candidateDir]
    [--samples N] [--conversations N] [--viewport WxH] [--out path]
    [--help]

Positional:
  referenceDir       Build served as the reference (default .qa/ralph/reference/dist)
  candidateDir       Build served as the candidate (default dist)

Flags:
  --samples <n>      Samples per build, median reported (default 3, 1..5)
  --conversations <n> Seeded conversations in the mock bootstrap (default 5000)
  --viewport <WxH>   Browser viewport (default 1280x820)
  --out <path>       JSON report path (default .qa/perf-workspace-latest.json)
  --help             Print this help and exit (no browser/server launched)

Seeds 5000 deterministic "Workspace chat NNNN" conversations (first pinned,
last titled "... zztarget") and measures sidebar startup, scroll, search,
selection, pin and keyboard focus. Exit code 0 when all runs verify.
`);
}

function parseArgs(argv) {
  const args = {
    referenceDir: DEFAULT_REFERENCE,
    candidateDir: DEFAULT_CANDIDATE,
    samples: 3,
    conversations: 5000,
    viewport: { width: 1280, height: 820 },
    out: DEFAULT_OUT,
    help: false,
  };
  const positionals = [];
  const rest = [...argv];
  while (rest.length > 0) {
    const a = rest.shift();
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--samples") args.samples = Number(rest.shift());
    else if (a === "--conversations") args.conversations = Number(rest.shift());
    else if (a === "--viewport") {
      const v = rest.shift();
      const m = /^(\d+)x(\d+)$/i.exec(v || "");
      if (!m) throw new Error(`invalid --viewport "${v}" (expected WxH)`);
      args.viewport = { width: Number(m[1]), height: Number(m[2]) };
    } else if (a === "--out") args.out = rest.shift();
    else if (a.startsWith("--")) throw new Error(`unknown flag: ${a}`);
    else positionals.push(a);
  }
  if (positionals.length > 2) throw new Error(`too many positional args: ${positionals.join(" ")}`);
  if (positionals[0]) args.referenceDir = path.resolve(positionals[0]);
  if (positionals[1]) args.candidateDir = path.resolve(positionals[1]);
  if (!Number.isInteger(args.samples) || args.samples < 1 || args.samples > 5) {
    throw new Error("--samples must be an integer in 1..5");
  }
  if (!Number.isInteger(args.conversations) || args.conversations < 20) {
    throw new Error("--conversations must be an integer >= 20");
  }
  return args;
}

function pad(n) {
  return String(n).padStart(4, "0");
}

/**
 * Mirrors the in-page mock seeding exactly (see kotobaWorkspaceMockInit):
 * 1-indexed zero-padded titles, first conversation pinned, unique
 * " zztarget" suffix on the last title.
 */
function workspaceTitle(index1, count) {
  return "Workspace chat " + pad(index1) + (index1 === count ? " " + SEARCH_TOKEN : "");
}

function r1(n) {
  return n == null || !Number.isFinite(n) ? null : Math.round(n * 10) / 10;
}

function medianOf(values) {
  if (!values || values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const contentTypes = new Map([
  [".html", "text/html; charset=utf-8"],
  [".js", "text/javascript; charset=utf-8"],
  [".css", "text/css; charset=utf-8"],
  [".svg", "image/svg+xml"],
  [".woff2", "font/woff2"],
  [".woff", "font/woff"],
  [".ttf", "font/ttf"],
]);

/** Static file server for one built dist dir (perf-startup pattern). */
async function serve(directory) {
  const root = path.resolve(directory);
  let html;
  try {
    html = await readFile(path.join(root, "index.html"), "utf8");
  } catch {
    throw new Error(`missing ${path.join(root, "index.html")} — pass a built dist directory`);
  }
  const scripts = [...html.matchAll(/(?:src|href)="\/?(assets\/[^"?]+\.js)"/g)].map(([, file]) => file);
  const startupFiles = await Promise.all(
    [...new Set(scripts)].map(async (name) => {
      let source;
      try {
        source = await readFile(path.join(root, name));
      } catch {
        return { name, bytes: 0, gzipBytes: 0 };
      }
      return { name, bytes: source.length, gzipBytes: gzipSync(source).length };
    }),
  );
  const server = createServer(async (request, response) => {
    try {
      const { pathname } = new URL(request.url, "http://localhost");
      const file = path.resolve(root, pathname === "/" ? "index.html" : `.${decodeURIComponent(pathname)}`);
      if (!file.startsWith(root + path.sep) && file !== root) throw new Error("Outside build directory");
      if (!file.startsWith(root + path.sep)) throw new Error("Outside build directory");
      const body = await readFile(file);
      response.writeHead(200, {
        "Content-Type": contentTypes.get(path.extname(file)) ?? "application/octet-stream",
        "Cache-Control": "no-store",
      });
      response.end(body);
    } catch {
      if (request.url === "/favicon.ico") {
        response.writeHead(204).end();
      } else {
        response.writeHead(404).end();
      }
    }
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  return { server, origin: `http://127.0.0.1:${server.address().port}`, startupFiles };
}

/** Portable local browser discovery (perf-feature-flows pattern). */
async function launchBrowser() {
  const candidates = [
    ...EDGE_PATHS.map((p) => ({ kind: "msedge", path: p })),
    ...CHROME_PATHS.map((p) => ({ kind: "chrome", path: p })),
  ].filter((c) => existsSync(c.path));
  const args = ["--no-first-run", "--no-default-browser-check", "--disable-dev-shm-usage"];
  for (const c of candidates) {
    try {
      process.stderr.write(`[qa] launching ${c.kind} from ${c.path}\n`);
      const browser = await chromium.launch({ executablePath: c.path, headless: true, args });
      return { browser, kind: c.kind, path: c.path };
    } catch (e) {
      process.stderr.write(`[qa] failed to launch ${c.path}: ${e.message}\n`);
    }
  }
  for (const channel of ["msedge", "chrome"]) {
    try {
      const browser = await chromium.launch({ channel, headless: true, args });
      return { browser, kind: channel, path: null };
    } catch {
      // try next
    }
  }
  process.stderr.write("[qa] no Edge/Chrome found, falling back to bundled chromium (needs `npx playwright install` if missing)\n");
  const browser = await chromium.launch({ headless: true, args });
  return { browser, kind: "chromium", path: null };
}

// ---------------------------------------------------------------------------
// Mock Tauri fixture (injected before the app bundle loads).
// Mirrors scripts/perf-feature-flows.mjs (kotobaMockTauriInit); only the
// conversation seeding is workspace-specific. Self-contained: no closure
// over Node/module scope, deterministic data only. The seeded titles must
// stay in sync with workspaceTitle() above.
// ---------------------------------------------------------------------------
function kotobaWorkspaceMockInit(count) {
  var N = count || 5000;
  var NOW = "2026-01-01T00:00:00.000Z";
  var BASE_TS = Date.parse("2026-11-27T00:00:00.000Z");
  // Start high so generated ids (conv-1001, ...) can never collide with seeds.
  var seq = 1000;
  function uid(prefix) {
    seq += 1;
    return prefix + "-" + seq;
  }
  function clone(v) {
    return JSON.parse(JSON.stringify(v));
  }
  function splitInto(text, n) {
    var parts = [];
    var size = Math.ceil(text.length / n);
    for (var i = 0; i < text.length; i += size) parts.push(text.slice(i, i + size));
    return parts;
  }
  // Deterministic 1-indexed zero-padded workspace: #1 pinned, last title
  // carries the unique search token. updated_at staggers newest-first so
  // palette recency ordering matches sidebar order.
  var conversations = [];
  for (var ci = 0; ci < N; ci++) {
    var cidx = ci + 1;
    var padded = String(cidx).padStart(4, "0");
    var ctitle = "Workspace chat " + padded + (ci === N - 1 ? " zztarget" : "");
    var stamp = new Date(BASE_TS + (N - ci) * 1000).toISOString();
    conversations.push({
      id: "ws-" + padded,
      title: ctitle,
      project_id: null,
      pinned: ci === 0,
      model_id: null,
      created_at: stamp,
      updated_at: stamp,
    });
  }
  var state = {
    calls: [],
    streamLog: [],
    streamDelayMs: 15,
    cancelled: {},
    settings: { theme: "apsis", colorMode: "dark", asciiMode: "on", previewMode: "true_paper", defaultModelId: "model-1", autonomyMode: "autonomous" },
    providers: [
      { id: "prov-1", name: "Mock OpenAI", kind: "openai", base_url: "https://api.openai.test/v1", enabled: true, created_at: NOW, updated_at: NOW },
      { id: "prov-2", name: "Mock Anthropic", kind: "anthropic", base_url: "https://api.anthropic.test/v1", enabled: true, created_at: NOW, updated_at: NOW },
    ],
    models: [
      { id: "model-1", provider_id: "prov-1", model_id: "mock-gpt-5", display_name: "Mock GPT-5", context_window: 200000, capabilities: "", enabled: true, is_recommended: true },
      { id: "model-2", provider_id: "prov-1", model_id: "mock-gpt-mini", display_name: "Mock GPT Mini", context_window: 128000, capabilities: "", enabled: true, is_recommended: false },
      { id: "model-3", provider_id: "prov-2", model_id: "mock-claude-sonnet", display_name: "Mock Claude Sonnet", context_window: 200000, capabilities: "", enabled: true, is_recommended: true },
    ],
    projects: [
      { id: "proj-1", name: "Fixture Project", path: null, color: "#E06C4A", created_at: NOW, updated_at: NOW },
    ],
    conversations: conversations,
    artifacts: [
      { id: "art-1", conversation_id: "ws-0001", project_id: null, kind: "doc", title: "Fixture document", content_json: "{}", created_at: NOW, updated_at: NOW },
    ],
    messages: {},
    versions: {
      "art-1": [{ id: "ver-1", artifact_id: "art-1", version: 1, content_json: "{}", created_at: NOW }],
    },
    comments: { "art-1": [] },
    attachments: {},
    memories: [
      { id: "mem-1", content: "Prefers concise APA-style summaries with bulleted takeaways", category: "preferences", created_at: NOW, updated_at: NOW },
      { id: "mem-2", content: "Works on Windows desktop with Rust and TypeScript", category: "environment", created_at: NOW, updated_at: NOW },
    ],
    mcp: [
      { id: "mcp-1", name: "Filesystem", description: "Access local files and folders with the agent", command: "npx", args_json: '["-y","@modelcontextprotocol/server-filesystem"]', env_json: "{}", enabled: true, created_at: NOW },
      { id: "mcp-2", name: "Web Search", description: "Search the web and fetch live results", command: "npx", args_json: '["-y","@modelcontextprotocol/server-brave-search"]', env_json: "{}", enabled: true, created_at: NOW },
    ],
    tasks: [
      { id: "task-1", name: "Morning AI Research Briefing", prompt: "Research the top AI news from the last 24 hours and create a concise 1-page briefing.", schedule_label: "Every weekday at 8:00 AM", cron_expr: "0 8 * * 1-5", enabled: true, last_run_at: null, created_at: NOW },
    ],
    secrets: {},
    webSearch: { provider: "auto", configured: {} },
  };
  window.__KOTOBA_MOCK__ = state;

  // Tauri event/callback plumbing (mirrors @tauri-apps/api/mocks.js).
  var callbacks = new Map();
  var listeners = new Map();
  var cbSeq = 0;
  function registerCallback(callback, once) {
    cbSeq += 1;
    var id = cbSeq;
    callbacks.set(id, function (data) {
      if (once) callbacks.delete(id);
      return callback && callback(data);
    });
    return id;
  }
  function unregisterCallback(id) {
    callbacks.delete(id);
  }
  function runCallback(id, data) {
    var cb = callbacks.get(id);
    if (cb) cb(data);
    else console.warn("[mock-tauri] no callback for id " + id);
  }
  function emit(event, payload) {
    var ids = (listeners.get(event) || []).slice();
    for (var i = 0; i < ids.length; i++) runCallback(ids[i], { event: event, id: ids[i], payload: payload });
  }
  state.emit = emit;
  state.listeners = listeners;
  state.callbacks = callbacks;

  async function invoke(cmd, args) {
    args = args || {};
    state.calls.push({ cmd: cmd, args: clone(args) });
    switch (cmd) {
      case "plugin:event|listen": {
        var arr = listeners.get(args.event) || [];
        arr.push(args.handler);
        listeners.set(args.event, arr);
        return args.handler;
      }
      case "plugin:event|unlisten": {
        var arr2 = listeners.get(args.event);
        if (arr2) {
          var idx2 = arr2.indexOf(args.eventId);
          if (idx2 !== -1) arr2.splice(idx2, 1);
        }
        unregisterCallback(args.eventId);
        return null;
      }
      case "plugin:event|emit":
      case "plugin:event|emit_to": {
        emit(args.event, args.payload);
        return null;
      }
      case "get_app_bootstrap":
        return { providers: clone(state.providers), models: clone(state.models), projects: clone(state.projects), conversations: clone(state.conversations), artifacts: clone(state.artifacts), settings: clone(state.settings) };
      case "get_settings":
        return clone(state.settings);
      case "set_setting":
        state.settings[args.key] = args.value;
        return null;
      case "save_secret":
        if (args.value) state.secrets[args.key] = true; else delete state.secrets[args.key];
        return null;
      case "has_secret":
        return !!state.secrets[args.key];
      case "delete_secret":
        delete state.secrets[args.key];
        return null;
      case "list_conversations":
        return clone(state.conversations);
      case "create_conversation": {
        var input = args.input || {};
        var conv = { id: uid("conv"), title: input.title && input.title.trim() ? input.title.trim() : "New chat", project_id: input.project_id ?? null, pinned: false, model_id: input.model_id ?? null, created_at: NOW, updated_at: NOW };
        state.conversations.unshift(conv);
        if (!state.messages[conv.id]) state.messages[conv.id] = [];
        return clone(conv);
      }
      case "update_conversation": {
        var c = state.conversations.find(function (x) { return x.id === args.id; });
        if (!c) throw new Error("conversation not found: " + args.id);
        if (args.patch.title != null) c.title = args.patch.title;
        if (args.patch.pinned != null) c.pinned = args.patch.pinned;
        c.updated_at = NOW;
        return clone(c);
      }
      case "delete_conversation":
        state.conversations = state.conversations.filter(function (x) { return x.id !== args.id; });
        delete state.messages[args.id];
        return null;
      case "list_projects":
        return clone(state.projects);
      case "create_project": {
        var pinput = args.input || {};
        var p = { id: uid("proj"), name: (pinput.name || "").trim(), path: pinput.path ?? null, color: pinput.color ?? null, created_at: NOW, updated_at: NOW };
        state.projects.unshift(p);
        return clone(p);
      }
      case "delete_project":
        state.projects = state.projects.filter(function (x) { return x.id !== args.id; });
        return null;
      case "list_artifacts":
        return clone(state.artifacts);
      case "create_artifact": {
        var ainput = args.input || {};
        var a = { id: uid("art"), conversation_id: ainput.conversation_id ?? null, project_id: ainput.project_id ?? null, kind: ainput.kind, title: (ainput.title || "").trim() || "Untitled document", content_json: ainput.content_json ?? "{}", created_at: NOW, updated_at: NOW };
        state.artifacts.unshift(a);
        state.versions[a.id] = [{ id: uid("ver"), artifact_id: a.id, version: 1, content_json: a.content_json, created_at: NOW }];
        state.comments[a.id] = [];
        return clone(a);
      }
      case "get_artifact": {
        var ga = state.artifacts.find(function (x) { return x.id === args.id; });
        if (!ga) throw new Error("artifact not found: " + args.id);
        return clone(ga);
      }
      case "update_artifact": {
        var ua = state.artifacts.find(function (x) { return x.id === args.id; });
        if (!ua) throw new Error("artifact not found: " + args.id);
        if (args.title != null && String(args.title).trim()) ua.title = args.title;
        if (args.contentJson != null && String(args.contentJson).trim()) ua.content_json = args.contentJson;
        ua.updated_at = NOW;
        if (args.saveVersion) {
          var vlist = state.versions[ua.id] || [];
          vlist.unshift({ id: uid("ver"), artifact_id: ua.id, version: vlist.length + 1, content_json: ua.content_json, created_at: NOW });
          state.versions[ua.id] = vlist;
        }
        return clone(ua);
      }
      case "duplicate_artifact": {
        var da = state.artifacts.find(function (x) { return x.id === args.id; });
        if (!da) throw new Error("artifact not found: " + args.id);
        var copy = Object.assign({}, clone(da), { id: uid("art"), title: da.title + " (Copy)", created_at: NOW, updated_at: NOW });
        state.artifacts.unshift(copy);
        state.versions[copy.id] = [{ id: uid("ver"), artifact_id: copy.id, version: 1, content_json: copy.content_json, created_at: NOW }];
        state.comments[copy.id] = [];
        return clone(copy);
      }
      case "delete_artifact":
        state.artifacts = state.artifacts.filter(function (x) { return x.id !== args.id; });
        delete state.versions[args.id];
        delete state.comments[args.id];
        return null;
      case "list_artifact_versions":
        return clone(state.versions[args.artifactId] || []);
      case "restore_artifact_version": {
        var ra = state.artifacts.find(function (x) { return x.id === args.artifactId; });
        if (!ra) throw new Error("artifact not found: " + args.artifactId);
        var rv = (state.versions[args.artifactId] || []).find(function (x) { return x.id === args.versionId; });
        if (!rv) throw new Error("artifact version not found: " + args.versionId);
        ra.content_json = rv.content_json;
        ra.updated_at = NOW;
        return clone(ra);
      }
      case "list_artifact_comments":
        return clone(state.comments[args.artifactId] || []);
      case "add_artifact_comment": {
        var cc = { id: uid("cmt"), artifact_id: args.artifactId, anchor_text: args.anchorText, body: args.body, author: args.author && String(args.author).trim() ? args.author : "You", resolved: false, created_at: NOW };
        var clist = state.comments[args.artifactId] || [];
        clist.push(cc);
        state.comments[args.artifactId] = clist;
        return clone(cc);
      }
      case "resolve_artifact_comment": {
        for (var ckey of Object.values(state.comments)) {
          var cf = ckey.find(function (x) { return x.id === args.commentId; });
          if (cf) {
            cf.resolved = args.resolved;
            return clone(cf);
          }
        }
        throw new Error("comment not found: " + args.commentId);
      }
      case "delete_artifact_comment":
        for (var dkey of Object.keys(state.comments)) state.comments[dkey] = state.comments[dkey].filter(function (x) { return x.id !== args.commentId; });
        return null;
      case "export_artifact":
      case "export_and_open_artifact": {
        var eid = args.artifactId || args.id;
        return { path: "mock-export/" + eid + "." + args.format, format: args.format, bytes_written: 0, engine: "mock-tauri" };
      }
      case "list_providers":
        return clone(state.providers);
      case "add_provider": {
        var pin = args.input || {};
        var pp = { id: uid("prov"), name: pin.name || "Provider", kind: pin.kind || "manual", base_url: pin.base_url ?? null, enabled: true, created_at: NOW, updated_at: NOW };
        state.providers.push(pp);
        return clone(pp);
      }
      case "update_provider": {
        var uin = args.input || {};
        var up = state.providers.find(function (x) { return x.id === uin.id; });
        if (!up) {
          up = { id: uin.id, name: uin.name, kind: "manual", base_url: uin.base_url ?? null, enabled: true, created_at: NOW, updated_at: NOW };
          state.providers.push(up);
        }
        up.name = uin.name;
        if (uin.base_url != null) up.base_url = uin.base_url;
        up.updated_at = NOW;
        return clone(up);
      }
      case "delete_provider":
        state.providers = state.providers.filter(function (x) { return x.id !== args.id; });
        state.models = state.models.filter(function (x) { return x.provider_id !== args.id; });
        return null;
      case "detect_local_providers":
        return { ollama_detected: false, ollama_url: "http://127.0.0.1:11434", ollama_models: 0, strata_detected: false, strata_url: "http://127.0.0.1:8000" };
      case "validate_and_sync_models":
        return clone(state.models.filter(function (m) { return m.provider_id === args.providerId; }));
      case "set_model_enabled": {
        var sm = state.models.find(function (x) { return x.id === args.modelId; });
        if (!sm) throw new Error("model not found: " + args.modelId);
        sm.enabled = !!args.enabled;
        return clone(sm);
      }
      case "bulk_set_models_enabled": {
        var blist = state.models.filter(function (x) { return x.provider_id === args.providerId; });
        for (var bi = 0; bi < blist.length; bi++) {
          if (args.mode === "all") blist[bi].enabled = true;
          else if (args.mode === "none") blist[bi].enabled = false;
          else if (args.mode === "recommended") blist[bi].enabled = !!blist[bi].is_recommended;
        }
        return clone(blist);
      }
      case "add_manual_model": {
        var mm = { id: uid("model"), provider_id: args.providerId, model_id: args.modelId, display_name: args.displayName, context_window: null, capabilities: "", enabled: true, is_recommended: false };
        state.models.push(mm);
        return clone(mm);
      }
      case "start_chatgpt_oauth":
      case "start_mistral_vibe_login": {
        var op = { id: uid("prov"), name: args.providerName || "Provider", kind: "manual", base_url: null, enabled: true, created_at: NOW, updated_at: NOW };
        state.providers.push(op);
        return clone(op);
      }
      case "list_messages":
        return clone(state.messages[args.conversationId] || []);
      case "truncate_messages_from": {
        var tlist = state.messages[args.conversationId] || [];
        var tidx = tlist.findIndex(function (m) { return m.id === args.messageId; });
        if (tidx === -1) return 0;
        var tremoved = tlist.length - tidx;
        state.messages[args.conversationId] = tlist.slice(0, tidx);
        return tremoved;
      }
      case "fork_conversation_from": {
        var flist = state.messages[args.conversationId] || [];
        var fidx = flist.findIndex(function (m) { return m.id === args.upToMessageId; });
        var fslice = fidx === -1 ? flist.slice() : flist.slice(0, fidx + 1);
        var fork = { id: uid("conv"), title: "Fork", project_id: null, pinned: false, model_id: null, created_at: NOW, updated_at: NOW };
        state.conversations.unshift(fork);
        state.messages[fork.id] = fslice.map(function (m) {
          var mc = clone(m);
          mc.id = uid("msg");
          mc.conversation_id = fork.id;
          return mc;
        });
        return clone(fork);
      }
      case "send_chat_message": {
        var sin = args.input || {};
        var convId = sin.conversation_id;
        var stext = String(sin.content || "");
        var userMsg = { id: uid("msg"), conversation_id: convId, role: "user", content: stext, thinking: null, tool_calls_json: null, created_at: NOW };
        var asstMsg = { id: uid("msg"), conversation_id: convId, role: "assistant", content: "", thinking: null, tool_calls_json: null, created_at: NOW };
        if (!state.messages[convId]) state.messages[convId] = [];
        state.messages[convId].push(userMsg, asstMsg);
        var isError = stext.indexOf("[mock-error]") !== -1;
        var isSlow = stext.indexOf("[mock-slow]") !== -1;
        var sdelay = isSlow ? 220 : state.streamDelayMs;
        var reply = isError ? "" : "Mock reply to \"" + stext.slice(0, 120) + "\" from " + (sin.model_id || "default-model") + ". Streaming verified.";
        var chunks = isError ? [] : splitInto(reply, 3);
        var ci2 = 0;
        function step() {
          if (state.cancelled[convId]) {
            delete state.cancelled[convId];
            var donePayload = { type: "done", conversation_id: convId, message_id: asstMsg.id };
            state.streamLog.push(donePayload);
            emit("chat://stream", donePayload);
            return;
          }
          if (ci2 < chunks.length) {
            var dp = { type: "text_delta", conversation_id: convId, message_id: asstMsg.id, delta: chunks[ci2] };
            state.streamLog.push(dp);
            emit("chat://stream", dp);
            ci2 += 1;
            setTimeout(step, sdelay);
          } else if (isError) {
            var ep = { type: "error", conversation_id: convId, message_id: asstMsg.id, error: "Mock streaming error (deterministic)" };
            state.streamLog.push(ep);
            emit("chat://stream", ep);
          } else {
            asstMsg.content = reply;
            var fin = { type: "done", conversation_id: convId, message_id: asstMsg.id };
            state.streamLog.push(fin);
            emit("chat://stream", fin);
          }
        }
        setTimeout(step, sdelay);
        return { user_message: clone(userMsg), assistant_message: clone(asstMsg) };
      }
      case "cancel_chat_stream":
        state.cancelled[args.conversationId] = true;
        return null;
      case "search_workspace": {
        var q = String(args.query || "").toLowerCase();
        if (!q) return [];
        var hits = [];
        for (var si = 0; si < state.conversations.length; si++) {
          var sconv = state.conversations[si];
          if (sconv.title.toLowerCase().indexOf(q) !== -1) {
            hits.push({ conversation_id: sconv.id, conversation_title: sconv.title, message_id: "", role: "", snippet: sconv.title, created_at: NOW });
          }
          var msgs = state.messages[sconv.id] || [];
          for (var mi = 0; mi < msgs.length; mi++) {
            var m = msgs[mi];
            if (m.content && m.content.toLowerCase().indexOf(q) !== -1) {
              hits.push({ conversation_id: sconv.id, conversation_title: sconv.title, message_id: m.id, role: m.role, snippet: m.content.slice(0, 120), created_at: NOW });
            }
          }
        }
        return hits.slice(0, 8);
      }
      case "list_memories":
        return clone(state.memories);
      case "add_memory": {
        var am = { id: uid("mem"), content: String(args.content || "").trim(), category: args.category && String(args.category).trim() ? args.category : "general", created_at: NOW, updated_at: NOW };
        if (!am.content) throw new Error("memory content must not be empty");
        state.memories.unshift(am);
        return clone(am);
      }
      case "update_memory": {
        var um = state.memories.find(function (x) { return x.id === args.id; });
        if (!um) throw new Error("memory not found: " + args.id);
        if (!String(args.content || "").trim()) throw new Error("memory content must not be empty");
        um.content = String(args.content).trim();
        um.category = args.category ? args.category : "general";
        um.updated_at = NOW;
        return clone(um);
      }
      case "delete_memory":
        state.memories = state.memories.filter(function (x) { return x.id !== args.id; });
        return null;
      case "list_mcp_servers":
        return clone(state.mcp);
      case "upsert_mcp_server": {
        var min = args.input || {};
        if (!String(min.name || "").trim()) throw new Error("mcp server name must not be empty");
        if (!String(min.command || "").trim()) throw new Error("mcp server command must not be empty");
        if (min.id) {
          var ms = state.mcp.find(function (x) { return x.id === min.id; });
          if (!ms) throw new Error("mcp server not found: " + min.id);
          ms.name = String(min.name).trim();
          ms.description = min.description ?? ms.description;
          ms.command = String(min.command).trim();
          ms.args_json = min.args_json ?? "[]";
          ms.env_json = min.env_json ?? "{}";
          if (min.enabled != null) ms.enabled = !!min.enabled;
          return clone(ms);
        }
        var ns = { id: uid("mcp"), name: String(min.name).trim(), description: min.description ?? "", command: String(min.command).trim(), args_json: min.args_json ?? "[]", env_json: min.env_json ?? "{}", enabled: min.enabled != null ? !!min.enabled : true, created_at: NOW };
        state.mcp.push(ns);
        return clone(ns);
      }
      case "set_mcp_server_enabled": {
        var es = state.mcp.find(function (x) { return x.id === args.id; });
        if (!es) throw new Error("mcp server not found: " + args.id);
        es.enabled = !!args.enabled;
        return clone(es);
      }
      case "delete_mcp_server":
        state.mcp = state.mcp.filter(function (x) { return x.id !== args.id; });
        return null;
      case "probe_mcp_server": {
        var pcommand = args.command;
        if (args.serverId) {
          var ps = state.mcp.find(function (x) { return x.id === args.serverId; });
          if (!ps) throw new Error("mcp server not found: " + args.serverId);
          pcommand = ps.command;
        }
        var binary = String(pcommand || "").trim().split(/\s+/)[0] || "";
        var known = ["npx", "node", "uvx", "python", "python3", "uv", "bunx", "deno"];
        if (known.indexOf(binary.toLowerCase()) !== -1 || binary.indexOf("/") !== -1 || binary.indexOf("\\") !== -1) {
          return { available: true, message: "Mock probe: '" + binary + "' is available." };
        }
        return { available: false, message: "Mock probe: '" + binary + "' not found on PATH." };
      }
      case "list_scheduled_tasks":
        return clone(state.tasks);
      case "create_scheduled_task": {
        var tin = args.input || {};
        if (!String(tin.name || "").trim()) throw new Error("scheduled task name must not be empty");
        if (!String(tin.prompt || "").trim()) throw new Error("scheduled task prompt must not be empty");
        if (!String(tin.schedule_label || "").trim()) throw new Error("scheduled task schedule_label must not be empty");
        if (!String(tin.cron_expr || "").trim()) throw new Error("scheduled task cron_expr must not be empty");
        var nt = { id: uid("task"), name: String(tin.name).trim(), prompt: String(tin.prompt).trim(), schedule_label: String(tin.schedule_label).trim(), cron_expr: String(tin.cron_expr).trim(), enabled: true, last_run_at: null, created_at: NOW };
        state.tasks.push(nt);
        return clone(nt);
      }
      case "set_scheduled_task_enabled": {
        var st = state.tasks.find(function (x) { return x.id === args.id; });
        if (!st) throw new Error("scheduled task not found: " + args.id);
        st.enabled = !!args.enabled;
        return clone(st);
      }
      case "delete_scheduled_task":
        state.tasks = state.tasks.filter(function (x) { return x.id !== args.id; });
        return null;
      case "run_scheduled_task_now": {
        var rt = state.tasks.find(function (x) { return x.id === args.id; });
        if (!rt) throw new Error("scheduled task not found: " + args.id);
        rt.last_run_at = NOW;
        var rc = { id: uid("conv"), title: rt.name, project_id: null, pinned: false, model_id: null, created_at: NOW, updated_at: NOW };
        state.conversations.unshift(rc);
        if (!state.messages[rc.id]) state.messages[rc.id] = [];
        return clone(rc);
      }
      case "get_web_search_config":
        return clone(state.webSearch);
      case "set_web_search_provider": {
        state.webSearch.provider = args.provider;
        if (args.apiKey != null) {
          if (String(args.apiKey).trim()) state.webSearch.configured[args.provider] = true;
          else delete state.webSearch.configured[args.provider];
        }
        return clone(state.webSearch);
      }
      case "test_web_search": {
        var via = state.webSearch.provider === "auto" ? "built-in" : state.webSearch.provider;
        return { ok: true, via: via, count: 5, sample: "Mock search result", error: null };
      }
      case "attach_file_bytes": {
        var fname = String(args.filename || "").trim();
        if (!fname) throw new Error("attachment filename must not be empty");
        var fmime = String(args.mimeType || "").trim();
        if (!fmime) throw new Error("attachment mime_type must not be empty");
        var fraw = String(args.base64Data || "");
        var fclean = fraw.indexOf(",") !== -1 ? fraw.slice(fraw.indexOf(",") + 1) : fraw;
        var fpad = fclean.endsWith("==") ? 2 : fclean.endsWith("=") ? 1 : 0;
        var fbytes = Math.max(0, Math.floor((fclean.length * 3) / 4) - fpad);
        var fatt = { id: uid("att"), conversation_id: args.conversationId, project_id: null, filename: fname, mime_type: fmime, file_path: null, extracted_text: "", image_base64: fmime.startsWith("image/") ? fraw : null, byte_size: fbytes, created_at: NOW };
        var flist = state.attachments[args.conversationId] || [];
        flist.push(fatt);
        state.attachments[args.conversationId] = flist;
        return clone(fatt);
      }
      case "list_attachments":
        return clone(state.attachments[args.conversationId] || []);
      case "delete_attachment":
        for (var akey of Object.keys(state.attachments)) state.attachments[akey] = state.attachments[akey].filter(function (x) { return x.id !== args.id; });
        return null;
      case "browser_open":
      case "browser_navigate":
        return args.url;
      case "browser_fetch_markdown":
        if (args.url === "kotoba://demo/sleep-study") {
          return { url: args.url, title: "Sleep Study — Kotoba Demo", excerpt: "Sleep duration strongly predicts next-day recall.", links: [{ text: "Sleep Facts", href: "kotoba://demo/sleep-study#facts" }] };
        }
        return { url: args.url, title: args.url, excerpt: "", links: [] };
      case "browser_capture_screenshot":
        return { capture_id: uid("cap"), path: null, width: 1280, height: 720 };
      case "transcribe_audio":
        return "Draft a 3-slide summary comparing sleep duration and memory recall.";
      case "stream_doc_draft": {
        var dart = args.artifactId;
        var sections = [{ id: "s1", heading: "Overview", placeholder: "Write the overview…" }];
        setTimeout(function () {
          emit("doc://stream", { type: "outline_ready", artifact_id: dart, sections: clone(sections) });
          emit("doc://stream", { type: "section_start", artifact_id: dart, section_id: "s1", heading: "Overview" });
          emit("doc://stream", { type: "section_delta", artifact_id: dart, section_id: "s1", delta: "Mock section text." });
          emit("doc://stream", { type: "done", artifact_id: dart });
        }, 30);
        return null;
      }
      case "respond_tool_approval":
      case "open_path_in_default_app":
      case "browser_set_bounds":
      case "browser_eval":
      case "browser_hide":
      case "browser_close":
        return null;
      default:
        return null;
    }
  }
  window.__TAURI_INTERNALS__ = {
    invoke: invoke,
    transformCallback: registerCallback,
    unregisterCallback: unregisterCallback,
    runCallback: runCallback,
    callbacks: callbacks,
    convertFileSrc: function (filePath) {
      return filePath;
    },
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: function (event, id) {
      var arr = listeners.get(event);
      if (arr) {
        var idx = arr.indexOf(id);
        if (idx !== -1) arr.splice(idx, 1);
      }
      unregisterCallback(id);
    },
  };
}

/** Long-task observer + shell/sidebar paint marks (perf-startup pattern). */
function kotobaWorkspaceTelemetryInit() {
  window.__longTasks = [];
  if (typeof PerformanceObserver !== "undefined") {
    try {
      new PerformanceObserver(function (list) {
        for (var entry of list.getEntries()) {
          window.__longTasks.push({
            duration: Math.round(entry.duration * 10) / 10,
            startTime: Math.round(entry.startTime),
          });
        }
      }).observe({ type: "longtask", buffered: true });
    } catch {
      // unsupported
    }
  }
  function markWhen(testid, markName) {
    var done = false;
    function check() {
      if (done) return;
      var el = document.querySelector('[data-testid="' + testid + '"]');
      if (!el) return;
      done = true;
      requestAnimationFrame(function () {
        requestAnimationFrame(function () {
          try {
            performance.mark(markName);
          } catch {
            // duplicate mark
          }
        });
      });
    }
    document.addEventListener("DOMContentLoaded", check);
    var mo = new MutationObserver(check);
    try {
      // Observe the document node itself: documentElement may not exist
      // yet when an init script first runs.
      mo.observe(document, { childList: true, subtree: true });
    } catch {
      if (document.documentElement) mo.observe(document.documentElement, { childList: true, subtree: true });
    }
    check();
  }
  markWhen("kotoba-shell", "ws-shell-painted");
  markWhen("kotoba-sidebar", "ws-sidebar-painted");
}

async function sidebarScrollTo(page, mode, title) {
  return page.evaluate(
    ([m, t]) =>
      new Promise((resolve) => {
        const sidebar = document.querySelector('[data-testid="kotoba-sidebar"]');
        let scroller = null;
        for (const el of sidebar.querySelectorAll("*")) {
          if (
            el.scrollHeight > el.clientHeight + 4 &&
            el.clientHeight > 0 &&
            (!scroller || el.scrollHeight > scroller.scrollHeight)
          ) {
            scroller = el;
          }
        }
        if (!scroller) return resolve({ ms: -1, scrollTop: -1, visible: false });
        const t0 = performance.now();
        const target =
          m === "top" ? 0 : m === "bottom" ? scroller.scrollHeight - scroller.clientHeight : Math.floor(scroller.scrollHeight / 2);
        scroller.scrollTop = target;
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            let visible = false;
            const btn = [...sidebar.querySelectorAll("button")].find((b) => b.textContent === t);
            if (btn) {
              const r = btn.getBoundingClientRect();
              const s = scroller.getBoundingClientRect();
              visible = r.bottom > s.top && r.top < s.bottom;
            }
            resolve({
              ms: Math.round((performance.now() - t0) * 10) / 10,
              scrollTop: Math.round(scroller.scrollTop),
              visible,
            });
          }),
        );
      }),
    [mode, title],
  );
}

async function mockCalls(page) {
  return page.evaluate(() => (window.__KOTOBA_MOCK__ ? window.__KOTOBA_MOCK__.calls : []));
}

async function measure(browser, origin, cfg) {
  const run = { errors: [] };
  const context = await browser.newContext({ viewport: cfg.viewport, deviceScaleFactor: 1 });
  let page = null;
  let cdp = null;
  try {
    await context.addInitScript(kotobaWorkspaceMockInit, cfg.conversations);
    await context.addInitScript(kotobaWorkspaceTelemetryInit);
    // Eliminate public CDN and internet variance; stay fully offline.
    await context.route("https://**", (route) => {
      const url = route.request().url();
      if (url.includes("fonts.googleapis.com")) {
        route.fulfill({ contentType: "text/css", body: "" });
      } else {
        route.abort();
      }
    });
    page = await context.newPage();
    page.on("pageerror", (e) => run.errors.push(`pageerror: ${e.message}`));
    page.on("response", (res) => {
      if (res.url().startsWith(`${origin}/`) && res.status() >= 400) {
        run.errors.push(`${res.status()} ${res.url()}`);
      }
    });
    page.on("console", (m) => {
      if (m.type() !== "error") return;
      const text = m.text() || "";
      const loc = m.location()?.url || "";
      if (/favicon/i.test(text) || /favicon/i.test(loc)) return;
      run.errors.push(`console: ${text}`);
    });
    cdp = await context.newCDPSession(page);
    await cdp.send("Performance.enable");

    // --- Sidebar startup -------------------------------------------------
    const navStart = Date.now();
    await page.goto(origin, { waitUntil: "domcontentloaded", timeout: 30000 });
    await page.locator('[data-testid="kotoba-shell"]').waitFor({ state: "visible", timeout: 30000 });
    await page.locator('[data-testid="kotoba-sidebar"]').waitFor({ state: "visible", timeout: 30000 });
    await page.locator('[data-testid="composer-input"]').waitFor({ state: "visible", timeout: 30000 });
    try {
      await page.waitForFunction(
        (expected) => {
          const m = window.__KOTOBA_MOCK__;
          if (!m || m.conversations.length !== expected) return false;
          const sidebar = document.querySelector('[data-testid="kotoba-sidebar"]');
          if (!sidebar) return false;
          const sections = [...sidebar.querySelectorAll('section[aria-label="Pinned conversations"], section[aria-label="Recent conversations"]')];
          const represented = sections.reduce((total, section) => {
            const rows = section.querySelectorAll("li");
            return total + Number(rows[0]?.getAttribute("aria-setsize") ?? rows.length);
          }, 0);
          return represented === expected;
        },
        cfg.conversations,
        { timeout: 60000 },
      );
    } catch (e) {
      const snap = await page.evaluate(() => ({
        tauri: typeof window.__TAURI_INTERNALS__,
        mock: window.__KOTOBA_MOCK__ ? { conv: window.__KOTOBA_MOCK__.conversations.length, calls: window.__KOTOBA_MOCK__.calls.length } : null,
        rows: document.querySelectorAll('[data-testid="kotoba-sidebar"] li').length,
        shell: !!document.querySelector('[data-testid="kotoba-shell"]'),
        sidebar: !!document.querySelector('[data-testid="kotoba-sidebar"]'),
        composer: !!document.querySelector('[data-testid="composer-input"]'),
      })).catch(() => null);
      throw new Error(`startup rows phase: ${e.message} snapshot=${JSON.stringify(snap)}`);
    }
    try {
      await page.waitForFunction(
        () => performance.getEntriesByName("ws-shell-painted").length > 0 && performance.getEntriesByName("ws-sidebar-painted").length > 0,
        null,
        { timeout: 60000 },
      );
    } catch (e) {
      const snap = await page.evaluate(() => ({
        shell: performance.getEntriesByName("ws-shell-painted").length,
        sidebar: performance.getEntriesByName("ws-sidebar-painted").length,
        rows: document.querySelectorAll('[data-testid="kotoba-sidebar"] li').length,
      })).catch(() => null);
      throw new Error(`startup paint-marks phase: ${e.message} snapshot=${JSON.stringify(snap)}`);
    }
    run.startupWallMs = Date.now() - navStart;
    const startupTiming = await page.evaluate(() => {
      const mark = (name) => performance.getEntriesByName(name)[0]?.startTime ?? null;
      return {
        shellPaintMs: mark("ws-shell-painted"),
        sidebarPaintMs: mark("ws-sidebar-painted"),
        rowsSettledMs: Math.round(performance.now() * 10) / 10,
      };
    });
    Object.assign(run, {
      shellPaintMs: r1(startupTiming.shellPaintMs),
      sidebarPaintMs: r1(startupTiming.sidebarPaintMs),
      rowsSettledMs: r1(startupTiming.rowsSettledMs),
    });
    assert(run.shellPaintMs != null, "shell paint mark missing");
    assert(run.sidebarPaintMs != null, "sidebar paint mark missing");

    const startupState = await page.evaluate(() => {
      const sidebar = document.querySelector('[data-testid="kotoba-sidebar"]');
      let scroller = null;
      for (const el of sidebar.querySelectorAll("*")) {
        if (
          el.scrollHeight > el.clientHeight + 4 &&
          el.clientHeight > 0 &&
          (!scroller || el.scrollHeight > scroller.scrollHeight)
        ) {
          scroller = el;
        }
      }
      const { metrics } = { metrics: [] };
      void metrics;
      return {
        mockConversationCount: window.__KOTOBA_MOCK__ ? window.__KOTOBA_MOCK__.conversations.length : -1,
        domRowCount: document.querySelectorAll('[data-testid="kotoba-sidebar"] li').length,
        domNodes: document.querySelectorAll("*").length,
        scrollHeight: scroller ? scroller.scrollHeight : 0,
        clientHeight: scroller ? scroller.clientHeight : 0,
      };
    });
    const heapAfterStartup = await cdp.send("Performance.getMetrics");
    Object.assign(run, {
      mockConversationCount: startupState.mockConversationCount,
      domRowCount: startupState.domRowCount,
      domNodes: startupState.domNodes,
      scroller: { scrollHeight: startupState.scrollHeight, clientHeight: startupState.clientHeight },
      heapAfterStartupBytes: heapAfterStartup.metrics.find(({ name }) => name === "JSHeapUsedSize")?.value ?? null,
    });
    assert(run.mockConversationCount === cfg.conversations, `mock conversations=${run.mockConversationCount}`);
    assert(run.domRowCount >= 1, "sidebar rows missing");
    assert(run.scroller.scrollHeight > run.scroller.clientHeight, "sidebar list is not scrollable");

    // --- Scroll ----------------------------------------------------------
    const firstTitle = workspaceTitle(1, cfg.conversations);
    const middleIndex = Math.ceil(cfg.conversations / 2);
    const middleTitle = workspaceTitle(middleIndex, cfg.conversations);
    const lastTitle = workspaceTitle(cfg.conversations, cfg.conversations);

    const mid = await sidebarScrollTo(page, "middle", middleTitle);
    run.scrollMiddleMs = r1(mid.ms);
    run.scrollMiddleScrollTop = mid.scrollTop;
    run.scrollMiddleVisible = mid.visible;
    assert(mid.visible, `middle row not in viewport (scrollTop=${mid.scrollTop})`);

    const bot = await sidebarScrollTo(page, "bottom", lastTitle);
    run.scrollBottomMs = r1(bot.ms);
    run.scrollBottomScrollTop = bot.scrollTop;
    run.scrollBottomVisible = bot.visible;
    assert(bot.visible, `last row not in viewport (scrollTop=${bot.scrollTop})`);

    const top = await sidebarScrollTo(page, "top", firstTitle);
    run.scrollTopMs = r1(top.ms);
    run.scrollTopVisible = top.visible;
    assert(top.visible, "first row not in viewport after scroll to top");

    // --- Search (Ctrl+K palette, unique token -> last conversation) -----
    const paletteStart = Date.now();
    await page.keyboard.press("Control+k");
    await page.locator('[data-testid="command-palette"]').waitFor({ state: "visible", timeout: 15000 });
    const paletteInput = page.locator('[data-testid="command-palette-input"]');
    await paletteInput.waitFor({ state: "visible", timeout: 15000 });
    await page.waitForFunction(
      () => {
        const input = document.querySelector('[data-testid="command-palette-input"]');
        return input && document.activeElement === input;
      },
      null,
      { timeout: 15000 },
    );
    run.paletteOpenMs = Date.now() - paletteStart;
    const searchStart = Date.now();
    await paletteInput.fill(SEARCH_TOKEN);
    await page.locator('[data-testid="command-palette"] button', { hasText: lastTitle }).first().waitFor({ state: "visible", timeout: 15000 });
    run.searchMs = Date.now() - searchStart;
    run.searchHitCount = await page.evaluate((t) => {
      const pal = document.querySelector('[data-testid="command-palette"]');
      if (!pal) return -1;
      return [...pal.querySelectorAll("button")].filter((b) => (b.textContent || "").includes(t)).length;
    }, lastTitle);
    assert(run.searchHitCount >= 1, "search target not found in palette");
    await page.waitForFunction((token) => window.__KOTOBA_MOCK__?.calls.some(
      (call) => call.cmd === "search_workspace" && String(call.args?.query ?? "").includes(token),
    ), SEARCH_TOKEN, { timeout: 5_000 });
    const callsAfterSearch = await mockCalls(page);
    run.searchCalled = callsAfterSearch.some((c) => c.cmd === "search_workspace" && String(c.args?.query ?? "").includes(SEARCH_TOKEN));
    assert(run.searchCalled, "mock search_workspace not called with token");
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !document.querySelector('[data-testid="command-palette"]'), null, { timeout: 10000 });

    // --- Selection (mid-list row) ---------------------------------------
    const selectStart = Date.now();
    await sidebarScrollTo(page, "middle", middleTitle);
    // Attribute locators (not getByRole) on purpose: resolving an accessible
    // name over a 5000-row tree costs seconds of Playwright-side ARIA
    // traversal per action, which would dominate the wall-clock budget and
    // flake. The row's title attribute and the pin button's aria-label are
    // the same UI contracts the role query matches, and every action below
    // is still a real Playwright click/hover/focus with full actionability.
    const selectRow = page.locator(`button[title="${middleTitle}"]`);
    await selectRow.click({ timeout: 30000 });
    await page.waitForFunction(
      (t) => {
        const btn = [...document.querySelectorAll('[data-testid="kotoba-sidebar"] button')].find((b) => b.textContent === t);
        return btn && btn.getAttribute("aria-current") === "true";
      },
      middleTitle,
      { timeout: 45000 },
    );
    run.selectMs = Date.now() - selectStart;
    run.selectedConfirmed = true;
    const selectId = "ws-" + pad(middleIndex);
    const callsAfterSelect = await mockCalls(page);
    run.listMessagesCalled = callsAfterSelect.some((c) => c.cmd === "list_messages" && c.args?.conversationId === selectId);
    assert(run.listMessagesCalled, `list_messages not called for ${selectId}`);

    // --- Pin (recent row -> Pinned section) ------------------------------
    const pinIndex = Math.min(8, cfg.conversations);
    const pinTitle = workspaceTitle(pinIndex, cfg.conversations);
    await sidebarScrollTo(page, "top", pinTitle);
    const pinnedBefore = await page.evaluate(() => {
      const sec = document.querySelector('[aria-label="Pinned conversations"]');
      return sec ? sec.querySelectorAll("li").length : 0;
    });
    run.pinnedBefore = pinnedBefore;
    const pinStart = Date.now();
    await page.locator(`button[title="${pinTitle}"]`).hover({ timeout: 30000 });
    await page.locator(`[aria-label="Pin ${pinTitle}"]`).click({ timeout: 30000 });
    await page.waitForFunction(
      (t) => {
        const sec = document.querySelector('[aria-label="Pinned conversations"]');
        return sec && (sec.textContent || "").includes(t);
      },
      pinTitle,
      { timeout: 45000 },
    );
    run.pinMs = Date.now() - pinStart;
    const pinnedAfter = await page.evaluate(() => {
      const sec = document.querySelector('[aria-label="Pinned conversations"]');
      return sec ? sec.querySelectorAll("li").length : 0;
    });
    run.pinnedAfter = pinnedAfter;
    run.pinnedConfirmed = pinnedAfter === pinnedBefore + 1;
    assert(run.pinnedConfirmed, `pinned count ${pinnedBefore} -> ${pinnedAfter}, expected +1`);
    const pinId = "ws-" + pad(pinIndex);
    const callsAfterPin = await mockCalls(page);
    run.updateCalled = callsAfterPin.some((c) => c.cmd === "update_conversation" && c.args?.id === pinId && c.args?.patch?.pinned === true);
    assert(run.updateCalled, `update_conversation(pinned) not called for ${pinId}`);

    // --- Key focus (row focus, focus-within reveal, Tab to Pin) ---------
    const focusTitle = workspaceTitle(2, cfg.conversations);
    const focusRow = page.locator(`button[title="${focusTitle}"]`);
    await focusRow.scrollIntoViewIfNeeded().catch(() => {});
    const focusStart = Date.now();
    await focusRow.focus({ timeout: 30000 });
    await page.waitForFunction(
      (t) => document.activeElement && document.activeElement.textContent === t,
      focusTitle,
      { timeout: 30000 },
    );
    run.rowFocusMs = Date.now() - focusStart;
    run.focusConfirmed = true;
    // Move the pointer away so the pin container reveal below is proven to
    // come from keyboard focus (:focus-within), not hover.
    await page.mouse.move(4, 4);
    await page.waitForTimeout(50);
    // The pin container fades in via a 150ms opacity transition; poll for
    // the settled value instead of sampling mid-transition.
    await page.waitForFunction(
      (t) => {
        const btn = [...document.querySelectorAll('[data-testid="kotoba-sidebar"] button')].find((b) => b.textContent === t);
        const li = btn ? btn.closest("li") : null;
        const container = li ? li.querySelector("div") : null;
        return container && getComputedStyle(container).opacity === "1";
      },
      focusTitle,
      { timeout: 5000 },
    );
    run.pinContainerOpacity = await page.evaluate((t) => {
      const btn = [...document.querySelectorAll('[data-testid="kotoba-sidebar"] button')].find((b) => b.textContent === t);
      const li = btn ? btn.closest("li") : null;
      const container = li ? li.querySelector("div") : null;
      return container ? getComputedStyle(container).opacity : null;
    }, focusTitle);
    assert(run.pinContainerOpacity === "1", `pin container opacity=${run.pinContainerOpacity}, expected 1 on focus-within`);
    const tabStart = Date.now();
    await page.keyboard.press("Tab");
    const tabLabel = await page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? null);
    run.tabToPinMs = Date.now() - tabStart;
    run.tabToPinConfirmed = tabLabel === `Pin ${focusTitle}`;
    assert(run.tabToPinConfirmed, `Tab landed on "${tabLabel}", expected "Pin ${focusTitle}"`);

    // --- Session aggregates ----------------------------------------------
    const longTasks = await page.evaluate(() => window.__longTasks ?? []);
    run.longTaskCount = longTasks.length;
    run.longTaskMaxMs = longTasks.reduce((m, t) => Math.max(m, t.duration), 0);
    run.longTasksTop = [...longTasks].sort((a, b) => b.duration - a.duration).slice(0, 5);
    const heapFinal = await cdp.send("Performance.getMetrics");
    run.heapAfterStepsBytes = heapFinal.metrics.find(({ name }) => name === "JSHeapUsedSize")?.value ?? null;
  } catch (e) {
    run.errors.push(e?.message ? String(e.message) : String(e));
  } finally {
    if (page) {
      run.domNodesFinal = await page.evaluate(() => document.querySelectorAll("*").length).catch(() => null);
    }
    await context.close().catch(() => {});
  }
  return run;
}

function collectNumbers(obj, prefix, keys) {
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) return;
  for (const [k, v] of Object.entries(obj)) {
    if (k === "errors") continue;
    const dotted = prefix ? `${prefix}.${k}` : k;
    if (typeof v === "number" && Number.isFinite(v)) keys.add(dotted);
    else if (v && typeof v === "object" && !Array.isArray(v)) collectNumbers(v, dotted, keys);
  }
}

function getPath(obj, dotted) {
  let cur = obj;
  for (const part of dotted.split(".")) {
    if (cur == null || typeof cur !== "object") return null;
    cur = cur[part];
  }
  return typeof cur === "number" && Number.isFinite(cur) ? cur : null;
}

function summarize(build, runs) {
  const keys = new Set();
  for (const run of runs) collectNumbers(run, "", keys);
  const median = {};
  for (const key of [...keys].sort()) {
    const values = runs.map((run) => getPath(run, key)).filter((v) => v != null);
    if (values.length) median[key] = r1(medianOf(values));
  }
  return {
    startupJsBytes: build.startupFiles.reduce((sum, file) => sum + file.bytes, 0),
    startupJsGzipBytes: build.startupFiles.reduce((sum, file) => sum + file.gzipBytes, 0),
    startupFiles: build.startupFiles,
    median,
    runs,
  };
}

function printSummary(label, summary) {
  const m = summary.median;
  const get = (k) => (m[k] == null ? "-" : `${m[k]}ms`);
  console.log(
    `[workspace] ${label}: startup=${get("startupWallMs")} shell=${get("shellPaintMs")} sidebar=${get("sidebarPaintMs")} rows=${get("rowsSettledMs")} ` +
      `scroll(m/b/t)=${get("scrollMiddleMs")}/${get("scrollBottomMs")}/${get("scrollTopMs")} ` +
      `search=${get("searchMs")} (open ${get("paletteOpenMs")}) select=${get("selectMs")} pin=${get("pinMs")} ` +
      `focus=${get("rowFocusMs")} tab=${get("tabToPinMs")} heap=${m["heapAfterStartupBytes"] != null ? Math.round(m["heapAfterStartupBytes"] / 1048576 * 10) / 10 + "MB" : "-"}`,
  );
}

const args = parseArgs(process.argv.slice(2));

if (args.help) {
  printHelp();
} else {
  const builds = {};
  let browser = null;
  let browserMeta = { kind: "unknown", path: null };
  try {
    builds.reference = await serve(args.referenceDir);
    builds.candidate = await serve(args.candidateDir);
    const launched = await launchBrowser();
    browser = launched.browser;
    browserMeta = { kind: launched.kind, path: launched.path };

    const runs = { reference: [], candidate: [] };
    for (let index = 0; index < args.samples; index++) {
      const order = index % 2 === 0 ? ["reference", "candidate"] : ["candidate", "reference"];
      for (const key of order) {
        process.stderr.write(`[qa] sample ${index + 1}/${args.samples}: ${key}\n`);
        runs[key].push(
          await measure(browser, builds[key].origin, {
            conversations: args.conversations,
            viewport: args.viewport,
          }),
        );
      }
    }

    const reference = summarize(builds.reference, runs.reference);
    const candidate = summarize(builds.candidate, runs.candidate);
    const delta = {};
    for (const key of Object.keys(candidate.median)) {
      if (reference.median[key] != null && typeof candidate.median[key] === "number") {
        delta[key] = r1(candidate.median[key] - reference.median[key]);
      }
    }
    const allRuns = [...runs.reference, ...runs.candidate];
    const ok = allRuns.every((run) => run.errors.length === 0);
    const report = {
      timestamp: new Date().toISOString(),
      config: {
        referenceDir: path.relative(REPO_ROOT, args.referenceDir) || ".",
        candidateDir: path.relative(REPO_ROOT, args.candidateDir) || ".",
        conversations: args.conversations,
        samples: args.samples,
        viewport: args.viewport,
        browser: browserMeta,
      },
      reference,
      candidate,
      delta,
      ok,
    };
    await mkdir(path.dirname(args.out), { recursive: true });
    await writeFile(args.out, JSON.stringify(report, null, 2), "utf8");
    printSummary("reference", reference);
    printSummary("candidate", candidate);
    console.log(`[workspace] delta (candidate-reference): ${JSON.stringify(delta)}`);
    console.log(`[workspace] ok=${ok} out=${path.relative(REPO_ROOT, args.out)}`);
    if (!ok) {
      for (const [key, list] of Object.entries(runs)) {
        list.forEach((run, i) => {
          if (run.errors.length) console.error(`[workspace] ${key} sample ${i + 1} errors: ${run.errors.map((e) => e.split("\n")[0].slice(0, 400)).join(" | ")}`);
        });
      }
      process.exitCode = 1;
    }
  } finally {
    if (browser) await browser.close().catch(() => {});
    await Promise.all(
      Object.values(builds).map(({ server }) => new Promise((resolve) => server.close(resolve))),
    );
  }
}
