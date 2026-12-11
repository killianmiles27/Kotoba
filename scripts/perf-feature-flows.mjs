#!/usr/bin/env node
/**
 * perf-feature-flows.mjs — Deterministic Playwright feature-flow suite for Kotoba.
 *
 * Drives the real Vite app in headless Edge/Chrome with a mock Tauri IPC
 * layer (window.__TAURI_INTERNALS__) so every flow runs offline, with no
 * real API keys, no backend, and byte-identical fixture data on each run.
 * The mock implements the full command surface used by src/lib/ipc.ts,
 * including send_chat_message + chat://stream streaming (3 deterministic
 * text_delta chunks then done; "[mock-slow]" slows streaming for the stop
 * test; "[mock-error]" emits a stream error).
 *
 * What is verified (see report.skips for explicit exclusions):
 *   - startup UI controls (shell, titlebar, composer tools, studio strip)
 *   - sidebar + command palette (collapse/expand, keyboard toggles, filter)
 *   - conversation / send / streaming (click + Enter send, stop/cancel,
 *     rename/pin/delete-cancel, find-in-chat toggle, edit+resend, fork)
 *   - onboarding first-run smoke (auto-open, pick-step cards, close)
 *   - model picker (select, filter, effort, set-default)
 *   - project / artifact controls (create/delete, workspace panel, studio)
 *   - scheduled control (create/toggle/run/delete in Settings > Scheduled)
 *   - settings / provider / theme / plugin (MCP) / memory
 *   - file attachments (upload chip + remove)
 *
 * Metrics: wall-clock durations per check plus median + all samples for
 * repeatable interactions (sidebar, palette, picker, nav) with --samples N
 * (default 3). A JSON report is written to .qa/feature-flows-latest.json
 * (override with --out) and a human summary is printed to stdout.
 * The suite defaults to the production preview build (no HMR/watch)
 * so concurrent edits under shared activity cannot reload the page
 * mid-run; pass --dev to use the Vite dev server instead.
 * Usage:
 *   node scripts/perf-feature-flows.mjs [--port 4217] [--samples 3]
 *     [--viewport 1280x820] [--filter <substring>] [--out <path>]
 *     [--dist-dir <dir>] [--preview] [--help]
 *
 * Use --dist-dir <dir> (e.g. .qa/ralph/reference/dist, the baseline bundle)
 * to preview an existing bundle without building; otherwise --preview
 * builds the current dist/ first (add --no-build to reuse it).
 *
 * Windows-local run (existing dependencies only: playwright-core + vite):
 *   node scripts/perf-feature-flows.mjs
 *
 * Shared runner note: scripts/perf-bench.mjs and scripts/verify-hillclimb.mjs
 * are standalone CLI entrypoints with top-level execution and no exports,
 * so they cannot be imported as libraries without running a second
 * benchmark. This suite therefore duplicates only the minimal
 * start-server / launch-browser / kill-tree helpers (same shapes, same
 * Edge/Chrome discovery as verify-hillclimb.mjs) and adds the mock Tauri
 * fixture that those scripts do not have.
 */
import { createRequire } from "node:module";
import { spawn, execSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright-core");

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");
const DEFAULT_PORT = 4217;
const DEFAULT_OUT = path.join(REPO_ROOT, ".qa", "feature-flows-latest.json");
const SHOT_DIR = path.join(REPO_ROOT, ".qa", "feature-flows-shots");
const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
];
const CHROME_PATHS = [
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
];

function printHelp() {
  console.log(`perf-feature-flows — deterministic Playwright feature-flow suite (mock Tauri IPC)

Usage:
  node scripts/perf-feature-flows.mjs [--port 4217] [--samples 3]
    [--viewport 1280x820] [--filter <substring>] [--out <path>]
    [--dist-dir <dir>] [--preview] [--no-build] [--help]

Flags:
  --port <n>         Vite dev/preview port (default ${DEFAULT_PORT})
  --samples <n>      Samples for repeatable metrics, median reported (default 3, 1..5)
  --viewport <WxH>   Browser viewport (default 1280x820)
  --filter <text>    Run only checks whose id contains <text> (others reported skipped-filter; order-dependent C02-C07/SP03 need C01's conversation)
  --out <path>       JSON report path (default .qa/feature-flows-latest.json)
  --dist-dir <dir>   Preview an existing dist dir, no build (e.g. .qa/ralph/reference/dist)
  --preview          Serve the production build (default)
  --dev              Serve the Vite dev server instead (HMR on; use for interactive debugging)
  --no-build         With --preview, reuse existing dist/ without rebuilding
  --help             Print this help and exit (no browser/server launched)

The suite mocks all Tauri IPC in-page (no real API keys, no backend).
Exit code 0 when every non-skipped check passes, 1 otherwise.
`);
}

function parseArgs(argv) {
  const args = {
    port: DEFAULT_PORT,
    samples: 3,
    viewport: { width: 1280, height: 820 },
    filter: null,
    out: DEFAULT_OUT,
    preview: true,
    noBuild: false,
    distDir: null,
    help: false,
  };
  const rest = [...argv];
  while (rest.length > 0) {
    const a = rest.shift();
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--port") args.port = Number(rest.shift());
    else if (a === "--samples") args.samples = Number(rest.shift());
    else if (a === "--viewport") {
      const v = rest.shift();
      const m = /^(\d+)x(\d+)$/i.exec(v || "");
      if (!m) throw new Error(`invalid --viewport "${v}" (expected WxH)`);
      args.viewport = { width: Number(m[1]), height: Number(m[2]) };
    } else if (a === "--filter") args.filter = rest.shift() || null;
    else if (a === "--out") args.out = rest.shift();
    else if (a === "--dist-dir") args.distDir = rest.shift() || null;
    else if (a === "--preview") args.preview = true;
    else if (a === "--dev") args.preview = false;
    else if (a === "--no-build") args.noBuild = true;
    else throw new Error(`unknown flag: ${a}`);
  }
  if (!Number.isInteger(args.port) || args.port < 1) throw new Error("--port must be a positive integer");
  if (args.distDir && !args.preview) throw new Error("--dist-dir requires preview mode (omit --dev)");
  args.samples = Math.min(5, Math.max(1, Number(args.samples) || 3));
  return args;
}

