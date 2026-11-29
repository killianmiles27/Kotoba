#!/usr/bin/env node
/**
 * perf-chat-stream.mjs — deterministic Playwright A/B for chat streaming.
 *
 * Serves two already-built `dist` directories over loopback HTTP (no Vite, no
 * rebuild, so concurrent edits under `src/` cannot perturb a run), loads each
 * in headless Edge/Chrome with a mock Tauri IPC layer (`__TAURI_INTERNALS__`)
 * and drives the real chat UI offline: no API keys, no backend, no live
 * network. Defaults: reference = .qa/ralph/reference/dist (pre-optimisation
 * baseline), candidate = dist (current build).
 *
 * Workload (identical fixtures and identical byte counts in both builds):
 *   1. chat-open        select a 100-message mixed transcript (user/assistant
 *                       markdown: headings, lists, tables, fenced code, inline
 *                       code, inline math, thinking blocks, tool-call blocks)
 *                       and sample frames until all rows are painted.
 *   2. pinned-stream    send a prompt; the mock streams a deterministic
 *                       4k-token document (one `chat://stream` text_delta per
 *                       token, paced per animation frame) while the thread is
 *                       pinned to the bottom (autoscroll path).
 *   3. offscreen-stream same deterministic stream, but the thread is scrolled
 *                       to the very top so autoscroll is unpinned and the
 *                       "Jump to latest" affordance appears (offscreen path).
 *   4. find             Ctrl+F-equivalent find-in-chat over the finished
 *                       104-message transcript: type a unique marker from the
 *                       streamed text, step to the match, let smooth scroll
 *                       settle.
 *
 * Per window it records in-page `requestAnimationFrame` gaps (p50/p95/p99/
 * max/jank share), Long Tasks (>50 ms) and, where supported, Long Animation
 * Frames; plus CDP script/layout/recalc-style deltas and wall time.
 *
 * Mock fidelity: implements the real Tauri plumbing the app uses
 * (`plugin:event|listen` / `transformCallback` / `runCallback`,
 * `plugin:window|is_maximized`, `get_app_bootstrap`, `list_messages`,
 * `list_attachments`, `send_chat_message`, `chat://stream`, ...), so the app
 * runs its production Tauri code path (`isTauri()` is true).
 *
 * Usage:
 *   node scripts/perf-chat-stream.mjs [referenceDir] [candidateDir]
 *     [--samples N] [--messages N] [--tokens N] [--tokens-per-frame N]
 *     [--viewport WxH] [--out path] [--builds both|reference|candidate]
 *     [--reduced-motion] [--help]
 *
 *   node scripts/perf-chat-stream.mjs --builds reference --samples 1
 *     Debug the workload against the baseline build only.
 *
 * Exit code 0 when every run verifies, the builds produce byte-identical
 * streamed transcripts, and (when comparing) both sides have samples.
 */
import { createServer } from "node:http";
import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright-core");

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");
const DEFAULT_REFERENCE = path.join(REPO_ROOT, ".qa", "ralph", "reference", "dist");
const DEFAULT_CANDIDATE = path.join(REPO_ROOT, "dist");
const DEFAULT_OUT = path.join(REPO_ROOT, ".qa", "perf-chat-stream-latest.json");
const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
];
const CHROME_PATHS = [
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
];
const SCENARIOS = ["chat-open", "pinned-stream", "offscreen-stream", "find"];
const LONG_TITLE = "Perf stream fixture";
const STREAM_MARKERS = ["zephyrquartz", "cobaltquartz"];
const FIND_MARKER = STREAM_MARKERS[0];

function printHelp() {
  console.log(`perf-chat-stream — deterministic Playwright chat-stream A/B (mock Tauri IPC)

Usage:
  node scripts/perf-chat-stream.mjs [referenceDir] [candidateDir]
    [--samples N] [--messages N] [--tokens N] [--tokens-per-frame N]
    [--viewport WxH] [--out path] [--builds both|reference|candidate]
    [--reduced-motion] [--help]

Positional:
  referenceDir          Build served as the reference (default .qa/ralph/reference/dist)
  candidateDir          Build served as the candidate (default dist)

Flags:
  --samples <n>         Fresh browser contexts per build, alternating build order (default 3, 1..5)
  --messages <n>        Seeded transcript length, rounded up to an even count (default 100)
  --tokens <n>          text_delta events in each deterministic stream (default 4000)
  --tokens-per-frame <n> Tokens emitted per animation frame (default 14, ~4.8s per stream at 60fps)
  --viewport <WxH>      Browser viewport (default 1280x820)
  --out <path>          JSON report path (default .qa/perf-chat-stream-latest.json)
  --builds <which>      both (default), reference or candidate only (debug runs)
  --reduced-motion      Emulate prefers-reduced-motion (freezes the ambient canvas; lower-noise variant)
  --help                Print this help and exit (no browser/server launched)

Serves prebuilt dist dirs as static files; all Tauri IPC, bootstrap data and
chat://stream events are mocked in-page. Exit code 0 when every run verifies.
`);
}

function parseArgs(argv) {
  const args = {
    referenceDir: DEFAULT_REFERENCE,
    candidateDir: DEFAULT_CANDIDATE,
    samples: 3,
    messages: 100,
    tokens: 4000,
    tokensPerFrame: 14,
    viewport: { width: 1280, height: 820 },
    out: DEFAULT_OUT,
    builds: "both",
    reducedMotion: false,
    help: false,
  };
  const positionals = [];
  const rest = [...argv];
  while (rest.length > 0) {
    const a = rest.shift();
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--samples") args.samples = Number(rest.shift());
    else if (a === "--messages") args.messages = Number(rest.shift());
    else if (a === "--tokens") args.tokens = Number(rest.shift());
    else if (a === "--tokens-per-frame") args.tokensPerFrame = Number(rest.shift());
    else if (a === "--viewport") {
      const v = rest.shift();
      const m = /^(\d+)x(\d+)$/i.exec(v || "");
      if (!m) throw new Error(`invalid --viewport "${v}" (expected WxH)`);
      args.viewport = { width: Number(m[1]), height: Number(m[2]) };
    } else if (a === "--out") args.out = rest.shift();
    else if (a === "--builds") args.builds = rest.shift();
    else if (a === "--reduced-motion") args.reducedMotion = true;
    else if (a.startsWith("--")) throw new Error(`unknown flag: ${a}`);
    else positionals.push(a);
  }
  if (positionals.length > 2) throw new Error(`too many positional args: ${positionals.join(" ")}`);
  if (positionals[0]) args.referenceDir = path.resolve(positionals[0]);
  if (positionals[1]) args.candidateDir = path.resolve(positionals[1]);
  if (!Number.isInteger(args.samples) || args.samples < 1 || args.samples > 5) {
    throw new Error("--samples must be an integer in 1..5");
  }
  if (!Number.isInteger(args.messages) || args.messages < 10 || args.messages > 1000) {
    throw new Error("--messages must be an integer in 10..1000");
  }
  args.messages += args.messages % 2; // user/assistant pairs
  if (!Number.isInteger(args.tokens) || args.tokens < 200) {
    throw new Error("--tokens must be an integer >= 200");
  }
  if (!Number.isInteger(args.tokensPerFrame) || args.tokensPerFrame < 1 || args.tokensPerFrame > 400) {
    throw new Error("--tokens-per-frame must be an integer in 1..400");
  }
  if (!["both", "reference", "candidate"].includes(args.builds)) {
    throw new Error("--builds must be both, reference or candidate");
  }
  return args;
}

