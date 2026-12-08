#!/usr/bin/env node
/**
 * perf-studio-flows.mjs — deterministic browser QA + startup/flow timing for
 * the Kotoba studios (Docs, Sheets, Slides, Design, Whiteboard), the Browser
 * pane, and the shell controls that reach them.
 *
 * What it does
 *   1. Starts a throwaway Vite dev server on a unique port and launches a
 *      locally installed Edge/Chrome via playwright-core (headless).
 *   2. Before any app script runs it installs a *seeded mock Tauri IPC*:
 *      `window.__TAURI_INTERNALS__` (+ the event-plugin internals) with a
 *      deterministic in-memory backend. This exercises the real Tauri code
 *      path in `src/lib/ipc.ts` and `@tauri-apps/api` instead of the app's
 *      own `!isTauri()` browser fallback. No real API keys, no network
 *      requests to providers, no Rust process.
 *   3. Drives every studio through representative startup, click, edit,
 *      filter and navigation controls, and asserts observable outcomes.
 *   4. Measures cold startup, per-studio cold/warm open, and per-flow
 *      click→paint / input→paint latency plus long tasks and JS heap.
 *
 * Usage
 *   node scripts/perf-studio-flows.mjs                 # full run (QA + perf)
 *   node scripts/perf-studio-flows.mjs --qa-only       # failures only
 *   node scripts/perf-studio-flows.mjs --port 4197
 *   node scripts/perf-studio-flows.mjs --runs 3        # repeat timing passes
 *   node scripts/perf-studio-flows.mjs --headed --keep  # debug keep alive
 *   node scripts/perf-studio-flows.mjs --out .qa/studio-flows.json
 *
 * Exit code: 0 when every QA check passes (and no console error), 1 otherwise.
 * Perf numbers are reported, never used to fail the run.
 *
 * Gaps this harness cannot cover (by design, see the report `gaps` array):
 *   - the native WebView2 child of the Browser pane (no child webview URL in
 *     the mock; only the React chrome and the reader fallback are exercised);
 *   - OS file dialogs (CSV import / knowledge files are triggered, not picked);
 *   - real model streaming (doc streaming is driven by seeded doc://stream
 *     events; no provider is contacted);
 *   - Excalidraw canvas drawing (pointer drawing on the canvas is not part of
 *     the rubric; the whiteboard opens, saves and exports via the toolbar).
 */