function median(nums) {
  if (!nums || nums.length === 0) return null;
  const sorted = [...nums].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function r1(n) {
  return n == null ? null : Math.round(n * 10) / 10;
}

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

function killTree(pid) {
  if (!pid) return;
  try {
    if (process.platform === "win32") execSync(`taskkill /PID ${pid} /T /F`, { stdio: "ignore" });
    else process.kill(-pid, "SIGKILL");
  } catch {
    // already exited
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
  throw new Error(`Vite server did not become ready at ${url}: ${lastErr?.message ?? "timeout"}`);
}

function startVite(port, preview, noBuild, distDir) {
  let outDir = null;
  if (distDir) {
    outDir = path.isAbsolute(distDir) ? distDir : path.join(REPO_ROOT, distDir);
    if (!existsSync(path.join(outDir, "index.html"))) {
      throw new Error(`--dist-dir not found (needs an existing dist with index.html): ${outDir}`);
    }
  }
  if (preview && !noBuild && !distDir) {
    execSync("npx vite build", { cwd: REPO_ROOT, stdio: "inherit" });
  }
  const viteBin = path.join(REPO_ROOT, "node_modules", "vite", "bin", "vite.js");
  const args = [viteBin, ...(preview ? ["preview"] : []), ...(outDir ? ["--outDir", outDir] : []), "--host", "127.0.0.1", "--port", String(port), "--strictPort"];
  const proc = spawn(process.execPath, args, { cwd: REPO_ROOT, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  proc.stdout.on("data", (d) => process.stderr.write(`[vite] ${d}`));
  proc.stderr.on("data", (d) => process.stderr.write(`[vite-err] ${d}`));
  return proc;
}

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
// Mock Tauri IPC fixture (injected before the app bundle loads).
// Self-contained: no closure over Node/module scope, deterministic data only.
// ---------------------------------------------------------------------------
function kotobaMockTauriInit(opts) {
  const firstRun = !!(opts && opts.firstRun);
  const NOW = "2026-01-01T00:00:00.000Z";
  // Start high so generated ids (conv-1001, ...) can never collide with seeds.
  let seq = 1000;
  function uid(prefix) {
    seq += 1;
    return prefix + "-" + seq;
  }
  function clone(v) {
    return JSON.parse(JSON.stringify(v));
  }
  function splitInto(text, n) {
    const parts = [];
    const size = Math.ceil(text.length / n);
    for (let i = 0; i < text.length; i += size) parts.push(text.slice(i, i + size));
    return parts;
  }
  const state = {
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
    conversations: [
      { id: "conv-1", title: "Welcome fixture", project_id: null, pinned: true, model_id: null, created_at: NOW, updated_at: NOW },
    ],
    artifacts: [
      { id: "art-1", conversation_id: "conv-1", project_id: null, kind: "doc", title: "Fixture document", content_json: "{}", created_at: NOW, updated_at: NOW },
    ],
    messages: { "conv-1": [] },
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
  // First-run variant reuses the same fixture, just with no providers/models
  // (defaultModelId blank) so the app auto-opens onboarding. No other blocks
  // are duplicated for this mode.
  if (firstRun) {
    state.providers = [];
    state.models = [];
    state.settings.defaultModelId = "";
  }
  window.__KOTOBA_MOCK__ = state;

  // Tauri event/callback plumbing (mirrors @tauri-apps/api/mocks.js).
  const callbacks = new Map();
  const listeners = new Map();
  let cbSeq = 0;
  function registerCallback(callback, once) {
    cbSeq += 1;
    const id = cbSeq;
    callbacks.set(id, (data) => {
      if (once) callbacks.delete(id);
      return callback && callback(data);
    });
    return id;
  }
  function unregisterCallback(id) {
    callbacks.delete(id);
  }
  function runCallback(id, data) {
    const cb = callbacks.get(id);
    if (cb) cb(data);
    else console.warn("[mock-tauri] no callback for id " + id);
  }
  function emit(event, payload) {
    const ids = (listeners.get(event) || []).slice();
    for (const id of ids) runCallback(id, { event, id, payload });
  }
  state.emit = emit;
  state.listeners = listeners;
  state.callbacks = callbacks;

  async function invoke(cmd, args) {
    args = args || {};
    state.calls.push({ cmd, args: clone(args) });
    switch (cmd) {
      case "plugin:event|listen": {
        const arr = listeners.get(args.event) || [];
        arr.push(args.handler);
        listeners.set(args.event, arr);
        return args.handler;
      }
      case "plugin:event|unlisten": {
        const arr = listeners.get(args.event);
        if (arr) {
          const idx = arr.indexOf(args.eventId);
          if (idx !== -1) arr.splice(idx, 1);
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
        const input = args.input || {};
        const conv = { id: uid("conv"), title: input.title && input.title.trim() ? input.title.trim() : "New chat", project_id: input.project_id ?? null, pinned: false, model_id: input.model_id ?? null, created_at: NOW, updated_at: NOW };
        state.conversations.unshift(conv);
        if (!state.messages[conv.id]) state.messages[conv.id] = [];
        return clone(conv);
      }
      case "update_conversation": {
        const c = state.conversations.find((x) => x.id === args.id);
        if (!c) throw new Error("conversation not found: " + args.id);
        if (args.patch.title != null) c.title = args.patch.title;
        if (args.patch.pinned != null) c.pinned = args.patch.pinned;
        c.updated_at = NOW;
        return clone(c);
      }
      case "delete_conversation":
        state.conversations = state.conversations.filter((x) => x.id !== args.id);
        delete state.messages[args.id];
        return null;
      case "list_projects":
        return clone(state.projects);
      case "create_project": {
        const input = args.input || {};
        const p = { id: uid("proj"), name: (input.name || "").trim(), path: input.path ?? null, color: input.color ?? null, created_at: NOW, updated_at: NOW };
        state.projects.unshift(p);
        return clone(p);
      }
      case "delete_project":
        state.projects = state.projects.filter((x) => x.id !== args.id);
        return null;
      case "list_artifacts":
        return clone(state.artifacts);
      case "create_artifact": {
        const input = args.input || {};
        const a = { id: uid("art"), conversation_id: input.conversation_id ?? null, project_id: input.project_id ?? null, kind: input.kind, title: (input.title || "").trim() || "Untitled document", content_json: input.content_json ?? "{}", created_at: NOW, updated_at: NOW };
        state.artifacts.unshift(a);
        state.versions[a.id] = [{ id: uid("ver"), artifact_id: a.id, version: 1, content_json: a.content_json, created_at: NOW }];
        state.comments[a.id] = [];
        return clone(a);
      }
      case "get_artifact": {
        const a = state.artifacts.find((x) => x.id === args.id);
        if (!a) throw new Error("artifact not found: " + args.id);
        return clone(a);
      }
      case "update_artifact": {
        const a = state.artifacts.find((x) => x.id === args.id);
        if (!a) throw new Error("artifact not found: " + args.id);
        if (args.title != null && String(args.title).trim()) a.title = args.title;
        if (args.contentJson != null && String(args.contentJson).trim()) a.content_json = args.contentJson;
        a.updated_at = NOW;
        if (args.saveVersion) {
          const list = state.versions[a.id] || [];
          list.unshift({ id: uid("ver"), artifact_id: a.id, version: list.length + 1, content_json: a.content_json, created_at: NOW });
          state.versions[a.id] = list;
        }
        return clone(a);
      }
      case "duplicate_artifact": {
        const a = state.artifacts.find((x) => x.id === args.id);
        if (!a) throw new Error("artifact not found: " + args.id);
        const copy = { ...clone(a), id: uid("art"), title: a.title + " (Copy)", created_at: NOW, updated_at: NOW };
        state.artifacts.unshift(copy);
        state.versions[copy.id] = [{ id: uid("ver"), artifact_id: copy.id, version: 1, content_json: copy.content_json, created_at: NOW }];
        state.comments[copy.id] = [];
        return clone(copy);
      }
      case "delete_artifact":
        state.artifacts = state.artifacts.filter((x) => x.id !== args.id);
        delete state.versions[args.id];
        delete state.comments[args.id];
        return null;
      case "list_artifact_versions":
        return clone(state.versions[args.artifactId] || []);
      case "restore_artifact_version": {
        const a = state.artifacts.find((x) => x.id === args.artifactId);
        if (!a) throw new Error("artifact not found: " + args.artifactId);
        const v = (state.versions[args.artifactId] || []).find((x) => x.id === args.versionId);
        if (!v) throw new Error("artifact version not found: " + args.versionId);
        a.content_json = v.content_json;
        a.updated_at = NOW;
        return clone(a);
      }
      case "list_artifact_comments":
        return clone(state.comments[args.artifactId] || []);
      case "add_artifact_comment": {
        const c = { id: uid("cmt"), artifact_id: args.artifactId, anchor_text: args.anchorText, body: args.body, author: args.author && String(args.author).trim() ? args.author : "You", resolved: false, created_at: NOW };
        const list = state.comments[args.artifactId] || [];
        list.push(c);
        state.comments[args.artifactId] = list;
        return clone(c);
      }
      case "resolve_artifact_comment": {
        for (const list of Object.values(state.comments)) {
          const f = list.find((x) => x.id === args.commentId);
          if (f) {
            f.resolved = args.resolved;
            return clone(f);
          }
        }
        throw new Error("comment not found: " + args.commentId);
      }
      case "delete_artifact_comment":
        for (const key of Object.keys(state.comments)) state.comments[key] = state.comments[key].filter((x) => x.id !== args.commentId);
        return null;
      case "export_artifact":
      case "export_and_open_artifact": {
        const id = args.artifactId || args.id;
        return { path: "mock-export/" + id + "." + args.format, format: args.format, bytes_written: 0, engine: "mock-tauri" };
      }
      case "list_providers":
        return clone(state.providers);
      case "add_provider": {
        const input = args.input || {};
        const p = { id: uid("prov"), name: input.name || "Provider", kind: input.kind || "manual", base_url: input.base_url ?? null, enabled: true, created_at: NOW, updated_at: NOW };
        state.providers.push(p);
        return clone(p);
      }
      case "update_provider": {
        const input = args.input || {};
        let p = state.providers.find((x) => x.id === input.id);
        if (!p) {
          p = { id: input.id, name: input.name, kind: "manual", base_url: input.base_url ?? null, enabled: true, created_at: NOW, updated_at: NOW };
          state.providers.push(p);
        }
        p.name = input.name;
        if (input.base_url != null) p.base_url = input.base_url;
        p.updated_at = NOW;
        return clone(p);
      }
      case "delete_provider":
        state.providers = state.providers.filter((x) => x.id !== args.id);
        state.models = state.models.filter((x) => x.provider_id !== args.id);
        return null;
      case "detect_local_providers":
        return { ollama_detected: false, ollama_url: "http://127.0.0.1:11434", ollama_models: 0, strata_detected: false, strata_url: "http://127.0.0.1:8000" };
      case "validate_and_sync_models":
        return clone(state.models.filter((m) => m.provider_id === args.providerId));
      case "set_model_enabled": {
        const m = state.models.find((x) => x.id === args.modelId);
        if (!m) throw new Error("model not found: " + args.modelId);
        m.enabled = !!args.enabled;
        return clone(m);
      }
      case "bulk_set_models_enabled": {
        const list = state.models.filter((x) => x.provider_id === args.providerId);
        for (const m of list) {
          if (args.mode === "all") m.enabled = true;
          else if (args.mode === "none") m.enabled = false;
          else if (args.mode === "recommended") m.enabled = !!m.is_recommended;
        }
        return clone(list);
      }
      case "add_manual_model": {
        const m = { id: uid("model"), provider_id: args.providerId, model_id: args.modelId, display_name: args.displayName, context_window: null, capabilities: "", enabled: true, is_recommended: false };
        state.models.push(m);
        return clone(m);
      }
      case "start_chatgpt_oauth":
      case "start_mistral_vibe_login": {
        const p = { id: uid("prov"), name: args.providerName || "Provider", kind: "manual", base_url: null, enabled: true, created_at: NOW, updated_at: NOW };
        state.providers.push(p);
        return clone(p);
      }
      case "list_messages":
        return clone(state.messages[args.conversationId] || []);
      case "truncate_messages_from": {
        const list = state.messages[args.conversationId] || [];
        const idx = list.findIndex((m) => m.id === args.messageId);
        if (idx === -1) return 0;
        const removed = list.length - idx;
        state.messages[args.conversationId] = list.slice(0, idx);
        return removed;
      }
      case "fork_conversation_from": {
        const list = state.messages[args.conversationId] || [];
        const idx = list.findIndex((m) => m.id === args.upToMessageId);
        const slice = idx === -1 ? [...list] : list.slice(0, idx + 1);
        const fork = { id: uid("conv"), title: "Fork", project_id: null, pinned: false, model_id: null, created_at: NOW, updated_at: NOW };
        state.conversations.unshift(fork);
        state.messages[fork.id] = slice.map((m) => ({ ...clone(m), id: uid("msg"), conversation_id: fork.id }));
        return clone(fork);
      }
      case "send_chat_message": {
        const input = args.input || {};
        const convId = input.conversation_id;
        const text = String(input.content || "");
        const userMsg = { id: uid("msg"), conversation_id: convId, role: "user", content: text, thinking: null, tool_calls_json: null, created_at: NOW };
        const asstMsg = { id: uid("msg"), conversation_id: convId, role: "assistant", content: "", thinking: null, tool_calls_json: null, created_at: NOW };
        if (!state.messages[convId]) state.messages[convId] = [];
        state.messages[convId].push(userMsg, asstMsg);
        const isError = text.includes("[mock-error]");
        const isSlow = text.includes("[mock-slow]");
        const delay = isSlow ? 220 : state.streamDelayMs;
        const reply = isError ? "" : 'Mock reply to "' + text.slice(0, 120) + '" from ' + (input.model_id || "default-model") + ". Streaming verified.";
        const chunks = isError ? [] : splitInto(reply, 3);
        let i = 0;
        function step() {
          if (state.cancelled[convId]) {
            delete state.cancelled[convId];
            const payload = { type: "done", conversation_id: convId, message_id: asstMsg.id };
            state.streamLog.push(payload);
            emit("chat://stream", payload);
            return;
          }
          if (i < chunks.length) {
            const payload = { type: "text_delta", conversation_id: convId, message_id: asstMsg.id, delta: chunks[i] };
            state.streamLog.push(payload);
            emit("chat://stream", payload);
            i += 1;
            setTimeout(step, delay);
          } else if (isError) {
            const payload = { type: "error", conversation_id: convId, message_id: asstMsg.id, error: "Mock streaming error (deterministic)" };
            state.streamLog.push(payload);
            emit("chat://stream", payload);
          } else {
            asstMsg.content = reply;
            const payload = { type: "done", conversation_id: convId, message_id: asstMsg.id };
            state.streamLog.push(payload);
            emit("chat://stream", payload);
          }
        }
        setTimeout(step, delay);
        return { user_message: clone(userMsg), assistant_message: clone(asstMsg) };
      }
      case "cancel_chat_stream":
        state.cancelled[args.conversationId] = true;
        return null;
      case "search_workspace": {
        const q = String(args.query || "").toLowerCase();
        if (!q) return [];
        const hits = [];
        for (const conv of state.conversations) {
          if (conv.title.toLowerCase().includes(q)) {
            hits.push({ conversation_id: conv.id, conversation_title: conv.title, message_id: "", role: "", snippet: conv.title, created_at: NOW });
          }
          for (const m of state.messages[conv.id] || []) {
            if (m.content && m.content.toLowerCase().includes(q)) {
              hits.push({ conversation_id: conv.id, conversation_title: conv.title, message_id: m.id, role: m.role, snippet: m.content.slice(0, 120), created_at: NOW });
            }
          }
        }
        return hits.slice(0, 8);
      }
      case "list_memories":
        return clone(state.memories);
      case "add_memory": {
        const m = { id: uid("mem"), content: String(args.content || "").trim(), category: args.category && String(args.category).trim() ? args.category : "general", created_at: NOW, updated_at: NOW };
        if (!m.content) throw new Error("memory content must not be empty");
        state.memories.unshift(m);
        return clone(m);
      }
      case "update_memory": {
        const m = state.memories.find((x) => x.id === args.id);
        if (!m) throw new Error("memory not found: " + args.id);
        if (!String(args.content || "").trim()) throw new Error("memory content must not be empty");
        m.content = String(args.content).trim();
        m.category = args.category ? args.category : "general";
        m.updated_at = NOW;
        return clone(m);
      }
      case "delete_memory":
        state.memories = state.memories.filter((x) => x.id !== args.id);
        return null;
      case "list_mcp_servers":
        return clone(state.mcp);
      case "upsert_mcp_server": {
        const input = args.input || {};
        if (!String(input.name || "").trim()) throw new Error("mcp server name must not be empty");
        if (!String(input.command || "").trim()) throw new Error("mcp server command must not be empty");
        if (input.id) {
          const s = state.mcp.find((x) => x.id === input.id);
          if (!s) throw new Error("mcp server not found: " + input.id);
          s.name = String(input.name).trim();
          s.description = input.description ?? s.description;
          s.command = String(input.command).trim();
          s.args_json = input.args_json ?? "[]";
          s.env_json = input.env_json ?? "{}";
          if (input.enabled != null) s.enabled = !!input.enabled;
          return clone(s);
        }
        const s = { id: uid("mcp"), name: String(input.name).trim(), description: input.description ?? "", command: String(input.command).trim(), args_json: input.args_json ?? "[]", env_json: input.env_json ?? "{}", enabled: input.enabled != null ? !!input.enabled : true, created_at: NOW };
        state.mcp.push(s);
        return clone(s);
      }
      case "set_mcp_server_enabled": {
        const s = state.mcp.find((x) => x.id === args.id);
        if (!s) throw new Error("mcp server not found: " + args.id);
        s.enabled = !!args.enabled;
        return clone(s);
      }
      case "delete_mcp_server":
        state.mcp = state.mcp.filter((x) => x.id !== args.id);
        return null;
      case "probe_mcp_server": {
        let command = args.command;
        if (args.serverId) {
          const s = state.mcp.find((x) => x.id === args.serverId);
          if (!s) throw new Error("mcp server not found: " + args.serverId);
          command = s.command;
        }
        const binary = String(command || "").trim().split(/\s+/)[0] || "";
        const known = ["npx", "node", "uvx", "python", "python3", "uv", "bunx", "deno"];
        if (known.includes(binary.toLowerCase()) || binary.includes("/") || binary.includes("\\")) {
          return { available: true, message: "Mock probe: '" + binary + "' is available." };
        }
        return { available: false, message: "Mock probe: '" + binary + "' not found on PATH." };
      }
      case "list_scheduled_tasks":
        return clone(state.tasks);
      case "create_scheduled_task": {
        const input = args.input || {};
        if (!String(input.name || "").trim()) throw new Error("scheduled task name must not be empty");
        if (!String(input.prompt || "").trim()) throw new Error("scheduled task prompt must not be empty");
        if (!String(input.schedule_label || "").trim()) throw new Error("scheduled task schedule_label must not be empty");
        if (!String(input.cron_expr || "").trim()) throw new Error("scheduled task cron_expr must not be empty");
        const t = { id: uid("task"), name: String(input.name).trim(), prompt: String(input.prompt).trim(), schedule_label: String(input.schedule_label).trim(), cron_expr: String(input.cron_expr).trim(), enabled: true, last_run_at: null, created_at: NOW };
        state.tasks.push(t);
        return clone(t);
      }
      case "set_scheduled_task_enabled": {
        const t = state.tasks.find((x) => x.id === args.id);
        if (!t) throw new Error("scheduled task not found: " + args.id);
        t.enabled = !!args.enabled;
        return clone(t);
      }
      case "delete_scheduled_task":
        state.tasks = state.tasks.filter((x) => x.id !== args.id);
        return null;
      case "run_scheduled_task_now": {
        const t = state.tasks.find((x) => x.id === args.id);
        if (!t) throw new Error("scheduled task not found: " + args.id);
        t.last_run_at = NOW;
        const conv = { id: uid("conv"), title: t.name, project_id: null, pinned: false, model_id: null, created_at: NOW, updated_at: NOW };
        state.conversations.unshift(conv);
        if (!state.messages[conv.id]) state.messages[conv.id] = [];
        return clone(conv);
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
        const via = state.webSearch.provider === "auto" ? "built-in" : state.webSearch.provider;
        return { ok: true, via, count: 5, sample: "Mock search result", error: null };
      }
      case "attach_file_bytes": {
        const name = String(args.filename || "").trim();
        if (!name) throw new Error("attachment filename must not be empty");
        const mine = String(args.mimeType || "").trim();
        if (!mine) throw new Error("attachment mime_type must not be empty");
        const raw = String(args.base64Data || "");
        const clean = raw.includes(",") ? raw.slice(raw.indexOf(",") + 1) : raw;
        const padding = clean.endsWith("==") ? 2 : clean.endsWith("=") ? 1 : 0;
        const byteSize = Math.max(0, Math.floor((clean.length * 3) / 4) - padding);
        const a = { id: uid("att"), conversation_id: args.conversationId, project_id: null, filename: name, mime_type: mine, file_path: null, extracted_text: "", image_base64: mine.startsWith("image/") ? raw : null, byte_size: byteSize, created_at: NOW };
        const list = state.attachments[args.conversationId] || [];
        list.push(a);
        state.attachments[args.conversationId] = list;
        return clone(a);
      }
      case "list_attachments":
        return clone(state.attachments[args.conversationId] || []);
      case "delete_attachment":
        for (const key of Object.keys(state.attachments)) state.attachments[key] = state.attachments[key].filter((x) => x.id !== args.id);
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
        const artifactId = args.artifactId;
        const sections = [
          { id: "s1", heading: "Overview", placeholder: "Write the overview…" },
          { id: "s2", heading: "Findings", placeholder: "Write the findings…" },
        ];
        setTimeout(() => {
          emit("doc://stream", { type: "outline_ready", artifact_id: artifactId, sections: clone(sections) });
          for (const section of sections) {
            emit("doc://stream", { type: "section_start", artifact_id: artifactId, section_id: section.id, heading: section.heading });
            for (let i = 0; i < 100; i++) {
              emit("doc://stream", { type: "section_delta", artifact_id: artifactId, section_id: section.id, delta: `${section.heading}-${i} ` });
            }
          }
          emit("doc://stream", { type: "done", artifact_id: artifactId });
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
    invoke,
    transformCallback: registerCallback,
    unregisterCallback,
    runCallback,
    callbacks,
    convertFileSrc: (filePath) => filePath,
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: (event, id) => {
      const arr = listeners.get(event);
      if (arr) {
        const idx = arr.indexOf(id);
        if (idx !== -1) arr.splice(idx, 1);
      }
      unregisterCallback(id);
    },
  };
}

function kotobaTelemetryInit() {
  window.__longTasks = [];
  window.__inputPaint = null;
  if (typeof PerformanceObserver !== "undefined") {
    try {
      new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
          window.__longTasks.push({ duration: Math.round(entry.duration * 10) / 10, startTime: Math.round(entry.startTime) });
        }
      }).observe({ type: "longtask", buffered: true });
    } catch {
      // unsupported
    }
  }
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return 0;
  }
  const base = `http://127.0.0.1:${opts.port}`;
  const filterRe = opts.filter ? new RegExp(opts.filter.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i") : null;
  const checks = [];
  const skips = [
    { id: "SKIP-ONBOARD", reason: "Onboarding is covered through ONB01 (auto-open with 0 providers, pick-step cards, Close setup) and SE09 (settings -> Add provider -> onboarding focus/Escape). Choosing a template, entering a key, and syncing models need credentials/network and are never exercised." },
    { id: "SKIP-OAUTH", reason: "ChatGPT OAuth and Mistral Vibe login require a real browser sign-in and are never triggered; the mock implements the commands but no test invokes them." },
    { id: "SKIP-PROVIDER-NETWORK", reason: "Provider sync/validation is mocked to return the fixture model catalog; no real HTTP calls or API keys are used." },
    { id: "SKIP-VOICE-MIC", reason: "Voice dictation requires a real microphone; the button is checked for presence/aria only and never activated." },
    { id: "SKIP-WINDOW-CHROME", reason: "Minimize/maximize/close are Tauri window-API actions; in the browser they are checked for presence only, never clicked." },
    { id: "SKIP-STUDIO-DEEP", reason: "Only DocsStudio mount is verified (open/close). Slides/Sheet/Design/Whiteboard studios and deep TipTap/Excalidraw editing are heavy lazy chunks beyond one Doc mount; their triggers are checked as menu items." },
    { id: "SKIP-BROWSER-PANE", reason: "Live browser WebView (browser_open/navigate/eval) is mocked at IPC level; the BrowserPane native child WebView is not mounted in the test browser." },
    { id: "SKIP-MSG-EDIT", reason: "Edit+resend and fork are covered via C06/C07; regenerate is left unexercised." },
    { id: "SKIP-EXPORT-FILE", reason: "Chat/artifact exports return fixture byte counts from the mock; no file download or on-disk write is asserted. Buttons are checked for presence." },
    { id: "SKIP-SCHEDULER-TICKER", reason: "scheduler://task_due ticker events are Tauri-only; scheduled coverage uses the Run-now mock path instead." },
  ];

  let viteProc = null;
  let browser = null;
  const consoleErrors = [];
  const report = {
    timestamp: new Date().toISOString(),
    port: opts.port,
    url: base,
    viewport: opts.viewport,
    mode: opts.preview ? "preview" : "dev",
    distDir: opts.distDir || null,
    samples: opts.samples,
    browser: "unknown",
    checks: [],
    skips,
    metrics: {},
    consoleErrors: [],
    ok: false,
  };

  async function runCheck(id, name, fn) {
    if (filterRe && !filterRe.test(id) && !filterRe.test(name)) {
      report.checks.push({ id, name, status: "skip", reason: "filtered out by --filter", durationMs: null });
      return;
    }
    const started = Date.now();
    const rec = { id, name, status: "pass", durationMs: null, samplesMs: null, medianMs: null, details: null, error: null, shot: null };
    try {
      const result = await fn();
      rec.durationMs = Date.now() - started;
      if (result && Array.isArray(result.samplesMs)) {
        rec.samplesMs = result.samplesMs.map(r1);
        rec.medianMs = r1(median(result.samplesMs));
      }
      if (result && result.details != null) rec.details = result.details;
    } catch (e) {
      rec.status = "fail";
      rec.durationMs = Date.now() - started;
      rec.error = e?.message ? String(e.message) : String(e);
      try {
        if (page && !page.isClosed()) {
          await mkdir(SHOT_DIR, { recursive: true });
          const shotPath = path.join(SHOT_DIR, `${id}.png`);
          await page.screenshot({ path: shotPath, fullPage: false });
          rec.shot = path.relative(REPO_ROOT, shotPath);
        }
      } catch {
        // screenshot is best-effort
      }
    }
    report.checks.push(rec);
    const mark = rec.status === "pass" ? "PASS" : "FAIL";
    const med = rec.medianMs != null ? ` median=${rec.medianMs}ms samples=[${(rec.samplesMs || []).join(",")}]` : "";
    console.log(`[${mark}] ${id} ${name} (${rec.durationMs}ms${med})${rec.error ? ` — ${rec.error}` : ""}`);
  }

  let page = null;
  let context = null;
  try {
    viteProc = startVite(opts.port, opts.preview, opts.noBuild, opts.distDir);
    const vitePid = viteProc.pid ?? null;
    let exiting = false;
    const forceExit = (code) => {
      if (exiting) return;
      exiting = true;
      killTree(vitePid);
      process.exit(code);
    };
    process.on("SIGINT", () => forceExit(130));
    process.on("SIGTERM", () => forceExit(143));

    await waitForServer(base);
    process.stderr.write("[qa] vite ready\n");
    const launched = await launchBrowser();
    browser = launched.browser;
    report.browser = launched.kind;

    context = await browser.newContext({ viewport: opts.viewport, deviceScaleFactor: 1 });
    await context.addInitScript(kotobaMockTauriInit);
    await context.addInitScript(kotobaTelemetryInit);
    page = await context.newPage();
    page.on("pageerror", (e) => {
      const t = String(e?.message ?? e);
      if (!/favicon/i.test(t)) consoleErrors.push(`pageerror: ${t}`);
    });
    page.on("console", (m) => {
      if (m.type() === "error") {
        const t = m.text() || "";
        const loc = m.location()?.url || "";
        if (/favicon/i.test(t) || /favicon/i.test(loc)) return;
        if (/404/.test(t) && /favicon/i.test(loc)) return;
        consoleErrors.push(t);
      }
    });

    const T = { shell: page.getByTestId("kotoba-shell"), sidebar: page.getByTestId("kotoba-sidebar"), composer: page.getByTestId("composer-input"), send: page.getByTestId("composer-send"), stop: page.getByTestId("composer-stop"), palette: page.getByTestId("command-palette"), paletteInput: page.getByTestId("command-palette-input"), settingsModal: page.getByTestId("provider-settings-modal"), newChat: page.getByTestId("new-chat-btn"), pickerTrigger: page.getByTestId("model-picker-trigger") };
    async function mockCalls() {
      return page.evaluate(() => (window.__KOTOBA_MOCK__ ? window.__KOTOBA_MOCK__.calls.map((c) => c.cmd) : []));
    }
    async function mockStreamLog() {
      return page.evaluate(() => (window.__KOTOBA_MOCK__ ? window.__KOTOBA_MOCK__.streamLog : []));
    }
    async function visible(loc, label, timeout = 10000) {
      await loc.first().waitFor({ state: "visible", timeout });
    }
    async function medianOf(label, once) {
      const samplesMs = [];
      for (let i = 0; i < opts.samples; i++) {
        const t0 = Date.now();
        await once(i);
        samplesMs.push(Date.now() - t0);
      }
      return { samplesMs, medianMs: r1(median(samplesMs)), details: `${label} over ${samplesMs.length} samples` };
    }
    async function dismissOverlays() {
      for (let i = 0; i < 2; i++) {
        await page.keyboard.press("Escape").catch(() => {});
        await page.waitForTimeout(80);
      }
    }
    async function goHome() {
      await page.getByTestId("new-chat-btn").click();
      await visible(page.getByTestId("composer-input"), "composer", 10000);
      await page.waitForTimeout(150);
    }
    async function waitForText(locator, text, timeout = 10000) {
      await locator.first().waitFor({ state: "visible", timeout });
      const start = Date.now();
      while (Date.now() - start < timeout) {
        const t = await locator.textContent().catch(() => "");
        if (t && t.includes(text)) return;
        await page.waitForTimeout(120);
      }
      throw new Error(`expected text "${text}" not found`);
    }

    // When S01 is filtered out, navigate once here so standalone checks
    // still start from the home shell. S01 (when run) does its own goto
    // and measures that navigation.
    const s01WillRun = !filterRe || filterRe.test("S01") || filterRe.test("cold launch");
    if (!s01WillRun) {
      await page.goto(`${base}/`, { waitUntil: "domcontentloaded", timeout: 30000 });
      await visible(T.shell, "kotoba-shell", 20000);
      await visible(T.composer, "composer-input", 10000);
      await page.waitForTimeout(300);
    }
    // --- S01: cold launch + shell ---
    let coldLaunchMs = null;
    await runCheck("S01", "cold launch + shell controls", async () => {
      const navStart = Date.now();
      await page.goto(`${base}/`, { waitUntil: "domcontentloaded", timeout: 30000 });
      await visible(T.shell, "kotoba-shell", 20000);
      await visible(page.getByTestId("kotoba-titlebar"), "titlebar", 10000);
      await visible(T.sidebar, "sidebar", 10000);
      await visible(T.composer, "composer-input", 10000);
      coldLaunchMs = Date.now() - navStart;
      await visible(page.getByTestId("composer-card"), "composer-card", 10000);
      assert(await T.send.isDisabled(), "send should be disabled with an empty draft");
      return { details: `shell+titlebar+sidebar+composer visible; send disabled when empty` };
    });

    await runCheck("S02", "titlebar controls present", async () => {
      const bar = page.getByTestId("kotoba-titlebar");
      await visible(bar, "titlebar");
      assert(await bar.count() === 1, "titlebar count should be 1");
      assert(await page.getByRole("button", { name: "New session" }).count() >= 1, "titlebar New session missing");
      assert(await page.getByRole("button", { name: "Minimize window" }).count() === 1, "Minimize missing");
      assert(await page.getByRole("button", { name: "Close window" }).count() === 1, "Close missing");
      const maxBtn = page.getByRole("button", { name: /Maximize window|Restore window/ });
      assert(await maxBtn.count() === 1, "Maximize/Restore missing");
      return { details: "window chrome presence-only (never clicked in browser)" };
    });

    await runCheck("S03", "composer tools", async () => {
      const dr = page.getByTestId("deep-research-toggle");
      await visible(dr, "deep-research-toggle");
      assert((await dr.getAttribute("aria-pressed")) === "false", "deep research should start off");
      await dr.click();
      assert((await dr.getAttribute("aria-pressed")) === "true", "deep research should toggle on");
      await dr.click();
      assert((await dr.getAttribute("aria-pressed")) === "false", "deep research should toggle off");
      const plus = page.getByRole("button", { name: "Create artifact or open browser" });
      await plus.click();
      await visible(page.getByRole("menu", { name: "Create or attach" }), "plus menu");
      await visible(page.getByTestId("attach-file-btn"), "attach menu item");
      await visible(page.getByTestId("toggle-browser-btn"), "live browser menu item");
      await page.keyboard.press("Escape");
      assert((await plus.getAttribute("aria-expanded")) === "false", "plus menu should close on Escape");
      await visible(page.getByTestId("voice-input-btn"), "voice button");
      assert((await page.getByTestId("voice-input-btn").getAttribute("aria-pressed")) === "false", "voice should start off (mic never used)");
      return { details: "deep research toggle round-trip, plus menu, voice presence (no mic)" };
    });

    await runCheck("S04", "studio strip + ascii toggle + onboarding absent", async () => {
      const strip = page.getByRole("toolbar", { name: "Open a studio" });
      await visible(strip, "studio strip");
      for (const label of ["Chat", "Doc", "Slides", "Sheet", "Design", "Whiteboard", "Browser"]) {
        assert(await strip.getByRole("button", { name: label }).count() >= 1, `studio strip missing ${label}`);
      }
      assert(await page.getByTestId("onboarding-modal").count() === 0, "onboarding should not be open with seeded providers");
      const ascii = page.getByTestId("ascii-mode-toggle");
      await visible(ascii, "ascii toggle");
      const label0 = await ascii.getAttribute("aria-label");
      await ascii.click();
      await page.waitForTimeout(150);
      const label1 = await ascii.getAttribute("aria-label");
      assert(label1 !== label0, "ascii toggle should cycle the mode label");
      await ascii.click();
      await ascii.click();
      await page.waitForTimeout(150);
      return { details: `studio strip x7; ascii cycled "${label0}" back to start` };
    });

    await runCheck("S05", "composer menus fit and respond to keys at minimum window size", async () => {
      const original = page.viewportSize();
      try {
        await page.setViewportSize({ width: 600, height: 540 });
        for (const [triggerName, menuName, itemRole] of [
          ["Create artifact or open browser", "Create or attach", "menuitem"],
          ["Assign project", "Assign project", "menuitemradio"],
        ]) {
          const trigger = page.getByRole("button", { name: triggerName, exact: true });
          const menu = page.getByRole("menu", { name: menuName, exact: true });
          await trigger.press("ArrowDown");
          await menu.waitFor({ state: "visible" });
          const first = menu.getByRole(itemRole).first();
          const last = menu.getByRole(itemRole).last();
          assert(await first.evaluate((element) => element === document.activeElement), `${menuName}: ArrowDown should focus the first item`);
          await page.keyboard.press("End");
          assert(await last.evaluate((element) => element === document.activeElement), `${menuName}: End should focus the last item`);
          const box = await menu.boundingBox();
          assert(box && box.x >= 0 && box.y >= 0 && box.x + box.width <= 601 && box.y + box.height <= 541,
            `${menuName} must fit within 600x540, actual: ${JSON.stringify(box)}`);
          await page.keyboard.press("Escape");
          await menu.waitFor({ state: "hidden" });
          assert(await trigger.evaluate((element) => element === document.activeElement), `${menuName}: Escape should restore trigger focus`);
        }
      } finally {
        await page.setViewportSize(original);
      }
      return { details: "Create and Project stay in bounds and support ArrowDown, End and Escape" };
    });

    await runCheck("SP01", "sidebar collapse/expand", async () => {
      await visible(page.getByRole("button", { name: "Collapse sidebar" }), "collapse btn");
      const r = await medianOf("sidebar cycle", async () => {
        await page.getByRole("button", { name: "Collapse sidebar" }).click();
        await page.waitForTimeout(120);
        assert((await page.getByTestId("kotoba-sidebar").count()) === 0, "sidebar should unmount on collapse");
        await page.getByRole("button", { name: "Expand sidebar" }).click();
        await visible(T.sidebar, "sidebar after expand", 10000);
      });
      return r;
    });

    await runCheck("SP02", "keyboard toggles + palette filter", async () => {
      await page.keyboard.press("Control+b");
      await page.waitForTimeout(150);
      assert((await page.getByTestId("kotoba-sidebar").count()) === 0, "Ctrl+B should collapse the sidebar");
      await page.keyboard.press("Control+b");
      await visible(T.sidebar, "sidebar after Ctrl+B");
      const r = await medianOf("palette open", async () => {
        await page.keyboard.press("Control+k");
        await visible(T.palette, "command palette", 10000);
        await T.paletteInput.fill("Welcome");
        await page.waitForTimeout(250);
        const pal = page.getByTestId("command-palette");
        assert((await pal.textContent())?.includes("Welcome fixture"), "palette should list the fixture session");
        await page.keyboard.press("Escape");
        await page.waitForTimeout(100);
        assert((await page.getByTestId("command-palette").count()) === 0, "palette should close on Escape");
      });
      await page.keyboard.press("Control+n");
      await page.waitForTimeout(200);
      await visible(T.composer, "composer after Ctrl+N");
      return r;
    });

    // --- Project assign must run before any send (menu only renders with no active conversation) ---
    await runCheck("P04", "composer project assign", async () => {
      await goHome();
      const assign = page.getByRole("button", { name: "Assign project" }).first();
      await visible(assign, "assign project btn");
      await assign.click();
      await visible(page.getByRole("menu", { name: "Assign project" }), "project menu");
      const opt = page.getByRole("menuitemradio", { name: "Fixture Project" }).first();
      await visible(opt, "Fixture Project option");
      await opt.click();
      await page.waitForTimeout(150);
      assert(await page.getByRole("button", { name: "Project: Fixture Project" }).count() === 1, "assign button should show the selected project");
      await page.getByRole("button", { name: "Project: Fixture Project" }).first().click();
      await visible(page.getByRole("menu", { name: "Assign project" }), "project menu (clear)", 5000);
      await page.getByRole("menuitemradio", { name: "No project" }).first().click();
      await page.waitForTimeout(150);
      assert(await page.getByRole("button", { name: "Assign project" }).count() >= 1, "No project should clear the assignment");
      await page.getByRole("button", { name: "Assign project" }).first().click();
      await page.getByRole("menuitemradio", { name: "Fixture Project" }).first().click();
      await page.waitForTimeout(150);
      assert(await page.getByRole("button", { name: "Project: Fixture Project" }).count() === 1, "assign button should show the selected project again");
      // Leave Fixture Project assigned: the next send creates its conversation inside this project.
      return { details: "assign Fixture Project -> No project -> Fixture Project (kept for the first send)" };
    });

    await runCheck("C01", "send message (click) + mock streaming", async () => {
      await T.composer.fill("Fixture hello from suite");
      assert(await T.send.isEnabled(), "send should enable with a draft");
      await page.evaluate(() => { window.__KOTOBA_MOCK__.calls.length = 0; window.__KOTOBA_MOCK__.streamLog.length = 0; });
      await T.send.click();
      await visible(page.getByTestId("chat-thread"), "chat thread", 10000);
      const thread = page.getByTestId("chat-thread");
      await thread.waitFor({ state: "visible", timeout: 10000 });
      await page.waitForTimeout(200);
      const text = await thread.textContent();
      assert(text.includes("Fixture hello from suite"), "thread should contain the user message");
      assert(text.includes("Mock reply to"), "thread should contain the streamed mock reply");
      await page.waitForTimeout(300);
      assert((await page.getByTestId("composer-stop").count()) === 0, "stop should hide once streaming completes");
      assert(await T.send.isDisabled(), "send should be disabled with an empty draft after completion");
      const cmds = await mockCalls();
      assert(cmds.includes("send_chat_message"), "mock log should contain send_chat_message");
      assert(cmds.includes("create_conversation"), "mock log should contain create_conversation");
      const log = await mockStreamLog();
      const deltas = log.filter((e) => e.type === "text_delta");
      assert(deltas.length === 3, `expected 3 text_delta events, got ${deltas.length}`);
      assert(log.length > 0 && log[log.length - 1].type === "done", "stream should end with done");
      const reply = 'Mock reply to "Fixture hello from suite" from mock-gpt-5';
      assert(text.includes(reply), "assistant reply should name the selected model");
      return { details: `3 deltas + done; reply names mock-gpt-5` };
    });

    await runCheck("C02", "Enter send + persistence across switch", async () => {
      await T.composer.click();
      await T.composer.fill("Second fixture message via Enter");
      await page.keyboard.press("Enter");
      await waitForText(page.getByTestId("chat-thread"), "Second fixture message", 10000);
      const threadText = await page.getByTestId("chat-thread").textContent();
      assert(threadText.includes("Fixture hello from suite"), "first message should persist");
      await page.getByTestId("new-chat-btn").click();
      await visible(T.composer, "composer after new chat");
      const back = page.getByRole("button", { name: /Fixture hello from suite/ }).first();
      await visible(back, "new conversation in sidebar", 10000);
      await back.click();
      await waitForText(page.getByTestId("chat-thread"), "Second fixture message", 10000);
      const again = await page.getByTestId("chat-thread").textContent();
      assert(again.includes("Fixture hello from suite"), "both messages should survive a switch");
      return { details: "Enter-to-send; switch away/back preserves thread" };
    });

    await runCheck("C03", "stop/cancel streaming", async () => {
      await T.composer.fill("[mock-slow] stop probe message");
      await T.send.click();
      await visible(page.getByTestId("composer-stop"), "stop button", 10000);
      const thread = page.getByTestId("chat-thread");
      await waitForText(thread, "stop probe", 10000);
      await page.getByTestId("composer-stop").click();
      await page.waitForTimeout(500);
      assert((await page.getByTestId("composer-stop").count()) === 0, "stop should hide after cancel");
      assert(await T.send.isDisabled(), "send should be disabled with an empty draft after cancel");
      const cmds = await mockCalls();
      assert(cmds.includes("cancel_chat_stream"), "mock log should contain cancel_chat_stream");
      return { details: "slow stream observed stop button, cancel logged, stop hidden" };
    });

    await runCheck("C04", "rename + pin + delete-cancel", async () => {
      const seeded = page.getByRole("button", { name: "Welcome fixture" }).first();
      await visible(seeded, "seeded conversation", 10000);
      await seeded.hover();
      // Pin toggle round-trip on the seeded row.
      await page.getByRole("button", { name: "Unpin Welcome fixture" }).click();
      await page.waitForTimeout(200);
      await page.getByRole("button", { name: "Welcome fixture" }).first().hover();
      await page.getByRole("button", { name: "Pin Welcome fixture" }).click();
      await page.waitForTimeout(200);
      // Rename round-trip.
      await page.getByRole("button", { name: "Welcome fixture" }).first().hover();
      await page.getByRole("button", { name: "Rename Welcome fixture" }).click();
      const input = page.getByTestId("conversation-rename-input").first();
      await visible(input, "rename input", 5000);
      await input.fill("Welcome fixture renamed");
      await page.getByRole("button", { name: "Save rename" }).click();
      await page.waitForTimeout(200);
      assert(await page.getByRole("button", { name: "Welcome fixture renamed" }).count() >= 1, "renamed title should appear");
      const renamed = page.getByRole("button", { name: "Welcome fixture renamed" }).first();
      await renamed.hover();
      await page.getByRole("button", { name: "Rename Welcome fixture renamed" }).click();
      const input2 = page.getByTestId("conversation-rename-input").first();
      await visible(input2, "rename input (revert)", 5000);
      await input2.fill("Welcome fixture");
      await page.keyboard.press("Enter");
      await page.waitForTimeout(200);
      assert(await page.getByRole("button", { name: "Welcome fixture" }).count() >= 1, "title should revert");
      // Delete-cancel on the freshly created conversation (non-destructive).
      const temp = page.getByRole("button", { name: /Fixture hello from suite/ }).first();
      await temp.hover();
      await page.getByRole("button", { name: /Delete Fixture hello from suite/ }).first().click();
      const confirm = page.getByTestId("conversation-delete-confirm-btn").first();
      await visible(confirm, "delete confirm", 5000);
      await page.getByRole("button", { name: "Cancel delete" }).click();
      await page.waitForTimeout(150);
      assert(await page.getByRole("button", { name: /Fixture hello from suite/ }).count() >= 1, "conversation should survive delete-cancel");
      return { details: "pin x2, rename round-trip, delete->cancel" };
    });

    await runCheck("C05", "find in chat + export presence", async () => {
      const find = page.getByTestId("chat-find-toggle");
      await visible(find, "find toggle", 10000);
      await find.click();
      const input = page.getByTestId("chat-find-input");
      await visible(input, "find input", 5000);
      await input.fill("Fixture hello");
      await page.waitForTimeout(200);
      assert(await page.getByTestId("chat-find-count").count() >= 1, "find count should render");
      await page.getByTestId("chat-find-close").click();
      await page.waitForTimeout(100);
      assert(await page.getByTestId("export-chat-btn").count() === 1, "export chat button should exist");
      return { details: "find open/query/close; export presence only" };
    });

    async function longestMsgs() {
      return page.evaluate(() => {
        const m = window.__KOTOBA_MOCK__;
        let best = { conv: null, msgs: [] };
        for (const [k, v] of Object.entries(m.messages)) if (v.length > best.msgs.length) best = { conv: k, msgs: v };
        return best;
      });
    }

    await runCheck("C06", "edit + resend first message", async () => {
      const best = await longestMsgs();
      const user = (best.msgs || []).find((x) => x.role === "user");
      assert(user?.id, "no user message found to edit");
      const box = page.locator(`[data-testid="chat-thread"] [data-message-id="${user.id}"]`);
      await visible(box, "user message bubble", 10000);
      await box.hover();
      await page.getByTestId(`edit-${user.id}`).click();
      const input = page.getByTestId(`edit-input-${user.id}`);
      await visible(input, "edit input", 5000);
      await input.fill("Edited fixture message");
      await page.getByTestId(`edit-save-${user.id}`).click();
      await waitForText(page.getByTestId("chat-thread"), "Edited fixture message", 10000);
      const cmds = await mockCalls();
      assert(cmds.includes("truncate_messages_from"), "mock should log truncate_messages_from");
      return { details: `edited user msg (${(best.msgs || []).length} msgs -> resent); mock truncated + resent` };
    });

    await runCheck("C07", "fork conversation smoke", async () => {
      const best = await longestMsgs();
      const asst = [...(best.msgs || [])].reverse().find((x) => x.role === "assistant");
      assert(asst?.id, "no assistant message found to fork from");
      const countForks = (cmds) => cmds.filter((c) => c === "fork_conversation_from").length;
      const before = countForks(await mockCalls());
      const box = page.locator(`[data-testid="chat-thread"] [data-message-id="${asst.id}"]`);
      await visible(box, "assistant message bubble", 10000);
      await box.hover();
      await page.getByTestId(`fork-${asst.id}`).click();
      const start = Date.now();
      while (Date.now() - start < 10000 && countForks(await mockCalls()) <= before) await page.waitForTimeout(150);
      assert(countForks(await mockCalls()) > before, "mock should log fork_conversation_from");
      await visible(page.getByRole("button", { name: "Fork", exact: true }).first(), "Fork conversation in sidebar", 10000);
      return { details: "fork logged; new Fork conversation active in sidebar" };
    });

    await runCheck("M01", "model picker select + filter", async () => {
      await goHome();
      const trig = page.getByTestId("model-picker-trigger");
      await visible(trig, "picker trigger");
      assert((await trig.textContent())?.includes("Mock GPT-5"), "trigger should start on the default model");
      const r = await medianOf("picker open", async () => {
        await trig.click();
        await visible(page.getByTestId("model-picker-popover"), "picker popover", 10000);
        await page.keyboard.press("Escape");
        await page.waitForTimeout(100);
      });
      await trig.click();
      await visible(page.getByTestId("model-picker-popover"), "picker popover (filter)");
      const filter = page.getByRole("combobox", { name: "Filter enabled models" });
      await filter.fill("Claude");
      await page.waitForTimeout(200);
      assert(await page.getByRole("option", { name: /Mock Claude Sonnet/ }).count() === 1, "filter should narrow to Claude");
      await filter.fill("");
      await page.waitForTimeout(200);
      await page.getByRole("option", { name: /Mock GPT Mini/ }).click();
      await page.waitForTimeout(200);
      assert((await trig.textContent())?.includes("Mock GPT Mini"), "trigger should update to the selected model");
      const withMedian = { ...r, details: "filter Claude -> 1 option; selected Mock GPT Mini" };
      return withMedian;
    });

    await runCheck("M02", "picker effort + set default", async () => {
      const trig = page.getByTestId("model-picker-trigger");
      await trig.click();
      await visible(page.getByTestId("model-picker-popover"), "picker popover");
      const pop = page.getByTestId("model-picker-popover");
      const low = pop.getByRole("button", { name: "Low", exact: true });
      await low.click();
      assert((await low.getAttribute("aria-pressed")) === "true", "Low effort should be pressed");
      await pop.getByRole("button", { name: "Auto", exact: true }).click();
      assert((await pop.getByRole("button", { name: "Auto", exact: true }).getAttribute("aria-pressed")) === "true", "Auto effort should be pressed");
      await pop.getByTestId("set-default-model-2").click();
      await page.waitForTimeout(200);
      assert((await pop.getByTestId("set-default-model-2").getAttribute("aria-pressed")) === "true", "model-2 should become default");
      await pop.getByTestId("set-default-model-1").click();
      await page.waitForTimeout(200);
      assert((await pop.getByTestId("set-default-model-1").getAttribute("aria-pressed")) === "true", "model-1 should be restored as default");
      await page.keyboard.press("Escape");
      return { details: "effort Auto->Low->Auto; default model-2 then restored model-1" };
    });

    await runCheck("P01", "projects view + workspace panel", async () => {
      await page.getByRole("button", { name: "Projects" }).first().click();
      await visible(page.getByTestId("project-card").first(), "project card", 10000);
      assert((await page.getByTestId("project-card").first().textContent())?.includes("Fixture Project"), "seeded project should render");
      await page.getByTestId("project-card").first().click();
      await visible(page.getByTestId("project-workspace-panel"), "project workspace panel", 10000);
      await visible(page.getByTestId("project-folder-input"), "folder input");
      await visible(page.getByTestId("project-instructions-input"), "instructions input");
      await visible(page.getByTestId("knowledge-upload-btn"), "knowledge upload");
      return { details: "seeded card, expand -> workspace panel + folder/instructions/knowledge" };
    });

    await runCheck("P02", "create + delete temp project", async () => {
      const nameInput = page.getByRole("textbox", { name: "New project name" });
      await visible(nameInput, "new project input");
      await nameInput.fill("Fixture Temp");
      await page.waitForTimeout(100);
      const createBtn = page.getByRole("button", { name: "Create" }).first();
      assert(await createBtn.isEnabled(), "Create should enable with a name");
      await createBtn.click();
      await waitForText(page.getByTestId("project-card").first(), "Fixture Temp", 10000);
      assert(await page.getByTestId("project-card").filter({ hasText: "Fixture Temp" }).count() === 1, "temp project card should appear");
      const card = page.getByTestId("project-card").filter({ hasText: "Fixture Temp" }).first();
      await card.getByRole("button", { name: "Delete project Fixture Temp" }).click();
      await page.waitForTimeout(300);
      assert((await page.getByTestId("project-card").filter({ hasText: "Fixture Temp" }).count()) === 0, "temp project should be deleted");
      return { details: "Fixture Temp created then deleted; seeded project untouched" };
    });

    await runCheck("SP03", "palette select session from Projects returns to chat", async () => {
      // Order-dependent: needs C01's non-empty conversation ("Fixture hello ...").
      await page.getByRole("button", { name: "Projects" }).first().click();
      await visible(page.getByTestId("project-card").first(), "project card", 10000);
      await page.getByRole("button", { name: "Projects" }).first().focus();
      await page.keyboard.press("Control+k");
      await visible(T.palette, "command palette", 10000);
      await page.waitForTimeout(250);
      const optionCount = await page.getByTestId("command-palette").locator('[role="option"]').count();
      assert(optionCount > 1, `palette should list many options with empty query, got ${optionCount}`);
      const activedesc = () => page.getByTestId("command-palette-input").getAttribute("aria-activedescendant");
      const firstId = await activedesc();
      assert(firstId && firstId.startsWith("apsis-palette-item-"), "first item should be active on open");
      await page.keyboard.press("ArrowDown");
      await page.waitForTimeout(150);
      assert((await activedesc()) !== firstId, "ArrowDown should move the active item");
      await page.keyboard.press("ArrowUp");
      await page.waitForTimeout(150);
      assert((await activedesc()) === firstId, "ArrowUp should return to the first item");
      await page.keyboard.press("ArrowUp");
      await page.waitForTimeout(150);
      const wrapped = await activedesc();
      assert(wrapped !== firstId, "ArrowUp from the first item should wrap to the last");
      await page.keyboard.press("Home");
      await page.waitForTimeout(150);
      assert((await activedesc()) === firstId, "Home should select the first item");
      await page.keyboard.press("End");
      await page.waitForTimeout(150);
      assert((await activedesc()) === wrapped, "End should select the last item");
      await T.paletteInput.fill("hello");
      await page.waitForFunction(() => Array.from(document.querySelectorAll('[data-testid="command-palette"] [role="option"]')).some((el) => (el.textContent || "").includes("Fixture hello")), null, { timeout: 10000 });
      // Search hits can add extra session rows (e.g. a C07 fork copy), so
      // navigate by keyboard until the hello session is active.
      const activeOptionText = () => page.evaluate(() => {
        const input = document.querySelector('[data-testid="command-palette-input"]');
        const id = input?.getAttribute("aria-activedescendant");
        const el = id ? document.getElementById(id) : null;
        return el ? (el.textContent || "") : "";
      });
      let found = false;
      for (let i = 0; i < 4 && !found; i++) {
        if ((await activeOptionText()).includes("Fixture hello")) found = true;
        else { await page.keyboard.press("ArrowDown"); await page.waitForTimeout(120); }
      }
      assert(found, "keyboard navigation should reach the Fixture hello session");
      await page.keyboard.press("Enter");
      await page.waitForTimeout(300);
      assert((await page.getByTestId("command-palette").count()) === 0, "palette should close after Enter-select");
      assert((await page.getByTestId("project-card").count()) === 0, "Projects view should be replaced by chat");
      // C06 truncated the thread at the first message, so the surviving
      // content is "Edited fixture message" (sidebar title keeps "Fixture hello").
      await waitForText(page.getByTestId("chat-thread"), "Edited fixture message", 10000);
      const sessionBtn = page.getByRole("button", { name: /Fixture hello/ }).first();
      assert((await sessionBtn.getAttribute("aria-current")) !== null, "selected session should be current in sidebar");
      assert((await page.getByRole("button", { name: "Projects" }).first().getAttribute("aria-current")) === null, "Projects nav should no longer be current");
      const invoker = await page.evaluate(() => {
        const a = document.activeElement;
        return !!a && a.tagName === "BUTTON" && (a.textContent || "").trim() === "Projects";
      });
      assert(invoker, "focus should restore to Projects trigger after palette select");
      return { details: "arrows/Home/End grammar + Enter-select hello session from Projects -> chat thread" };
    });

    await runCheck("P03", "artifact create + docs studio open/close", async () => {
      await page.getByRole("button", { name: "Artifacts" }).first().click();
      await page.waitForTimeout(300);
      assert((await page.textContent("body"))?.includes("Fixture document"), "seeded artifact should list");
      const newArt = page.getByRole("button", { name: "New artifact" }).first();
      await visible(newArt, "new artifact btn");
      await newArt.click();
      await visible(page.getByRole("menu", { name: "Create new artifact" }), "create menu");
      await page.getByRole("menuitem", { name: "Doc", exact: true }).click();
      await visible(page.getByTestId("docs-studio"), "docs studio", 20000);
      const editor = page.getByTestId("docs-sheet").locator('[contenteditable="true"]');
      await editor.click();
      await editor.pressSequentially("This is a revision fixture.");
      await editor.press("Home");
      await editor.press("Shift+End");
      await page.waitForFunction(() => window.getSelection()?.toString().includes("revision fixture"));
      await page.getByTestId("docs-ask-assistant").click();
      await page.getByTestId("docs-ask-input").fill("Draft from the local fixture");
      await page.getByTestId("docs-ask-submit").click();
      const expected = ["Overview", "Findings"].map((heading) =>
        Array.from({ length: 100 }, (_, i) => `${heading}-${i} `).join(""),
      ).join("\n\n").trim();
      await page.waitForFunction((text) => document.querySelector('[data-testid="docs-diff-proposed"]')?.textContent === text, expected);
      await page.getByTestId("ai-doc-streaming").waitFor({ state: "hidden" });
      await page.getByRole("button", { name: "Close studio pane" }).first().click();
      await page.waitForTimeout(300);
      await goHome();
      return { details: "Created a Doc, verified all 200 streamed deltas in section order, then closed it" };
    });

    await runCheck("A01", "attach file chip + remove", async () => {
      await goHome();
      const fileInput = page.getByTestId("attach-file-input");
      await fileInput.setInputFiles({ name: "fixture-note.txt", mimeType: "text/plain", buffer: Buffer.from("hello fixture", "utf8") });
      await visible(page.getByTestId("attachment-chip"), "attachment chip", 10000);
      assert((await page.getByTestId("attachment-chip").first().textContent())?.includes("fixture-note.txt"), "chip should name the file");
      await page.getByRole("button", { name: "Remove fixture-note.txt" }).click();
      await page.waitForTimeout(200);
      assert((await page.getByTestId("attachment-chip").count()) === 0, "chip should clear after remove");
      const cmds = await mockCalls();
      assert(cmds.includes("attach_file_bytes"), "mock log should contain attach_file_bytes");
      return { details: "txt upload -> chip -> remove; mock attach logged" };
    });

    // --- Settings helpers ---
    async function openSettings() {
      await page.getByRole("button", { name: "Open settings" }).first().click();
      await visible(T.settingsModal, "settings modal", 10000);
      await page.waitForTimeout(200);
    }
    async function closeSettings() {
      await page.getByRole("button", { name: "Close provider settings" }).click();
      await page.waitForTimeout(200);
    }
    async function gotoTab(testId, panelTestId) {
      await page.getByTestId(testId).click();
      await visible(page.getByTestId(panelTestId), panelTestId, 10000);
    }

    await runCheck("SE01", "settings providers", async () => {
      await openSettings();
      await visible(page.getByTestId("settings-panel-providers"), "providers panel");
      const modal = page.getByTestId("provider-settings-modal");
      assert(await modal.getByRole("option", { name: /Mock OpenAI/ }).count() === 1, "Mock OpenAI option missing");
      await modal.getByRole("option", { name: /Mock Anthropic/ }).click();
      await page.waitForTimeout(200);
      const sync = modal.getByRole("button", { name: "Sync models" });
      await visible(sync, "sync button");
      await sync.click();
      await visible(modal.getByRole("status").filter({ hasText: /synced/ }), "synced status", 10000);
      const filter = modal.getByRole("textbox", { name: "Filter models" });
      await filter.fill("Claude");
      await page.waitForTimeout(200);
      assert((await modal.textContent())?.includes("Mock Claude Sonnet"), "filter should show Claude");
      await filter.fill("");
      const addInput = page.getByTestId("add-model-id-input");
      await addInput.fill("mock-gpt-manual");
      await page.getByTestId("add-model-btn").click();
      await page.waitForTimeout(300);
      assert((await modal.textContent())?.includes("mock-gpt-manual"), "manual model should appear");
      // Toggle the manual model off then on (row button aria-pressed).
      const rowBtn = modal.getByRole("button").filter({ hasText: "mock-gpt-manual" }).first();
      await rowBtn.click();
      await page.waitForTimeout(200);
      assert((await rowBtn.getAttribute("aria-pressed")) === "false", "manual model should toggle off");
      await rowBtn.click();
      await page.waitForTimeout(200);
      assert((await rowBtn.getAttribute("aria-pressed")) === "true", "manual model should toggle on");
      // Edit provider name round-trip (leave API key blank: nothing real is sent).
      await modal.getByRole("button", { name: "Edit provider Mock Anthropic" }).click();
      await visible(page.getByTestId("provider-edit-panel"), "edit panel", 5000);
      const nameInput = page.getByTestId("provider-edit-name");
      await nameInput.fill("Mock Anthropic Edited");
      await page.getByTestId("provider-edit-save").click();
      await page.waitForTimeout(300);
      assert((await modal.textContent())?.includes("Mock Anthropic Edited"), "edited name should show");
      await modal.getByRole("button", { name: "Edit provider Mock Anthropic Edited" }).click();
      await page.getByTestId("provider-edit-name").fill("Mock Anthropic");
      await page.getByTestId("provider-edit-save").click();
      await page.waitForTimeout(300);
      // Remove -> cancel (non-destructive).
      await modal.getByRole("button", { name: "Remove provider Mock Anthropic" }).click();
      await visible(page.getByTestId("provider-remove-confirm"), "remove confirm");
      await page.getByTestId("provider-remove-cancel").click();
      await page.waitForTimeout(150);
      assert((await modal.textContent())?.includes("Mock Anthropic"), "provider should survive remove-cancel");
      await closeSettings();
      return { details: "switch + sync + filter + add/toggle manual model + edit round-trip + remove-cancel" };
    });

    await runCheck("SE02", "settings web search", async () => {
      await openSettings();
      await gotoTab("settings-tab-search", "settings-panel-search");
      const sel = page.getByTestId("web-search-providers");
      await visible(sel, "web-search providers");
      assert(await page.getByTestId("web-search-test-btn").isEnabled(), "test button should be enabled");
      await page.getByTestId("web-search-test-btn").click();
      await visible(page.getByTestId("web-search-test-result"), "search test result", 10000);
      assert((await page.getByTestId("web-search-test-result").textContent())?.includes("Mock search result"), "mock result should render");
      await closeSettings();
      return { details: "provider select present; test search renders mock result" };
    });

    await runCheck("SE03", "settings themes + mode", async () => {
      await openSettings();
      await gotoTab("settings-tab-themes", "settings-panel-themes");
      await visible(page.getByTestId("theme-apply-muse"), "muse apply", 10000);
      await page.getByTestId("theme-apply-muse").click();
      await page.waitForFunction(() => document.documentElement.dataset.theme === "muse", null, { timeout: 10000 });
      await page.waitForTimeout(250);
      await page.getByTestId("theme-apply-mistral").click();
      await page.waitForFunction(() => document.documentElement.dataset.theme === "mistral", null, { timeout: 10000 });
      await page.waitForTimeout(250);
      const modal = page.getByTestId("provider-settings-modal");
      const light = modal.getByRole("button", { name: "Light", exact: true }).first();
      await light.click();
      await page.waitForFunction(() => document.documentElement.dataset.colorMode === "light", null, { timeout: 10000 });
      const dark = modal.getByRole("button", { name: "Dark", exact: true }).first();
      await dark.click();
      await page.waitForFunction(() => document.documentElement.dataset.colorMode === "dark", null, { timeout: 10000 });
      await page.getByTestId("theme-apply-apsis").click();
      await page.waitForFunction(() => document.documentElement.dataset.theme === "apsis", null, { timeout: 10000 });
      await page.waitForTimeout(250);
      await closeSettings();
      return { details: "muse -> mistral -> Light -> Dark -> aps restored; dataset attrs verified" };
    });

    await runCheck("TH01", "replacing and removing an active custom theme", async () => {
      await page.route("https://fonts.googleapis.com/css2?**", (route) =>
        route.fulfill({ contentType: "text/css", body: "" }));
      const id = "theme-hook-fixture";
      const fontUrl = (family) => `https://fonts.googleapis.com/css2?family=${family}`;
      const install = async (background, family, mode) => {
        await page.getByTestId("themes-subview-import").click();
        await page.locator("#theme-import-json").fill(JSON.stringify({
          schemaVersion: 1,
          id,
          name: "Theme hook fixture",
          identity: { homeGreeting: "Fixture theme" },
          tokens: { [mode]: { bg: background } },
          fonts: { googleFontsUrl: fontUrl(family) },
        }));
        await page.getByRole("button", { name: "Validate & Install" }).click();
        await page.getByTestId(`theme-card-${id}`).waitFor();
        await page.waitForFunction(({ id, background, mode }) => {
          const root = document.documentElement;
          return root.dataset.theme === id && root.dataset.colorMode === mode
            && getComputedStyle(root).getPropertyValue("--bg").trim() === background;
        }, { id, background, mode });
      };
      await openSettings();
      await gotoTab("settings-tab-themes", "settings-panel-themes");
      await install("#dcebf0", "Fixture+One", "light");
      assert(await page.locator(`link[href="${fontUrl("Fixture+One")}"]`).count() === 1, "initial font sheet missing");
      await install("#203040", "Fixture+Two", "dark");
      assert(await page.locator(`link[href="${fontUrl("Fixture+Two")}"]`).count() === 1, "updated font sheet missing");
      assert(await page.locator(`link[href="${fontUrl("Fixture+One")}"]`).count() === 0, "previous font sheet should be removed");
      await page.getByRole("button", { name: "Remove Theme hook fixture" }).click();
      await page.waitForFunction(() => document.documentElement.dataset.theme === "apsis");
      assert(await page.locator(`link[href="${fontUrl("Fixture+Two")}"]`).count() === 0, "removed theme font sheet should be gone");
      await closeSettings();
      return { details: "Import, replace under the same ID, switch tokens and fonts, then restore Apsis on removal" };
    });

    await runCheck("SE04", "settings memory lifecycle", async () => {
      await openSettings();
      await gotoTab("settings-tab-memory", "settings-panel-memory");
      await visible(page.getByTestId("memory-item").first(), "memory item", 10000);
      await page.getByTestId("memory-content").fill("Fixture memory: prefers bullet summaries");
      await page.getByTestId("memory-category").fill("preferences");
      await page.getByTestId("memory-add-btn").click();
      await page.waitForTimeout(300);
      assert((await page.textContent("body"))?.includes("Fixture memory:"), "new memory should list");
      const item = page.getByTestId("memory-item").filter({ hasText: "Fixture memory:" }).first();
      await item.getByTestId("memory-edit-btn").click();
      const edit = page.getByTestId("memory-edit-content");
      await visible(edit, "memory edit", 5000);
      await edit.fill("Fixture memory: prefers bullet summaries (edited)");
      await page.getByTestId("memory-save-btn").click();
      await page.waitForTimeout(300);
      assert((await page.textContent("body"))?.includes("bullet summaries (edited)"), "edited memory should show");
      const edited = page.getByTestId("memory-item").filter({ hasText: "bullet summaries (edited)" }).first();
      await edited.getByTestId("memory-delete-btn").click();
      await edited.getByTestId("memory-delete-btn-confirm").click();
      await page.waitForTimeout(300);
      assert(!((await page.textContent("body"))?.includes("Fixture memory:")), "deleted memory should be gone");
      await closeSettings();
      return { details: "add -> edit -> delete temp memory; seeded memories intact" };
    });

    await runCheck("SE05", "settings MCP (plugin)", async () => {
      await openSettings();
      await gotoTab("settings-tab-mcp", "settings-panel-mcp");
      await visible(page.getByTestId("mcp-item").first(), "mcp item", 10000);
      await page.getByTestId("mcp-name").fill("Fixture MCP");
      await page.getByTestId("mcp-command").fill("npx");
      await page.getByTestId("mcp-args").fill("-y @fixture/server");
      await page.getByTestId("mcp-add-btn").click();
      await page.waitForTimeout(300);
      assert((await page.textContent("body"))?.includes("Fixture MCP"), "new server should list");
      const item = page.getByTestId("mcp-item").filter({ hasText: "Fixture MCP" }).first();
      await item.getByTestId("mcp-probe-btn").click();
      await visible(page.getByTestId("mcp-health-status").first(), "health status", 10000);
      const toggle = item.getByTestId("mcp-toggle-btn");
      assert((await toggle.getAttribute("aria-checked")) === "true", "new server should start enabled");
      await toggle.click();
      await page.waitForTimeout(200);
      assert((await toggle.getAttribute("aria-checked")) === "false", "server should toggle off");
      await toggle.click();
      await page.waitForTimeout(200);
      assert((await toggle.getAttribute("aria-checked")) === "true", "server should toggle on");
      await item.getByTestId("mcp-delete-btn").click();
      await item.getByTestId("mcp-delete-btn-confirm").click();
      await page.waitForTimeout(300);
      assert(!((await page.textContent("body"))?.includes("Fixture MCP")), "deleted server should be gone");
      await closeSettings();
      return { details: "add -> probe health -> toggle off/on -> delete; seeded servers intact" };
    });

    await runCheck("SE06", "settings scheduled lifecycle", async () => {
      await openSettings();
      await gotoTab("settings-tab-scheduled", "settings-panel-scheduled");
      await visible(page.getByTestId("scheduled-task-item").first(), "scheduled item", 10000);
      assert((await page.textContent("body"))?.includes("Morning AI Research Briefing"), "seeded task should list");
      await page.getByTestId("task-name").fill("Fixture Daily");
      await page.getByTestId("task-prompt").fill("Summarize fixture news in bullets.");
      await page.getByTestId("task-cron").fill("0 9 * * 1-5");
      await page.getByTestId("task-label").fill("Daily at 9:00 AM");
      const createBtn = page.getByTestId("task-create-btn");
      assert(await createBtn.isEnabled(), "create task should enable when name/prompt/cron are filled");
      await createBtn.click();
      await page.waitForTimeout(300);
      assert((await page.getByTestId("scheduled-task-item").filter({ hasText: "Fixture Daily" }).count()) === 1, "new task should list");
      const item = page.getByTestId("scheduled-task-item").filter({ hasText: "Fixture Daily" }).first();
      const toggle = item.getByTestId("scheduled-task-toggle-btn");
      assert((await toggle.getAttribute("aria-checked")) === "true", "new task should start enabled");
      await toggle.click();
      await page.waitForTimeout(200);
      assert((await toggle.getAttribute("aria-checked")) === "false", "task should toggle off");
      await toggle.click();
      await page.waitForTimeout(200);
      assert((await toggle.getAttribute("aria-checked")) === "true", "task should toggle on");
      const cmdsBefore = await mockCalls();
      await item.getByTestId("scheduled-task-run-btn").click();
      await page.waitForTimeout(300);
      const cmds = await mockCalls();
      assert(cmds.includes("create_scheduled_task"), "mock should log create_scheduled_task");
      assert(cmds.includes("set_scheduled_task_enabled"), "mock should log set_scheduled_task_enabled");
      assert(cmds.slice(cmdsBefore.length).includes("run_scheduled_task_now"), "mock should log run_scheduled_task_now");
      await item.getByTestId("scheduled-task-delete-btn").click();
      await item.getByTestId("scheduled-task-delete-btn-confirm").click();
      await page.waitForTimeout(300);
      assert((await page.getByTestId("scheduled-task-item").filter({ hasText: "Fixture Daily" }).count()) === 0, "deleted task should be gone");
      await closeSettings();
      return { details: "create -> toggle off/on -> run now -> delete; seeded task intact" };
    });

    await runCheck("SE07", "settings autonomy", async () => {
      await openSettings();
      await gotoTab("settings-tab-autonomy", "settings-panel-autonomy");
      await visible(page.getByTestId("autonomy-options"), "autonomy options", 10000);
      const strict = page.getByTestId("autonomy-option-confirm_all");
      await strict.click();
      await page.waitForTimeout(250);
      assert((await strict.getAttribute("aria-checked")) === "true", "Strict should be checked");
      assert((await page.getByTestId("autonomy-option-autonomous").getAttribute("aria-checked")) === "false", "Autonomous should be unchecked");
      await page.getByTestId("autonomy-option-autonomous").click();
      await page.waitForTimeout(250);
      assert((await page.getByTestId("autonomy-option-autonomous").getAttribute("aria-checked")) === "true", "Autonomous should be restored");
      await closeSettings();
      return { details: "Strict -> Autonomous round-trip (persisted via mock set_setting)" };
    });

    await runCheck("SE08", "settings tabs arrow/Home/End keyboard", async () => {
      await openSettings();
      await page.getByTestId("settings-tab-providers").click();
      await page.waitForTimeout(150);
      const prov = page.getByTestId("settings-tab-providers");
      assert((await prov.getAttribute("aria-selected")) === "true", "providers should be selected after open");
      await prov.focus();
      // Roving tabindex: selected tab is tabbable (0), the rest are not (-1).
      const roving = () => page.evaluate(() => Array.from(document.querySelectorAll('[data-testid="settings-tabs"] [role="tab"]')).map((el) => ({ id: el.getAttribute("data-testid"), sel: el.getAttribute("aria-selected") === "true", ti: el.tabIndex })));
      const tabState = (id) => page.evaluate((tid) => {
        const el = document.querySelector(`[data-testid="${tid}"]`);
        return { focus: document.activeElement === el, selected: el?.getAttribute("aria-selected") === "true" };
      }, id);
      await page.keyboard.press("ArrowRight");
      await page.waitForTimeout(150);
      const moved = await tabState("settings-tab-search");
      assert(moved.focus || moved.selected, "ArrowRight should move focus or selection to Web Search");
      await page.keyboard.press("Enter");
      await visible(page.getByTestId("settings-panel-search"), "search panel after ArrowRight+Enter", 10000);
      const rows = await roving();
      const searchRow = rows.find((r) => r.id === "settings-tab-search");
      assert(searchRow?.sel === true && searchRow?.ti === 0, "Web Search should be selected with roving tabindex 0");
      assert(rows.filter((r) => r.id !== "settings-tab-search").every((r) => r.ti === -1), "inactive tabs should keep tabindex -1");
      await page.getByTestId("settings-tab-search").focus();
      await page.keyboard.press("End");
      await page.waitForTimeout(150);
      const endState = await tabState("settings-tab-autonomy");
      assert(endState.focus || endState.selected, "End should move focus or selection to Autonomy (last tab)");
      await page.keyboard.press("Enter");
      await visible(page.getByTestId("settings-panel-autonomy"), "autonomy panel after End+Enter", 10000);
      await page.getByTestId("settings-tab-autonomy").focus();
      await page.keyboard.press("ArrowRight");
      await page.waitForTimeout(150);
      const wrappedState = await tabState("settings-tab-providers");
      assert(wrappedState.focus || wrappedState.selected, "ArrowRight from Autonomy should wrap to Providers (first tab)");
      await page.keyboard.press("Enter");
      await visible(page.getByTestId("settings-panel-providers"), "providers panel after wrap+Enter", 10000);
      await page.getByTestId("settings-tab-providers").focus();
      await page.keyboard.press("ArrowLeft");
      await page.waitForTimeout(150);
      const leftState = await tabState("settings-tab-autonomy");
      assert(leftState.focus || leftState.selected, "ArrowLeft from Providers should wrap to Autonomy (last tab)");
      await page.keyboard.press("Enter");
      await visible(page.getByTestId("settings-panel-autonomy"), "autonomy panel after ArrowLeft+Enter", 10000);
      await page.getByTestId("settings-tab-autonomy").focus();
      await page.keyboard.press("Home");
      await page.waitForTimeout(150);
      const homeState = await tabState("settings-tab-providers");
      assert(homeState.focus || homeState.selected, "Home should move focus or selection to Providers (first tab)");
      await closeSettings();
      return { details: "ArrowRight/Left wrap + Home/End + roving tabindex + Enter activation" };
    });

    await runCheck("SE09", "modal focus stack + restore (settings/onboarding/approval)", async () => {
      const inside = (testId) => page.evaluate((id) => { const m = document.querySelector(`[data-testid="${id}"]`); return !!m && !!document.activeElement && m.contains(document.activeElement); }, testId);
      // Leg 1: open moves focus inside settings; Escape restores the trigger.
      const trigger = page.getByRole("button", { name: "Open settings" }).first();
      await trigger.focus();
      await trigger.click();
      await visible(T.settingsModal, "settings modal", 10000);
      await page.waitForTimeout(200);
      assert(await inside("provider-settings-modal"), "focus should be inside settings modal after open");
      await page.keyboard.press("Escape");
      await page.waitForTimeout(250);
      assert((await T.settingsModal.count()) === 0, "settings should close on Escape");
      const restored = await page.evaluate(() => { const a = document.activeElement; return !!a && a.tagName === "BUTTON" && a.getAttribute("aria-label") === "Open settings"; });
      assert(restored, "focus should restore to Open settings trigger");
      // Leg 2: settings -> Add provider -> onboarding; focus inside; Escape closes onboarding only.
      await openSettings();
      await page.getByRole("button", { name: "Add provider" }).first().click();
      await visible(page.getByTestId("onboarding-modal"), "onboarding modal", 10000);
      await page.waitForTimeout(200);
      assert((await T.settingsModal.count()) === 0, "settings should be replaced by onboarding");
      assert(await inside("onboarding-modal"), "focus should be inside onboarding after Add provider");
      await page.keyboard.press("Escape");
      await page.waitForTimeout(250);
      assert((await page.getByTestId("onboarding-modal").count()) === 0, "onboarding should close on Escape");
      const shellFocus = await page.evaluate(() => { const a = document.activeElement; return !!a && a.tagName !== "BODY"; });
      assert(shellFocus, "focus should return to the shell after onboarding Escape (not body)");
      // Ordinary shell shortcuts should not open a dialog over Settings.
      await openSettings();
      await page.keyboard.press("Control+k");
      assert((await T.palette.count()) === 0, "Ctrl+K should stay scoped to the shell outside dialogs");
      // An incoming approval may still appear above Settings.
      await page.evaluate(() => window.__KOTOBA_MOCK__.emit("agent://approval_needed", {
        request_id: "fixture-stacked-approval", tool_name: "web_search",
        summary: "Fixture approval above Settings.", args_preview: "{}",
      }));
      const approval = page.getByTestId("autonomy-approval-modal");
      await visible(approval, "approval over settings");
      await page.keyboard.press("Escape");
      await approval.waitFor({ state: "hidden" });
      assert(await T.settingsModal.isVisible(), "one Escape should close only the approval dialog");
      assert(await inside("provider-settings-modal"), "focus should return to Settings");
      await page.keyboard.press("Escape");
      await T.settingsModal.waitFor({ state: "hidden" });
      return { details: "Settings Escape restore, Add provider onboarding focus, and approval Escape restores Settings" };
    });

    await runCheck("AP01", "approval opt-in + focus/keyboard (mock event)", async () => {
      await openSettings();
      await gotoTab("settings-tab-autonomy", "settings-panel-autonomy");
      await page.getByTestId("autonomy-option-confirm_all").click();
      await page.waitForTimeout(250);
      assert((await page.getByTestId("autonomy-option-confirm_all").getAttribute("aria-checked")) === "true", "Strict (confirm_all) opt-in should be checked");
      const mode = await page.evaluate(() => window.__KOTOBA_MOCK__.settings.autonomyMode);
      assert(mode === "confirm_all", "opt-in should persist autonomyMode=confirm_all");
      const emitApproval = (requestId) => page.evaluate((id) => { window.__KOTOBA_MOCK__.emit("agent://approval_needed", { request_id: id, tool_name: "web_search", summary: "Fixture tool call for approval.", args_preview: "{}" }); }, requestId);
      const approvalCalls = () => page.evaluate(() => window.__KOTOBA_MOCK__.calls.filter((c) => c.cmd === "respond_tool_approval").map((c) => ({ requestId: c.args.requestId, approved: c.args.approved })));
      // Deny via keyboard: focus Deny, Enter must deny (not approve).
      await emitApproval("fixture-req-deny");
      await visible(page.getByTestId("autonomy-approval-modal"), "approval modal 1", 10000);
      const inside = await page.evaluate(() => { const m = document.querySelector('[data-testid="autonomy-approval-modal"]'); return !!m && !!document.activeElement && m.contains(document.activeElement); });
      assert(inside, "focus should be inside approval modal on open");
      for (let i = 0; i < 5; i++) {
        await page.keyboard.press("Tab");
        const trapped = await page.evaluate(() => { const m = document.querySelector('[data-testid="autonomy-approval-modal"]'); return !!m && !!document.activeElement && m.contains(document.activeElement); });
        assert(trapped, "Tab should stay inside approval modal");
      }
      await page.getByTestId("approval-deny").focus();
      await page.keyboard.press("Enter");
      await page.waitForTimeout(250);
      assert((await page.getByTestId("autonomy-approval-modal").count()) === 0, "approval should close after Deny");
      assert((await approvalCalls()).some((a) => a.requestId === "fixture-req-deny" && a.approved === false), "Enter on Deny should deny with correct request_id");
      // Approve via keyboard: focus Approve, Enter must approve.
      await emitApproval("fixture-req-approve");
      await visible(page.getByTestId("autonomy-approval-modal"), "approval modal 2", 10000);
      await page.getByTestId("approval-approve").focus();
      await page.keyboard.press("Enter");
      await page.waitForTimeout(250);
      assert((await page.getByTestId("autonomy-approval-modal").count()) === 0, "approval should close after Approve");
      assert((await approvalCalls()).some((a) => a.requestId === "fixture-req-approve" && a.approved === true), "Enter on Approve should approve with correct request_id");
      // Restore Autonomous before the standalone Escape leg, so settings
      // state never depends on which stacked Escape closes first.
      await page.getByTestId("autonomy-option-autonomous").click();
      await page.waitForTimeout(250);
      assert((await page.getByTestId("autonomy-option-autonomous").getAttribute("aria-checked")) === "true", "Autonomous should be restored");
      await closeSettings();
      // Escape denies (standalone, no stacked modal).
      await emitApproval("fixture-req-esc");
      await visible(page.getByTestId("autonomy-approval-modal"), "approval modal 3", 10000);
      await page.keyboard.press("Escape");
      await page.waitForTimeout(250);
      assert((await page.getByTestId("autonomy-approval-modal").count()) === 0, "approval should close after Escape");
      assert((await approvalCalls()).some((a) => a.requestId === "fixture-req-esc" && a.approved === false), "Escape should deny with correct request_id");
      return { details: "Strict opt-in persisted + modal focus/trap + Enter Deny/Approve + Esc deny (Rust gate not exercised in browser mock)" };
    });

    await runCheck("ONB01", "onboarding first-run smoke", async () => {
      const ctx2 = await browser.newContext({ viewport: opts.viewport, deviceScaleFactor: 1 });
      try {
        await ctx2.addInitScript(kotobaMockTauriInit, { firstRun: true });
        await ctx2.addInitScript(kotobaTelemetryInit);
        const p2 = await ctx2.newPage();
        await p2.goto(`${base}/`, { waitUntil: "domcontentloaded", timeout: 30000 });
        const modal = p2.getByTestId("onboarding-modal");
        await modal.waitFor({ state: "visible", timeout: 20000 });
        assert((await p2.locator('[data-testid^="provider-card-"]').count()) >= 3, "provider cards should render");
        assert((await p2.getByTestId("provider-card-openrouter").count()) === 1, "openrouter card missing");
        assert((await modal.textContent())?.includes("Fastest ways to start"), "pick-step heading missing");
        await p2.getByRole("button", { name: "Close setup" }).click();
        await p2.waitForTimeout(200);
        assert((await p2.getByTestId("onboarding-modal").count()) === 0, "onboarding should close");
        await p2.getByTestId("composer-input").waitFor({ state: "visible", timeout: 10000 });
        return { details: "auto-opens with 0 providers; pick cards rendered; Close setup returns to shell (no keys used)" };
      } finally {
        await ctx2.close().catch(() => {});
      }
    });

    report.metrics.coldLaunchMs = coldLaunchMs;
    report.metrics.domNodes = await page.evaluate(() => document.querySelectorAll("*").length).catch(() => null);
    report.metrics.mockCallCount = (await mockCalls()).length;
    report.metrics.mockCommands = [...new Set(await mockCalls())];
    report.metrics.streamEventCount = (await mockStreamLog()).length;
    report.metrics.longTasks = await page.evaluate(() => window.__longTasks || []).catch(() => []);
    report.metrics.jsHeapMB = await page.evaluate(() => (performance.memory ? Math.round((performance.memory.usedJSHeapSize / (1024 * 1024)) * 10) / 10 : null)).catch(() => null);
    report.telemetryBarCount = await page.getByTestId("apsis-telemetry-bar").count().catch(() => null);
    report.coverage = {
      covered: [
        "startup shell/titlebar/composer/studio-strip",
        "sidebar collapse/expand + Ctrl+B/Ctrl+N + Ctrl+K palette filter + SP03 palette arrows/Home/End/Enter select from Projects -> chat",
        "settings tabs arrow/Home/End keyboard + roving tabindex (SE08)",
        "modal focus stack and restore across Settings, onboarding and approval (SE09)",
        "approval opt-in (confirm_all persisted) + modal focus/trap + Enter/Esc (AP01; Rust gate excluded in browser)",
        "conversation send (click + Enter), streaming deltas, stop/cancel, persistence",
        "conversation pin/rename/delete-cancel, find-in-chat toggle",
        "conversation edit+resend / fork smoke",
        "onboarding first-run (pick-step cards + close)",
        "model picker select/filter/effort/set-default",
        "composer project assign",
        "projects view/workspace panel/create/delete",
        "artifacts view/create Doc/docs-studio mount-close",
        "scheduled create/toggle/run/delete (settings)",
        "settings providers/search/themes/mode/memory/MCP/autonomy",
        "file attach chip/remove",
      ],
      skipped: skips.map((s) => s.id),
    };
  } catch (e) {
    report.fatal = e?.message ? String(e.message) : String(e);
  } finally {
    report.consoleErrors = [...new Set(consoleErrors)];
    const passed = report.checks.filter((c) => c.status === "pass").length;
    const failed = report.checks.filter((c) => c.status === "fail").length;
    const skipped = report.checks.filter((c) => c.status === "skip").length;
    report.counts = { total: report.checks.length, passed, failed, skipped };
    report.ok = failed === 0 && !report.fatal && report.consoleErrors.length === 0;
    try {
      if (!report.fatal && report.checks.length > 0) {
        const outAbs = path.isAbsolute(opts.out) ? opts.out : path.join(REPO_ROOT, opts.out);
        await mkdir(path.dirname(outAbs), { recursive: true });
        await writeFile(outAbs, JSON.stringify(report, null, 2), "utf8");
        console.log(`\nFeature-flow suite: ${passed} passed, ${failed} failed, ${skipped} skipped-filter, ${skips.length} explicit skips.`);
        console.log(`Report: ${outAbs}`);
        if (report.consoleErrors.length > 0) console.log(`Console errors (${report.consoleErrors.length}):\n${report.consoleErrors.join("\n")}`);
      }
    } catch {
      // best-effort report write
    }
    if (browser) await browser.close().catch(() => {});
    if (viteProc?.pid) killTree(viteProc.pid);
    if (!report.ok && report.fatal) console.error(`FATAL: ${report.fatal}`);
    process.exit(report.ok ? 0 : 1);
  }
}

await main();