function r1(n) {
  return n == null || !Number.isFinite(n) ? null : Math.round(n * 10) / 10;
}

function ms(v) {
  return v == null || !Number.isFinite(v) ? null : Math.round(v * 10000) / 10; // seconds -> ms, 1 decimal
}

function medianOf(values) {
  if (!values || values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

/** Linear-interpolated percentile (R-7) over an ascending array. */
function percentile(sorted, p) {
  if (!sorted || sorted.length === 0) return null;
  if (sorted.length === 1) return sorted[0];
  const rank = (sorted.length - 1) * p;
  const lo = Math.floor(rank);
  const hi = Math.ceil(rank);
  if (lo === hi) return sorted[lo];
  return sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo);
}

function gapStats(gaps) {
  const clean = (gaps || []).filter((g) => Number.isFinite(g) && g >= 0);
  if (clean.length === 0) {
    return { frames: 0, p50: null, p90: null, p95: null, p99: null, max: null, mean: null, jankPct: null, over50: 0 };
  }
  const sorted = [...clean].sort((a, b) => a - b);
  const janky = clean.filter((g) => g > 32).length;
  return {
    frames: clean.length,
    p50: percentile(sorted, 0.5),
    p90: percentile(sorted, 0.9),
    p95: percentile(sorted, 0.95),
    p99: percentile(sorted, 0.99),
    max: sorted[sorted.length - 1],
    mean: clean.reduce((sum, g) => sum + g, 0) / clean.length,
    jankPct: (janky / clean.length) * 100,
    over50: clean.filter((g) => g >= 50).length,
  };
}

function longTaskStats(list) {
  const tasks = (list || []).filter((t) => Number.isFinite(t.duration));
  return {
    count: tasks.length,
    maxMs: tasks.reduce((m, t) => Math.max(m, t.duration), 0),
    totalMs: tasks.reduce((sum, t) => sum + t.duration, 0),
  };
}

function assert(cond, message) {
  if (!cond) throw new Error(message);
}

const contentTypes = new Map([
  [".html", "text/html; charset=utf-8"],
  [".js", "text/javascript; charset=utf-8"],
  [".mjs", "text/javascript; charset=utf-8"],
  [".css", "text/css; charset=utf-8"],
  [".svg", "image/svg+xml"],
  [".woff2", "font/woff2"],
  [".woff", "font/woff"],
  [".ttf", "font/ttf"],
]);

/** Static file server for one built dist dir (perf-startup / perf-workspace shape). */
async function serve(directory) {
  const root = path.resolve(directory);
  let html;
  try {
    html = await readFile(path.join(root, "index.html"), "utf8");
  } catch {
    throw new Error(`missing ${path.join(root, "index.html")} — pass a built dist directory`);
  }
  const scripts = [...html.matchAll(/(?:src|href)="\/?(assets\/[^"?]+\.js)"/g)].map(([, file]) => file);
  const entryFiles = await Promise.all(
    [...new Set(scripts)].map(async (name) => {
      try {
        const source = await readFile(path.join(root, name));
        return { name, bytes: source.length };
      } catch {
        return { name, bytes: 0 };
      }
    }),
  );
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
  return { server, origin: `http://127.0.0.1:${server.address().port}`, entryFiles };
}

/** Portable local browser discovery (perf-feature-flows pattern). */
async function launchBrowser() {
  const candidates = [
    ...EDGE_PATHS.map((p) => ({ kind: "msedge", path: p })),
    ...CHROME_PATHS.map((p) => ({ kind: "chrome", path: p })),
  ].filter((c) => existsSync(c.path));
  const args = ["--no-first-run", "--no-default-browser-check", "--disable-dev-shm-usage"];
  for (const candidate of candidates) {
    try {
      process.stderr.write(`[chat-stream] launching ${candidate.kind} from ${candidate.path}\n`);
      const browser = await chromium.launch({ executablePath: candidate.path, headless: true, args });
      return { browser, kind: candidate.kind, path: candidate.path };
    } catch (e) {
      process.stderr.write(`[chat-stream] failed to launch ${candidate.path}: ${e.message}\n`);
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
  process.stderr.write("[chat-stream] no Edge/Chrome found, falling back to bundled chromium\n");
  const browser = await chromium.launch({ headless: true, args });
  return { browser, kind: "chromium", path: null };
}

// ---------------------------------------------------------------------------
// Mock Tauri IPC fixture (injected before the app bundle loads).
// Self-contained: no closure over Node/module scope, deterministic data only.
// Seeded titles/lengths must stay in sync with the Node-side expectations
// (LONG_TITLE, STREAM_MARKERS, args.messages, args.tokens).
// ---------------------------------------------------------------------------
function kotobaChatMockInit(cfg) {
  "use strict";
  const NOW = "2026-01-01T00:00:00.000Z";
  const BASE_TS = Date.parse("2026-11-27T00:00:00.000Z");
  const MESSAGE_COUNT = cfg.messages;
  const CONVERSATION_COUNT = cfg.conversations;
  const TOTAL_TOKENS = cfg.tokens;
  const TOKENS_PER_FRAME = cfg.tokensPerFrame;
  const LONG_ID = "conv-stream-fixture";
  const LONG_TITLE = "Perf stream fixture";
  const MARKERS = ["zephyrquartz", "cobaltquartz"];

  /** mulberry32 — fixed seed, identical output on every run and every build. */
  function makeRng(seed) {
    let a = seed >>> 0;
    return function next() {
      a = (a + 0x6d2b79f5) >>> 0;
      let t = a;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  const WORDS = [
    "latency", "render", "stream", "frame", "budget", "cache", "layout", "paint",
    "queue", "commit", "window", "buffer", "chunk", "thread", "measure", "profile",
    "sample", "trace", "delta", "flush", "batch", "inspect", "cold", "warm",
    "steady", "cohort", "timeline", "budgeted", "ordered", "coalesced", "deferred",
    "incremental", "deterministic", "observed", "bounded", "capped", "stable",
    "nested", "virtualised", "memoised", "portable", "explicit", "compact",
    "reliable", "measured", "median", "percentile", "outlier", "regression",
    "baseline", "candidate", "reference", "interval", "quantile", "variance",
    "throughput", "overhead", "scheduler", "compositor", "raster", "glyph",
    "cursor", "selection", "scroll", "anchor", "offscreen", "pinned", "toolbar",
    "sidebar", "composer", "transcript", "markdown", "heading", "bullet",
    "table", "inline", "fenced", "payload", "socket", "listener", "callback",
    "promise", "microtask", "macrotask", "budgeting", "mutation", "observer",
    "animation", "velocity", "thermal", "headroom", "tolerance", "satellite",
    "orbit", "section", "paragraph", "sentence", "token", "streamed", "answer",
    "instrument", "telemetry", "harness", "fixture", "seed", "replay", "audit",
  ];

  function word(rng) {
    return WORDS[Math.floor(rng() * WORDS.length) % WORDS.length];
  }

  function sentence(rng, words) {
    const out = [];
    for (let i = 0; i < words; i++) out.push(word(rng));
    const text = out.join(" ");
    return text.charAt(0).toUpperCase() + text.slice(1) + ".";
  }

  function sentences(rng, count, words) {
    const out = [];
    for (let i = 0; i < count; i++) out.push(sentence(rng, words));
    return out.join(" ");
  }

  // --- deterministic ~4k-token streamed markdown document ----------------
  function buildStreamDoc(marker) {
    const rng = makeRng(0x51ed270b);
    const target = TOTAL_TOKENS * 5;
    const parts = [];
    parts.push("# Streamed performance report\n\n");
    parts.push(sentences(rng, 3, 12) + "\n");
    let section = 0;
    let length = parts.join("").length;
    while (length < target) {
      section += 1;
      const kind = section % 4;
      if (kind === 1) {
        parts.push("\n## Section " + section + " — Measurements\n\n");
        parts.push(sentences(rng, 3, 12) + "\n\n");
        for (let i = 0; i < 5; i++) parts.push("- **" + word(rng) + "**: " + sentences(rng, 1, 9) + "\n");
        if (section === 5) parts.push("- **" + marker + "**: deterministic streaming marker.\n");
      } else if (kind === 2) {
        parts.push("\n## Section " + section + " — Instrumentation\n\n");
        parts.push("```js\n");
        for (let i = 0; i < 7; i++) {
          parts.push("const " + word(rng) + i + " = measure(" + Math.floor(10 + rng() * 900) + ", () => " + word(rng) + ");\n");
        }
        parts.push("```\n\n");
        parts.push(sentences(rng, 2, 11) + "\n");
      } else if (kind === 3) {
        parts.push("\n## Section " + section + " — Comparison\n\n");
        parts.push("| Metric | Reference | Candidate |\n| --- | --- | --- |\n");
        for (let i = 0; i < 7; i++) {
          parts.push(
            "| `" + word(rng) + "." + i + "` | " + Math.round(rng() * 400) + " ms | " +
              Math.round(rng() * 400) + " ms |\n",
          );
        }
        parts.push("\n" + sentences(rng, 2, 10) + "\n");
      } else {
        parts.push("\n### Section " + section + " — Notes\n\n");
        parts.push("> " + sentences(rng, 2, 10) + "\n\n");
        if (section === 8) parts.push("Frame cost scales as `" + word(rng) + "` and roughly $O(n \\log n)$ per flush.\n\n");
        parts.push(sentences(rng, 3, 11) + "\n\n");
        for (let i = 0; i < 3; i++) parts.push("- " + sentences(rng, 1, 8) + "\n");
      }
      length = parts.join("").length;
    }
    return parts.join("");
  }

  /** Split text into exactly `total` chunks whose concatenation is `text`. */
  function splitPieces(text, total) {
    const pieces = [];
    for (let i = 0; i < total; i++) {
      pieces.push(text.slice(Math.floor((i * text.length) / total), Math.floor(((i + 1) * text.length) / total)));
    }
    return pieces;
  }

  // --- deterministic 100-message mixed transcript ------------------------
  function buildSeedMessages() {
    const rng = makeRng(0x2f6e2b1a);
    const out = [];
    for (let i = 0; i < MESSAGE_COUNT; i++) {
      const index = i + 1;
      const isUser = i % 2 === 0;
      const id = "seed-msg-" + String(index).padStart(4, "0");
      const stamp = new Date(BASE_TS + index * 60000).toISOString();
      if (isUser) {
        let content = "Turn " + index + ": " + sentences(rng, 1, 10);
        if (i % 6 === 0) content += "\n\n- " + sentences(rng, 1, 6) + "\n- " + sentences(rng, 1, 6);
        if (i % 10 === 2) content += "\n\n`" + word(rng) + "` checkpoint with **" + word(rng) + "** detail.";
        out.push({
          id: id,
          conversation_id: LONG_ID,
          role: "user",
          content: content,
          thinking: null,
          tool_calls_json: null,
          created_at: stamp,
        });
        continue;
      }
      const parts = ["### Response " + index + "\n\n", sentences(rng, 4, 12) + "\n\n"];
      if (i % 3 === 1) {
        parts.push("```js\n");
        for (let k = 0; k < 4; k++) {
          parts.push("const " + word(rng) + " = " + word(rng) + "(" + Math.floor(rng() * 99) + ");\n");
        }
        parts.push("```\n\n");
      }
      if (i % 4 === 1) {
        parts.push("| Item | Value |\n| --- | --- |\n");
        for (let k = 0; k < 4; k++) parts.push("| " + word(rng) + " | " + Math.round(rng() * 500) + " |\n");
        parts.push("\n");
      }
      parts.push("- " + sentences(rng, 1, 8) + "\n- " + sentences(rng, 1, 8) + "\n");
      const thinking = i % 5 === 3 ? sentences(rng, 2, 12) : null;
      let toolCalls = null;
      if (i % 7 === 3) {
        toolCalls = JSON.stringify([
          {
            tool_call_id: "seed-tool-" + index + "-a",
            name: "web_search",
            args_json: JSON.stringify({ query: word(rng) + " " + word(rng) }),
            result_summary: "4 sources reviewed",
          },
          {
            tool_call_id: "seed-tool-" + index + "-b",
            name: "read_urls_batch",
            args_json: JSON.stringify({ urls: ["https://example.test/" + index] }),
            result_summary: "3 pages summarised",
          },
        ]);
      }
      out.push({
        id: id,
        conversation_id: LONG_ID,
        role: "assistant",
        content: parts.join(""),
        thinking: thinking,
        tool_calls_json: toolCalls,
        created_at: stamp,
      });
    }
    return out;
  }

  const conversations = [];
  conversations.push({
    id: LONG_ID,
    title: LONG_TITLE,
    project_id: null,
    pinned: true,
    model_id: null,
    created_at: new Date(BASE_TS).toISOString(),
    updated_at: new Date(BASE_TS + MESSAGE_COUNT * 60000).toISOString(),
  });
  for (let i = 2; i <= CONVERSATION_COUNT; i++) {
    const padded = String(i).padStart(4, "0");
    const stamp = new Date(BASE_TS - (i - 1) * 86400000).toISOString();
    conversations.push({
      id: "conv-filler-" + padded,
      title: "Workspace chat " + padded,
      project_id: null,
      pinned: false,
      model_id: null,
      created_at: stamp,
      updated_at: stamp,
    });
  }

  const streamDocs = [buildStreamDoc(MARKERS[0]), buildStreamDoc(MARKERS[1])];
  const streamPieces = streamDocs.map(function (doc) {
    return splitPieces(doc, TOTAL_TOKENS);
  });

  const state = {
    calls: [],
    streams: [],
    streamLog: [],
    cancelled: {},
    conversations: conversations,
    messages: {},
    providers: [
      { id: "prov-1", name: "Mock OpenAI", kind: "openai", base_url: "https://api.openai.test/v1", enabled: true, created_at: NOW, updated_at: NOW },
      { id: "prov-2", name: "Mock Anthropic", kind: "anthropic", base_url: "https://api.anthropic.test/v1", enabled: true, created_at: NOW, updated_at: NOW },
    ],
    models: [
      { id: "model-1", provider_id: "prov-1", model_id: "mock-gpt-5", display_name: "Mock GPT-5", context_window: 200000, capabilities: "", enabled: true, is_recommended: true },
      { id: "model-2", provider_id: "prov-1", model_id: "mock-gpt-mini", display_name: "Mock GPT Mini", context_window: 128000, capabilities: "", enabled: true, is_recommended: false },
      { id: "model-3", provider_id: "prov-2", model_id: "mock-claude-sonnet", display_name: "Mock Claude Sonnet", context_window: 200000, capabilities: "", enabled: true, is_recommended: true },
    ],
    projects: [{ id: "proj-1", name: "Fixture Project", path: null, color: "#E06C4A", created_at: NOW, updated_at: NOW }],
    artifacts: [],
    settings: { theme: "apsis", colorMode: "dark", asciiMode: "on", previewMode: "true_paper", defaultModelId: "model-1", autonomyMode: "autonomous" },
    sequence: 1000,
  };

  function uid(prefix) {
    state.sequence += 1;
    return prefix + "-" + state.sequence;
  }
  function clone(v) {
    return JSON.parse(JSON.stringify(v));
  }

  const seedMessages = buildSeedMessages();
  state.messages[LONG_ID] = seedMessages;
  for (let i = 2; i < conversations.length; i++) state.messages[conversations[i].id] = [];

  // --- Tauri callback / event plumbing (mirrors @tauri-apps/api mocks) ---
  const callbacks = new Map();
  const listeners = new Map();
  let callbackSeq = 0;
  function registerCallback(callback, once) {
    callbackSeq += 1;
    const id = callbackSeq;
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
    const cb = callbacks.get(id);
    if (cb) cb(data);
  }
  function emit(event, payload) {
    const ids = (listeners.get(event) || []).slice();
    for (let i = 0; i < ids.length; i++) runCallback(ids[i], { event: event, id: ids[i], payload: payload });
  }

  // --- deterministic paced streaming ------------------------------------
  function startStream(streamIndex, conversationId, assistantMessage) {
    const doc = streamDocs[streamIndex] || streamDocs[streamDocs.length - 1];
    const pieces = streamPieces[streamIndex] || streamPieces[streamPieces.length - 1];
    const info = {
      index: streamIndex,
      conversationId: conversationId,
      messageId: assistantMessage.id,
      tokens: pieces.length,
      deltas: 0,
      chars: 0,
      frames: 0,
      head: doc.slice(0, 48),
      tail: doc.slice(-32),
      totalChars: doc.length,
      marker: MARKERS[streamIndex] || MARKERS[MARKERS.length - 1],
      startedAt: performance.now(),
      completedAt: null,
      completed: false,
      cancelled: false,
    };
    state.streams.push(info);
    state.streamInfo = info;
    let index = 0;

    function finish() {
      assistantMessage.content = doc;
      info.completedAt = performance.now();
      info.completed = true;
      emit("chat://stream", {
        type: "done",
        conversation_id: conversationId,
        message_id: assistantMessage.id,
      });
    }

    function frame() {
      const handlers = listeners.get("chat://stream") || [];
      if (handlers.length === 0) {
        // The store registers its listener asynchronously on first send.
        setTimeout(frame, 4);
        return;
      }
      if (state.cancelled[conversationId]) {
        info.cancelled = true;
        state.streamLog.push({ type: "done-cancelled", conversation_id: conversationId });
        finish();
        return;
      }
      info.frames += 1;
      let emitted = 0;
      while (index < pieces.length && emitted < TOKENS_PER_FRAME) {
        const delta = pieces[index];
        index += 1;
        emitted += 1;
        info.deltas += 1;
        info.chars += delta.length;
        const payload = {
          type: "text_delta",
          conversation_id: conversationId,
          message_id: assistantMessage.id,
          delta: delta,
        };
        state.streamLog.push(payload);
        emit("chat://stream", payload);
      }
      if (index >= pieces.length) {
        finish();
        return;
      }
      requestAnimationFrame(frame);
    }
    if (streamIndex === 1) {
      state.releaseOffscreenStream = () => {
        info.startedAt = performance.now();
        requestAnimationFrame(frame);
        state.releaseOffscreenStream = null;
      };
    } else {
      requestAnimationFrame(frame);
    }
  }

  async function invoke(cmd, args) {
    const a = args || {};
    state.calls.push({ cmd: cmd });
    switch (cmd) {
      case "plugin:event|listen": {
        const list = listeners.get(a.event) || [];
        list.push(a.handler);
        listeners.set(a.event, list);
        return a.handler;
      }
      case "plugin:event|unlisten": {
        const list = listeners.get(a.event);
        if (list) {
          const idx = list.indexOf(a.eventId);
          if (idx !== -1) list.splice(idx, 1);
        }
        unregisterCallback(a.eventId);
        return null;
      }
      case "plugin:event|emit":
      case "plugin:event|emit_to": {
        emit(a.event, a.payload);
        return null;
      }
      case "plugin:window|is_maximized":
      case "plugin:window|is_fullscreen":
        return false;
      case "get_app_bootstrap":
        return {
          providers: clone(state.providers),
          models: clone(state.models),
          projects: clone(state.projects),
          conversations: clone(state.conversations),
          artifacts: clone(state.artifacts),
          settings: clone(state.settings),
        };
      case "get_settings":
        return clone(state.settings);
      case "set_setting":
        state.settings[a.key] = a.value;
        return null;
      case "list_conversations":
        return clone(state.conversations);
      case "list_messages":
        return clone(state.messages[a.conversationId] || []);
      case "list_attachments":
        return [];
      case "list_memories":
      case "list_mcp_servers":
      case "list_scheduled_tasks":
        return [];
      case "send_chat_message": {
        const input = a.input || {};
        const conversationId = input.conversation_id;
        const streamIndex = state.streams.length;
        const userMessage = {
          id: uid("msg"),
          conversation_id: conversationId,
          role: "user",
          content: String(input.content || ""),
          thinking: null,
          tool_calls_json: null,
          created_at: NOW,
        };
        const assistantMessage = {
          id: uid("msg"),
          conversation_id: conversationId,
          role: "assistant",
          content: "",
          thinking: null,
          tool_calls_json: null,
          created_at: NOW,
        };
        if (!state.messages[conversationId]) state.messages[conversationId] = [];
        state.messages[conversationId].push(userMessage, assistantMessage);
        startStream(streamIndex, conversationId, assistantMessage);
        return { user_message: clone(userMessage), assistant_message: clone(assistantMessage) };
      }
      case "cancel_chat_stream":
        state.cancelled[a.conversationId] = true;
        return null;
      default:
        return null;
    }
  }

  window.__KOTOBA_CHAT__ = state;
  window.__TAURI_INTERNALS__ = {
    invoke: invoke,
    transformCallback: registerCallback,
    unregisterCallback: unregisterCallback,
    runCallback: runCallback,
    callbacks: callbacks,
    convertFileSrc: function (filePath) {
      return filePath;
    },
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { windowLabel: "main", label: "main" },
    },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: function (event, id) {
      const list = listeners.get(event);
      if (list) {
        const idx = list.indexOf(id);
        if (idx !== -1) list.splice(idx, 1);
      }
      unregisterCallback(id);
    },
  };
}

// ---------------------------------------------------------------------------
// In-page frame-gap + long-task sampler (installed before the app loads).
// ---------------------------------------------------------------------------
function kotobaChatTelemetryInit() {
  "use strict";
  const perf = {
    active: null,
    longTasks: [],
    loaf: [],
    supported: { longtask: false, loaf: false },
  };
  window.__perf = perf;

  let lastTs = null;
  function loop(ts) {
    if (perf.active) {
      if (lastTs !== null) perf.active.gaps.push(ts - lastTs);
      lastTs = ts;
    }
    requestAnimationFrame(loop);
  }
  requestAnimationFrame(loop);

  perf.start = function (name) {
    if (perf.active) throw new Error("sampler already active: " + perf.active.name);
    perf.active = { name: name, startTime: performance.now(), gaps: [] };
    lastTs = null;
  };

  perf.stop = function (name) {
    const active = perf.active;
    if (!active || active.name !== name) throw new Error("sampler is not active for " + name);
    const endTime = performance.now();
    perf.active = null;
    lastTs = null;
    const within = function (entry) {
      return entry.startTime >= active.startTime - 1 && entry.startTime <= endTime;
    };
    return {
      name: name,
      startTime: active.startTime,
      endTime: endTime,
      durationMs: endTime - active.startTime,
      gaps: active.gaps,
      longTasks: perf.longTasks.filter(within),
      loaf: perf.loaf.filter(within),
    };
  };

  if (typeof PerformanceObserver !== "undefined") {
    try {
      new PerformanceObserver(function (list) {
        const entries = list.getEntries();
        for (let i = 0; i < entries.length; i++) {
          perf.longTasks.push({ startTime: entries[i].startTime, duration: entries[i].duration, name: entries[i].name });
        }
      }).observe({ type: "longtask", buffered: true });
      perf.supported.longtask = true;
    } catch (e) {
      perf.supported.longtask = false;
    }
    try {
      new PerformanceObserver(function (list) {
        const entries = list.getEntries();
        for (let i = 0; i < entries.length; i++) {
          perf.loaf.push({
            startTime: entries[i].startTime,
            duration: entries[i].duration,
            blockingDuration: entries[i].blockingDuration,
          });
        }
      }).observe({ type: "long-animation-frame", buffered: true });
      perf.supported.loaf = true;
    } catch (e) {
      perf.supported.loaf = false;
    }
  }
}

// ---------------------------------------------------------------------------
// Page helpers
// ---------------------------------------------------------------------------
async function getMetrics(cdp) {
  try {
    const { metrics } = await cdp.send("Performance.getMetrics");
    return Object.fromEntries(metrics.map((m) => [m.name, m.value]));
  } catch {
    return {};
  }
}

function cdpDelta(before, after) {
  const diff = (key) => {
    const a = before[key];
    const b = after[key];
    return Number.isFinite(a) && Number.isFinite(b) ? b - a : null;
  };
  return {
    taskMs: ms(diff("TaskDuration")),
    scriptMs: ms(diff("ScriptDuration")),
    layoutMs: ms(diff("LayoutDuration")),
    recalcStyleMs: ms(diff("RecalcStyleDuration")),
    layoutCount: diff("LayoutCount"),
    recalcStyleCount: diff("RecalcStyleCount"),
  };
}

async function nextPaint(page) {
  await page.evaluate(
    () =>
      new Promise((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve(null)));
      }),
  );
}

/**
 * Run `fn` inside a named in-page sampling window, bracketed by CDP metric
 * snapshots. The sampler is always stopped, even when `fn` throws.
 */
async function measureWindow(page, cdp, name, fn) {
  const before = await getMetrics(cdp);
  const wallStart = Date.now();
  await page.evaluate((n) => window.__perf.start(n), name);
  let error = null;
  try {
    await fn();
  } catch (e) {
    error = e;
  }
  const sample = await page.evaluate((n) => window.__perf.stop(n), name).catch(() => null);
  const after = await getMetrics(cdp);
  if (error) throw error;
  return {
    sample,
    wallMs: Date.now() - wallStart,
    cdp: cdpDelta(before, after),
  };
}

async function waitForStreamComplete(page, streamIndex) {
  await page.waitForFunction(
    (idx) => {
      const state = window.__KOTOBA_CHAT__;
      return !!(state && state.streams[idx] && state.streams[idx].completed === true);
    },
    streamIndex,
    { timeout: 180000 },
  );
  await page.waitForFunction(() => !document.querySelector('[data-testid="composer-stop"]'), null, {
    timeout: 30000,
  });
  await nextPaint(page);
}

async function readChatState(page) {
  return page.evaluate(() => {
    const thread = document.querySelector('[data-testid="chat-thread"]');
    const scroller = thread ? thread.parentElement : null;
    const buttons = Array.prototype.slice.call(document.querySelectorAll("button"));
    const jump = buttons.filter((b) => (b.textContent || "").trim() === "Jump to latest");
    return {
      renderedRows: document.querySelectorAll('[data-testid="chat-thread"] [data-message-id]').length,
      scrollTop: scroller ? scroller.scrollTop : null,
      scrollDistance: scroller ? scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight : null,
      scrollHeight: scroller ? scroller.scrollHeight : null,
      jumpVisible: jump.length > 0,
      domNodes: document.querySelectorAll("*").length,
    };
  });
}

/**
 * Wheel over the actual scroller while the second response is pending.
 * The fixture releases tokens after this gesture, so each build starts
 * the measured stream at the same scroll position.
 */
async function scrollOffscreen(page) {
  const box = await page.evaluate(() => {
    const thread = document.querySelector('[data-testid="chat-thread"]');
    const scroller = thread ? thread.parentElement : null;
    if (!scroller) return null;
    const r = scroller.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) return null;
    // Centre of the visible pane. Clamp inside the viewport box so the
    // wheel is always delivered to the scroller, never to the titlebar.
    const x = Math.min(Math.max(r.x + r.width / 2, 0), window.innerWidth - 1);
    const y = Math.min(Math.max(r.y + r.height / 2, 0), window.innerHeight - 1);
    return { x, y };
  });
  if (!box) throw new Error("Chat scroller has no visible viewport");
  await nextPaint(page);
  await page.mouse.move(box.x, box.y);
  await page.mouse.wheel(0, -100_000);
  await page.waitForFunction(() => {
    const scroller = document.querySelector('[data-testid="chat-thread"]')?.parentElement;
    return scroller && scroller.scrollTop < 10;
  }, null, { timeout: 5_000 });
}

// ---------------------------------------------------------------------------
// One measured run of the full workload against one build
// ---------------------------------------------------------------------------
async function runScenario(browser, build, origin, cfg) {
  const run = {
    build: build.key,
    runIndex: build.runIndex,
    windows: {},
    checks: [],
    errors: [],
    startedAt: new Date().toISOString(),
  };
  const check = (name, ok, detail) => {
    run.checks.push({ name, ok: !!ok, detail: detail === undefined ? null : detail });
    assert(ok, name + (detail ? ` — ${detail}` : ""));
  };

  const context = await browser.newContext({
    viewport: cfg.viewport,
    deviceScaleFactor: 1,
    reducedMotion: cfg.reducedMotion ? "reduce" : "no-preference",
  });
  let page = null;
  try {
    await context.route("https://fonts.googleapis.com/**", (route) =>
      route.fulfill({ contentType: "text/css", body: "" }),
    );
    await context.addInitScript(kotobaChatMockInit, {
      messages: cfg.messages,
      tokens: cfg.tokens,
      tokensPerFrame: cfg.tokensPerFrame,
      conversations: 12,
    });
    await context.addInitScript(kotobaChatTelemetryInit);

    page = await context.newPage();
    page.on("pageerror", (e) => {
      const text = String(e && e.message ? e.message : e);
      if (!/favicon/i.test(text)) run.errors.push("pageerror: " + text);
    });
    page.on("console", (m) => {
      if (m.type() !== "error") return;
      const text = m.text() || "";
      if (/favicon/i.test(text)) return;
      if (/fonts\.googleapis|fonts\.gstatic|ERR_INTERNET_DISCONNECTED|ERR_NAME_NOT_RESOLVED/i.test(text)) return;
      run.errors.push(text);
    });

    const cdp = await context.newCDPSession(page);
    await cdp.send("Performance.enable");

    // --- 1. boot --------------------------------------------------------
    const bootStart = Date.now();
    await page.goto(origin, { waitUntil: "domcontentloaded" });
    await page.waitForFunction(
      () =>
        !!document.querySelector('[data-testid="kotoba-shell"]') &&
        !!document.querySelector('[data-testid="kotoba-sidebar"]') &&
        !!document.querySelector('[data-testid="composer-input"]'),
      null,
      { timeout: 45000 },
    );
    await nextPaint(page);
    run.bootMs = Date.now() - bootStart;
    check("shell+sidebar+composer painted", true);

    const seeded = await page.evaluate(() => {
      const state = window.__KOTOBA_CHAT__;
      const messages = state.messages["conv-stream-fixture"] || [];
      return {
        conversations: state.conversations.length,
        messages: messages.length,
        chars: messages.reduce((sum, m) => sum + (m.content || "").length, 0),
        roles: messages.filter((m) => m.role === "user").length,
      };
    });
    check("mock seeded transcript", seeded.messages === cfg.messages && seeded.conversations === 12, JSON.stringify(seeded));

    // --- 2. open the long transcript (frame gaps while it mounts) ------
    const row = page.locator(`[data-testid="kotoba-sidebar"] button[title="${LONG_TITLE}"]`);
    check("long transcript row in sidebar", (await row.count()) === 1);
    const openWindow = await measureWindow(page, cdp, "chat-open", async () => {
      await row.click();
      await page.waitForFunction(
        (n) => document.querySelectorAll('[data-testid="chat-thread"] [data-message-id]').length === n,
        cfg.messages,
        { timeout: 45000 },
      );
      await nextPaint(page);
    });
    run.windows["chat-open"] = openWindow;
    const opened = await readChatState(page);
    check("100 transcript rows rendered", opened.renderedRows === cfg.messages, `rows=${opened.renderedRows}`);
    check("thread pinned to bottom after open", opened.jumpVisible === false && opened.scrollDistance < 60, JSON.stringify(opened));

    const composer = page.getByTestId("composer-input");

    // --- 3. pinned streaming (autoscroll path) -------------------------
    await composer.fill("Stream the deterministic report, part one.");
    await composer.press("Enter");
    await page.waitForFunction(() => !!document.querySelector('[data-testid="composer-stop"]'), null, {
      timeout: 20000,
    });
    const pinnedWindow = await measureWindow(page, cdp, "pinned-stream", async () => {
      await waitForStreamComplete(page, 0);
    });
    run.windows["pinned-stream"] = pinnedWindow;
    const pinnedState = await readChatState(page);
    check("stream 1 completed in UI", pinnedWindow.sample != null);
    check(
      "pinned stream stayed pinned",
      pinnedState.jumpVisible === false && pinnedState.scrollDistance < 80,
      JSON.stringify({ scrollTop: pinnedState.scrollTop, distance: pinnedState.scrollDistance, jump: pinnedState.jumpVisible }),
    );

    // --- 4. offscreen streaming (scrolled to top, autoscroll off) ------
    await composer.fill("Stream the deterministic report, part two.");
    await composer.press("Enter");
    await page.waitForFunction(() => !!document.querySelector('[data-testid="composer-stop"]'), null, {
      timeout: 20000,
    });
    await page.waitForFunction(
      (n) => document.querySelectorAll('[data-testid="chat-thread"] [data-message-id]').length === n,
      cfg.messages + 4,
      { timeout: 20000 },
    );
    await scrollOffscreen(page);
    const offscreenWindow = await measureWindow(page, cdp, "offscreen-stream", async () => {
      await page.evaluate(() => window.__KOTOBA_CHAT__.releaseOffscreenStream());
      await page.getByRole("button", { name: "Jump to latest", exact: true }).waitFor();
      await waitForStreamComplete(page, 1);
    });
    run.windows["offscreen-stream"] = offscreenWindow;
    const offscreenEnd = await readChatState(page);
    check("offscreen stream completed in UI", offscreenWindow.sample != null);
    check(
      "offscreen thread never followed the stream",
      offscreenEnd.scrollTop !== null && offscreenEnd.scrollTop < 60 && offscreenEnd.jumpVisible,
      JSON.stringify({ scrollTop: offscreenEnd.scrollTop, jump: offscreenEnd.jumpVisible }),
    );

    // --- 5. find in chat over the finished transcript ------------------
    await page.getByTestId("chat-find-toggle").click();
    await page.waitForFunction(
      () => {
        const el = document.activeElement;
        return !!el && el.getAttribute("data-testid") === "chat-find-input";
      },
      null,
      { timeout: 15000 },
    );
    const findWindow = await measureWindow(page, cdp, "find", async () => {
      await page.getByTestId("chat-find-input").pressSequentially(FIND_MARKER, { delay: 0 });
      await page.waitForFunction(
        () => {
          const el = document.querySelector('[data-testid="chat-find-count"]');
          return !!el && /^\d+\/\d+$/.test((el.textContent || "").trim());
        },
        null,
        { timeout: 15000 },
      );
      await page.getByTestId("chat-find-next").click();
      await page.waitForTimeout(450);
    });
    run.windows["find"] = findWindow;
    const findCount = await page.getByTestId("chat-find-count").textContent();
    check("find matched exactly one message", (findCount || "").trim() === "1/1", `count=${(findCount || "").trim()}`);

    // --- 6. end state --------------------------------------------------
    const streamSummary = await page.evaluate(() => {
      const state = window.__KOTOBA_CHAT__;
      return {
        streams: state.streams.map((s) => ({
          tokens: s.tokens,
          deltas: s.deltas,
          chars: s.chars,
          totalChars: s.totalChars,
          frames: s.frames,
          head: s.head,
          tail: s.tail,
          marker: s.marker,
          completed: s.completed,
          wallMs: s.completedAt != null ? s.completedAt - s.startedAt : null,
        })),
        renderedRows: document.querySelectorAll('[data-testid="chat-thread"] [data-message-id]').length,
      };
    });
    check("two deterministic streams of expected size", streamSummary.streams.length === 2 &&
      streamSummary.streams.every((s) => s.tokens === cfg.tokens && s.deltas === cfg.tokens && s.chars === s.totalChars && s.completed),
      JSON.stringify(streamSummary.streams.map((s) => ({ deltas: s.deltas, chars: s.chars }))));
    check("transcript grew to 104 rows", streamSummary.renderedRows === cfg.messages + 4, `rows=${streamSummary.renderedRows}`);

    const final = await readChatState(page);
    const finalMetrics = await getMetrics(cdp);
    run.domNodes = final.domNodes;
    run.heapBytes = Number.isFinite(finalMetrics.JSHeapUsedSize) ? finalMetrics.JSHeapUsedSize : null;
    run.transcriptRows = final.renderedRows;
    run.fingerprint = {
      seededMessages: seeded.messages,
      seededChars: seeded.chars,
      transcriptRows: streamSummary.renderedRows,
      streams: streamSummary.streams.map((s) => ({
        tokens: s.tokens,
        chars: s.chars,
        head: s.head,
        tail: s.tail,
        marker: s.marker,
      })),
    };
    run.streams = streamSummary.streams;
    run.telemetry = await page.evaluate(() => ({
      supported: window.__perf.supported,
      longTasksObserved: window.__perf.longTasks.length,
    }));
  } catch (e) {
    run.checks.push({ name: "run completed", ok: false, detail: e && e.message ? e.message : String(e) });
    run.error = e && e.message ? e.message : String(e);
  } finally {
    await context.close().catch(() => {});
  }

  run.finishedAt = new Date().toISOString();
  // Runtime errors (pageerror / console.error, favicon + fonts already
  // filtered at collection) must fail the run even when every check
  // passes. Previously `run.errors` was only printed, so a crashing
  // build could still verify green.
  run.ok = !run.error && (run.errors || []).length === 0 && run.checks.every((c) => c.ok);
  run.verification = { ok: run.ok, checks: run.checks };
  return run;
}

// ---------------------------------------------------------------------------
// Aggregation
// ---------------------------------------------------------------------------
function summarizeWindow(samples) {
  const present = samples.filter(Boolean);
  if (present.length === 0) return null;
  const pooledGaps = present.flatMap((s) => s.sample.gaps || []);
  const pooled = gapStats(pooledGaps);
  const perSample = present.map((s) => ({
    ...gapStats(s.sample.gaps),
    wallMs: s.wallMs,
    durationMs: s.sample.durationMs,
    longTasks: longTaskStats(s.sample.longTasks),
    loafCount: (s.sample.loaf || []).length,
    loafBlockingMs: (s.sample.loaf || []).reduce((sum, e) => sum + (Number.isFinite(e.blockingDuration) ? e.blockingDuration : 0), 0),
    cdp: s.cdp,
  }));
  const medianOfField = (key) => medianOf(perSample.map((s) => s[key]).filter((v) => Number.isFinite(v)));
  const medianOfTask = (key) => medianOf(perSample.map((s) => s.longTasks[key]).filter((v) => Number.isFinite(v)));
  const medianOfCdp = (key) => medianOf(perSample.map((s) => s.cdp[key]).filter((v) => Number.isFinite(v)));
  return {
    samples: perSample.map((s) => ({
      frames: s.frames,
      p50: r1(s.p50),
      p95: r1(s.p95),
      p99: r1(s.p99),
      max: r1(s.max),
      jankPct: r1(s.jankPct),
      wallMs: s.wallMs,
      durationMs: r1(s.durationMs),
      longTasks: s.longTasks.count,
      longTaskMaxMs: r1(s.longTasks.maxMs),
      longTaskTotalMs: r1(s.longTasks.totalMs),
      loafBlockingMs: r1(s.loafBlockingMs),
      cdp: {
        scriptMs: r1(s.cdp.scriptMs),
        layoutMs: r1(s.cdp.layoutMs),
        recalcStyleMs: r1(s.cdp.recalcStyleMs),
      },
    })),
    median: {
      p50: r1(medianOfField("p50")),
      p95: r1(medianOfField("p95")),
      p99: r1(medianOfField("p99")),
      max: r1(medianOfField("max")),
      jankPct: r1(medianOfField("jankPct")),
      frames: r1(medianOfField("frames")),
      wallMs: medianOfField("wallMs"),
      streamedDurationMs: r1(medianOf(present.map((s) => s.sample.durationMs))),
      longTasks: medianOfTask("count"),
      longTaskMaxMs: r1(medianOfTask("maxMs")),
      longTaskTotalMs: r1(medianOfTask("totalMs")),
      loafBlockingMs: r1(medianOfField("loafBlockingMs")),
      scriptMs: r1(medianOfCdp("scriptMs")),
      layoutMs: r1(medianOfCdp("layoutMs")),
      recalcStyleMs: r1(medianOfCdp("recalcStyleMs")),
      layoutCount: r1(medianOfCdp("layoutCount")),
      recalcStyleCount: r1(medianOfCdp("recalcStyleCount")),
    },
    pooled: {
      frames: pooled.frames,
      p50: r1(pooled.p50),
      p95: r1(pooled.p95),
      p99: r1(pooled.p99),
      max: r1(pooled.max),
      jankPct: r1(pooled.jankPct),
    },
  };
}

function summarizeBuild(runs, entryFiles) {
  const okRuns = runs.filter((r) => r.ok);
  const scenarios = {};
  for (const name of SCENARIOS) {
    scenarios[name] = summarizeWindow(runs.map((r) => r.windows[name]));
  }
  return {
    entryFiles,
    runs: runs.length,
    verifiedRuns: okRuns.length,
    bootMs: r1(medianOf(okRuns.map((r) => r.bootMs).filter(Number.isFinite))),
    domNodes: r1(medianOf(okRuns.map((r) => r.domNodes).filter(Number.isFinite))),
    heapBytes: medianOf(okRuns.map((r) => r.heapBytes).filter(Number.isFinite)),
    scenarios,
    fingerprint: okRuns.length > 0 ? okRuns[0].fingerprint : null,
    errors: runs.flatMap((r) => r.errors || []),
    raw: runs,
  };
}

function compareScenario(reference, candidate) {
  if (!reference || !candidate) return null;
  const fields = ["p50", "p95", "p99", "max", "jankPct", "longTasks", "longTaskMaxMs", "scriptMs", "layoutMs", "recalcStyleMs"];
  const delta = {};
  for (const field of fields) {
    const a = reference.median[field];
    const b = candidate.median[field];
    if (!Number.isFinite(a) || !Number.isFinite(b)) {
      delta[field] = null;
      continue;
    }
    delta[field] = {
      reference: a,
      candidate: b,
      change: r1(b - a),
      changePct: a === 0 ? null : Math.round(((b - a) / a) * 1000) / 10,
    };
  }
  return delta;
}

function fmt(n, digits = 1) {
  return n == null || !Number.isFinite(n) ? "n/a" : n.toFixed(digits);
}

function printSummary(report) {
  const cfg = report.config;
  const b = report.environment.browser;
  console.log("");
  console.log(`[chat-stream] browser=${b} samples=${cfg.samples} viewport=${cfg.viewport.width}x${cfg.viewport.height}`);
  console.log(
    `[chat-stream] messages=${cfg.messages} tokens=${cfg.tokens} tokensPerFrame=${cfg.tokensPerFrame} ` +
      `reducedMotion=${cfg.reducedMotion}`,
  );
  console.log(`[chat-stream] reference=${report.reference.dir}`);
  if (report.candidate) console.log(`[chat-stream] candidate=${report.candidate.dir}`);
  console.log("");
  const header = ["scenario", "build", "p50", "p95", "p99", "max", "jank%", "longTasks", "ltMax", "frames", "wall"];
  const rows = [header];
  for (const name of SCENARIOS) {
    for (const [label, side] of [
      ["ref", report.reference.summary.scenarios[name]],
      ["cand", report.candidate ? report.candidate.summary.scenarios[name] : null],
    ]) {
      if (!side) continue;
      rows.push([
        name,
        label,
        fmt(side.median.p50),
        fmt(side.median.p95),
        fmt(side.median.p99),
        fmt(side.median.max),
        fmt(side.median.jankPct),
        fmt(side.median.longTasks, 0),
        fmt(side.median.longTaskMaxMs),
        fmt(side.median.frames, 0),
        fmt(side.median.wallMs, 0),
      ]);
    }
  }
  const widths = header.map((h, i) => Math.max(...rows.map((r) => String(r[i]).length)));
  for (const row of rows) console.log(row.map((v, i) => String(v).padEnd(widths[i])).join("  ").trimEnd());
  console.log("");
  if (report.comparison) {
    console.log("[chat-stream] delta candidate - reference");
    for (const name of SCENARIOS) {
      const delta = report.comparison[name];
      if (!delta) continue;
      const parts = ["p50", "p95", "longTasks", "scriptMs", "layoutMs"].map((field) => {
        const d = delta[field];
        if (!d) return `${field}=n/a`;
        return `${field}=${d.change >= 0 ? "+" : ""}${fmt(d.change)}${d.changePct == null ? "" : ` (${d.changePct >= 0 ? "+" : ""}${fmt(d.changePct)}%)`}`;
      });
      console.log(`  ${name.padEnd(16)} ${parts.join("  ")}`);
    }
    console.log("");
  }
  const det = report.determinism;
  if (det) {
    console.log(`[chat-stream] transcript determinism (ref vs cand): ${det.identical ? "identical" : "DIVERGED"}`);
    if (!det.identical) {
      for (const line of det.differences) console.log(`  - ${line}`);
    }
    console.log("");
  }
  const ver = report.verification;
  console.log(`[chat-stream] verification: ${ver.verifiedRuns}/${ver.runs} runs ok`);
  for (const failure of ver.failures) console.log(`  FAIL ${failure.build}#${failure.runIndex}: ${failure.detail}`);
  const errs = report.errors || [];
  if (errs.length > 0) {
    console.log(`[chat-stream] console/page errors: ${errs.length}`);
    for (const line of errs.slice(0, 12)) console.log(`  - ${line}`);
  }
  console.log(`[chat-stream] report: ${report.outPath}`);
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------
async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    printHelp();
    return 0;
  }
  const entries = [];
  if (args.builds === "both" || args.builds === "reference") {
    entries.push({ key: "reference", dir: path.resolve(args.referenceDir) });
  }
  if (args.builds === "both" || args.builds === "candidate") {
    entries.push({ key: "candidate", dir: path.resolve(args.candidateDir) });
  }
  const cfg = {
    samples: args.samples,
    messages: args.messages,
    tokens: args.tokens,
    tokensPerFrame: args.tokensPerFrame,
    viewport: args.viewport,
    reducedMotion: args.reducedMotion,
    builds: args.builds,
  };

  const builds = {};
  const served = [];
  let launched = null;
  try {
    for (const entry of entries) {
      const handle = await serve(entry.dir);
      served.push(handle);
      builds[entry.key] = { ...entry, ...handle, runs: [] };
    }
    launched = await launchBrowser();
    const browser = launched.browser;

    for (let sample = 0; sample < cfg.samples; sample++) {
      const order = sample % 2 === 0 ? entries.map((e) => e.key) : entries.map((e) => e.key).reverse();
      for (const key of order) {
        const build = builds[key];
        build.runIndex = sample;
        process.stderr.write(`[chat-stream] ${key} sample ${sample + 1}/${cfg.samples}\n`);
        const run = await runScenario(browser, build, build.origin, cfg);
        build.runs.push(run);
        process.stderr.write(
          `[chat-stream] ${key} sample ${sample + 1}: ${run.ok ? "ok" : "FAIL " + (run.error || "")}\n`,
        );
      }
    }

    const report = {
      timestamp: new Date().toISOString(),
      outPath: path.resolve(args.out),
      config: cfg,
      environment: {
        browser: launched.kind,
        browserPath: launched.path,
        node: process.version,
        platform: `${process.platform} ${process.arch}`,
        viewport: cfg.viewport,
      },
      reference: null,
      candidate: null,
      comparison: null,
      determinism: null,
      verification: { runs: 0, verifiedRuns: 0, ok: false, failures: [] },
      errors: [],
    };

    if (builds.reference) {
      report.reference = {
        dir: builds.reference.dir,
        summary: summarizeBuild(builds.reference.runs, builds.reference.entryFiles),
      };
    }
    if (builds.candidate) {
      report.candidate = {
        dir: builds.candidate.dir,
        summary: summarizeBuild(builds.candidate.runs, builds.candidate.entryFiles),
      };
    }
    if (report.reference && report.candidate) {
      report.comparison = {};
      for (const name of SCENARIOS) {
        report.comparison[name] = compareScenario(
          report.reference.summary.scenarios[name],
          report.candidate.summary.scenarios[name],
        );
      }
      const refPrint = JSON.stringify(report.reference.summary.fingerprint);
      const candPrint = JSON.stringify(report.candidate.summary.fingerprint);
      const differences = [];
      if (refPrint !== candPrint) {
        const r = report.reference.summary.fingerprint;
        const c = report.candidate.summary.fingerprint;
        if (r && c) {
          if (r.seededMessages !== c.seededMessages) differences.push(`seeded messages ${r.seededMessages} vs ${c.seededMessages}`);
          if (r.seededChars !== c.seededChars) differences.push(`seeded chars ${r.seededChars} vs ${c.seededChars}`);
          if (r.transcriptRows !== c.transcriptRows) differences.push(`transcript rows ${r.transcriptRows} vs ${c.transcriptRows}`);
          const count = Math.max((r.streams || []).length, (c.streams || []).length);
          for (let i = 0; i < count; i++) {
            const rs = (r.streams || [])[i];
            const cs = (c.streams || [])[i];
            if (!rs || !cs) {
              differences.push(`stream ${i + 1} missing on one side`);
              continue;
            }
            for (const field of ["tokens", "chars", "head", "tail", "marker"]) {
              if (rs[field] !== cs[field]) differences.push(`stream ${i + 1} ${field} differs`);
            }
          }
        }
        if (differences.length === 0) differences.push("fingerprint payload differs");
      }
      report.determinism = { identical: differences.length === 0, differences };
    }

    const allRuns = [...builds.reference?.runs ?? [], ...builds.candidate?.runs ?? []];
    report.verification = {
      runs: allRuns.length,
      verifiedRuns: allRuns.filter((r) => r.ok).length,
      ok: allRuns.length > 0 && allRuns.every((r) => r.ok) && (!report.determinism || report.determinism.identical),
      failures: allRuns
        .filter((r) => !r.ok)
        .map((r) => ({
          build: r.build,
          runIndex: r.runIndex,
          detail: r.error || (r.checks.find((c) => !c.ok) || {}).detail || "verification failed",
        })),
    };
    report.errors = [...new Set(allRuns.flatMap((r) => r.errors || []))];

    await mkdir(path.dirname(path.resolve(args.out)), { recursive: true });
    await writeFile(path.resolve(args.out), JSON.stringify(report, null, 2) + "\n", "utf8");
    printSummary(report);
    return report.verification.ok ? 0 : 1;
  } finally {
    await launched?.browser?.close().catch(() => {});
    await Promise.all(
      served.map(({ server }) => new Promise((resolve) => server.close(resolve))),
    );
  }
}

const exitCode = await main().catch((e) => {
  console.error(`[chat-stream] fatal: ${e && e.stack ? e.stack : e}`);
  return 2;
});
process.exitCode = exitCode;