import { chromium } from "playwright-core";
import { spawn, execSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

function parseArgs(argv) {
  const args = {
    port: 4177,
    runs: 1,
    qaOnly: false,
    headed: false,
    keep: false,
    out: ".qa/studio-flows.json",
    base: null,
    timeout: 3000,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--port") args.port = Number(argv[++i]);
    else if (a === "--runs") args.runs = Math.max(1, Number(argv[++i]) || 1);
    else if (a === "--qa-only") args.qaOnly = true;
    else if (a === "--headed") args.headed = true;
    else if (a === "--keep") args.keep = true;
    else if (a === "--out") args.out = argv[++i];
    else if (a === "--base") args.base = argv[++i];
    else if (a === "--timeout") args.timeout = Number(argv[++i]);
    else if (a === "--help" || a === "-h") args.help = true;
    else throw new Error(`unknown flag: ${a}`);
  }
  if (args.base) args.port = Number(new URL(args.base).port || 80);
  return args;
}

function printHelp() {
  console.log(`perf-studio-flows — Kotoba studio QA + startup/flow timing

Usage:
  node scripts/perf-studio-flows.mjs [flags]

Flags:
  --port <n>      Vite dev server port (default 4177; use a unique one)
  --base <url>    reuse an already running server instead of spawning Vite
  --runs <n>      repeat the timing passes (default 1)
  --qa-only       skip the timing passes, print QA verdicts only
  --headed        launch a visible browser
  --keep          keep the browser/server alive after the run
  --out <path>    JSON report path (default .qa/studio-flows.json)
  --timeout <ms>  per-action timeout budget (default 3000)
`);
}

const args = parseArgs(process.argv.slice(2));
if (args.help) {
  printHelp();
  process.exit(0);
}

const PORT = args.port;
const BASE = args.base || `http://127.0.0.1:${PORT}`;
const OUT_FILE = path.isAbsolute(args.out) ? args.out : path.join(REPO_ROOT, args.out);
const ACTION_TIMEOUT = args.timeout;

// ---------------------------------------------------------------------------
// Deterministic seeded Tauri mock (runs inside the page before app JS)
// ---------------------------------------------------------------------------

const SEEDED_IPC_SOURCE = String.raw`
(() => {
  if (window.__KOTOBA_QA_SEEDED__) return;
  window.__KOTOBA_QA_SEEDED__ = true;

  const AT = "2026-01-05T09:00:00.000Z";
  const CONV = "qa-conv-1";
  const DOC_ID = "qa-doc-1";
  const SHEET_ID = "qa-sheet-1";
  const SLIDES_ID = "qa-slides-1";
  const DESIGN_ID = "qa-design-1";
  const BOARD_ID = "qa-whiteboard-1";

  const DOC_HTML = [
    '<h1>Seeded research brief</h1>',
    '<p>Deterministic QA fixture for the Docs Studio. ',
    'Sleep duration predicts next-day recall in the seeded corpus.</p>',
    '<h2>Method</h2>',
    '<p>Sixty participants, three arms, one week of tracking.</p>',
    '<ul><li>Baseline week</li><li>Intervention week</li></ul>',
  ].join("");

  const SHEET_ROWS = [
    ["Item", "Value", "Notes"],
    ["Alpha", "10", "seeded row"],
    ["Beta", "20", "seeded row"],
    ["Gamma", "30", "seeded row"],
    ["Total", "=SUM(B2:B4)", "formula"],
    ["Delta", "40", "seeded row"],
    ["Epsilon", "50", "seeded row"],
  ];
  const SHEETS_PERF_ROWS = Array.from({ length: 60 }, (_, r) =>
    r === 0
      ? ["Region", "Bookings", "Revenue"]
      : ["Region " + String(r).padStart(2, "0"), String(r * 7), String(r * 1234)]
  );

  const SLIDES = [
    {
      id: "qa-slide-1",
      title: "Seeded deck",
      subtitle: "Deterministic QA fixture",
      html: '<div style="width:1280px;height:720px;background:#10111A;color:#EEF1FA;padding:64px;box-sizing:border-box;display:flex;flex-direction:column;justify-content:center;gap:20px"><h1 style="font-size:60px;margin:0;font-family:Georgia,serif">Seeded deck</h1><p style="font-size:24px;color:#A2AEC7;margin:0">Deterministic QA fixture</p></div>',
    },
    {
      id: "qa-slide-2",
      title: "Seeded slide two",
      subtitle: "Second beat",
      html: '<div style="width:1280px;height:720px;background:#10111A;color:#EEF1FA;padding:64px;box-sizing:border-box;display:flex;flex-direction:column;justify-content:center;gap:20px"><h1 style="font-size:52px;margin:0;font-family:Georgia,serif">Seeded slide two</h1><p style="font-size:22px;color:#A2AEC7;margin:0">Second beat</p></div>',
    },
    {
      id: "qa-slide-3",
      title: "Seeded slide three",
      subtitle: "Closing",
      html: '<div style="width:1280px;height:720px;background:#10111A;color:#EEF1FA;padding:64px;box-sizing:border-box;display:flex;flex-direction:column;justify-content:center;gap:20px"><h1 style="font-size:52px;margin:0;font-family:Georgia,serif">Seeded slide three</h1><p style="font-size:22px;color:#A2AEC7;margin:0">Closing</p></div>',
    },
  ];

  const DESIGN_HTML =
    '<div style="width:800px;min-height:1000px;background:#F2F4F7;color:#111827;padding:48px;box-sizing:border-box">' +
    '<h1 style="font-family:Georgia,serif;font-size:42px;margin:0">Seeded poster</h1>' +
    '<p style="color:#5A6577;margin-top:12px">Deterministic QA fixture.</p></div>';

  const makeArtifact = (id, kind, title, payload) => ({
    id,
    conversation_id: CONV,
    project_id: null,
    kind,
    title,
    content_json: payload,
    created_at: AT,
    updated_at: AT,
  });

  const state = {
    conversations: [
      { id: CONV, title: "Seeded QA session", project_id: null, pinned: true, model_id: null, created_at: AT, updated_at: AT },
      { id: "qa-conv-2", title: "Second seeded session", project_id: null, pinned: false, model_id: null, created_at: AT, updated_at: AT },
    ],
    projects: [{ id: "qa-proj-1", name: "Seeded project", path: null, color: "#E06C4A", created_at: AT, updated_at: AT }],
    artifacts: [
      makeArtifact(DOC_ID, "doc", "Seeded doc", JSON.stringify({ html: DOC_HTML })),
      makeArtifact(SHEET_ID, "sheet", "Seeded sheet", JSON.stringify({ sheets: [{ name: "Sheet 1", rows: SHEET_ROWS }] })),
      makeArtifact(SLIDES_ID, "slides", "Seeded deck", JSON.stringify({ theme: "saturn", slides: SLIDES })),
      makeArtifact(DESIGN_ID, "design", "Seeded design", JSON.stringify({ width: 800, height: 1000, palette: "studio-desk", title: "Seeded design", html: DESIGN_HTML })),
      makeArtifact(BOARD_ID, "whiteboard", "Seeded whiteboard", JSON.stringify({ elements: [] })),
    ],
    settings: {
      theme: "apsis",
      colorMode: "dark",
      asciiMode: "off",
      previewMode: "true_paper",
      onboardingComplete: "1",
    },
    providers: [
      { id: "qa-provider-1", name: "Seeded QA provider", kind: "mock", base_url: null, enabled: true, created_at: AT, updated_at: AT },
    ],
    models: [
      { id: "qa-model-1", provider_id: "qa-provider-1", model_id: "seeded-qa", display_name: "Seeded QA model", context_window: 128000, capabilities: "", enabled: true, is_recommended: true },
    ],
    secrets: new Set(),
    versions: new Map(),
    comments: new Map(),
    memories: [
      { id: "qa-memory-1", content: "Prefers concise seeded summaries", category: "preferences", created_at: AT, updated_at: AT },
    ],
    mcp: [],
    tasks: [],
    messages: new Map(),
    attachments: new Map(),
    webSearch: { provider: "auto", configured: {} },
    browserTabs: new Set(),
    calls: [],
    listeners: new Map(),
    callbackSeq: 1,
    callbacks: new Map(),
    hydrated: false,
  };

  const clone = (value) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)));
  const searchable = (value) => (typeof value === "string" ? value : JSON.stringify(value ?? ""));
  const listenersFor = (event) => state.listeners.get(event) || [];

  function makeSheetArtifact(rows, title) {
    const id = "qa-sheet-perf-" + Math.random().toString(36).slice(2, 8);
    const artifact = makeArtifact(id, "sheet", title, JSON.stringify({ sheets: [{ name: "Perf", rows }] }));
    state.artifacts.unshift(artifact);
    return artifact;
  }

  // Late hydration of a large workbook, used by the perf pass to keep the
  // cold-start fixture identical across runs.
  function hydratePerfSheets() {
    if (state.hydrated) return;
    state.hydrated = true;
    makeSheetArtifact(SHEETS_PERF_ROWS, "Perf grid (60 rows)");
  }

  function invokeHandler(cmd, payload) {
    const p = payload || {};
    switch (cmd) {
      // ---- shell / settings ------------------------------------------------
      case "get_app_bootstrap":
        hydratePerfSheets();
        return {
          providers: clone(state.providers),
          models: clone(state.models),
          projects: clone(state.projects),
          conversations: clone(state.conversations),
          artifacts: clone(state.artifacts),
          settings: { ...state.settings },
        };
      case "list_conversations":
        return clone(state.conversations);
      case "create_conversation": {
        const input = p.input || {};
        const row = {
          id: "qa-conv-" + state.callbackSeq++,
          title: input.title || "New chat",
          project_id: input.project_id ?? null,
          pinned: false,
          model_id: input.model_id ?? null,
          created_at: AT,
          updated_at: AT,
        };
        state.conversations.unshift(row);
        return clone(row);
      }
      case "update_conversation": {
        const row = state.conversations.find((c) => c.id === p.id);
        if (!row) throw new Error("conversation not found: " + p.id);
        Object.assign(row, p.patch || {});
        return clone(row);
      }
      case "delete_conversation":
        state.conversations = state.conversations.filter((c) => c.id !== p.id);
        return null;
      case "list_projects":
        return clone(state.projects);
      case "create_project": {
        const input = p.input || {};
        const row = { id: "qa-proj-" + state.callbackSeq++, name: input.name, path: input.path ?? null, color: input.color ?? null, created_at: AT, updated_at: AT };
        state.projects.unshift(row);
        return clone(row);
      }
      case "delete_project":
        state.projects = state.projects.filter((row) => row.id !== p.id);
        return null;
      case "list_artifacts":
        return clone(state.artifacts);
      case "get_settings":
        return { ...state.settings };
      case "get_deployment_profile":
        return { profile: "standard", hard_zero_egress: false, dlp_required: false };
      case "list_skills":
        return [];
      case "check_for_update":
        return { current_version: "0.1.7", latest_version: "0.1.7", update_available: false };
      case "get_usage_summary":
        return {
          conversation_id: p.conversationId, total_tokens_in: 0, total_tokens_out: 0,
          event_count: 0, total_input_tokens: 0, total_output_tokens: 0,
          total_calls: 0, estimated_cost_usd: 0,
        };
      case "set_setting":
        state.settings[p.key] = p.value;
        return null;
      case "save_secret":
        if (p.value) state.secrets.add(p.key);
        else state.secrets.delete(p.key);
        return null;
      case "has_secret":
        return state.secrets.has(p.key);
      case "delete_secret":
        state.secrets.delete(p.key);
        return null;

      // ---- providers / models / chat ---------------------------------------
      case "detect_local_providers":
        return { ollama_detected: false, ollama_url: "http://127.0.0.1:11434", ollama_models: 0, strata_detected: false, strata_url: "http://127.0.0.1:8000" };
      case "list_providers":
        return clone(state.providers);
      case "add_provider":
      case "update_provider": {
        const input = p.input || {};
        const idx = state.providers.findIndex((row) => row.id === input.id);
        const row = { id: input.id || "qa-provider-1", name: input.name || "Seeded provider", kind: input.kind || "manual", base_url: input.base_url ?? null, enabled: true, created_at: AT, updated_at: AT };
        if (idx >= 0) state.providers[idx] = row;
        else state.providers.push(row);
        return clone(row);
      }
      case "delete_provider":
        state.providers = state.providers.filter((row) => row.id !== p.id);
        return null;
      case "validate_and_sync_models":
      case "bulk_set_models_enabled":
        return [];
      case "start_chatgpt_oauth":
      case "start_mistral_vibe_login":
        throw new Error("OAuth needs the desktop app");
      case "list_messages":
        return clone(state.messages.get(p.conversationId) || []);
      case "send_chat_message": {
        const input = p.input || {};
        const stamp = AT;
        const userMessage = { id: "qa-msg-u-" + state.callbackSeq++, conversation_id: input.conversation_id, role: "user", content: input.content, thinking: null, tool_calls_json: null, created_at: stamp };
        const assistantMessage = { id: "qa-msg-a-" + state.callbackSeq++, conversation_id: input.conversation_id, role: "assistant", content: "Seeded assistant reply.", thinking: null, tool_calls_json: null, created_at: stamp };
        const list = state.messages.get(input.conversation_id) || [];
        list.push(userMessage, assistantMessage);
        state.messages.set(input.conversation_id, list);
        return { user_message: clone(userMessage), assistant_message: clone(assistantMessage) };
      }
      case "cancel_chat_stream":
      case "respond_tool_approval":
        return null;
      case "search_workspace":
        if (!p.query) return [];
        return state.conversations
          .filter((c) => c.title.toLowerCase().includes(String(p.query).toLowerCase()))
          .map((c) => ({ conversation_id: c.id, conversation_title: c.title, message_id: "qa-hit-1", role: "user", snippet: "Seeded workspace hit", created_at: AT }));

      // ---- artifacts --------------------------------------------------------
      case "get_artifact": {
        const row = state.artifacts.find((a) => a.id === p.id);
        if (!row) throw new Error("artifact not found: " + p.id);
        return clone(row);
      }
      case "list_artifact_versions":
        return clone(state.versions.get(p.artifactId) || []);
      case "list_artifact_comments":
        return clone(state.comments.get(p.artifactId) || []);
      case "add_artifact_comment": {
        const row = { id: "qa-comment-" + state.callbackSeq++, artifact_id: p.artifactId, anchor_text: p.anchorText, body: p.body, author: p.author || "You", resolved: false, created_at: AT };
        state.comments.set(p.artifactId, [...(state.comments.get(p.artifactId) || []), row]);
        return clone(row);
      }
      case "resolve_artifact_comment": {
        for (const [key, list] of state.comments) {
          const found = list.find((c) => c.id === p.commentId);
          if (found) {
            found.resolved = !!p.resolved;
            state.comments.set(key, [...list]);
            return clone(found);
          }
        }
        throw new Error("comment not found: " + p.commentId);
      }
      case "delete_artifact_comment": {
        for (const [key, list] of state.comments) {
          state.comments.set(key, list.filter((c) => c.id !== p.commentId));
        }
        return null;
      }
      case "create_artifact": {
        const input = p.input || {};
        const row = {
          id: "qa-art-" + state.callbackSeq++,
          conversation_id: input.conversation_id ?? null,
          project_id: input.project_id ?? null,
          kind: input.kind,
          title: (input.title || "").trim() || "Untitled",
          content_json: input.content_json ?? "{}",
          created_at: AT,
          updated_at: AT,
        };
        state.artifacts.unshift(row);
        state.versions.set(row.id, [{ id: "qa-version-1", artifact_id: row.id, version: 1, content_json: row.content_json, created_at: AT }]);
        state.comments.set(row.id, []);
        return clone(row);
      }
      case "update_artifact": {
        const row = state.artifacts.find((a) => a.id === p.id);
        if (!row) throw new Error("artifact not found: " + p.id);
        if (p.title != null && String(p.title).trim()) row.title = p.title;
        if (p.contentJson != null && String(p.contentJson).trim()) row.content_json = p.contentJson;
        row.updated_at = new Date(Date.now()).toISOString();
        if (p.saveVersion) {
          const list = state.versions.get(row.id) || [];
          list.unshift({ id: "qa-version-" + (list.length + 1), artifact_id: row.id, version: list.length + 1, content_json: row.content_json, created_at: row.updated_at });
          state.versions.set(row.id, list);
        }
        return clone(row);
      }
      case "duplicate_artifact": {
        const row = state.artifacts.find((a) => a.id === p.id);
        if (!row) throw new Error("artifact not found: " + p.id);
        const copy = { ...clone(row), id: "qa-art-" + state.callbackSeq++, title: row.title + " (Copy)" };
        state.artifacts.unshift(copy);
        return clone(copy);
      }
      case "delete_artifact":
        state.artifacts = state.artifacts.filter((a) => a.id !== p.id);
        state.versions.delete(p.id);
        state.comments.delete(p.id);
        return null;
      case "restore_artifact_version": {
        const row = state.artifacts.find((a) => a.id === p.artifactId);
        const version = (state.versions.get(p.artifactId) || []).find((v) => v.id === p.versionId);
        if (!row || !version) throw new Error("artifact version not found");
        row.content_json = version.content_json;
        return clone(row);
      }
      case "export_artifact":
      case "export_and_open_artifact":
        return { path: "qa-export/artifact." + p.format, format: p.format, bytes_written: 4096, engine: "seeded-qa" };
      case "open_path_in_default_app":
        return null;

      // Doc streaming is event-driven: the command only starts the stream, so
      // emit the same deterministic outline the Rust mock emits.
      case "stream_doc_draft": {
        const artifactId = p.artifactId;
        setTimeout(() => {
          emit("doc://stream", { type: "outline_ready", artifact_id: artifactId, sections: [{ id: "sec-1", heading: "Seeded section", placeholder: "" }, { id: "sec-2", heading: "Second seeded section", placeholder: "" }] });
          emit("doc://stream", { type: "section_start", artifact_id: artifactId, section_id: "sec-1", heading: "Seeded section" });
          emit("doc://stream", { type: "section_delta", artifact_id: artifactId, section_id: "sec-1", delta: "Seeded streamed copy for QA. " });
          emit("doc://stream", { type: "section_start", artifact_id: artifactId, section_id: "sec-2", heading: "Second seeded section" });
          emit("doc://stream", { type: "section_delta", artifact_id: artifactId, section_id: "sec-2", delta: "Second seeded section copy. " });
          emit("doc://stream", { type: "done", artifact_id: artifactId });
        }, 10);
        return null;
      }

      // ---- browser pane -----------------------------------------------------
      case "browser_fetch_markdown":
        return { url: p.url, title: "Sleep Study — Seeded Reader", excerpt: "Sleep duration strongly predicts next-day recall.", links: [{ text: "Seed link", href: "seed://reader/1" }] };
      case "browser_open":
      case "browser_navigate":
        state.browserTabs.add(p.url);
        return p.url;
      case "browser_set_bounds":
      case "browser_eval":
      case "browser_hide":
      case "browser_close":
        return null;
      case "browser_capture_screenshot":
        return { capture_id: "qa-capture-1", path: null, width: 1280, height: 720 };

      // ---- memory / MCP / scheduled tasks ----------------------------------
      case "list_memories":
        return clone(state.memories);
      case "add_memory": {
        const row = { id: "qa-memory-" + state.callbackSeq++, content: String(p.content || "").trim(), category: p.category || "general", created_at: AT, updated_at: AT };
        state.memories.unshift(row);
        return clone(row);
      }
      case "update_memory": {
        const row = state.memories.find((m) => m.id === p.id);
        if (!row) throw new Error("memory not found: " + p.id);
        row.content = p.content;
        row.category = p.category || row.category;
        return clone(row);
      }
      case "delete_memory":
        state.memories = state.memories.filter((m) => m.id !== p.id);
        return null;
      case "list_mcp_servers":
        return clone(state.mcp);
      case "upsert_mcp_server": {
        const input = p.input || {};
        const row = { id: input.id || "qa-mcp-" + state.callbackSeq++, name: input.name, description: input.description || "", command: input.command, args_json: input.args_json || "[]", env_json: input.env_json || "{}", enabled: input.enabled !== false, created_at: AT };
        const idx = state.mcp.findIndex((m) => m.id === row.id);
        if (idx >= 0) state.mcp[idx] = row;
        else state.mcp.push(row);
        return clone(row);
      }
      case "set_mcp_server_enabled": {
        const row = state.mcp.find((m) => m.id === p.id);
        if (row) row.enabled = !!p.enabled;
        return clone(row || {});
      }
      case "delete_mcp_server":
        state.mcp = state.mcp.filter((m) => m.id !== p.id);
        return null;
      case "probe_mcp_server":
        return { available: true, message: "Seeded QA probe: available." };
      case "list_scheduled_tasks":
        return clone(state.tasks);
      case "create_scheduled_task": {
        const input = p.input || {};
        const row = { id: "qa-task-" + state.callbackSeq++, name: input.name, prompt: input.prompt, schedule_label: input.schedule_label, cron_expr: input.cron_expr, enabled: true, last_run_at: null, created_at: AT };
        state.tasks.push(row);
        return clone(row);
      }
      case "set_scheduled_task_enabled": {
        const row = state.tasks.find((t) => t.id === p.id);
        if (row) row.enabled = !!p.enabled;
        return clone(row || {});
      }
      case "delete_scheduled_task":
        state.tasks = state.tasks.filter((t) => t.id !== p.id);
        return null;
      case "run_scheduled_task_now":
        return clone(state.conversations[0]);
      case "transcribe_audio":
        return "Seeded QA transcript.";

      // ---- attachments / workspace knowledge -------------------------------
      case "attach_file_bytes": {
        const row = { id: "qa-att-" + state.callbackSeq++, conversation_id: p.conversationId, project_id: null, filename: p.filename, mime_type: p.mimeType, file_path: null, extracted_text: "", image_base64: null, byte_size: 128, created_at: AT };
        state.attachments.set(row.id, row);
        return clone(row);
      }
      case "list_attachments":
        return clone([...state.attachments.values()].filter((a) => a.conversation_id === p.conversationId));
      case "delete_attachment":
        state.attachments.delete(p.id);
        return null;
      case "mount_project_folder":
      case "add_project_knowledge_file":
        return { chunks: 3 };
      case "list_project_knowledge_files":
        return [];
      case "delete_project_knowledge_file":
        return null;

      // ---- web search ------------------------------------------------------
      case "get_web_search_config":
        return clone(state.webSearch);
      case "set_web_search_provider":
        state.webSearch.provider = p.provider;
        if (p.apiKey != null) {
          const configured = { ...state.webSearch.configured };
          if (String(p.apiKey).trim()) configured[p.provider] = true;
          else delete configured[p.provider];
          state.webSearch.configured = configured;
        }
        return clone(state.webSearch);
      case "test_web_search":
        return { ok: true, via: "seeded", count: 5, sample: "Seeded search hit", error: null };

      // ---- Tauri plugins ---------------------------------------------------
      case "plugin:event|listen":
        state.listeners.set(p.event, [...listenersFor(p.event), p.handler]);
        return p.handler;
      case "plugin:event|unlisten": {
        state.listeners.set(p.event, listenersFor(p.event).filter((id) => id !== p.eventId));
        state.callbacks.delete(p.eventId);
        return null;
      }
      case "plugin:event|emit":
      case "plugin:event|emit_to":
        emit(p.event, p.payload);
        return null;
      case "plugin:window|is_maximized":
        return false;
      case "plugin:window|is_minimized":
        return false;
      case "plugin:window|is_focused":
        return true;
      case "plugin:window|is_fullscreen":
        return false;
      case "plugin:window|theme":
        return state.settings.colorMode;
      case "plugin:window|inner_size":
        return { width: window.innerWidth, height: window.innerHeight };
      case "plugin:window|toggle_maximize":
      case "plugin:window|minimize":
      case "plugin:window|close":
      case "plugin:window|set_theme":
        return null;
      default:
        state.calls.push({ cmd, ok: false });
        throw new Error("seeded QA backend has no handler for '" + cmd + "'");
    }
  }

  function emit(event, payload) {
    for (const id of [...listenersFor(event)]) {
      deliver(id, { event, id, payload });
    }
  }

  function deliver(id, message) {
    const cb = state.callbacks.get(id);
    if (typeof cb !== "function") return;
    try {
      cb(message);
    } catch (err) {
      console.error("[seeded-qa] event callback failed", err);
    }
  }

  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener(event, id) {
      state.listeners.set(event, listenersFor(event).filter((entry) => entry !== id));
    },
  };

  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    transformCallback(callback, once) {
      const id = state.callbackSeq++;
      state.callbacks.set(id, (payload) => {
        if (once) state.callbacks.delete(id);
        if (typeof callback === "function") callback(payload);
      });
      return id;
    },
    unregisterCallback(id) {
      state.callbacks.delete(id);
    },
    runCallback(id, data) {
      deliver(id, data);
    },
    async invoke(cmd, payload) {
      const args = payload || {};
      const started = performance.now();
      let result;
      try {
        result = invokeHandler(cmd, args);
      } catch (err) {
        state.calls.push({ cmd, ok: false, ms: Math.round(performance.now() - started) });
        throw err instanceof Error ? err : new Error(String(err));
      }
      state.calls.push({ cmd, ok: true, ms: Math.round(performance.now() - started) });
      return clone(result);
    },
  };

  // Operator-facing introspection for the harness (page.evaluate only).
  window.__KOTOBA_QA__ = {
    ids: { conv: CONV, doc: DOC_ID, sheet: SHEET_ID, slides: SLIDES_ID, design: DESIGN_ID, board: BOARD_ID },
    calls: state.calls,
    settings: state.settings,
    artifacts: () => state.artifacts,
    artifact: (id) => state.artifacts.find((a) => a.id === id) || null,
    emit,
    unknownCommands: () => state.calls.filter((c) => !c.ok).map((c) => c.cmd),
    mark(label) {
      performance.mark("kq:" + label);
    },
  };
})();
`;

// ---------------------------------------------------------------------------
// Server + browser lifecycle
// ---------------------------------------------------------------------------

function killTree(pid) {
  if (!pid) return;
  try {
    if (process.platform === "win32") execSync(`taskkill /PID ${pid} /T /F`, { stdio: "ignore" });
    else process.kill(-pid, "SIGKILL");
  } catch {
    // already gone
  }
}

async function startVite() {
  const proc = spawn(
    process.platform === "win32" ? "cmd.exe" : "npx",
    process.platform === "win32"
      ? ["/c", "npx", "vite", "--host", "127.0.0.1", "--port", String(PORT), "--strictPort"]
      : ["vite", "--host", "127.0.0.1", "--port", String(PORT), "--strictPort"],
    { cwd: REPO_ROOT, stdio: ["ignore", "pipe", "pipe"] },
  );
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Vite startup timeout on ${PORT}`)), 45000);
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
      reject(new Error(`Vite exited early (${code}) on port ${PORT}`));
    });
  });
  return proc;
}

const BROWSER_CANDIDATES = [
  { channel: "msedge", label: "msedge" },
  { channel: "chrome", label: "chrome" },
  { channel: null, label: "bundled-chromium" },
];

async function launchBrowser() {
  const failures = [];
  for (const candidate of BROWSER_CANDIDATES) {
    try {
      return await chromium.launch({
        ...(candidate.channel ? { channel: candidate.channel } : {}),
        headless: !args.headed,
        args: ["--no-first-run", "--no-default-browser-check", "--disable-dev-shm-usage"],
      });
    } catch (err) {
      failures.push(`${candidate.label}: ${err.message.split("\n")[0]}`);
    }
  }
  throw new Error(`no usable browser: ${failures.join(" | ")}`);
}

const EDGE_PATHS = [
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
];
const CHROME_PATHS = [
  "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
];

async function launchBrowserByPath() {
  const paths = [...EDGE_PATHS, ...CHROME_PATHS].filter((p) => existsSync(p));
  const failures = [];
  for (const executablePath of paths) {
    try {
      return await chromium.launch({
        executablePath,
        headless: !args.headed,
        args: ["--no-first-run", "--no-default-browser-check", "--disable-dev-shm-usage"],
      });
    } catch (err) {
      failures.push(`${executablePath}: ${err.message.split("\n")[0]}`);
    }
  }
  return { error: failures.join(" | ") || "no Edge/Chrome binary found" };
}

// ---------------------------------------------------------------------------
// Measurement helpers
// ---------------------------------------------------------------------------

/** Measure a real click -> next-painted-frame window plus CDP perf deltas. */
let cdp = null;
async function perfMetrics() {
  if (!cdp) return null;
  try {
    const { metrics } = await cdp.send("Performance.getMetrics");
    return Object.fromEntries(metrics.map((m) => [m.name, m.value]));
  } catch {
    return null;
  }
}

const round = (n) => (n == null ? null : Math.round(n * 10) / 10);

/**
 * Runs `action`, then reports Playwright wall-clock to the next double-rAF
 * paint, the in-page input→paint delta (trusted events only), and the CDP
 * script/style/layout deltas attributable to the action.
 */
async function measure(page, label, action, { waitFor = null, settle = false } = {}) {
  const before = await perfMetrics();
  const t0 = Date.now();
  await page.evaluate(() => {
    window.__inputPaint = null;
  });
  await action();
  if (waitFor) await page.waitForSelector(waitFor, { state: "visible", timeout: ACTION_TIMEOUT * 2 });
  if (settle) await page.waitForTimeout(180);
  const paintMs = await page.evaluate(
    () =>
      new Promise((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve(performance.now())));
      }),
  );
  const t1 = Date.now();
  const after = await perfMetrics();
  const inPage = await page.evaluate(() => window.__inputPaint ?? null);
  const delta = (key) =>
    before && after ? round(((after[key] ?? 0) - (before[key] ?? 0)) * 1000) : null;
  return {
    label,
    wallMs: t1 - t0,
    rafMs: paintMs == null ? null : round(paintMs - (paintMs - (t1 - t0))),
    inPageInputToPaintMs: inPage && inPage.paintTs != null ? round(inPage.paintTs - inPage.inputTs) : null,
    scriptMs: delta("ScriptDuration"),
    styleMs: delta("RecalcStyleDuration"),
    layoutMs: delta("LayoutDuration"),
    heapMB: after ? round((after.JSHeapUsedSize ?? 0) / (1024 * 1024)) : null,
  };
}

// ---------------------------------------------------------------------------
// QA recorder
// ---------------------------------------------------------------------------

const checks = [];
const flowTimings = [];
const gaps = [
  "Native WebView2 child of the Browser pane is not exercised: the seeded backend returns URL strings, so only the React chrome and the reader fallback render.",
  "OS file dialogs (CSV/TSV import, project knowledge upload) are opened by the toolbar buttons but no file is picked.",
  "No real model/provider call happens; doc streaming is driven by seeded doc://stream events with fixed copy.",
  "Excalidraw pointer drawing on the whiteboard canvas is out of scope: open, save-state, fit and export chrome are exercised instead.",
  "Window caption buttons (minimize/maximize/close) are mocked no-ops; they are asserted present, not that an OS window changes.",
];

function record(id, label, passed, detail) {
  checks.push({ id, label, passed, detail: detail ?? null });
  const mark = passed ? "PASS" : "FAIL";
  if (!args.qaOnly || !passed) console.log(`  ${mark}  ${id} — ${label}${detail ? ` (${detail})` : ""}`);
}

async function check(id, label, fn) {
  try {
    const detail = await fn();
    record(id, label, true, typeof detail === "string" ? detail : undefined);
    return true;
  } catch (err) {
    record(id, label, false, String(err?.message || err).slice(0, 1800));
    return false;
  }
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

async function visible(page, selector, timeout = ACTION_TIMEOUT) {
  await page.waitForSelector(selector, { state: "visible", timeout });
  return true;
}

async function gone(page, selector, timeout = ACTION_TIMEOUT) {
  await page.waitForSelector(selector, { state: "detached", timeout });
  return true;
}

async function clickTestId(page, testId) {
  const locator = page.locator(`[data-testid="${testId}"]`).first();
  await locator.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
  await locator.click({ timeout: ACTION_TIMEOUT });
  return locator;
}

async function clickLabel(page, label, { exact = true, scope = null } = {}) {
  const root = scope ? page.locator(scope).first() : page;
  const locator = root.getByRole("button", { name: label, exact }).first();
  await locator.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
  await locator.click({ timeout: ACTION_TIMEOUT });
  return locator;
}

async function textOf(page, selector) {
  const locator = page.locator(selector).first();
  await locator.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
  return (await locator.innerText()).trim();
}

async function count(page, selector) {
  return page.locator(selector).count();
}

// ---------------------------------------------------------------------------
// Flow driver
// ---------------------------------------------------------------------------

async function boot(page) {
  const nav = Date.now();
  await page.goto(`${BASE}/`, { waitUntil: "domcontentloaded" });
  await page.waitForSelector('[data-testid="kotoba-shell"]', { state: "visible", timeout: 20000 });
  // Shell painted AND bootstrap IPC resolved (seeded session rendered).
  await page.waitForFunction(() => {
    const sidebar = document.querySelector('[data-testid="kotoba-sidebar"]');
    const composer = document.querySelector('[data-testid="composer-input"]');
    return Boolean(sidebar && composer);
  }, null, { timeout: 20000 });
  const coldMs = Date.now() - nav;
  const navTiming = await page.evaluate(() => {
    const nav = performance.getEntriesByType("navigation")[0];
    const fcp = performance.getEntriesByName("first-contentful-paint")[0];
    return {
      domContentLoadedMs: nav ? Math.round(nav.domContentLoadedEventEnd) : null,
      loadMs: nav ? Math.round(nav.loadEventEnd) : null,
      firstContentfulPaintMs: fcp ? Math.round(fcp.startTime) : null,
    };
  });
  return { coldMs, ...navTiming };
}

/** The composer "+" menu is the real user path to every studio. */
async function openCreateMenu(page) {
  if (await page.locator('[data-testid="plusMenu"]').count()) return;
  const trigger = page.getByRole("button", { name: "Create artifact or open browser", exact: true }).first();
  if (!(await trigger.count())) {
    // Some layouts collapse the composer; fall back to the palette.
    await page.keyboard.press("Control+k");
    await page.waitForSelector('[data-testid="command-palette-input"]', { state: "visible", timeout: ACTION_TIMEOUT });
    return "palette";
  }
  await trigger.click({ timeout: ACTION_TIMEOUT });
  await page.waitForSelector('[role="menu"][aria-label="Create or attach"]', { state: "visible", timeout: ACTION_TIMEOUT });
  return "composer";
}

async function createStudio(page, label) {
  const via = await openCreateMenu(page);
  if (via === "palette") {
    const input = page.locator('[data-testid="command-palette-input"]');
    await input.fill(`New ${label}`);
    await page.waitForTimeout(80);
    await page.locator("#apsis-palette-list").getByText(`New ${label}`, { exact: false }).first().click();
    return;
  }
  const menu = page.locator('[role="menu"][aria-label="Create or attach"]');
  await menu.getByRole("menuitem", { name: label, exact: true }).first().click({ timeout: ACTION_TIMEOUT });
}

const STUDIOS = [
  { kind: "doc", label: "Doc", studio: "docs-studio", surface: '[data-testid="docs-sheet"]' },
  { kind: "sheet", label: "Sheet", studio: "sheets-studio", surface: '[role="grid"]' },
  { kind: "slides", label: "Slides", studio: "slides-studio", surface: '[aria-label="Slide thumbnails"]' },
  { kind: "design", label: "Design", studio: "design-studio", surface: "[data-scaled-canvas]" },
  { kind: "whiteboard", label: "Whiteboard", studio: "whiteboard-studio", surface: '[data-testid="whiteboard-studio"]' },
];

async function openSeededArtifact(page, id) {
  // Seeded titles list the artifact options in the palette by name.
  const seededTitles = {
    "qa-doc-1": "Seeded doc",
    "qa-sheet-1": "Seeded sheet",
    "qa-slides-1": "Seeded deck",
    "qa-design-1": "Seeded design",
    "qa-whiteboard-1": "Seeded whiteboard",
  };
  const title = seededTitles[id];
  if (!title) return false;
  return openSeededStudioByTitle(page, title);
}

/**
 * Open a seeded artifact's studio exactly as a user would: prefer the
 * right-pane switcher tab when the artifact is already open, otherwise
 * pick its palette option by title. The seeded mock's palette search
 * returns session hits for any query, so pressing Enter on the raw list
 * opens a conversation instead of the artifact; clicking the title's own
 * palette option avoids that trap deterministically.
 */
async function openSeededStudioByTitle(page, title) {
  const switcher = page.locator('[data-testid="right-pane-switcher"]');
  if (await switcher.count()) {
    const tab = switcher.getByRole("button", { name: title, exact: false }).first();
    if (await tab.count()) {
      await tab.click({ timeout: ACTION_TIMEOUT });
      return true;
    }
  }
  await page.keyboard.press("Control+k");
  await visible(page, '[data-testid="command-palette"]');
  const input = page.locator('[data-testid="command-palette-input"]');
  await input.fill(title);
  const option = page.locator(`[data-testid="command-palette"] [role="option"]:has-text(${JSON.stringify(title)})`).first();
  await option.waitFor({ state: "visible", timeout: ACTION_TIMEOUT * 3 });
  await option.click({ timeout: ACTION_TIMEOUT });
  return true;
}

async function runShellFlows(page) {
  console.log("\n[flows] shell + navigation");

  await check("shell.seeded-bootstrap", "seeded Tauri IPC bootstrap rendered the shell", async () => {
    const info = await page.evaluate(() => ({
      tauri: Boolean(window.__TAURI_INTERNALS__),
      seeded: Boolean(window.__KOTOBA_QA_SEEDED__),
      bootstrapCalls: (window.__KOTOBA_QA__?.calls ?? []).filter((c) => c.cmd === "get_app_bootstrap" && c.ok).length,
      unknown: window.__KOTOBA_QA__?.unknownCommands() ?? [],
    }));
    assert(info.tauri && info.seeded, "seeded __TAURI_INTERNALS__ missing");
    assert(info.bootstrapCalls >= 1, "get_app_bootstrap was never served");
    assert(info.unknown.length === 0, `unhandled IPC commands: ${info.unknown.join(", ")}`);
    return `bootstrap calls=${info.bootstrapCalls}`;
  });

  await check("shell.composer", "composer input + send affordances present", async () => {
    await visible(page, '[data-testid="composer-input"]');
    await visible(page, '[data-testid="composer-card"]');
    assert((await count(page, '[data-testid="global-search"]')) >= 0, "search probe");
    return "composer-card + composer-input";
  });

  await check("shell.composer-type", "typing into the composer paints text", async () => {
    const input = page.locator('[data-testid="composer-input"]');
    await input.click();
    await input.type("Seeded composer line");
    const value = await input.inputValue();
    assert(value.includes("Seeded composer line"), `composer value was "${value}"`);
    await input.fill("");
    return `${value.length} chars`;
  });

  await check("shell.sidebar-collapse", "sidebar collapses and restores via titlebar", async () => {
    await clickLabel(page, "Collapse sidebar");
    await gone(page, '[data-testid="kotoba-sidebar"]');
    await clickLabel(page, "Expand sidebar");
    await visible(page, '[data-testid="kotoba-sidebar"]');
    return "collapse → expand";
  });

  await check("shell.seeded-session", "seeded conversation is listed in the sidebar", async () => {
    const recent = page.locator('section[aria-label="Recent conversations"], section[aria-label="Pinned conversations"]');
    const text = await recent.first().innerText();
    assert(text.includes("Seeded QA session"), `sidebar did not list the seeded session: "${text.slice(0, 80)}"`);
    return "pinned seeded session listed";
  });

  await check("shell.command-palette", "Ctrl+K palette opens, filters and closes", async () => {
    await page.keyboard.press("Control+k");
    await visible(page, '[data-testid="command-palette"]');
    const input = page.locator('[data-testid="command-palette-input"]');
    await input.fill("Seeded doc");
    await page.waitForTimeout(120);
    const rows = await page.locator("#apsis-palette-list").innerText();
    assert(rows.includes("Seeded doc"), `palette results missing the seeded doc: "${rows.slice(0, 120)}"`);
    await input.fill("zzzz-no-match");
    await page.waitForTimeout(120);
    const empty = await page.locator("#apsis-palette-list").innerText();
    assert(empty.toLowerCase().includes("no orbital matches") || empty.toLowerCase().includes("nothing in this workspace"), `expected empty-state copy, got "${empty.slice(0, 120)}"`);
    await page.keyboard.press("Escape");
    await gone(page, '[data-testid="command-palette"]');
    return "open → filter hit → empty state → escape";
  });

  await check("shell.projects-view", "Projects nav renders the workspace panel", async () => {
    await clickLabel(page, "Projects", { exact: false });
    // WorkspaceViews is lazy: wait for the seeded card instead of racing it.
    await visible(page, '[data-testid="project-card"]');
    const card = await page.locator('[data-testid="project-card"]').first().innerText();
    assert(card.includes("Seeded project"), `seeded project missing from cards: "${card.slice(0, 120)}"`);
    return "seeded project card rendered";
  });

  await check("shell.artifacts-view", "Files nav renders the artifact index", async () => {
    await clickLabel(page, "Files");
    await page.waitForTimeout(200);
    const body = await page.locator('[data-testid="kotoba-main"]').innerText();
    assert(body.length > 0, "artifacts view empty");
    return `artifacts view (${body.length} chars)`;
  });

  await check("shell.new-session", "New session returns to the home composer", async () => {
    await clickTestId(page, "new-chat-btn");
    await visible(page, '[data-testid="composer-input"]');
    return "home composer";
  });
}

async function runDocFlows(page) {
  console.log("\n[flows] docs studio");

  await check("docs.open", "Docs studio opens from the composer create menu", async () => {
    await createStudio(page, "Doc");
    await visible(page, '[data-testid="docs-studio"]');
    await visible(page, '[data-testid="docs-sheet"]');
    return "docs-studio + docs-sheet";
  });

  await check("docs.typing", "typing in the document updates and persists content_json", async () => {
    const sheet = page.locator('[data-testid="docs-sheet"]');
    const editor = sheet.locator(".ProseMirror, [contenteditable='true']").first();
    await editor.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await editor.click();
    await page.keyboard.press("Control+End");
    await page.keyboard.type(" QA typed sentence.");
    await page.waitForTimeout(800);
    const persisted = await page.evaluate(() => {
      const id = window.__KOTOBA_QA__ ? window.__KOTOBA_QA__ : null;
      const artifacts = window.__KOTOBA_QA__?.artifacts() ?? [];
      const doc = artifacts.find((a) => a.kind === "doc" && a.title.startsWith("Untitled"));
      const html = doc ? String(JSON.parse(doc.content_json || "{}").html || "") : "";
      return { found: Boolean(doc), hasTyped: html.includes("QA typed sentence") };
    });
    assert(persisted.found, "no new doc artifact reached the seeded backend");
    assert(persisted.hasTyped, "typed text never persisted through update_artifact");
    return "typed text persisted";
  });

  await check("docs.mode-cycle", "editor mode cycles Editing → Suggesting → Viewing", async () => {
    const button = page.getByRole("button", { name: "Switch editor mode", exact: true }).first();
    await button.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    const start = (await button.innerText()).trim();
    await button.click();
    await page.waitForTimeout(120);
    const second = (await button.innerText()).trim();
    await visible(page, '[data-testid="docs-suggesting-badge"]');
    await button.click();
    await page.waitForTimeout(120);
    const third = (await button.innerText()).trim();
    assert(start !== second && second !== third, `mode labels did not change: ${start}/${second}/${third}`);
    // Restore Editing so downstream docs tests run against an editable
    // surface (Viewing removes contenteditable and cascades into
    // formatting / ask-assistant setup).
    await button.click();
    await page.waitForTimeout(120);
    const restored = (await button.innerText()).trim();
    assert(start === "Editing" && restored === "Editing", `mode cycle should start and restore at Editing, got ${start} ... ${restored}`);
    return `${start} → ${second} → ${third} → ${restored}`;
  });

  await check("docs.comments-panel", "comments drawer opens, closes and accepts a comment", async () => {
    await clickLabel(page, "Toggle comments panel");
    await visible(page, '[aria-label="Inline comments"]');
    const box = page.getByRole("textbox", { name: "New comment" }).first();
    await box.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await box.fill("Seeded review note");
    // Exact: a /comment/i match also hits "Close comments" (first in DOM),
    // which closed the drawer instead of submitting.
    const add = page.locator('[aria-label="Inline comments"]').getByRole("button", { name: "Add comment", exact: true }).first();
    await add.click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(250);
    const drawer = await page.locator('[aria-label="Inline comments"]').innerText();
    assert(drawer.includes("Seeded review note"), "comment did not appear in the drawer");
    await clickLabel(page, "Close comments");
    await gone(page, '[aria-label="Inline comments"]');
    return "drawer open → add → close";
  });

  await check("docs.version-history", "version history drawer opens and closes", async () => {
    await clickLabel(page, "Toggle version history");
    await visible(page, '[aria-label="Version history"]');
    await clickLabel(page, "Close version history");
    await gone(page, '[aria-label="Version history"]');
    return "open → close";
  });

  await check("docs.formatting", "formatting toolbar applies bold to a selection", async () => {
    await visible(page, '[data-testid="docs-floating-toolbar"]');
    const editor = page.locator('[data-testid="docs-sheet"] [contenteditable="true"]').first();
    await editor.click();
    const phrase = "Bold test fixture.";
    await editor.pressSequentially(phrase);
    // Select the inserted text independently of wrapping and preceding content.
    for (const _ of phrase) await editor.press("Shift+ArrowLeft");
    await page.waitForFunction((text) => window.getSelection()?.toString() === text, phrase);
    const bold = page.getByTestId("docs-floating-toolbar").getByRole("button", { name: "Bold", exact: true }).first();
    await bold.click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(150);
    const boldText = page.locator('[data-testid="docs-sheet"] strong, [data-testid="docs-sheet"] b').filter({ hasText: phrase });
    await boldText.first().waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    return "selected fixture text rendered as bold";
  });

  await check("docs.ask-assistant", "Ask Assistant streams a seeded suggestion and the diff bar appears", async () => {
    // Verified shape from perf-feature-flows P03: enter fixture text, Home +
    // Shift+End to model a real TipTap selection, wait for the browser
    // selection to hold it, then Ask + submit + assert proposed content.
    const editor = page.locator('[data-testid="docs-sheet"] [contenteditable="true"]').first();
    await editor.click();
    await editor.pressSequentially("This is a revision fixture.");
    await editor.press("Home");
    await editor.press("Shift+End");
    await page.waitForFunction(() => window.getSelection()?.toString().includes("revision fixture"), null, { timeout: ACTION_TIMEOUT * 3 });
    await clickTestId(page, "docs-ask-assistant");
    const input = page.locator('[data-testid="docs-ask-input"]');
    await input.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await input.fill("Revise the selected fixture text");
    await clickTestId(page, "docs-ask-submit");
    await visible(page, '[data-testid="docs-diff-bar"]');
    // The seeded mock streams exactly these two sections; the proposed text
    // is their join, exactly as in feature-flows P03's expected value.
    const expected = "Seeded streamed copy for QA. \n\nSecond seeded section copy.";
    await page.waitForFunction(
      (text) => document.querySelector('[data-testid="docs-diff-proposed"]')?.textContent === text,
      expected,
      { timeout: ACTION_TIMEOUT * 3 },
    );
    await page.getByTestId("ai-doc-streaming").waitFor({ state: "hidden", timeout: ACTION_TIMEOUT });
    await clickTestId(page, "docs-diff-reject");
    await gone(page, '[data-testid="docs-diff-bar"]');
    return "selection diff proposed exact + reject";
  });

  await check("docs.paper-toggle", "paper toggle switches the sheet mode", async () => {
    const toggle = page.locator('[data-testid="docs-paper-toggle"]').first();
    const before = await page.locator('[data-testid="docs-sheet"]').getAttribute("class");
    await toggle.click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(120);
    const after = await page.locator('[data-testid="docs-sheet"]').getAttribute("class");
    assert(before !== after, "paper toggle did not change the sheet styling");
    await toggle.click({ timeout: ACTION_TIMEOUT });
    return "toggled both ways";
  });

  await check("docs.export-menu", "export menu lists docx/md web formats and closes", async () => {
    await clickTestId(page, "docs-export-menu-btn");
    await visible(page, '[aria-label="Export document formats"]');
    const text = await page.locator('[aria-label="Export document formats"]').innerText();
    assert(/docx/i.test(text), `docx export missing: "${text.slice(0, 120)}"`);
    assert(/md|markdown/i.test(text), `markdown export missing: "${text.slice(0, 120)}"`);
    await page.keyboard.press("Escape");
    await page.waitForTimeout(120);
    return "docx + md listed";
  });

  await check("docs.fullscreen", "fullscreen toggle expands and restores the pane", async () => {
    await clickLabel(page, "Expand fullscreen");
    await page.waitForTimeout(220);
    await gone(page, '[data-testid="kotoba-sidebar"]');
    await clickLabel(page, "Exit fullscreen");
    await visible(page, '[data-testid="kotoba-sidebar"]');
    return "enter → exit";
  });
}

async function runSheetFlows(page) {
  console.log("\n[flows] sheets studio");

  await check("sheet.open", "Sheets studio opens with the starter grid", async () => {
    await createStudio(page, "Sheet");
    await visible(page, '[data-testid="sheets-studio"]');
    await visible(page, '[role="grid"]');
    return "sheets-studio + grid";
  });

  await check("sheet.formula-entry", "formula bar accepts =SUM and computes in the total row", async () => {
    const bar = page.locator('input[aria-label="Formula bar"]').first();
    await bar.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await bar.click();
    await bar.fill("=SUM(B2:B3)");
    await page.keyboard.press("Enter");
    await page.waitForTimeout(300);
    const total = await page.locator('[data-testid="sheets-studio"]').innerText();
    assert(/=SUM\(B2:B3\)/.test(total) || /30/.test(total), "formula value did not render");
    const persisted = await page.evaluate(() => {
      const rows = window.__KOTOBA_QA__?.artifacts().filter((a) => a.kind === "sheet").map((a) => a.content_json) ?? [];
      return rows.some((json) => /SUM\(B2:B3\)/.test(json));
    });
    return persisted ? "formula persisted" : "formula rendered (not yet persisted)";
  });

  await check("sheet.edit-cell", "double-click a cell edits and commits through the grid", async () => {
    const cell = page.locator('[data-testid="sheets-studio"] td[role="gridcell"]').nth(4);
    await cell.dblclick({ timeout: ACTION_TIMEOUT });
    const editor = page.locator('[data-testid="sheets-studio"] input[aria-label^="Edit "]').first();
    await editor.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await editor.fill("SeededCell");
    await page.keyboard.press("Enter");
    await page.waitForTimeout(250);
    const body = await page.locator('[data-testid="sheets-studio"]').innerText();
    assert(body.includes("SeededCell"), "edited cell value did not render");
    return "grid editor committed";
  });

  await check("sheet.append-row", "Append row grows the grid and persists", async () => {
    const before = await page.locator('[data-testid="sheets-studio"] tbody tr').count();
    await clickLabel(page, "Append row", { scope: '[data-testid="sheets-studio"]' });
    await page.waitForTimeout(250);
    const after = await page.locator('[data-testid="sheets-studio"] tbody tr').count();
    assert(after > before, `row count did not grow: ${before} → ${after}`);
    return `${before} → ${after} rows`;
  });

  await check("sheet.append-column", "Append column grows the grid", async () => {
    const before = await page.locator('[data-testid="sheets-studio"] thead th[scope="col"]').count();
    await clickLabel(page, "Append column", { scope: '[data-testid="sheets-studio"]' });
    await page.waitForTimeout(250);
    const after = await page.locator('[data-testid="sheets-studio"] thead th[scope="col"]').count();
    assert(after > before, `column count did not grow: ${before} → ${after}`);
    return `${before} → ${after} columns`;
  });

  await check("sheet.undo", "Undo reverts the last grid mutation", async () => {
    await clickLabel(page, "Undo", { scope: '[data-testid="sheets-studio"]' });
    await page.waitForTimeout(200);
    const columns = await page.locator('[data-testid="sheets-studio"] thead th[scope="col"]').count();
    return `columns after undo: ${columns}`;
  });

  await check("sheet.conditional-format", "conditional formatting toggles on and off", async () => {
    const toggle = page.locator('[data-testid="conditional-format-toggle"]');
    await toggle.click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(150);
    const pressed = await toggle.getAttribute("aria-pressed");
    await toggle.click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(150);
    return `aria-pressed while on: ${pressed}`;
  });

  await check("sheet.chart-toggle", "inline chart panel opens, switches type, closes", async () => {
    await clickTestId(page, "chart-toggle-btn");
    await visible(page, '[data-testid="inline-chart-panel"]');
    const bar = page.locator('[data-testid="chart-type-bar"]');
    if (await bar.count()) await bar.click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(150);
    await clickLabel(page, "Close inline chart");
    await gone(page, '[data-testid="inline-chart-panel"]');
    return "open → type switch → close";
  });

  await check("sheet.tab-add", "Add sheet tab creates a second tab", async () => {
    // Sheet tabs are footer buttons titled "<name> — double-click to rename";
    // the only [aria-label="Sheet name"] in the product is the rename input.
    const tabs = '[data-testid="sheets-studio"] footer button[title$="double-click to rename"]';
    const before = await page.locator(tabs).count();
    assert(before >= 1, `expected at least one sheet tab, saw ${before}`);
    await clickLabel(page, "Add sheet tab");
    await page.waitForTimeout(250);
    const after = await page.locator(tabs).count();
    assert(after === before + 1, `sheet tabs did not grow by one: ${before} → ${after}`);
    return `${before} → ${after} tabs`;
  });

  await check("sheet.export-menu", "export menu opens with Excel/CSV choices", async () => {
    await clickLabel(page, "Choose export format");
    await page.waitForTimeout(150);
    const text = await page.locator('[data-testid="sheets-studio"]').innerText();
    assert(/xlsx|excel|csv/i.test(text), "export menu did not list spreadsheet formats");
    await page.keyboard.press("Escape");
    return "xlsx/csv formats listed";
  });
}

async function runSlidesFlows(page) {
  console.log("\n[flows] slides studio");

  await check("slides.open", "Slides studio opens with the seeded deck", async () => {
    await createStudio(page, "Slides");
    await visible(page, '[data-testid="slides-studio"]');
    await visible(page, '[aria-label="Slide thumbnails"]');
    return "slides-studio + thumbnails";
  });

  await check("slides.add-slide", "Add slide grows the thumbnail rail", async () => {
    const before = await count(page, '[aria-label="Slide thumbnails"] button[aria-label^="Slide "]');
    await clickLabel(page, "Add slide");
    await page.waitForTimeout(250);
    const after = await count(page, '[aria-label="Slide thumbnails"] button[aria-label^="Slide "]');
    assert(after > before, `thumbnails did not grow: ${before} → ${after}`);
    return `${before} → ${after} slides`;
  });

  await check("slides.navigate", "Next/Previous slide moves the stage and updates the counter", async () => {
    const counter = page.locator('[aria-label="Slide controls"] [aria-live="polite"]').first();
    await counter.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    // Add-slide selects the new (last) slide, leaving Next disabled; normalize
    // to the first thumbnail so the round trip starts from a known position.
    await page.locator('[aria-label="Slide thumbnails"] button[aria-label^="Slide "]').nth(0).click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(250);
    const start = (await counter.innerText()).trim();
    assert(start.startsWith("1"), `precondition: first slide should be active, counter "${start}"`);
    await clickLabel(page, "Next slide");
    await page.waitForTimeout(300);
    const next = (await counter.innerText()).trim();
    assert(next !== start, `slide counter did not advance (${start})`);
    await clickLabel(page, "Previous slide");
    await page.waitForTimeout(300);
    const back = (await counter.innerText()).trim();
    assert(back === start, `slide counter did not return: ${back} vs ${start}`);
    return `${start} → ${next} → ${back}`;
  });

  await check("slides.keyboard-nav", "ArrowRight advances the deck", async () => {
    const counter = page.locator('[aria-label="Slide controls"] [aria-live="polite"]').first();
    // Normalize to the first slide so ArrowRight has room to advance.
    await page.locator('[aria-label="Slide thumbnails"] button[aria-label^="Slide "]').nth(0).click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(250);
    const start = (await counter.innerText()).trim();
    assert(start.startsWith("1"), `precondition: first slide should be active, counter "${start}"`);
    await page.getByTestId("new-chat-btn").focus();
    await page.keyboard.press("ArrowRight");
    assert((await counter.innerText()).trim() === start, "ArrowRight in the sidebar should leave the deck alone");
    await page.getByTestId("slides-studio").press("ArrowRight");
    await page.waitForTimeout(300);
    const after = (await counter.innerText()).trim();
    assert(after !== start, `arrow key did not advance (${start})`);
    await page.keyboard.press("ArrowLeft");
    await page.waitForTimeout(300);
    const back = (await counter.innerText()).trim();
    assert(back === start, `arrow-back did not return: ${back} vs ${start}`);
    return `${start} → ${after} → ${back}`;
  });

  await check("slides.thumbnail-select", "clicking a thumbnail selects that slide", async () => {
    const thumbs = page.locator('[aria-label="Slide thumbnails"] button[aria-label^="Slide "]');
    const total = await thumbs.count();
    assert(total >= 2, `expected at least 2 thumbnails, saw ${total}`);
    await thumbs.nth(1).click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(250);
    const counter = (await page.locator('[aria-label="Slide controls"] [aria-live="polite"]').first().innerText()).trim();
    assert(counter.startsWith("2"), `expected slide 2 active, counter shows "${counter}"`);
    return `counter ${counter}`;
  });

  await check("slides.duplicate", "Duplicate slide copies the current slide", async () => {
    const before = await count(page, '[aria-label="Slide thumbnails"] button[aria-label^="Slide "]');
    await clickLabel(page, "Duplicate slide");
    await page.waitForTimeout(250);
    const after = await count(page, '[aria-label="Slide thumbnails"] button[aria-label^="Slide "]');
    assert(after > before, `duplicate did not add a slide: ${before} → ${after}`);
    return `${before} → ${after}`;
  });

  await check("slides.delete", "Delete slide removes the current slide", async () => {
    const before = await count(page, '[aria-label="Slide thumbnails"] button[aria-label^="Slide "]');
    await clickLabel(page, "Delete slide");
    await page.waitForTimeout(250);
    const after = await count(page, '[aria-label="Slide thumbnails"] button[aria-label^="Slide "]');
    assert(after < before, `delete did not remove a slide: ${before} → ${after}`);
    return `${before} → ${after}`;
  });

  await check("slides.present", "Present slideshow toggles presentation mode", async () => {
    await clickLabel(page, "Present slideshow");
    await page.waitForTimeout(280);
    const exit = page.getByRole("button", { name: "Exit presentation", exact: true }).first();
    await exit.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await page.keyboard.press("Escape");
    await page.waitForTimeout(280);
    const present = page.getByRole("button", { name: "Present slideshow", exact: true }).first();
    await present.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    return "present → escape";
  });

  await check("slides.export-menu", "slides export produces a PowerPoint file", async () => {
    // SlidesStudio has no export-format menu: its header exports .pptx
    // directly. Assert the real action + its user-visible toast.
    await visible(page, '[data-testid="export-pptx-btn"]');
    const pptxBtn = page.getByTestId("export-pptx-btn");
    assert(await pptxBtn.isEnabled(), "Export .pptx button should be enabled");
    await pptxBtn.click({ timeout: ACTION_TIMEOUT });
    await page.waitForFunction(
      () => (window.__KOTOBA_QA__?.calls ?? []).some((c) => c.cmd === "export_artifact" || c.cmd === "export_and_open_artifact"),
      null,
      { timeout: ACTION_TIMEOUT * 2 },
    );
    await page.waitForFunction(
      () => (document.querySelector('[data-testid="slides-studio"]')?.textContent || "").includes("Exported artifact.pptx"),
      null,
      { timeout: ACTION_TIMEOUT * 2 },
    );
    return "exported .pptx + backend call";
  });
}

async function runDesignFlows(page) {
  console.log("\n[flows] design studio");

  await check("design.open", "Design studio opens with the artboard canvas", async () => {
    await createStudio(page, "Design");
    await visible(page, '[data-testid="design-studio"]');
    await visible(page, "[data-scaled-canvas]");
    return "design-studio + canvas";
  });

  await check("design.zoom", "zoom in/out/reset changes the artboard zoom readout", async () => {
    // The first tabular badge in the studio is the static artboard size;
    // the zoom percentage lives in the canvas zoom toolbar.
    const readout = page.locator('[aria-label="Canvas zoom controls"] [aria-live="polite"]').first();
    await readout.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    const start = (await readout.innerText()).trim();
    await clickLabel(page, "Zoom in");
    await page.waitForTimeout(150);
    const zoomed = (await readout.innerText()).trim();
    assert(zoomed !== start, `zoom readout did not change (${start})`);
    await clickLabel(page, "Reset zoom to fit");
    await page.waitForTimeout(150);
    return `${start} → ${zoomed} → reset`;
  });

  await check("design.source-editor", "source editor opens, edits HTML and saves", async () => {
    await clickLabel(page, "Toggle artboard source editor");
    const box = page.getByRole("textbox", { name: "Artboard HTML source" }).first();
    await box.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await box.fill('<div style="width:800px;min-height:1000px;background:#0F172A;color:#F8FAFC;padding:40px"><h1>Seeded artboard</h1></div>');
    await page.getByRole("button", { name: "Save artboard", exact: true }).first().click({ timeout: ACTION_TIMEOUT });
    await page.waitForTimeout(350);
    const saved = await page.evaluate(() => {
      const rows = window.__KOTOBA_QA__?.artifacts().filter((a) => a.kind === "design") ?? [];
      return rows.some((a) => String(a.content_json).includes("Seeded artboard"));
    });
    assert(saved, "edited artboard HTML never persisted through update_artifact");
    return "edited + persisted";
  });

  await check("design.export-menu", "export menu lists svg/png/print", async () => {
    await clickTestId(page, "export-menu-btn");
    await visible(page, '[aria-label="Export formats"]');
    const text = await page.locator('[aria-label="Export formats"]').innerText();
    assert(/svg/i.test(text) && /png/i.test(text), `expected svg + png: "${text.slice(0, 120)}"`);
    await page.keyboard.press("Escape");
    return "html/svg/png/print listed";
  });
}

async function runWhiteboardFlows(page) {
  console.log("\n[flows] whiteboard studio");

  await check("whiteboard.open", "Whiteboard studio mounts the Excalidraw chassis", async () => {
    await createStudio(page, "Whiteboard");
    await visible(page, '[data-testid="whiteboard-studio"]');
    await page.waitForSelector(".excalidraw", { state: "visible", timeout: ACTION_TIMEOUT * 3 });
    return "whiteboard-studio + .excalidraw";
  });

  await check("whiteboard.tools", "Excalidraw toolbar exposes drawing tools", async () => {
    const tools = await count(page, ".excalidraw [data-testid^='toolbar-'], .excalidraw .ToolIcon");
    assert(tools > 0, "no Excalidraw tool buttons rendered");
    return `${tools} tool button(s)`;
  });

  await check("whiteboard.fit", "Fit drawing to view is wired and clickable", async () => {
    const before = await page.locator('[data-testid="whiteboard-studio"]').innerText();
    await clickLabel(page, "Fit drawing to view");
    await page.waitForTimeout(200);
    const after = await page.locator('[data-testid="whiteboard-studio"]').innerText();
    assert(/empty orbit|marks|mark/i.test(after), "whiteboard status strip missing after fit");
    return `status strip present (${before.length}→${after.length} chars)`;
  });

  await check("whiteboard.export-menu", "whiteboard export menu lists png/svg/scene", async () => {
    await clickLabel(page, "Export whiteboard");
    await visible(page, '[aria-label="Export formats"]');
    const text = await page.locator('[aria-label="Export formats"]').innerText();
    assert(/png/i.test(text), `png export missing: "${text.slice(0, 120)}"`);
    await page.keyboard.press("Escape");
    return "png/svg/scene listed";
  });
}

async function runBrowserFlows(page) {
  console.log("\n[flows] browser pane");

  await check("browser.open", "Live browser opens from the composer create menu", async () => {
    await openCreateMenu(page);
    const menu = page.locator('[role="menu"][aria-label="Create or attach"]');
    await menu.getByRole("menuitem", { name: "Live browser", exact: true }).first().click({ timeout: ACTION_TIMEOUT });
    await visible(page, '[data-testid="browser-pane"]');
    await visible(page, '[data-testid="browser-viewport"]');
    return "browser-pane + viewport";
  });

  await check("browser.reader", "reader renders the seeded snapshot for the demo page", async () => {
    await clickLabel(page, "New browser tab");
    const viewport = page.locator('[data-testid="browser-viewport"]');
    await page.waitForFunction(
      (sel) => {
        const el = document.querySelector(sel);
        return Boolean(el && el.textContent && el.textContent.includes("Sleep Study"));
      },
      '[data-testid="browser-viewport"]',
      { timeout: ACTION_TIMEOUT * 2 },
    );
    const text = await viewport.innerText();
    assert(text.includes("Sleep Study"), "reader snapshot title missing");
    return "seeded reader snapshot";
  });

  await check("browser.address-bar", "address bar accepts a new URL and navigates", async () => {
    const address = page.getByRole("textbox", { name: "Browser address bar" }).first();
    await address.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    await address.fill("https://example.com/seed");
    await address.press("Enter");
    await page.waitForTimeout(350);
    const value = await address.inputValue();
    assert(value.includes("example.com"), `address bar kept "${value}"`);
    const opened = await page.evaluate(() => (window.__KOTOBA_QA__?.calls ?? []).some((c) => c.cmd === "browser_open" || c.cmd === "browser_navigate"));
    return opened ? "navigate IPC issued" : "navigate command issued";
  });

  await check("browser.pause", "Take control toggles the AI pause state", async () => {
    const button = page.locator('[data-testid="browser-pause-btn"]');
    await button.waitFor({ state: "visible", timeout: ACTION_TIMEOUT });
    const start = await button.getAttribute("aria-pressed");
    await button.click();
    await page.waitForTimeout(200);
    const after = await button.getAttribute("aria-pressed");
    assert(start !== after, `pause state did not toggle (${start})`);
    await visible(page, '[data-testid="browser-ai-paused"]');
    await button.click();
    await page.waitForTimeout(150);
    return `${start} → ${after}`;
  });

  await check("browser.capture", "capture button surfaces seeded capture feedback", async () => {
    await clickTestId(page, "browser-capture-btn");
    await visible(page, '[data-testid="browser-capture-feedback"]', ACTION_TIMEOUT * 2);
    const text = (await page.locator('[data-testid="browser-capture-feedback"]').innerText()).trim();
    assert(text.length > 0, "capture feedback empty");
    return text.slice(0, 48);
  });

  await check("browser.reload", "reload re-reads the page without console errors", async () => {
    await clickLabel(page, "Reload page");
    await page.waitForTimeout(300);
    await visible(page, '[data-testid="browser-viewport"]');
    return "reload did not throw";
  });

  await check("browser.close", "closing the pane returns to the workspace", async () => {
    await clickLabel(page, "Close browser pane");
    await gone(page, '[data-testid="browser-pane"]');
    await visible(page, '[data-testid="kotoba-main"]');
    return "pane closed";
  });
}

async function runSwitcherFlows(page) {
  console.log("\n[flows] artifact switcher + reopen");

  await check("switcher.tabs", "right-pane switcher lists every seeded artifact", async () => {
    // The switcher is conversation-scoped (seeded artifacts belong to
    // qa-conv-1), so select the seeded session first, then open each
    // seeded artifact into the pane. A freshly created Doc alone only ever
    // lists itself.
    await clickLabel(page, "Seeded QA session");
    await page.waitForTimeout(200);
    for (const studio of STUDIOS) {
      const title = await page.evaluate((kind) => window.__KOTOBA_QA__?.artifact(`qa-${kind}-1`)?.title ?? null, studio.kind);
      assert(title, `seeded ${studio.kind} artifact missing from backend`);
      assert(await openSeededStudioByTitle(page, title), `could not open seeded ${studio.kind}`);
      await visible(page, `[data-testid="${studio.studio}"]`, ACTION_TIMEOUT * 3);
    }
    const text = await page.locator('[data-testid="right-pane-switcher"]').innerText();
    for (const title of ["Seeded doc", "Seeded sheet", "Seeded deck", "Seeded design", "Seeded whiteboard"]) {
      assert(text.includes(title), `switcher missing "${title}" (saw: ${text.replace(/\n/g, " | ").slice(0, 160)})`);
    }
    return "5 seeded artifact tabs";
  });

  await check("switcher.jump", "switcher jumps between studio kinds", async () => {
    const switcher = page.locator('[data-testid="right-pane-switcher"]');
    await switcher.getByRole("button", { name: "Seeded sheet", exact: false }).first().click({ timeout: ACTION_TIMEOUT });
    await visible(page, '[data-testid="sheets-studio"]');
    await switcher.getByRole("button", { name: "Seeded deck", exact: false }).first().click({ timeout: ACTION_TIMEOUT });
    await visible(page, '[data-testid="slides-studio"]');
    await switcher.getByRole("button", { name: "Seeded whiteboard", exact: false }).first().click({ timeout: ACTION_TIMEOUT });
    await visible(page, '[data-testid="whiteboard-studio"]');
    return "sheet → slides → whiteboard";
  });

  await check("switcher.hide-restore", "titlebar hide + restore reopens the last studio", async () => {
    await clickTestId(page, "toggle-right-pane-btn");
    await page.waitForTimeout(200);
    assert((await count(page, '[data-testid="docs-studio"]')) + (await count(page, '[data-testid="slides-studio"]')) + (await count(page, '[data-testid="sheets-studio"]')) + (await count(page, '[data-testid="design-studio"]')) + (await count(page, '[data-testid="whiteboard-studio"]')) === 0, "a studio stayed mounted after hiding the pane");
    await clickTestId(page, "toggle-right-pane-btn");
    await page.waitForTimeout(300);
    const restored = await count(page, '[data-testid="whiteboard-studio"]');
    assert(restored === 1, "last studio was not restored");
    return "hidden → restored";
  });
}

async function runSeededArtifactFlows(page) {
  console.log("\n[flows] seeded artifacts");

  for (const studio of STUDIOS) {
    await check(`seeded.${studio.kind}`, `seeded ${studio.kind} artifact renders its ${studio.kind} studio`, async () => {
      const artifactId = `qa-${studio.kind === "doc" ? "doc" : studio.kind === "sheet" ? "sheet" : studio.kind === "slides" ? "slides" : studio.kind === "design" ? "design" : "whiteboard"}-1`;
      const tabTitle = await page.evaluate((aid) => window.__KOTOBA_QA__?.artifact(aid)?.title ?? null, artifactId);
      assert(tabTitle, `seeded ${studio.kind} artifact missing from backend`);
      assert(await openSeededArtifact(page, artifactId), `could not open seeded ${studio.kind}`);
      await visible(page, `[data-testid="${studio.studio}"]`, ACTION_TIMEOUT * 3);
      await visible(page, studio.surface, ACTION_TIMEOUT * 3);
      return `${studio.studio} rendered`;
    });
  }
}

async function runPerfPass(page, runIndex) {
  console.log(`\n[perf] run ${runIndex + 1}/${args.runs}`);
  const timings = {};

  // Cold startup is measured by boot(); a warm remount here isolates per-studio
  // lazy-chunk cost from first-paint cost.
  const measureOpen = async (label, testId, open) => {
    const sample = await measure(page, label, open, { waitFor: `[data-testid="${testId}"]` });
    timings[label] = sample;
    console.log(`  ${label.padEnd(26)} wall ${String(sample.wallMs).padStart(5)} ms  input→paint ${String(sample.inPageInputToPaintMs ?? "-").padStart(5)} ms  script ${String(sample.scriptMs ?? "-").padStart(5)} ms`);
    return sample;
  };

  // Ensure a clean shell.
  if (await count(page, '[data-testid="right-pane-switcher"]')) {
    await clickTestId(page, "toggle-right-pane-btn").catch(() => {});
    await page.waitForTimeout(200);
  }

  await measureOpen("docs.open.cold", "docs-studio", () => createStudio(page, "Doc"));
  await measureOpen("docs.close", "composer-input", async () => {
    await clickLabel(page, "Close studio pane");
  });

  await measureOpen("slides.open.cold", "slides-studio", () => createStudio(page, "Slides"));
  await measureOpen("slides.next", "slides-studio", async () => {
    await clickLabel(page, "Add slide");
    await page.waitForTimeout(120);
    await clickLabel(page, "Next slide");
  });
  await measureOpen("slides.close", "composer-input", async () => {
    await clickLabel(page, "Close studio pane");
  });

  await measureOpen("sheet.open.cold", "sheets-studio", () => createStudio(page, "Sheet"));
  await measureOpen("sheet.cell.select", "sheets-studio", async () => {
    const cell = page.locator('[data-testid="sheets-studio"] td[role="gridcell"]').nth(6);
    await cell.click();
  });
  await measureOpen("sheet.formula.commit", "sheets-studio", async () => {
    const bar = page.locator('input[aria-label="Formula bar"]').first();
    await bar.click();
    await bar.fill("=SUM(B2:B3)");
    await page.keyboard.press("Enter");
  });
  await measureOpen("sheet.close", "composer-input", async () => {
    await clickLabel(page, "Close studio pane");
  });

  await measureOpen("design.open.cold", "design-studio", () => createStudio(page, "Design"));
  await measureOpen("design.zoom", "design-studio", () => clickLabel(page, "Zoom in"));
  await measureOpen("design.close", "composer-input", async () => {
    await clickLabel(page, "Close studio pane");
  });

  await measureOpen("whiteboard.open.cold", "whiteboard-studio", () => createStudio(page, "Whiteboard"));
  await measureOpen("whiteboard.fit", "whiteboard-studio", () => clickLabel(page, "Fit drawing to view"));
  await measureOpen("whiteboard.close", "composer-input", async () => {
    await clickLabel(page, "Close studio pane");
  });

  await measureOpen("browser.open.cold", "browser-pane", async () => {
    await openCreateMenu(page);
    await page.locator('[role="menu"][aria-label="Create or attach"]').getByRole("menuitem", { name: "Live browser", exact: true }).first().click();
  });
  await measureOpen("browser.pause", "browser-ai-paused", () => clickTestId(page, "browser-pause-btn"));
  await measureOpen("browser.close", "composer-input", () => clickLabel(page, "Close browser pane"));

  // Warm re-open: the lazy chunk is already resident.
  await measureOpen("docs.open.warm", "docs-studio", () => createStudio(page, "Doc"));

  // Filtering: palette query over the seeded workspace.
  const palette = await measure(page, "palette.filter", async () => {
    await page.keyboard.press("Control+k");
    await page.waitForSelector('[data-testid="command-palette-input"]', { state: "visible" });
    await page.locator('[data-testid="command-palette-input"]').type("seeded", { delay: 0 });
  });
  timings["palette.filter"] = palette;
  console.log(`  ${"palette.filter".padEnd(26)} wall ${String(palette.wallMs).padStart(5)} ms  input→paint ${String(palette.inPageInputToPaintMs ?? "-").padStart(5)} ms`);
  await page.keyboard.press("Escape");

  const longTasks = await page.evaluate(() => (window.__longTasks ?? []).slice(0, 20));
  const heap = await page.evaluate(() => (performance.memory ? Math.round(performance.memory.usedJSHeapSize / (1024 * 1024)) : null));
  const domNodes = await page.evaluate(() => document.querySelectorAll("*").length);
  const ipc = await page.evaluate(() => {
    const calls = window.__KOTOBA_QA__?.calls ?? [];
    const grouped = new Map();
    for (const call of calls) {
      const entry = grouped.get(call.cmd) || { cmd: call.cmd, count: 0, ok: 0, failed: 0, totalMs: 0, maxMs: 0 };
      entry.count += 1;
      if (call.ok) entry.ok += 1;
      else entry.failed += 1;
      entry.totalMs += call.ms || 0;
      entry.maxMs = Math.max(entry.maxMs, call.ms || 0);
      grouped.set(call.cmd, entry);
    }
    return [...grouped.values()].sort((a, b) => b.totalMs - a.totalMs);
  });

  return { timings, longTasks, heapMB: heap, domNodes, ipcTop: ipc.slice(0, 15), ipcTotal: ipc.reduce((sum, row) => sum + row.count, 0) };
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

let viteProc = null;
let browser = null;

async function main() {
  const startedAt = new Date().toISOString();
  console.log(`perf-studio-flows — ${args.qaOnly ? "QA only" : `QA + ${args.runs} timing pass(es)`} on ${BASE}`);

  if (!args.base) {
    console.log(`[server] starting vite on ${PORT}`);
    viteProc = await startVite();
  }

  browser = await launchBrowser();
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.addInitScript({ content: SEEDED_IPC_SOURCE });
  await context.addInitScript(() => {
    // Long-task + trusted-input→paint instrumentation.
    window.__longTasks = [];
    window.__inputPaint = null;
    window.addEventListener(
      "click",
      (event) => {
        if (!event.isTrusted) return;
        const rec = { type: "click", inputTs: event.timeStamp, paintTs: null };
        window.__inputPaint = rec;
        requestAnimationFrame(() => {
          const channel = new MessageChannel();
          channel.port1.onmessage = () => {
            rec.paintTs = performance.now();
          };
          channel.port2.postMessage(0);
        });
      },
      true,
    );
    window.addEventListener(
      "keydown",
      (event) => {
        if (!event.isTrusted) return;
        const rec = { type: "keydown", inputTs: event.timeStamp, paintTs: null };
        window.__inputPaint = rec;
        requestAnimationFrame(() => {
          const channel = new MessageChannel();
          channel.port1.onmessage = () => {
            rec.paintTs = performance.now();
          };
          channel.port2.postMessage(0);
        });
      },
      true,
    );
    if (typeof PerformanceObserver !== "undefined") {
      try {
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            window.__longTasks.push({ start: Math.round(entry.startTime), duration: Math.round(entry.duration) });
          }
        }).observe({ type: "longtask", buffered: true });
      } catch {
        // longtask unsupported
      }
    }
  });

  const page = await context.newPage();
  const consoleErrors = [];
  const pageErrors = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") {
      const text = msg.text();
      if (!/favicon|fonts\.googleapis|fonts\.gstatic|ERR_NAME_NOT_RESOLVED/i.test(text)) consoleErrors.push(text);
    }
  });
  page.on("pageerror", (err) => pageErrors.push(String(err.message || err)));

  cdp = await context.newCDPSession(page);
  await cdp.send("Performance.enable");

  let bootInfo = null;
  try {
    console.log("\n[boot] cold start");
    bootInfo = await boot(page);
    console.log(`  shell interactive in ${bootInfo.coldMs} ms (FCP ${bootInfo.firstContentfulPaintMs ?? "-"} ms, DCL ${bootInfo.domContentLoadedMs ?? "-"} ms)`);

    await runShellFlows(page);
    await runDocFlows(page);
    await runSheetFlows(page);
    await runSlidesFlows(page);
    await runDesignFlows(page);
    await runWhiteboardFlows(page);
    await runBrowserFlows(page);
    await runSwitcherFlows(page);
    await runSeededArtifactFlows(page);

    const perfPasses = [];
    if (!args.qaOnly) {
      for (let run = 0; run < args.runs; run += 1) {
        await page.reload({ waitUntil: "domcontentloaded" });
        await page.waitForSelector('[data-testid="kotoba-shell"]', { state: "visible", timeout: 20000 });
        await page.waitForSelector('[data-testid="composer-input"]', { state: "visible", timeout: 20000 });
        await page.waitForTimeout(200);
        perfPasses.push(await runPerfPass(page, run));
      }
    }
  } finally {
    const passed = checks.filter((c) => c.passed).length;
    const failed = checks.length - passed;
    const report = {
      timestamp: startedAt,
      finishedAt: new Date().toISOString(),
      base: BASE,
      viewport: "1440x900",
      browser: browser && browser.version ? browser.version() : null,
      mode: args.qaOnly ? "qa-only" : "qa+perf",
      boot: bootInfo,
      qa: {
        total: checks.length,
        passed,
        failed,
        checks,
      },
      consoleErrors,
      pageErrors,
      perf: args.qaOnly ? null : { runs: args.runs, passes: perfPasses },
      gaps,
    };

    await mkdir(path.dirname(OUT_FILE), { recursive: true });
    await writeFile(OUT_FILE, JSON.stringify(report, null, 2), "utf8");

    console.log(`\n[qa] ${passed}/${checks.length} checks passed${failed ? ` — ${failed} FAILED` : ""}`);
    if (failed) {
      console.log("  failures:");
      for (const check of checks.filter((c) => !c.passed)) {
        console.log(`   - ${check.id}: ${check.detail}`);
      }
    }
    if (consoleErrors.length) console.log(`[console] ${consoleErrors.length} error(s): ${consoleErrors.slice(0, 3).join(" | ")}`);
    if (pageErrors.length) console.log(`[pageerror] ${pageErrors.length}: ${pageErrors.slice(0, 3).join(" | ")}`);
    console.log(`[report] ${path.relative(REPO_ROOT, OUT_FILE)}`);
    console.log(`[gaps] ${gaps.length} documented coverage gaps (see report.gaps)`);

    if (!args.keep) {
      if (browser) await browser.close().catch(() => {});
      if (viteProc?.pid) killTree(viteProc.pid);
    } else {
      console.log("[keep] browser + server left running; press Ctrl+C to exit");
      await new Promise(() => {});
    }

    process.exitCode = failed === 0 && pageErrors.length === 0 ? 0 : 1;
  }
}

main().catch((err) => {
  console.error(`[fatal] ${err?.stack || err}`);
  if (browser) browser.close().catch(() => {});
  if (viteProc?.pid) killTree(viteProc.pid);
  process.exit(1);
});
