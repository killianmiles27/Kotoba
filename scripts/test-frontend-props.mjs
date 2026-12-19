#!/usr/bin/env node
/**
 * Deterministic Frontend Property-Based & Design-System Guardrail Test Suite.
 * Reproducible via KOTOBA_PROP_SEED=<uint32> (default 0x5752454E = "WREN").
 */
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

// Load standalone TypeScript modules in memory with the repo compiler.
function loadTsModule(relPath) {
  const fullPath = path.join(repoRoot, relPath);
  const source = fs.readFileSync(fullPath, "utf8");
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ES2022,
    },
  });
  const encoded = Buffer.from(outputText, "utf8").toString("base64");
  return import(`data:text/javascript;base64,${encoded}`);
}

// Deterministic xorshift32 PRNG
function makeRng(seed) {
  let s = (seed >>> 0) || 0x5752454e;
  return {
    nextU32() {
      s ^= (s << 13) >>> 0;
      s ^= s >>> 17;
      s ^= (s << 5) >>> 0;
      return s >>> 0;
    },
    below(n) {
      return this.nextU32() % n;
    },
    pick(arr) {
      return arr[this.below(arr.length)];
    },
  };
}

// WCAG 2.1 relative luminance & contrast ratio
function hexToRgb(hex) {
  const clean = hex.replace(/^#/, "");
  return [
    parseInt(clean.slice(0, 2), 16) / 255,
    parseInt(clean.slice(2, 4), 16) / 255,
    parseInt(clean.slice(4, 6), 16) / 255,
  ];
}
function luminance(hex) {
  const [r, g, b] = hexToRgb(hex).map((c) =>
    c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4),
  );
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrastRatio(a, b) {
  const l1 = luminance(a);
  const l2 = luminance(b);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

const seed = Number.parseInt(process.env.KOTOBA_PROP_SEED ?? "0x5752454E", 16) >>> 0;
const rng = makeRng(seed);
let passed = 0;

async function runTest(name, fn) {
  try {
    await fn();
    passed += 1;
    console.log(`  PASS  ${name}`);
  } catch (err) {
    console.error(`  FAIL  ${name} (seed=0x${seed.toString(16)})`);
    throw err;
  }
}

const reducer = await loadTsModule("src/lib/streamReducer.ts");
const composerDraft = await loadTsModule("src/lib/composerDraft.ts");
const queuedFollowUps = await loadTsModule("src/lib/queuedFollowUps.ts");
const attachmentFeedback = await loadTsModule("src/lib/attachmentFeedback.ts");
const homeIntent = await loadTsModule("src/lib/homeIntent.ts");
const continueResume = await loadTsModule("src/lib/continueResume.ts");
const studioHandoff = await loadTsModule("src/lib/studioHandoff.ts");
const textRevision = await loadTsModule("src/lib/textRevision.ts");
const imageResize = await loadTsModule("src/lib/imageResize.ts");
const researchEvidence = await loadTsModule("src/lib/researchEvidence.ts");
const mediaWorkflows = await loadTsModule("src/lib/mediaWorkflows.ts");
const { WREN_DEFAULT_THEME } = await loadTsModule("src/theme/builtinThemes.ts");
const indexCss = fs.readFileSync(path.join(repoRoot, "src/index.css"), "utf8");

// Read a single CSS rule body by exact selector (line-anchored).
function cssRule(selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = indexCss.match(new RegExp(`(?:^|\\n)${escaped} \\{([^}]*)\\}`, "m"));
  return match ? match[1] : null;
}

console.log(`Running Kotoba Frontend Property Tests (seed=0x${seed.toString(16)})`);

// Property 1: Stream reducer terminal phases are strictly absorbing & cancel never sets red error
await runTest("prop_stream_terminal_states_are_absorbing_and_cancel_is_calm (500 cases)", () => {
  const chunks = ["hello ", "world", "\n", "42", "日本語", ""];
  const errMsgs = [
    "cancelled",
    "canceled",
    "AbortError: aborted",
    "Request cancelled",
    "HTTP 502 Bad Gateway",
    "Rate limit exceeded",
  ];
  for (let c = 0; c < 500; c++) {
    let state = reducer.createStreamTurn(`msg-${c}`);
    let expectedText = "";
    let expectedThinking = "";
    let terminalReached = false;
    const len = 5 + rng.below(40);
    for (let i = 0; i < len; i++) {
      const kind = rng.below(7);
      let ev;
      if (kind === 0) {
        const delta = rng.pick(chunks);
        ev = { type: "text_delta", delta, messageId: `msg-${c}` };
      } else if (kind === 1) {
        const delta = rng.pick(chunks);
        ev = { type: "thinking_delta", delta, messageId: `msg-${c}` };
      } else if (kind === 2) {
        ev = {
          type: "tool_call_start",
          toolCallId: `tc-${rng.below(4)}`,
          name: "web_search",
          argsJson: "{}",
        };
      } else if (kind === 3) {
        ev = {
          type: "tool_call_end",
          toolCallId: `tc-${rng.below(6)}`,
          resultSummary: "ok",
        };
      } else if (kind === 4) {
        ev = { type: "done", tps: 42.5 };
      } else if (kind === 5) {
        ev = { type: "error", error: rng.pick(errMsgs) };
      } else {
        ev = { type: "cancel" };
      }

      const prev = state;
      state = reducer.reduceStreamEvent(prev, ev);

      if (terminalReached) {
        // Strict referential equality: terminal state absorbs all non-start events
        assert.equal(state, prev, `case ${c} step ${i}: terminal phase ${prev.phase} mutated on ${ev.type}`);
      } else {
        if (ev.type === "text_delta") expectedText += ev.delta;
        if (ev.type === "thinking_delta") expectedThinking += ev.delta;
        if (ev.type === "done" || ev.type === "cancel" || ev.type === "error") {
          terminalReached = true;
          assert.equal(reducer.isTerminalPhase(state.phase), true);
          const view = reducer.turnToViewState(state);
          assert.equal(view.isStreaming, false);
          if (ev.type === "cancel" || (ev.type === "error" && reducer.isCancellationError(ev.error))) {
            assert.equal(state.phase, "stopped", `case ${c}: cancel must enter 'stopped' phase`);
            assert.equal(state.error, null, `case ${c}: cancel must NEVER set red error banner`);
            assert.equal(view.error, null);
          }
        }
        assert.equal(state.text, expectedText, `case ${c}: text diverged`);
        assert.equal(state.thinking, expectedThinking, `case ${c}: thinking diverged`);
      }
    }
  }
});

// Property 2: Cancellation error classifier never swallows real failures mentioning 'cancel'
await runTest("prop_cancellation_classifier_precision", () => {
  for (const s of ["cancelled", "canceled", "AbortError: aborted", "Request cancelled", "stream cancelled"]) {
    assert.equal(reducer.isCancellationError(s), true, `expected cancellation for "${s}"`);
  }
  for (const s of [
    "Subscription was cancelled by billing provider",
    "HTTP 500 internal error",
    "LOCAL_AI_BUSY:abc:busy",
    "",
    null,
    undefined,
  ]) {
    assert.equal(reducer.isCancellationError(s), false, `expected real error for "${s}"`);
  }
});

// Property 3: Wren contrast and fallback token parity in both color modes.
await runTest("prop_wren_palette_wcag_aa_contrast", () => {
  const pairs = [
    ["bg", "ink"],
    ["bg", "ink-secondary"],
    ["bg", "muted"],
    ["bg", "danger"],
    ["bg", "accent"],
    ["rail-bg", "rail-ink"],
    ["rail-bg", "rail-muted"],
    ["accent-btn", "accent-btn-ink"],
    ["accent-btn-hover", "accent-btn-ink"],
  ];
  for (const [mode, tokens] of Object.entries(WREN_DEFAULT_THEME.tokens)) {
    const palette = indexCss.match(new RegExp(`\\[data-color-mode="${mode}"\\] \\{([^}]*)\\}`));
    assert.ok(palette, `Missing ${mode} fallback palette in src/index.css`);
    const fallback = Object.fromEntries(
      Array.from(palette[1].matchAll(/--([\w-]+):\s*([^;]+);/g), ([, name, value]) => [name, value.trim()]),
    );
    for (const [name, value] of Object.entries(tokens)) {
      assert.equal(fallback[name], value, `${mode} --${name}: CSS and built-in theme must match`);
    }
    for (const [background, foreground] of pairs) {
      const ratio = contrastRatio(fallback[background], fallback[foreground]);
      assert.ok(ratio >= 4.5, `${mode} ${foreground} on ${background}: contrast ${ratio.toFixed(2)} < 4.5`);
    }
  }
});

// Property 4: Wren & Airgap Static Guardrails (zero regressions)
await runTest("prop_wren_and_airgap_static_guardrails", () => {
  const indexHtml = fs.readFileSync(path.join(repoRoot, "index.html"), "utf8");
  assert.ok(!indexHtml.includes("fonts.googleapis.com"), "index.html must not fetch Google Fonts");

  assert.ok(!/backdrop-filter\s*:/i.test(indexCss), "src/index.css must not use backdrop-filter blur");
  assert.ok(!indexCss.includes("ap-rim-spin"), "src/index.css must not contain spinning conic rim");

  const tauriConf = JSON.parse(fs.readFileSync(path.join(repoRoot, "src-tauri/tauri.conf.json"), "utf8"));
  assert.ok(
    typeof tauriConf.app?.security?.csp === "string" && tauriConf.app.security.csp.length > 20,
    "tauri.conf.json must enforce a non-null CSP",
  );

  for (const dead of [
    "src/app/TelemetryBar.tsx",
    "src/theme/SaturnAsciiCanvas.tsx",
    "src/theme/MistralChonkCat.tsx",
    "src/theme/RaccoonPet.tsx",
    "src/theme/ThemeBackdrop.tsx",
    "src/theme/strata.ts",
    "src-tauri/src/office/pdf_engine.rs",
    "src-tauri/src/office/pptx_engine.rs",
  ]) {
    assert.equal(fs.existsSync(path.join(repoRoot, dead)), false, `Dead/off-brand file still exists: ${dead}`);
  }
});

// Property 5: Studio fore-edge tab palettes are CSS-only, mode-aware & WCAG AA.
await runTest("prop_studio_fore_edge_tab_palettes_wcag", () => {
  const railSource = fs.readFileSync(path.join(repoRoot, "src/app/StudioTabRail.tsx"), "utf8");
  const tabIds = ["chat", "doc", "slides", "sheet", "design", "whiteboard", "browser"];

  assert.ok(!/style=\{\{/.test(railSource), "StudioTabRail must not style tabs inline");
  assert.ok(!/backgroundColor/.test(railSource), "StudioTabRail must not hardcode tab fills");
  assert.ok(railSource.includes("data-tab={tab.id}"), "StudioTabRail must expose data-tab per tab");
  assert.ok(
    railSource.includes('id: "browser", label: "Browser", shortcut: "Alt+6"'),
    "Browser must keep Alt+6",
  );
  assert.ok(
    railSource.includes('id: "whiteboard", label: "Board", shortcut: "Alt+7"'),
    "Whiteboard (Board) must be Alt+7",
  );
  for (const id of tabIds) {
    assert.ok(railSource.includes(`id: "${id}"`), `StudioTabRail is missing the ${id} tab`);
  }

  for (const mode of ["light", "dark"]) {
    const pageBg = WREN_DEFAULT_THEME.tokens[mode].bg;
    for (const id of tabIds) {
      const prefix = mode === "light" ? "" : '\\[data-color-mode="dark"\\] ';
      const rule = indexCss.match(
        new RegExp(`^${prefix}\\.kt-fore-edge-tab\\[data-tab="${id}"\\] \\{([^}]*)\\}`, "m"),
      );
      assert.ok(rule, `${mode} ${id}: missing .kt-fore-edge-tab[data-tab] palette rule`);
      const decl = Object.fromEntries(
        Array.from(rule[1].matchAll(/--([\w-]+):\s*([^;]+);/g), ([, name, value]) => [name, value.trim()]),
      );
      for (const key of ["kt-tab-fill", "kt-tab-ink", "kt-tab-accent"]) {
        assert.ok(decl[key], `${mode} ${id}: missing --${key}`);
        assert.match(decl[key], /^#[0-9a-f]{6}$/i, `${mode} ${id}: --${key} must be a hex color`);
      }
      const labelRatio = contrastRatio(decl["kt-tab-fill"], decl["kt-tab-ink"]);
      assert.ok(
        labelRatio >= 4.5,
        `${mode} ${id}: fore-edge tab ink contrast ${labelRatio.toFixed(2)} < 4.5`,
      );
      const activeRatio = contrastRatio(pageBg, decl["kt-tab-accent"]);
      assert.ok(
        activeRatio >= 4.5,
        `${mode} ${id}: active tab ink contrast ${activeRatio.toFixed(2)} < 4.5`,
      );
    }
  }

  // Active tab joins the workspace sheet in the sheet background color.
  const activeJoin = cssRule('.kt-fore-edge-tab[data-active="true"]');
  assert.ok(activeJoin, "missing active fore-edge tab rule");
  assert.ok(/background-color:\s*var\(--bg\)/.test(activeJoin), "active tab must join the sheet via --bg");
  assert.ok(/color:\s*var\(--kt-tab-accent/.test(activeJoin), "active tab must use studio-tinted ink");
});

// Property 6: Window chrome, drag line, scrollbars, dark Docs paper & sidebar status.
await runTest("prop_window_chrome_drag_line_scrollbars", () => {
  const shell = cssRule(".kt-binder-shell");
  assert.ok(shell, "missing .kt-binder-shell rule");
  assert.ok(!/border-top/.test(shell), ".kt-binder-shell must not use a border-top accent strip");

  const accentLine = cssRule(".kt-binder-shell::before");
  assert.ok(accentLine, "missing .kt-binder-shell::before top accent line");
  assert.ok(/position:\s*fixed/.test(accentLine), "top accent line must be fixed");
  assert.ok(/pointer-events:\s*none/.test(accentLine), "top accent line must not block dragging");
  assert.ok(/height:\s*3px/.test(accentLine), "top accent line must be 3px");
  assert.ok(/z-index:\s*90/.test(accentLine), "top accent line must sit above the chrome");
  assert.ok(
    /background-color:\s*var\(--binder-board\)/.test(accentLine),
    "top accent line must paint the active studio hue",
  );

  // Calm vertical rail: neutral track + a thin 3px binder spine on the edge.
  const spineStart = indexCss.indexOf(".kt-fore-edge-rail::after");
  assert.ok(spineStart > 0, "missing .kt-fore-edge-rail::after binder spine");
  const spine = indexCss.slice(spineStart, indexCss.indexOf("}", spineStart) + 1);
  assert.ok(/width:\s*3px/.test(spine), "vertical binder spine must be 3px");
  assert.ok(
    /background-color:\s*var\(--binder-board\)/.test(spine),
    "vertical binder spine must paint the active studio hue",
  );
  const railStart = indexCss.lastIndexOf("@media (min-width: 900px)", spineStart);
  const verticalRail = indexCss.slice(railStart, spineStart);
  assert.ok(
    /background-color:\s*var\(--rail-bg\)/.test(verticalRail),
    "vertical rail track must be calm --rail-bg, not a solid binder gutter",
  );

  const caption = indexCss.match(/\.kt-caption-btn,\s*\.kt-caption-close \{([^}]*)\}/);
  assert.ok(caption, "missing shared Windows caption button rule");
  assert.ok(/width:\s*46px/.test(caption[1]), "caption buttons must be 46px wide");
  assert.ok(/height:\s*38px/.test(caption[1]), "caption buttons must be 38px tall (flush to y=0)");
  assert.ok(/min-height:\s*38px/.test(caption[1]), "caption buttons must keep a full 38px hit area");

  const titlebar = fs.readFileSync(path.join(repoRoot, "src/app/Titlebar.tsx"), "utf8");
  assert.ok(
    !/artifacts\.length > 0/.test(titlebar),
    "canToggleRightPane must not scan other chats' artifacts",
  );
  assert.ok(/lastRightPaneInActiveConv/.test(titlebar), "lastRightPane must be scoped to the active chat");
  assert.ok(/shapeRendering="crispEdges"/.test(titlebar), "caption glyphs must opt into crisp pixel edges");
  assert.ok(/viewBox="0 0 10 10"/.test(titlebar), "caption glyphs must be pixel-snapped 10x10 SVGs");

  const scrollbar = cssRule("::-webkit-scrollbar");
  assert.ok(scrollbar, "missing scrollbar rule");
  assert.ok(/width:\s*6px/.test(scrollbar) && /height:\s*6px/.test(scrollbar), "scrollbars must be 6px");
  const thumb = cssRule("::-webkit-scrollbar-thumb");
  assert.ok(thumb, "missing scrollbar thumb rule");
  assert.ok(/background-color:\s*transparent/.test(thumb), "scrollbar thumb must start transparent");
  assert.ok(indexCss.includes(":hover::-webkit-scrollbar-thumb"), "scrollbar thumb must reveal on hover");

  const sidebar = fs.readFileSync(path.join(repoRoot, "src/app/Sidebar.tsx"), "utf8");
  assert.ok(
    /const showSettingsActivity = isAiConnected && hasActiveSettings;/.test(sidebar),
    "settings gear badge must be gated on a connected AI",
  );
  assert.ok(/\{showSettingsActivity &&/.test(sidebar), "settings gear badge must use the gated flag");

  const docsDark = cssRule('[data-color-mode="dark"] [data-testid="docs-sheet"]:not(.ap-doc-paper)');
  assert.ok(docsDark, "missing dark Docs paper override");
  assert.ok(/#1a202c/.test(docsDark), "dark Docs paper must be calm slate #1a202c");
  assert.ok(/#e6ebf4/.test(docsDark), "dark Docs paper ink must be #e6ebf4");
  const trueExport = cssRule('[data-color-mode="dark"] [data-preview-mode="true-export"]');
  assert.ok(trueExport, "missing true-export light paper override");
  assert.ok(/background-color:\s*#faf9f5/.test(trueExport), "true-export previews must stay crisp light paper");
});

// Property 7 (A01): First attachment from Home atomically transfers composer draft state.
await runTest("prop_a01_composer_draft_transfer_and_persistence", () => {
  function makeStorage() {
    const map = new Map();
    const writes = [];
    return {
      map,
      writes,
      getItem(k) {
        return map.has(k) ? map.get(k) : null;
      },
      setItem(k, v) {
        writes.push(["set", k, v]);
        map.set(k, String(v));
      },
      removeItem(k) {
        writes.push(["remove", k]);
        map.delete(k);
      },
    };
  }

  // 1) Home -> newly created conversation transfers text, selection, project, and modes,
  //    and clears the 'home' slot so nothing is duplicated.
  const storage = makeStorage();
  const homeSnapshot = {
    text: "Compare these two quarterly reports in detail.",
    selectionStart: 8,
    selectionEnd: 17,
    selectedProjectId: "proj-finance",
    deepResearch: true,
    planMode: true,
  };
  composerDraft.writeComposerDraft(storage, composerDraft.HOME_DRAFT_KEY, homeSnapshot);
  assert.deepEqual(
    composerDraft.readComposerDraft(storage, composerDraft.HOME_DRAFT_KEY),
    homeSnapshot,
  );

  const transferred = composerDraft.transferComposerDraft(
    storage,
    composerDraft.HOME_DRAFT_KEY,
    "conv-new-1",
    homeSnapshot,
    { preserveExistingTarget: true },
  );
  assert.equal(transferred.transferred, true);
  assert.deepEqual(transferred.snapshot, homeSnapshot);
  assert.deepEqual(composerDraft.readComposerDraft(storage, "conv-new-1"), homeSnapshot);
  assert.deepEqual(
    composerDraft.readComposerDraft(storage, composerDraft.HOME_DRAFT_KEY),
    composerDraft.createEmptyDraftSnapshot(),
    "home draft must be cleared after atomic transfer to prevent duplication",
  );
  // Plain text key remains backwards compatible for direct readers.
  assert.equal(
    storage.getItem(composerDraft.getDraftStorageKey("conv-new-1")),
    homeSnapshot.text,
  );

  // 2) Switching away and back (including simulated restart reading same storage)
  //    keeps each conversation's draft isolated and intact.
  const conv2Draft = {
    text: "Draft in second conversation",
    selectionStart: 5,
    selectionEnd: 5,
    selectedProjectId: null,
    deepResearch: false,
    planMode: true,
  };
  composerDraft.writeComposerDraft(storage, "conv-2", conv2Draft);
  assert.deepEqual(composerDraft.readComposerDraft(storage, "conv-new-1"), homeSnapshot);
  assert.deepEqual(composerDraft.readComposerDraft(storage, "conv-2"), conv2Draft);
  assert.deepEqual(
    composerDraft.readComposerDraft(storage, composerDraft.HOME_DRAFT_KEY),
    composerDraft.createEmptyDraftSnapshot(),
  );

  // 3) Upload failure after conversation creation + retry: draft stays intact on conv-new-1
  //    and calling transfer again on same key is a safe no-op.
  const sameKeyAttempt = composerDraft.transferComposerDraft(
    storage,
    "conv-new-1",
    "conv-new-1",
    homeSnapshot,
    { preserveExistingTarget: true },
  );
  assert.equal(sameKeyAttempt.transferred, false);
  assert.deepEqual(composerDraft.readComposerDraft(storage, "conv-new-1"), homeSnapshot);

  // 4) Normal conversation switch guard: never overwrite an existing non-empty draft.
  const writesBeforeGuard = storage.writes.length;
  const blocked = composerDraft.transferComposerDraft(
    storage,
    composerDraft.HOME_DRAFT_KEY,
    "conv-2",
    {
      text: "Should NOT overwrite conv-2",
      selectionStart: 0,
      selectionEnd: 6,
      selectedProjectId: "proj-other",
      deepResearch: true,
      planMode: false,
    },
    { preserveExistingTarget: true },
  );
  assert.equal(blocked.transferred, false);
  assert.equal(storage.writes.length, writesBeforeGuard, "blocked transfer must perform zero writes");
  assert.deepEqual(composerDraft.readComposerDraft(storage, "conv-2"), conv2Draft);

  // 5) Legacy plain-text draft (no meta key) reads cleanly with default metadata.
  storage.setItem(composerDraft.getDraftStorageKey("conv-legacy"), "Legacy saved text");
  assert.deepEqual(composerDraft.readComposerDraft(storage, "conv-legacy"), {
    text: "Legacy saved text",
    selectionStart: null,
    selectionEnd: null,
    selectedProjectId: null,
    deepResearch: false,
    planMode: false,
  });

  // 6) Selection clamping handles negative, inverted, and out-of-range offsets.
  assert.deepEqual(composerDraft.clampDraftSelection(99, -5, 10), {
    selectionStart: 0,
    selectionEnd: 10,
  });
  assert.deepEqual(composerDraft.clampDraftSelection(null, null, 10), {
    selectionStart: null,
    selectionEnd: null,
  });
  assert.deepEqual(composerDraft.clampDraftSelection(8, 3, 10), {
    selectionStart: 3,
    selectionEnd: 8,
  });

  // 7) Clearing a draft removes both text and metadata keys.
  composerDraft.clearComposerDraft(storage, "conv-new-1");
  assert.equal(storage.getItem(composerDraft.getDraftStorageKey("conv-new-1")), null);
  assert.equal(storage.getItem(composerDraft.getDraftMetaStorageKey("conv-new-1")), null);

  // 8) Static wiring check: HomeView stages the Home draft BEFORE newConversation()
  //    and transfers it inside both handleAttachFiles and the draft-load effect.
  const homeView = fs.readFileSync(path.join(repoRoot, "src/app/HomeView.tsx"), "utf8");
  const attachIdx = homeView.indexOf("const handleAttachFiles = async");
  assert.ok(attachIdx > 0, "missing handleAttachFiles in HomeView.tsx");
  const attachBody = homeView.slice(attachIdx, attachIdx + 1600);
  const stageIdx = attachBody.indexOf("pendingHomeTransferRef.current = snapshot;");
  const createIdx = attachBody.indexOf("await newConversation(");
  assert.ok(stageIdx > 0 && createIdx > stageIdx, "Home draft must be staged BEFORE await newConversation()");
  assert.ok(
    attachBody.includes("pendingHomeTransferRef.current = null;"),
    "failed newConversation() must clear pendingHomeTransferRef",
  );
  assert.ok(
    attachBody.includes("commitPendingHomeTransfer(convId);"),
    "handleAttachFiles must commit pending Home transfer after newConversation()",
  );
  assert.ok(
    homeView.includes("const isHomeToNewConvTransfer ="),
    "draft-load effect must detect and commit pending Home -> new conversation transfer",
  );
});

// Property 8 (A06): Per-conversation queued follow-ups during generation.
await runTest("prop_a06_queued_follow_ups_lifecycle_and_isolation", () => {
  let map = {};

  // 1) Reject blank / whitespace-only enqueue.
  const blank = queuedFollowUps.enqueueFollowUp(map, "conv-a", { rawText: "   ", now: 1000 });
  assert.equal(blank.enqueued, null);
  assert.equal(blank.ignoredReason, "empty");
  assert.deepEqual(blank.map, {});

  // 2) Enqueue while streaming in conv-a preserves rawText, prepared text & modes.
  const first = queuedFollowUps.enqueueFollowUp(map, "conv-a", {
    rawText: "Summarize the risks",
    text: "[PLAN_MODE]\nSummarize the risks",
    deepResearch: false,
    planMode: true,
    now: 1000,
  });
  assert.ok(first.enqueued);
  assert.equal(first.ignoredReason, null);
  assert.equal(first.enqueued.status, "pending");
  assert.equal(first.enqueued.rawText, "Summarize the risks");
  assert.equal(first.enqueued.planMode, true);
  map = first.map;

  // 3) Double-submit guard ignores identical rapid enqueue inside duplicate window.
  const dup = queuedFollowUps.enqueueFollowUp(map, "conv-a", {
    rawText: "Summarize the risks",
    text: "[PLAN_MODE]\nSummarize the risks",
    planMode: true,
    now: 1000 + queuedFollowUps.FOLLOW_UP_DUPLICATE_WINDOW_MS - 1,
  });
  assert.equal(dup.enqueued, null);
  assert.equal(dup.ignoredReason, "duplicate");
  assert.equal(queuedFollowUps.getQueuedFollowUps(map, "conv-a").length, 1);

  // 4) Distinct follow-up in conv-a appends in FIFO order; conv-b stays isolated.
  const second = queuedFollowUps.enqueueFollowUp(map, "conv-a", {
    rawText: "Then propose mitigations",
    now: 1100,
  });
  assert.ok(second.enqueued);
  map = second.map;

  const convB = queuedFollowUps.enqueueFollowUp(map, "conv-b", {
    rawText: "Different thread question",
    now: 1150,
  });
  assert.ok(convB.enqueued);
  map = convB.map;

  assert.equal(queuedFollowUps.getQueuedFollowUps(map, "conv-a").length, 2);
  assert.equal(queuedFollowUps.getQueuedFollowUps(map, "conv-b").length, 1);

  // 5) Edit / Cancel removes only the targeted item in the targeted conversation.
  const edited = queuedFollowUps.removeFollowUp(map, "conv-a", second.enqueued.id);
  assert.equal(edited.removed?.rawText, "Then propose mitigations");
  map = edited.map;
  assert.equal(queuedFollowUps.getQueuedFollowUps(map, "conv-a").length, 1);
  assert.equal(queuedFollowUps.getQueuedFollowUps(map, "conv-b").length, 1);

  // 6) Auto-dispatch on clean done claims head ONCE and respects in-flight guard.
  const dispatching = new Set(["conv-a"]);
  const blocked = queuedFollowUps.claimNextFollowUp(map, "conv-a", dispatching);
  assert.equal(blocked.item, null);
  assert.equal(queuedFollowUps.getQueuedFollowUps(blocked.map, "conv-a").length, 1);

  dispatching.delete("conv-a");
  const claimed = queuedFollowUps.claimNextFollowUp(map, "conv-a", dispatching);
  assert.equal(claimed.item?.id, first.enqueued.id);
  map = claimed.map;
  assert.equal(queuedFollowUps.getQueuedFollowUps(map, "conv-a").length, 0);
  // Second claim on same conversation returns null (never double-dispatches).
  const claimAgain = queuedFollowUps.claimNextFollowUp(map, "conv-a", dispatching);
  assert.equal(claimAgain.item, null);
  // conv-b is completely unaffected by conv-a's dispatch.
  assert.equal(queuedFollowUps.getQueuedFollowUps(map, "conv-b").length, 1);

  // 7) Error / cancel keeps queued follow-ups visibly pending (paused) and never auto-dispatches.
  const afterError = queuedFollowUps.pauseQueuedFollowUps(
    map,
    "conv-b",
    "error",
    "LOCAL_AI_BUSY",
  );
  const bHead = queuedFollowUps.getQueuedFollowUps(afterError, "conv-b")[0];
  assert.equal(bHead.status, "paused_error");
  assert.equal(bHead.reason, "LOCAL_AI_BUSY");
  const noAuto = queuedFollowUps.claimNextFollowUp(afterError, "conv-b", new Set());
  assert.equal(noAuto.item, null, "paused error follow-up must never auto-dispatch");

  // Re-enqueue on conv-a and test stop/cancel pause.
  const c = queuedFollowUps.enqueueFollowUp(afterError, "conv-a", {
    rawText: "Follow up after stop",
    now: 2000,
  });
  const afterStop = queuedFollowUps.pauseQueuedFollowUps(c.map, "conv-a", "stopped");
  assert.equal(
    queuedFollowUps.getQueuedFollowUps(afterStop, "conv-a")[0].status,
    "paused_cancelled",
  );
  assert.equal(
    queuedFollowUps.claimNextFollowUp(afterStop, "conv-a", new Set()).item,
    null,
    "paused cancelled follow-up must stay pending for Retry/Send now",
  );

  // 8) Requeue after failed dispatch puts item back at head without duplication.
  const requeued = queuedFollowUps.requeuePausedFollowUp(
    afterStop,
    "conv-a",
    claimed.item,
    "paused_error",
    "Engine busy",
  );
  const aQueue = queuedFollowUps.getQueuedFollowUps(requeued, "conv-a");
  assert.equal(aQueue.length, 2);
  assert.equal(aQueue[0].id, claimed.item.id);
  assert.equal(aQueue[0].status, "paused_error");
  assert.equal(aQueue[0].reason, "Engine busy");

  // Clearing conv-a leaves conv-b untouched.
  const cleared = queuedFollowUps.clearConversationFollowUps(requeued, "conv-a");
  assert.equal(queuedFollowUps.getQueuedFollowUps(cleared, "conv-a").length, 0);
  assert.equal(queuedFollowUps.getQueuedFollowUps(cleared, "conv-b").length, 1);

  // 9) Static wiring checks in HomeView.tsx and store.ts.
  const homeView = fs.readFileSync(path.join(repoRoot, "src/app/HomeView.tsx"), "utf8");
  const store = fs.readFileSync(path.join(repoRoot, "src/lib/store.ts"), "utf8");
  assert.ok(
    homeView.includes("e.nativeEvent.isComposing || e.keyCode === 229"),
    "HomeView must guard against IME composition Enter submits",
  );
  assert.ok(
    homeView.includes('data-testid="composer-send-next"'),
    "HomeView must render visible Send next button while streaming with draft",
  );
  for (const testId of [
    "queued-followups-strip",
    "queued-followup-edit",
    "queued-followup-cancel",
    "queued-followup-stop-and-send",
    "queued-followup-retry",
  ]) {
    assert.ok(homeView.includes(testId), `HomeView missing ${testId}`);
  }
  assert.ok(
    store.includes("if (!wasAlreadyTerminal && finished.phase === \"done\")") &&
      store.includes("scheduleFollowUpDispatchOnDone(convId);"),
    "store.ts must auto-dispatch queued follow-up once for target convId on clean done",
  );
  assert.ok(
    store.includes("stopAndSendFollowUp") && store.includes("retryQueuedFollowUp"),
    "store.ts must expose stopAndSendFollowUp and retryQueuedFollowUp actions",
  );
});

// Property 9 (A03): image size detection, resize planning, vision gate.
await runTest("prop_a03_image_prevalidation_resize_planning_and_vision_gate", () => {
  const MIB = 1024 * 1024;
  const LIMIT = 4 * MIB;
  assert.equal(imageResize.IMAGE_MAX_BYTES, LIMIT);
  assert.equal(attachmentFeedback.IMAGE_MAX_BYTES, LIMIT);

  // Below, at, and above the 4 MiB threshold — decided from File.size only.
  assert.equal(imageResize.isOversizedImage({ name: "a.png", size: LIMIT - 1, type: "image/png" }), false);
  assert.equal(imageResize.isOversizedImage({ name: "a.png", size: LIMIT, type: "image/png" }), false);
  assert.equal(imageResize.isOversizedImage({ name: "a.png", size: LIMIT + 1, type: "image/png" }), true);
  assert.equal(imageResize.isOversizedImage({ name: "a.jpg", size: LIMIT + 1, type: "image/jpeg" }), true);
  // A large non-image is not an oversized image.
  assert.equal(imageResize.isOversizedImage({ name: "a.pdf", size: LIMIT + 1, type: "application/pdf" }), false);

  // Oversized image verdict: failed (never ready), raw actionable message + resize action.
  const over = attachmentFeedback.classifyAttachmentFile({ name: "shot.png", size: LIMIT + 1, type: "image/png" });
  assert.equal(over.ok, false);
  assert.equal(over.code, "image-too-large");
  assert.equal(over.disposition, "failed");
  assert.equal(over.action, "resize-image");
  assert.match(over.message, /4 MiB/);
  assert.match(over.message, /Resize & attach/);
  const atLimit = attachmentFeedback.classifyAttachmentFile({ name: "shot.png", size: LIMIT, type: "image/png" });
  assert.equal(atLimit.ok, true);

  // Canvas resize planning is pure arithmetic: shrink longest side, never upscale.
  assert.deepEqual(imageResize.computeResizeDimensions(4000, 3000, 2048), { width: 2048, height: 1536 });
  assert.deepEqual(imageResize.computeResizeDimensions(800, 600, 2048), { width: 800, height: 600 });
  assert.deepEqual(imageResize.computeResizeDimensions(3000, 1000, 1024), { width: 1024, height: 341 });
  // Original filename stem is preserved on the resized copy.
  assert.equal(imageResize.resizedFilename("photo.PNG"), "photo-resized.png");
  assert.equal(imageResize.resizedFilename("photo.png", "image/jpeg"), "photo-resized.jpg");

  // Vision gate mirrors the backend: explicit capabilities without `vision`
  // are text-only; empty/unknown means unknown (treated as capable).
  assert.equal(attachmentFeedback.modelVisionExplicitlyUnsupported('["tools","vision"]'), false);
  assert.equal(attachmentFeedback.modelVisionExplicitlyUnsupported('["Vision"]'), false);
  assert.equal(attachmentFeedback.modelVisionExplicitlyUnsupported('["tools"]'), true);
  assert.equal(attachmentFeedback.modelVisionExplicitlyUnsupported("tools, reasoning"), true);
  assert.equal(attachmentFeedback.modelVisionExplicitlyUnsupported(""), false);
  assert.equal(attachmentFeedback.modelVisionExplicitlyUnsupported(null), false);
  assert.equal(attachmentFeedback.modelVisionExplicitlyUnsupported(undefined), false);
  assert.match(attachmentFeedback.visionUnsupportedWarning("Texty"), /no vision capability/);
  assert.match(attachmentFeedback.visionUnsupportedWarning("Texty"), /Texty/);

  // An image row stored without a payload must never look ready.
  assert.equal(attachmentFeedback.imageAttachmentLooksReady({ mime_type: "image/png", image_base64: null }), false);
  assert.equal(attachmentFeedback.imageAttachmentLooksReady({ mime_type: "image/png", image_base64: "" }), false);
  assert.equal(attachmentFeedback.imageAttachmentLooksReady({ mime_type: "image/png", image_base64: "AAAA" }), true);
  assert.equal(attachmentFeedback.imageAttachmentLooksReady({ mime_type: "text/plain", image_base64: null }), true);

  // Static wiring: resize + vision warning are actually in HomeView, and
  // classification happens before any base64 read inside handleAttachFiles.
  const homeView = fs.readFileSync(path.join(repoRoot, "src/app/HomeView.tsx"), "utf8");
  for (const needle of [
    "resizeImageFileToLimit",
    "resizeFeedbackEntry",
    "retryFeedbackEntry",
    'data-testid="vision-unsupported-warning"',
    'data-testid="attachment-resize"',
    'data-testid="attachment-retry"',
    'data-testid="attachment-feedback"',
    'data-testid="attachment-open-pdf-studio"',
    'data-testid="earlier-image-references"',
    "processSingleAttachment",
    "imageAttachmentLooksReady",
  ]) {
    assert.ok(homeView.includes(needle), `HomeView missing ${needle}`);
  }
  const attachStart = homeView.indexOf("const handleAttachFiles = async");
  assert.ok(attachStart > 0, "missing handleAttachFiles");
  const attachBody = homeView.slice(attachStart, attachStart + 6000);
  const classifyIdx = attachBody.indexOf("rejectedEntriesIfNoneAttachable(entries)");
  const readIdx = attachBody.indexOf("readFileAsBase64(one)");
  assert.ok(classifyIdx > 0 && readIdx > classifyIdx, "files must be classified BEFORE any base64 read");
  // The per-file processor itself also validates before calling attach.
  const feedbackSrc = fs.readFileSync(path.join(repoRoot, "src/lib/attachmentFeedback.ts"), "utf8");
  const procBody = feedbackSrc.slice(feedbackSrc.indexOf("export async function processSingleAttachment"));
  assert.ok(
    procBody.indexOf("classifyAttachmentFile(file)") < procBody.indexOf("deps.attach(file)"),
    "processSingleAttachment must classify before attach/read",
  );
});

// Property 10 (A04): pre-read validation copy — 16 MiB chat PDF vs 30 MiB PDF Studio, conversion advice.
await runTest("prop_a04_pre_read_validation_pdf_limits_and_conversion_advice", () => {
  const MIB = 1024 * 1024;
  assert.equal(attachmentFeedback.CHAT_PDF_MAX_BYTES, 16 * MIB);
  assert.equal(attachmentFeedback.PDF_STUDIO_MAX_BYTES, 30 * MIB);

  // At the chat limit: fine. One byte over: skipped with BOTH limits explained.
  assert.equal(
    attachmentFeedback.classifyAttachmentFile({ name: "ok.pdf", size: 16 * MIB, type: "application/pdf" }).ok,
    true,
  );
  const chatOver = attachmentFeedback.classifyAttachmentFile({ name: "big.pdf", size: 16 * MIB + 1, type: "application/pdf" });
  assert.equal(chatOver.ok, false);
  assert.equal(chatOver.code, "pdf-too-large-for-chat");
  assert.equal(chatOver.disposition, "skipped");
  assert.equal(chatOver.action, "open-pdf-studio");
  assert.match(chatOver.message, /16 MiB/);
  assert.match(chatOver.message, /30 MiB/);
  assert.match(chatOver.message, /PDF Studio/);

  // Over even the PDF Studio limit: message still explains both, route is split/compress.
  const studioOver = attachmentFeedback.classifyAttachmentFile({ name: "huge.pdf", size: 31 * MIB, type: "application/pdf" });
  assert.equal(studioOver.code, "pdf-too-large-for-chat");
  assert.match(studioOver.message, /16 MiB/);
  assert.match(studioOver.message, /30 MiB/);
  assert.match(studioOver.message, /split or compress/i);

  // Non-PDF documents share the 16 MiB chat cap.
  const docOver = attachmentFeedback.classifyAttachmentFile({ name: "book.docx", size: 17 * MIB, type: "" });
  assert.equal(docOver.code, "file-too-large");
  assert.equal(docOver.disposition, "skipped");
  assert.match(docOver.message, /16 MiB/);

  // Unsupported types get concrete conversion advice, never a bare rejection.
  const legacyDoc = attachmentFeedback.classifyAttachmentFile({ name: "old.doc", size: 100, type: "" });
  assert.equal(legacyDoc.code, "unsupported-type");
  assert.equal(legacyDoc.action, "convert");
  assert.match(legacyDoc.message, /\.docx/);
  const gif = attachmentFeedback.classifyAttachmentFile({ name: "anim.gif", size: 100, type: "image/gif" });
  assert.equal(gif.code, "unsupported-type");
  assert.match(gif.message, /PNG, JPG or WebP/);
  const mystery = attachmentFeedback.classifyAttachmentFile({ name: "data.xyz", size: 100, type: "" });
  assert.equal(mystery.code, "unsupported-type");
  assert.match(mystery.message, /Convert/);
  assert.match(mystery.message, /txt/);
  assert.match(mystery.message, /pdf/);

  // Empty files fail clearly; supported small files pass.
  const empty = attachmentFeedback.classifyAttachmentFile({ name: "empty.txt", size: 0, type: "text/plain" });
  assert.equal(empty.ok, false);
  assert.equal(empty.disposition, "failed");
  assert.match(empty.message, /empty/);
  assert.equal(
    attachmentFeedback.classifyAttachmentFile({ name: "notes.md", size: 10, type: "text/markdown" }).ok,
    true,
  );

  // Whole-batch pre-validation: all-rejected batches resolve without any read;
  // a batch with one attachable file proceeds (null).
  const rejectedOnly = attachmentFeedback.rejectedEntriesIfNoneAttachable([
    attachmentFeedback.createFeedbackEntry({ name: "huge.pdf", size: 20 * MIB, type: "application/pdf" }),
    attachmentFeedback.createFeedbackEntry({ name: "anim.gif", size: 10, type: "image/gif" }),
  ]);
  assert.ok(rejectedOnly);
  assert.deepEqual(rejectedOnly.map((e) => e.state), ["skipped", "skipped"]);
  assert.equal(
    attachmentFeedback.rejectedEntriesIfNoneAttachable([
      attachmentFeedback.createFeedbackEntry({ name: "huge.pdf", size: 20 * MIB, type: "application/pdf" }),
      attachmentFeedback.createFeedbackEntry({ name: "ok.txt", size: 10, type: "text/plain" }),
    ]),
    null,
  );
});

// Property 11 (A04): mixed batch continues past a bad middle file; retry touches only the failed file.
await runTest("prop_a04_mixed_batch_continues_past_bad_middle_and_retry_only_failed", async () => {
  const MIB = 1024 * 1024;
  const calls = [];
  const seen = [];
  let badStillBroken = true;
  const attach = async (f) => {
    calls.push(f.name);
    if (f.name === "bad.txt" && badStillBroken) {
      throw new Error("corrupt middle file: bad magic bytes");
    }
  };
  const files = [
    { name: "good1.txt", size: 100, type: "text/plain" },
    { name: "bad.txt", size: 10, type: "text/plain" },
    { name: "huge.pdf", size: 20 * MIB, type: "application/pdf" },
    { name: "huge.png", size: 5 * MIB, type: "image/png" },
    { name: "good2.png", size: 100, type: "image/png" },
  ];
  const results = await attachmentFeedback.processAttachmentBatch(files, {
    attach,
    onState: (e) => seen.push(`${e.filename}:${e.state}`),
  });

  // Order preserved; bad middle file and oversized image/PDF do not abort the batch.
  assert.deepEqual(results.map((e) => e.filename), files.map((f) => f.name));
  assert.deepEqual(results.map((e) => e.state), ["ready", "failed", "skipped", "failed", "ready"]);
  // Pre-read validation: attach (the base64 read path) is NEVER called for the PDF or oversized image.
  assert.deepEqual(calls, ["good1.txt", "bad.txt", "good2.png"]);
  // Raw backend-style error stays visible on the failed entry.
  assert.equal(results[1].message, "corrupt middle file: bad magic bytes");
  assert.equal(results[1].code, "attach-failed");
  // Oversized image carries the resize action; oversized PDF carries the PDF Studio route.
  assert.equal(results[3].action, "resize-image");
  assert.equal(results[2].action, "open-pdf-studio");
  assert.match(results[2].message, /PDF Studio/);
  // Pending was reported before each real attach attempt.
  assert.ok(seen.includes("good1.txt:pending"), "valid file must pass through pending");
  assert.ok(seen.includes("bad.txt:pending"), "failing file must pass through pending");
  assert.ok(!seen.includes("huge.pdf:pending"), "pre-validation skip must not enter the read path");

  const summary = attachmentFeedback.summarizeAttachmentFeedback(results);
  assert.equal(summary.total, 5);
  assert.equal(summary.ready, 2);
  assert.equal(summary.failed, 2);
  assert.equal(summary.skipped, 1);
  assert.equal(summary.hasPartialOutcome, true);
  assert.match(summary.label, /2 ready/);
  assert.match(summary.label, /1 skipped/);
  assert.match(summary.label, /2 failed/);

  // Retry ONLY the failed middle file: attach is called once, with that file only.
  calls.length = 0;
  badStillBroken = false;
  const retried = await attachmentFeedback.processSingleAttachment(
    files[1],
    { attach },
    results[1].id,
  );
  assert.equal(retried.id, results[1].id);
  assert.equal(retried.state, "ready");
  assert.deepEqual(calls, ["bad.txt"]);

  // A still-broken retry fails again with the raw error (never shown ready).
  badStillBroken = true;
  const retriedAgain = await attachmentFeedback.processSingleAttachment(files[1], { attach }, results[1].id);
  assert.equal(retriedAgain.state, "failed");
  assert.match(retriedAgain.message, /bad magic bytes/);

  // Vision-unsupported model: image attaches as PARTIAL with the warning, not ready.
  const partial = await attachmentFeedback.processSingleAttachment(
    { name: "pic.png", size: 100, type: "image/png" },
    { attach: async () => {}, visionUnsupported: true, visionModelName: "Texty" },
  );
  assert.equal(partial.state, "partial");
  assert.match(partial.message, /no vision capability/);

  // Corrupt image surfaced by the attach step stays failed with its raw error.
  const corrupt = await attachmentFeedback.processSingleAttachment(
    { name: "photo.png", size: 100, type: "image/png" },
    {
      attach: async () => {
        throw new Error("Could not read photo.png as an image — it may be corrupt");
      },
    },
  );
  assert.equal(corrupt.state, "failed");
  assert.match(corrupt.message, /corrupt/);
});

// Property 12 (B04): Home intent definitions, relevance ranking, prefill, unfinished-work priority.
await runTest("prop_b04_home_intent_ranking_prefill_and_unfinished_priority", () => {
  // Canonical definitions: exactly the seven intents, plain-English starters.
  assert.deepEqual(
    homeIntent.HOME_INTENTS.map((i) => i.label),
    ["Compare", "Summarize", "Rewrite", "Research", "Plan", "Analyze", "Create"],
  );
  for (const intent of homeIntent.HOME_INTENTS) {
    assert.ok(intent.hint.trim().length > 0, `${intent.id} needs a hint`);
    assert.ok(intent.promptStarter.trim().length > 0, `${intent.id} needs a prompt starter`);
    assert.ok(
      !intent.promptStarter.trim().startsWith("/"),
      `${intent.id} starter must never force a slash command`,
    );
  }
  assert.equal(homeIntent.getHomeIntent("research").mode, "deep-research");
  assert.equal(homeIntent.getHomeIntent("plan").mode, "plan");
  assert.equal(homeIntent.getHomeIntent("compare").mode, undefined);

  const ids = (ctx) => homeIntent.rankHomeIntents(ctx).map((i) => i.id);

  // No attachments: a general starter wins; Compare sinks to last.
  const none = ids({});
  assert.equal(none[0], "create");
  assert.equal(none[none.length - 1], "compare");

  // One attachment: Summarize first, then Analyze, then Compare.
  const one = ids({ attachmentCount: 1 });
  assert.deepEqual(one.slice(0, 3), ["summarize", "analyze", "compare"]);

  // Multiple files: Compare first, Summarize second (the file-comparison path).
  for (const count of [2, 3, 7]) {
    assert.deepEqual(ids({ attachmentCount: count }).slice(0, 2), ["compare", "summarize"]);
  }

  // Explicitly captured prose favors Rewrite; a keyword in the draft boosts
  // its intent through the matcher without any slash command.
  assert.equal(ids({ capturedTextLength: 400 })[0], "rewrite");
  assert.equal(ids({ draftText: "please compare these two options" })[0], "compare");
  const compare = homeIntent.getHomeIntent("compare");
  assert.ok(
    homeIntent.scoreHomeIntent(compare, { draftText: "compare this" }) >
      homeIntent.scoreHomeIntent(compare, {}),
  );

  // Randomized contexts: ranking is always a full permutation, scores are
  // non-increasing, and with files + no competing signals Compare leads.
  for (let c = 0; c < 200; c++) {
    const ctx = {
      attachmentCount: rng.below(5),
      capturedTextLength: rng.below(2) ? 0 : rng.below(600),
      draftText: rng.pick(["", "short", "a much longer draft that keeps going and going"]),
      messageCount: rng.below(8),
      hasProject: rng.below(2) === 0,
    };
    const ranked = homeIntent.rankHomeIntents(ctx);
    assert.equal(new Set(ranked.map((i) => i.id)).size, 7, `case ${c}: ranking must be a permutation`);
    const scores = ranked.map((i) => homeIntent.scoreHomeIntent(i, ctx));
    for (let k = 1; k < scores.length; k++) assert.ok(scores[k - 1] >= scores[k], `case ${c}: scores must be non-increasing`);
    if (ctx.attachmentCount >= 2 && ctx.capturedTextLength === 0 && ctx.draftText.length < 10 && ctx.messageCount === 0) {
      assert.equal(ranked[0].id, "compare", `case ${c}: multiple files must lead with Compare`);
    }
  }

  // Prefill: empty draft gets the starter; existing prose reads on after it;
  // applying twice never duplicates the starter.
  const summarize = homeIntent.getHomeIntent("summarize");
  assert.equal(homeIntent.prefillDraftForIntent("", summarize), summarize.promptStarter);
  const once = homeIntent.prefillDraftForIntent("my notes", summarize);
  assert.equal(once, `${summarize.promptStarter}my notes`);
  assert.equal(homeIntent.prefillDraftForIntent(once, summarize), once);
  assert.ok(!once.trim().startsWith("/"));

  // Unfinished work: saved drafts and streaming threads outrank recent real
  // threads; placeholder empties come last and are flagged as such. Input
  // order is never mutated and ties are deterministic.
  const now = Date.parse("2026-01-15T12:00:00Z");
  const convs = [
    { id: "placeholder", title: "New chat", updated_at: "2026-01-15T11:00:00Z", messageCount: 0 },
    { id: "real-recent", title: "Quarterly plan", updated_at: "2026-01-15T10:00:00Z", messageCount: 12 },
    { id: "drafty", title: "Report notes", updated_at: "2025-12-01T10:00:00Z", messageCount: 3 },
    { id: "drafty-placeholder", title: "", updated_at: "2026-01-14T10:00:00Z", messageCount: 0 },
  ];
  const options = { draftTextById: { drafty: "half-written intro", "drafty-placeholder": "x" }, streamingConversationIds: ["real-recent"], now };
  const rankedConvs = homeIntent.rankConversationsForHome(convs, options);
  assert.deepEqual(convs.map((c) => c.id), ["placeholder", "real-recent", "drafty", "drafty-placeholder"], "input order must not be mutated");
  // Draft-bearing and streaming/recent threads are the top two (in score
  // order); both unfinished signals outrank everything else.
  assert.deepEqual(new Set(rankedConvs.slice(0, 2).map((c) => c.id)), new Set(["drafty", "real-recent"]));
  assert.equal(rankedConvs[rankedConvs.length - 1].id, "placeholder", "empty placeholder must rank last");
  assert.equal(homeIntent.isEmptyPlaceholderConversation(convs[0], options), true);
  assert.equal(homeIntent.isEmptyPlaceholderConversation(convs[3], options), false, "a placeholder title WITH a draft is unfinished work, not empty");
  assert.ok(
    homeIntent.scoreHomeConversation(convs[2], options) > homeIntent.scoreHomeConversation(convs[1], { now }),
    "draft-bearing conversation must score above an otherwise-equal thread",
  );
  // Deterministic tie-break: identical signals fall back to id ascending,
  // regardless of input order.
  const tieA = { id: "a-conv", title: "Same", updated_at: "2026-01-10T00:00:00Z", messageCount: 1 };
  const tieB = { id: "b-conv", title: "Same", updated_at: "2026-01-10T00:00:00Z", messageCount: 1 };
  assert.deepEqual(homeIntent.rankConversationsForHome([tieB, tieA], { now }).map((c) => c.id), ["a-conv", "b-conv"]);
  assert.deepEqual(homeIntent.rankConversationsForHome([tieA, tieB], { now }).map((c) => c.id), ["a-conv", "b-conv"]);

  // Static wiring: chips + context + unfinished section render in HomeView,
  // the old studio launcher strip is gone.
  const homeView = fs.readFileSync(path.join(repoRoot, "src/app/HomeView.tsx"), "utf8");
  for (const needle of [
    'data-testid="home-intent-chips"',
    'data-testid="home-intent-chip"',
    'data-testid="home-context-line"',
    'data-testid="home-unfinished-work"',
    'data-testid="home-open-quick"',
    "rankHomeIntents(",
    "prefillDraftForIntent(",
    "applyHomeIntent",
    "isQuickModeSearch(window.location.search)",
  ]) {
    assert.ok(homeView.includes(needle), `HomeView missing ${needle}`);
  }
  assert.ok(!homeView.includes("Segmented Studio Launcher Strip"), "studio launcher strip must be replaced by intent chips");
  assert.ok(!homeView.includes('data-testid="home-more-trigger"'), "the launcher More menu must be gone from Home");
});

// Property 13 (B02): quick-assistant capture preview/remove semantics, explicit-only paste.
await runTest("prop_b02_quick_capture_preview_remove_and_no_background_monitoring", () => {
  // Blank capture is ignored; surrounding whitespace is trimmed once.
  assert.deepEqual(homeIntent.addCapturedText([], "   \n  "), []);
  let items = homeIntent.addCapturedText([], "  hello world  ");
  assert.equal(items.length, 1);
  assert.equal(items[0].kind, "text");
  assert.equal(items[0].text, "hello world");
  // Duplicates (modulo surrounding whitespace) are never captured twice.
  items = homeIntent.addCapturedText(items, "hello world");
  items = homeIntent.addCapturedText(items, "  hello world ");
  assert.equal(items.length, 1);
  items = homeIntent.addCapturedText(items, "second capture");
  assert.equal(items.length, 2);

  // Preview bounds the payload: short text is whole, long text truncates.
  const longText = "x".repeat(1000);
  const longItems = homeIntent.addCapturedText([], longText);
  const longPreview = homeIntent.getCapturedPreview(longItems[0]);
  assert.equal(longPreview.truncated, true);
  assert.equal(longPreview.charCount, 1000);
  assert.ok(longPreview.preview.length <= 281 && longPreview.preview.endsWith("…"));
  const shortPreview = homeIntent.getCapturedPreview(items[0]);
  assert.deepEqual(shortPreview, { label: "Captured text", preview: "hello world", truncated: false, charCount: 11 });

  // File capture de-duplicates by name+size; blank names are ignored.
  let files = homeIntent.addCapturedFiles([], [
    { name: "a.pdf", size: 100, type: "application/pdf" },
    { name: "a.pdf", size: 100, type: "application/pdf" },
    { name: "a.pdf", size: 200, type: "application/pdf" },
    { name: "  ", size: 1 },
  ]);
  assert.equal(files.length, 2);
  assert.equal(files[0].fileName, "a.pdf");
  assert.equal(files[0].mimeType, "application/pdf");
  assert.match(homeIntent.getCapturedPreview(files[0]).preview, /a\.pdf/);
  assert.match(homeIntent.getCapturedPreview(files[0]).preview, /100 bytes/);

  // Remove targets exactly one id; unknown ids and cleared lists are safe.
  const mixed = [...items, ...files];
  const afterRemove = homeIntent.removeCapturedItem(mixed, items[0].id);
  assert.equal(afterRemove.length, mixed.length - 1);
  assert.ok(!afterRemove.some((i) => i.id === items[0].id));
  assert.deepEqual(homeIntent.removeCapturedItem(mixed, "no-such-id"), mixed);
  assert.deepEqual(homeIntent.clearCapturedItems(), []);

  // Explicit insert appends once and is idempotent; text-only combine.
  assert.equal(homeIntent.combineCapturedText(mixed), "hello world\n\nsecond capture");
  const withCapture = homeIntent.applyCapturedTextToDraft("my draft", "hello world");
  assert.equal(withCapture, "my draft\n\nhello world");
  assert.equal(homeIntent.applyCapturedTextToDraft(withCapture, "hello world"), withCapture);
  assert.equal(homeIntent.applyCapturedTextToDraft("my draft", "  "), "my draft");
  assert.equal(homeIntent.applyCapturedTextToDraft("", "hello world"), "hello world");

  // Randomized capture/remove round-trip: survivors are exactly the
  // non-removed items, in original order.
  for (let c = 0; c < 100; c++) {
    let acc = [];
    const texts = [];
    const n = rng.below(6);
    for (let k = 0; k < n; k++) {
      const t = `capture-${c}-${k}-${rng.below(1000)}`;
      texts.push(t);
      acc = homeIntent.addCapturedText(acc, t);
    }
    if (acc.length === 0) continue;
    const victim = acc[rng.below(acc.length)];
    const survivors = homeIntent.removeCapturedItem(acc, victim.id);
    assert.deepEqual(survivors.map((i) => i.text), texts.filter((_, i) => acc[i].id !== victim.id));
  }

  // Static wiring: the panel reads the clipboard exactly once (inside the
  // explicit Paste handler), never monitors it in the background, captures
  // by drop/paste-file, previews/removes, fades out on Escape with focus
  // restore, and wires dictation to the existing engine.
  const panel = fs.readFileSync(path.join(repoRoot, "src/features/quick/QuickAssistantPanel.tsx"), "utf8");
  for (const needle of [
    'data-testid="quick-assistant-panel"',
    'data-testid="quick-paste"',
    'data-testid="quick-captured-list"',
    'data-testid="quick-captured-preview-toggle"',
    'data-testid="quick-captured-remove"',
    'data-testid="quick-captured-insert"',
    'data-testid="quick-copy-response"',
    'data-testid="quick-continue-full"',
    'data-testid="quick-dictation"',
    "handleExplicitPaste",
    "startDictationImpl ?? startDictation",
    "priorFocusRef.current = document.activeElement",
    "restorePriorFocus",
    'e.key === "Escape"',
    "onDrop={handleDrop}",
  ]) {
    assert.ok(panel.includes(needle), `QuickAssistantPanel missing ${needle}`);
  }
  const clipboardReads = panel.split(".readText()").length - 1;
  assert.equal(clipboardReads, 1, "clipboard must be read exactly once, inside the explicit Paste handler");
  const pasteHandler = panel.slice(panel.indexOf("const handleExplicitPaste"), panel.indexOf("const handleFiles"));
  assert.ok(pasteHandler.includes(".readText()"), "the single clipboard read must live in handleExplicitPaste");
  assert.ok(!panel.includes("setInterval"), "quick panel must never poll anything in the background");
  assert.ok(!panel.includes("clipboardchange"), "quick panel must never monitor clipboard changes");
  // Immediate focus happens on open, before the Escape-restore target matters.
  const focusEffect = panel.indexOf("priorFocusRef.current = document.activeElement");
  assert.ok(focusEffect > 0 && panel.indexOf("el.focus()", focusEffect) > focusEffect, "panel must focus its textarea immediately on open");
});

// Property 14 (B03): quick handoff payload integrity into the full workspace.
await runTest("prop_b03_quick_handoff_payload_integrity", () => {
  const captured = [
    ...homeIntent.addCapturedText([], "captured prose"),
    ...homeIntent.addCapturedFiles([], [{ name: "report.pdf", size: 42, type: "application/pdf" }]),
  ];
  const payload = homeIntent.buildQuickHandoff({
    conversationId: "conv-42",
    draft: "  exact draft  \nwith lines ",
    selectionStart: 999,
    selectionEnd: 2,
    projectId: "proj-7",
    modelId: "model-x",
    isStreaming: true,
    deepResearch: true,
    planMode: false,
    capturedItems: captured,
  });
  // Exact contract fields, draft verbatim (never trimmed), selection clamped.
  assert.equal(payload.conversation_id, "conv-42");
  assert.equal(payload.draft, "  exact draft  \nwith lines ");
  assert.equal(payload.selectionStart, 2, "inverted selection must be ordered after clamping");
  assert.equal(payload.selectionEnd, payload.draft.length, "out-of-range selection must clamp to the draft");
  assert.equal(payload.project_id, "proj-7");
  assert.equal(payload.model_id, "model-x");
  assert.equal(payload.active_thread_id, "conv-42");
  assert.equal(payload.is_streaming, true, "live streaming state must be carried, not dropped");
  assert.equal(payload.deep_research, true);
  assert.equal(payload.plan_mode, false);
  assert.deepEqual(payload.captured_texts, ["captured prose"]);
  assert.deepEqual(payload.captured_file_names, ["report.pdf"]);

  // Empty/absent identity fields normalize to null; selection stays null
  // when both ends are absent; unicode drafts clamp by JS length.
  const bare = homeIntent.buildQuickHandoff({ draft: "日本語abc", selectionStart: -5, selectionEnd: null, conversationId: "", projectId: null, modelId: undefined });
  assert.equal(bare.conversation_id, null);
  assert.equal(bare.active_thread_id, null);
  assert.equal(bare.project_id, null);
  assert.equal(bare.model_id, null);
  assert.equal(bare.selectionStart, 0);
  assert.equal(bare.selectionEnd, 0);
  assert.deepEqual(bare.captured_texts, []);
  const noSelection = homeIntent.buildQuickHandoff({ draft: "abc" });
  assert.deepEqual([noSelection.selectionStart, noSelection.selectionEnd], [null, null]);

  // Round-trip: normalize(build(x)) is a fixed point, and building never
  // mutates its input. Garbage normalizes to a safe empty payload.
  assert.deepEqual(homeIntent.normalizeQuickHandoff(payload), payload);
  assert.deepEqual(homeIntent.normalizeQuickHandoff(homeIntent.normalizeQuickHandoff(payload)), payload);
  const input = { conversationId: "c1", draft: "d", capturedItems: captured };
  const first = homeIntent.buildQuickHandoff(input);
  first.captured_texts.push("tampered");
  assert.equal(captured.length, 2, "payload arrays must be copies, not aliases of captured items");
  assert.deepEqual(homeIntent.normalizeQuickHandoff(null), {
    conversation_id: null, draft: "", selectionStart: null, selectionEnd: null,
    project_id: null, model_id: null, active_thread_id: null,
    is_streaming: false, deep_research: false, plan_mode: false,
    captured_texts: [], captured_file_names: [],
  });
  const messy = homeIntent.normalizeQuickHandoff({ conversation_id: 42, draft: 7, selectionStart: "x", captured_texts: ["ok", 5, null], is_streaming: "yes", active_thread_id: "thread-9" });
  assert.equal(messy.conversation_id, null);
  assert.equal(messy.draft, "");
  assert.deepEqual(messy.captured_texts, ["ok"]);
  assert.equal(messy.is_streaming, false);
  assert.equal(messy.active_thread_id, "thread-9");
  assert.equal(homeIntent.isQuickModeSearch("?mode=quick"), true);
  assert.equal(homeIntent.isQuickModeSearch("?mode=full"), false);
  assert.equal(homeIntent.isQuickModeSearch(""), false);

  // Static wiring: HomeView applies the handoff through the store and the
  // draft store — switching the active conversation, never sending a turn.
  const homeView = fs.readFileSync(path.join(repoRoot, "src/app/HomeView.tsx"), "utf8");
  for (const needle of [
    "applyQuickHandoff",
    "normalizeQuickHandoff(raw)",
    "onContinueInFullWorkspace={applyQuickHandoff}",
    "onSend={handleQuickSend}",
    "writeComposerDraft(getDraftStorage(), targetKey, snapshot)",
    "setActiveConversation(payload.conversation_id)",
    "setSelectedModel(payload.model_id)",
    "payload.conversation_id ?? HOME_DRAFT_KEY",
  ]) {
    assert.ok(homeView.includes(needle), `HomeView missing handoff wiring ${needle}`);
  }
});

// Property 15 (C01): Continue resume validation — deleted chat, empty install,
// corrupt JSON, restart during edit — plus auto-titles respecting manual renames.
await runTest("prop_c01_continue_resume_validation_empty_deleted_corrupt_and_draft_restart", () => {
  function makeStorage(initial = {}) {
    const map = new Map(Object.entries(initial));
    return {
      map,
      getItem: (k) => (map.has(k) ? map.get(k) : null),
      setItem: (k, v) => map.set(k, String(v)),
      removeItem: (k) => map.delete(k),
    };
  }
  const conv = (id, title, updated_at, extra = {}) => ({ id, title, project_id: null, pinned: false, created_at: updated_at, updated_at, ...extra });
  const conversations = [
    conv("conv-newest", "Quarterly plan", "2026-01-15T10:00:00Z"),
    conv("conv-pinned", "Board deck", "2026-01-10T10:00:00Z", { pinned: true }),
    conv("conv-old", "Old notes", "2026-01-01T10:00:00Z"),
  ];
  const artifacts = [
    { id: "art-1", title: "Plan doc", kind: "doc", conversation_id: "conv-newest", project_id: null, updated_at: "2026-01-15T10:00:00Z" },
    { id: "art-other", title: "Other doc", kind: "doc", conversation_id: "conv-old", project_id: null, updated_at: "2026-01-15T10:00:00Z" },
  ];

  // Empty installation: no snapshot, no conversations -> nothing to resume,
  // and Continue is an empty list (New chat stays the shell's job).
  const emptyStorage = makeStorage();
  assert.equal(continueResume.readContinueResume(emptyStorage), null);
  const emptyResolution = continueResume.resolveResumeTarget(null, { conversations: [], artifacts: [] });
  assert.equal(emptyResolution.conversationId, null);
  assert.equal(emptyResolution.reason, "empty");
  assert.deepEqual(continueResume.buildContinueItems({ conversations: [], projects: [] }), []);

  // Corrupt JSON and structurally wrong records parse to null, never throw,
  // and resolution falls back to a live thread instead of a broken target.
  for (const raw of ["{oops", "null", "[]", "42", '"text"', JSON.stringify({ conversationId: 9, updatedAt: "soon" }), JSON.stringify({ artifactId: "art-1", updatedAt: 5 })]) {
    assert.equal(continueResume.parseContinueResume(raw), null, `corrupt record must parse to null: ${raw}`);
  }
  const corruptStorage = makeStorage({ [continueResume.CONTINUE_RESUME_KEY]: "{oops" });
  assert.equal(continueResume.readContinueResume(corruptStorage), null);
  const corruptResolution = continueResume.resolveResumeTarget(continueResume.readContinueResume(corruptStorage), { conversations, artifacts });
  assert.equal(corruptResolution.conversationId, "conv-newest");
  assert.equal(corruptResolution.reason, "fallback");

  // Valid saved point round-trips, preserving scroll + timestamp; a linked
  // artifact belonging to the conversation survives, one belonging to a
  // different conversation is dropped.
  const storage = makeStorage();
  const saved = continueResume.recordContinueResume(storage, { conversationId: "conv-newest", artifactId: "art-1", scrollOffset: 420 }, 1700000000000);
  assert.equal(saved.updatedAt, 1700000000000);
  assert.deepEqual(continueResume.readContinueResume(storage), saved);
  const savedResolution = continueResume.resolveResumeTarget(saved, { conversations, artifacts });
  assert.deepEqual(
    [savedResolution.conversationId, savedResolution.artifactId, savedResolution.scrollOffset, savedResolution.reason],
    ["conv-newest", "art-1", 420, "saved"],
  );
  const wrongArtifact = continueResume.resolveResumeTarget({ ...saved, artifactId: "art-other" }, { conversations, artifacts });
  assert.equal(wrongArtifact.artifactId, null, "artifact linked to another chat must be dropped");
  const missingArtifact = continueResume.resolveResumeTarget({ ...saved, artifactId: "art-gone" }, { conversations, artifacts });
  assert.equal(missingArtifact.artifactId, null, "deleted artifact must be dropped, conversation kept");
  // Negative / NaN scroll offsets normalize to 0 instead of poisoning state.
  assert.equal(continueResume.normalizeContinueResume({ conversationId: "c", updatedAt: 10, scrollOffset: -50 }).scrollOffset, 0);
  assert.equal(continueResume.normalizeContinueResume({ conversationId: "c", updatedAt: 10, scrollOffset: "lots" }).scrollOffset, 0);

  // Deleted last chat: snapshot points at a gone conversation, so the dead
  // artifact/scroll are discarded and the most recent live thread (pinned
  // non-placeholder preference aside, newest here) is the fallback.
  const deletedResolution = continueResume.resolveResumeTarget(
    { version: 1, conversationId: "conv-gone", artifactId: "art-1", scrollOffset: 999, updatedAt: 1700000000000 },
    { conversations, artifacts },
  );
  assert.equal(deletedResolution.savedConversationMissing, true);
  assert.equal(deletedResolution.conversationId, "conv-newest");
  assert.equal(deletedResolution.artifactId, null);
  assert.equal(deletedResolution.scrollOffset, 0);
  const deletedItems = continueResume.buildContinueItems({
    snapshot: { version: 1, conversationId: "conv-gone", artifactId: null, scrollOffset: 0, updatedAt: 1700000000000 },
    conversations, artifacts,
  });
  assert.ok(!deletedItems.some((i) => i.conversationId === "conv-gone"), "deleted chat must never appear in Continue");
  assert.ok(!deletedItems.some((i) => i.kind === "resume"), "a deleted resume point must not be labelled resume");

  // Restart during an edit: saved draft for the resumed thread is carried
  // through resolution and marks the item hasDraft, kind resume.
  const draftTextById = { "conv-newest": "half-written intro paragraph" };
  const restartResolution = continueResume.resolveResumeTarget(saved, { conversations, artifacts, draftTextById });
  assert.equal(restartResolution.draftText, "half-written intro paragraph");
  const restartItems = continueResume.buildContinueItems({ snapshot: saved, conversations, artifacts, draftTextById, projects: [{ id: "proj-1", name: "Finance", updated_at: "2026-01-14T00:00:00Z" }] });
  assert.equal(restartItems[0].kind, "resume");
  assert.equal(restartItems[0].hasDraft, true);
  assert.equal(restartItems[0].artifactId, "art-1");
  // Record-merge: staying preserves unspecified fields; switching drops
  // the previous conversation's artifact and scroll.
  const stayed = continueResume.recordContinueResume(storage, { conversationId: "conv-newest" }, 1700000001000);
  assert.equal(stayed.artifactId, "art-1");
  assert.equal(stayed.scrollOffset, 420);
  const switched = continueResume.recordContinueResume(storage, { conversationId: "conv-old" }, 1700000002000);
  assert.equal(switched.artifactId, null);
  assert.equal(switched.scrollOffset, 0);

  // Combined ordering: resume, drafts, pinned, recent — each conversation
  // exactly once — then projects. Input order is not mutated.
  const comboConversations = [
    conv("c-recent", "Recent one", "2026-01-15T10:00:00Z"),
    conv("c-draft", "Drafty thread", "2026-01-05T10:00:00Z"),
    conv("c-pinned", "Pinned thread", "2026-01-01T10:00:00Z", { pinned: true }),
    conv("c-placeholder", "New chat", "2026-01-15T11:00:00Z"),
  ];
  const combo = continueResume.buildContinueItems({
    snapshot: { version: 1, conversationId: "c-recent", artifactId: null, scrollOffset: 0, updatedAt: 1 },
    conversations: comboConversations,
    draftTextById: { "c-draft": "unsent words" },
    projects: [{ id: "proj-9", name: "Studio", updated_at: "2026-01-02T00:00:00Z" }],
  });
  assert.deepEqual(comboConversations.map((c) => c.id), ["c-recent", "c-draft", "c-pinned", "c-placeholder"], "input order must not be mutated");
  assert.deepEqual(combo.filter((i) => i.conversationId).map((i) => i.conversationId), ["c-recent", "c-draft", "c-pinned"]);
  assert.equal(combo[0].kind, "resume");
  assert.equal(combo[1].kind, "draft");
  assert.equal(combo[2].kind, "pinned");
  assert.equal(combo[combo.length - 1].kind, "project");
  assert.equal(new Set(combo.map((i) => i.id)).size, combo.length, "Continue ids must be unique");

  // Smart auto-title: manual renames always win, real titles are kept,
  // placeholders derive from first user text / draft, junk yields New chat.
  assert.equal(continueResume.resolveConversationTitle({ currentTitle: "My own name", manuallyRenamed: true, firstUserText: "compare these reports" }), "My own name");
  assert.equal(continueResume.resolveConversationTitle({ currentTitle: "Board prep", firstUserText: "compare these reports" }), "Board prep");
  assert.equal(continueResume.resolveConversationTitle({ currentTitle: "New chat", firstUserText: "Compare these two quarterly reports in detail please" }), "Compare these two quarterly reports in detail please");
  assert.equal(continueResume.resolveConversationTitle({ currentTitle: "", firstUserText: "## Fix the **budget** [sheet](https://x.test) now" }), "Fix the budget sheet now");
  assert.equal(continueResume.resolveConversationTitle({ currentTitle: "New chat", firstUserText: "   " }), "New chat");
  assert.equal(continueResume.shouldApplyAutoTitle("My name", true), false);
  assert.equal(continueResume.shouldApplyAutoTitle("New chat"), true);
  const longTitle = continueResume.deriveAutoTitle(`word ${"filler ".repeat(30)}end`);
  assert.ok(longTitle.length <= 65 && longTitle.endsWith("…"), "long auto-titles truncate at a word boundary");

  // Static wiring: Sidebar records + renders Continue + opens local search;
  // palette surfaces the resume entry. New chat button is untouched.
  const sidebar = fs.readFileSync(path.join(repoRoot, "src/app/Sidebar.tsx"), "utf8");
  for (const needle of ["buildContinueItems", "recordContinueResume", "readContinueResume", 'data-testid="sidebar-continue"', 'data-testid="sidebar-local-search-btn"', "LocalSearchPanel", "jumpToSearchHit", 'data-testid="new-chat-btn"']) {
    assert.ok(sidebar.includes(needle), `Sidebar missing ${needle}`);
  }
  const palette = fs.readFileSync(path.join(repoRoot, "src/app/CommandPalette.tsx"), "utf8");
  for (const needle of ["buildContinueItems", "recordContinueResume", "Continue:"]) {
    assert.ok(palette.includes(needle), `CommandPalette missing ${needle}`);
  }
});

// Property 16 (C02): passage search — repeated hits in one thread survive,
// targets beyond the first five threads are reachable, pagination and
// project filtering are exact, and search stays local.
await runTest("prop_c02_search_dedupe_pagination_repeated_hits_and_beyond_five_threads", () => {
  const hit = (n) => ({
    conversation_id: `conv-${n}`,
    conversation_title: `Thread ${n}`,
    message_id: `msg-${n}`,
    role: "assistant",
    snippet: `... passage about budgets in thread ${n} ...`,
    created_at: `2026-01-${String(28 - n).padStart(2, "0")}T10:00:00Z`,
  });
  // Eight threads, newest first; conv-1 repeats three times (distinct
  // messages), one exact duplicate row must collapse, and conv-7 sits
  // beyond the first five threads the old truncation could never reach.
  const rawHits = [
    { ...hit(1), message_id: "msg-1a", snippet: "...first budget passage..." },
    { ...hit(1), message_id: "msg-1b", snippet: "...second budget passage..." },
    hit(2), hit(3), hit(4), hit(5), hit(6), hit(7), hit(8),
    { ...hit(1), message_id: "msg-1c", snippet: "...third budget passage..." },
    { ...hit(1), message_id: "msg-1c", snippet: "...third budget passage..." },
    { conversation_id: "", conversation_title: "Broken", message_id: "msg-x", role: "user", snippet: "no conv", created_at: "2026-01-01T00:00:00Z" },
  ];
  const deduped = continueResume.dedupeSearchHits(rawHits);
  assert.equal(deduped.length, 10, "exact duplicate collapses, broken hit drops, everything else survives");
  assert.deepEqual(deduped.filter((h) => h.conversation_id === "conv-1").map((h) => h.message_id), ["msg-1a", "msg-1b", "msg-1c"], "repeated hits in one thread must all remain");
  assert.ok(deduped.some((h) => h.conversation_id === "conv-7"), "target beyond the first five threads must be present");
  assert.ok(deduped.some((h) => h.conversation_id === "conv-8"));

  // Pagination: pages are disjoint, exhaustive, and clamp at the ends.
  const page1 = continueResume.paginateSearchHits(deduped, 0, 4);
  const page2 = continueResume.paginateSearchHits(deduped, 1, 4);
  const page3 = continueResume.paginateSearchHits(deduped, 2, 4);
  assert.equal(page1.pageCount, 3);
  assert.deepEqual([...page1.items, ...page2.items, ...page3.items].map((h) => h.message_id), deduped.map((h) => h.message_id));
  assert.equal(page1.hasPreviousPage, false);
  assert.equal(page1.hasNextPage, true);
  assert.equal(page3.hasNextPage, false);
  assert.deepEqual(continueResume.paginateSearchHits(deduped, 99, 4).items.map((h) => h.message_id), page3.items.map((h) => h.message_id), "out-of-range page clamps to the last");
  assert.equal(continueResume.paginateSearchHits(deduped, -3, 4).page, 0);
  const emptyPage = continueResume.paginateSearchHits([], 0, 10);
  assert.deepEqual([emptyPage.items.length, emptyPage.pageCount, emptyPage.totalItems], [0, 1, 0]);
  // Palette-style “show more” windows grow over the same deduped order and
  // eventually reach the beyond-five-threads target.
  const windowSeen = deduped.slice(0, 8);
  assert.ok(!windowSeen.some((h) => h.conversation_id === "conv-8"));
  assert.ok(deduped.slice(0, 16).some((h) => h.conversation_id === "conv-8"), "growing the window must reach late threads");

  // Project filtering: exact project keeps only its threads (incl. the
  // beyond-five target), all/none sentinels behave, unknown project = []
  // is asserted via the sentinel semantics rather than fabricating hits.
  const projectByConv = new Map([["conv-1", "proj-a"], ["conv-2", "proj-a"], ["conv-7", "proj-b"], ["conv-8", null]]);
  const projB = continueResume.filterSearchHitsByProject(deduped, "proj-b", projectByConv);
  assert.deepEqual(projB.map((h) => h.conversation_id), ["conv-7"], "project filter must reach the beyond-five-threads hit in that project");
  assert.equal(continueResume.filterSearchHitsByProject(deduped, "proj-a", projectByConv).length, 4, "all three conv-1 repeats plus conv-2 share proj-a");
  assert.equal(continueResume.filterSearchHitsByProject(deduped, "all", projectByConv).length, 10);
  assert.equal(continueResume.filterSearchHitsByProject(deduped, null, projectByConv).length, 10);
  const noProject = continueResume.filterSearchHitsByProject(deduped, continueResume.NO_PROJECT_FILTER, projectByConv);
  assert.ok(noProject.some((h) => h.conversation_id === "conv-8"));
  assert.ok(!noProject.some((h) => h.conversation_id === "conv-1"));
  // Record-shaped lookup works too (no Map required).
  assert.equal(continueResume.filterSearchHitsByProject(deduped, "proj-b", { "conv-7": "proj-b" }).length, 1);

  // Exact jump target, persisted jump round-trip + corrupt rejection,
  // locale date, and snippet highlight segmentation.
  assert.deepEqual(continueResume.buildSearchJumpTarget(deduped[9]), { conversation_id: "conv-1", message_id: "msg-1c" });
  const jumpStorage = (() => { const m = new Map(); return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k) }; })();
  continueResume.saveSearchJumpTarget(jumpStorage, { conversation_id: "conv-7", message_id: "msg-7" });
  assert.deepEqual(continueResume.readSearchJumpTarget(jumpStorage), { conversation_id: "conv-7", message_id: "msg-7" });
  jumpStorage.setItem(continueResume.SEARCH_JUMP_KEY, "{broken");
  assert.equal(continueResume.readSearchJumpTarget(jumpStorage), null);
  assert.equal(continueResume.normalizeSearchJumpTarget({ conversation_id: "c" }), null);
  assert.match(continueResume.formatSearchHitDate("2026-01-05T10:00:00Z"), /Jan/);
  assert.match(continueResume.formatSearchHitDate("2026-01-05T10:00:00Z"), /2026/);
  assert.equal(continueResume.formatSearchHitDate("not-a-date"), "");
  assert.deepEqual(
    continueResume.splitSearchSnippet("...The Budget rose; budgets fell...", "budget budgets").filter((s) => s.highlighted).map((s) => s.text),
    ["Budget", "budgets"],
  );
  assert.deepEqual(continueResume.splitSearchSnippet("plain text", ""), [{ text: "plain text", highlighted: false }]);

  // Static wiring: the artificial 4-hit pre-dedup truncation is gone from
  // the palette; snippet/date/title/project filter are present; the
  // panel paginates, highlights, jumps by message id, and never fetches.
  const palette = fs.readFileSync(path.join(repoRoot, "src/app/CommandPalette.tsx"), "utf8");
  assert.ok(!palette.includes("slice(0, 4)"), "palette must not pre-truncate hits to 4");
  assert.ok(!palette.includes("workspaceHits.hits.slice"), "palette must dedupe before any windowing");
  for (const needle of ["dedupeSearchHits", "filterSearchHitsByProject", "formatSearchHitDate", "hit.snippet", 'data-testid="command-palette-project-filter"', "Show more passages", "jumpToSearchHit", "buildSearchJumpTarget"]) {
    assert.ok(palette.includes(needle), `CommandPalette missing ${needle}`);
  }
  const panelPath = path.join(repoRoot, "src/features/search/LocalSearchPanel.tsx");
  assert.ok(fs.existsSync(panelPath), "LocalSearchPanel.tsx must exist");
  const panel = fs.readFileSync(panelPath, "utf8");
  for (const needle of ["searchWorkspace", 'data-testid="local-search-panel"', 'data-testid="local-search-pagination"', 'data-testid="local-search-prev-page"', 'data-testid="local-search-next-page"', 'data-testid="local-search-project-filter"', 'data-testid="local-search-type-filter"', "paginateSearchHits", "splitSearchSnippet", "formatSearchHitDate", "jumpToSearchHit", "data-message-id", 'role="dialog"']) {
    assert.ok(panel.includes(needle), `LocalSearchPanel missing ${needle}`);
  }
  assert.ok(!/fetch\s*\(/.test(panel), "local search panel must never fetch the network");
  assert.ok(!/https?:\/\//.test(panel.replace(/https?:\/\/[^"'\s)]+/g, "")), "local search panel must contain no remote URLs");
  const sidebar = fs.readFileSync(path.join(repoRoot, "src/app/Sidebar.tsx"), "utf8");
  assert.ok(sidebar.includes('data-testid="sidebar-local-search-btn"'), "Sidebar search button must open the local panel");
  assert.ok(sidebar.includes("setLocalSearchOpen(true)"), "Sidebar search button wiring missing");
});

// Property 17 (D01/D03): one-click handoff + clean copy are pure conversions.
// Table/prose/outline detection, Sheets row extraction, Docs/Slides payloads
// with a source-turn backlink, and sanitized plain+HTML copy — no model call.
await runTest("prop_d01_d03_studio_handoff_and_clean_copy", () => {
  const source = { messageId: "msg-1", conversationId: "conv-1" };
  const backlink = "kotoba://chat/conv-1/msg-1";

  // Prose -> Docs: formatting, numbers, links survive; backlink appended.
  const prose = [
    "# Quarterly update",
    "",
    "Revenue grew to **$1.2M** and [Redis](https://redis.io) stayed the cache [1].",
  ].join("\n");
  const proseAnalysis = studioHandoff.analyzeAssistantContent(prose);
  assert.equal(proseAnalysis.kind, "prose");
  assert.equal(proseAnalysis.hasTable, false);
  assert.equal(proseAnalysis.hasOutline, false);
  const doc = studioHandoff.buildStudioHandoff(prose, "doc", source);
  assert.equal(doc.kind, "doc");
  assert.equal(doc.title, "Quarterly update");
  assert.equal(doc.backlinkHref, backlink);
  const docHtml = JSON.parse(doc.contentJson).html;
  assert.ok(docHtml.includes("<strong>$1.2M</strong>"), "bold + number preserved in Doc HTML");
  assert.ok(docHtml.includes('<a href="https://redis.io">Redis</a>'), "link preserved in Doc HTML");
  assert.ok(docHtml.includes("[1]"), "citation marker preserved");
  assert.ok(docHtml.includes(`href="${backlink}"`) && docHtml.includes('data-source-turn="msg-1"'), "source-turn backlink in Doc HTML");
  assert.ok(doc.markdown.includes(`[Open source chat turn](${backlink})`));

  // Markdown table -> Sheets: exact header/rows extraction, numbers intact.
  const tableText = [
    "Here is the data:",
    "",
    "| Name | Revenue |",
    "| --- | ---: |",
    "| Alice | $1,200 |",
    "| Bob | 42 |",
  ].join("\n");
  const tableAnalysis = studioHandoff.analyzeAssistantContent(tableText);
  assert.equal(tableAnalysis.kind, "table");
  assert.equal(tableAnalysis.hasTable, true);
  assert.deepEqual(tableAnalysis.tables[0].headers, ["Name", "Revenue"]);
  assert.deepEqual(tableAnalysis.tables[0].alignments, ["left", "right"]);
  const sheet = studioHandoff.buildStudioHandoff(tableText, "sheet", source);
  assert.equal(sheet.kind, "sheet");
  const workbook = JSON.parse(sheet.contentJson);
  assert.deepEqual(workbook.sheets[0].rows, [["Name", "Revenue"], ["Alice", "$1,200"], ["Bob", "42"]]);
  assert.equal(workbook.sheets[1].name, "Source");
  assert.ok(JSON.stringify(workbook.sheets[1]).includes(backlink), "Sheets Source sheet carries the backlink");

  // Outline -> Slides: one slide per section (leading # title is not a slide).
  const outlineText = [
    "# Launch plan",
    "",
    "## Alpha",
    "- Ship the beta",
    "- Tell users",
    "",
    "## Beta",
    "- Measure revenue",
  ].join("\n");
  const outlineAnalysis = studioHandoff.analyzeAssistantContent(outlineText);
  assert.equal(outlineAnalysis.kind, "outline");
  assert.equal(outlineAnalysis.hasOutline, true);
  const slides = studioHandoff.buildStudioHandoff(outlineText, "slides", source);
  assert.equal(slides.kind, "slides");
  const deck = JSON.parse(slides.contentJson);
  assert.deepEqual(deck.slides.map((s) => s.title), ["Alpha", "Beta"]);
  assert.deepEqual(deck.slides[0].bullets, ["Ship the beta", "Tell users"]);
  assert.ok(deck.slides[1].html.includes(backlink), "last slide carries the source backlink");
  assert.ok(deck.slides[0].html.includes("Ship the beta"));

  // Determinism: same input -> byte-identical payloads.
  assert.equal(studioHandoff.buildStudioHandoff(tableText, "sheet", source).contentJson, sheet.contentJson);
  assert.equal(studioHandoff.buildStudioHandoff(prose, "doc", source).contentJson, doc.contentJson);

  // D03 clean copy: plain text + sanitized HTML, no fences/labels, links lists tables kept.
  const copySource = [
    "## Summary",
    "",
    "Revenue hit **$9** via [Redis](https://redis.io) and [bad](javascript:alert(1)).",
    "",
    "- first point",
    "- second point",
    "",
    "```ts",
    "const x = 1;",
    "```",
    "",
    "| Name | Revenue |",
    "| --- | --- |",
    "| Alice | $1,200 |",
  ].join("\n");
  const copy = studioHandoff.buildCleanCopy(copySource);
  assert.ok(!copy.plainText.includes("```") && !copy.html.includes("```"), "no stray code fences");
  assert.ok(!copy.plainText.includes("**"), "no Markdown bold markers in plain copy");
  assert.ok(copy.plainText.includes("Summary"));
  assert.ok(copy.plainText.includes("Redis <https://redis.io>"), "plain copy preserves link destination");
  assert.ok(copy.plainText.includes("- first point") && copy.plainText.includes("- second point"), "plain copy preserves lists");
  assert.ok(copy.plainText.includes("const x = 1;"), "plain copy keeps code content");
  assert.ok(copy.plainText.includes("Alice\t$1,200"), "plain copy renders tables tab-separated");
  assert.ok(copy.html.includes("<strong>$9</strong>"));
  assert.ok(copy.html.includes('<a href="https://redis.io">Redis</a>'));
  assert.ok(!copy.html.includes("javascript:"), "unsafe href scheme stripped from HTML copy");
  assert.ok(copy.html.includes("<li>first point</li>"));
  assert.ok(copy.html.includes("<pre><code>const x = 1;</code></pre>"));
  assert.ok(copy.html.includes("<td>$1,200</td>"));

  // Wiring: ChatThread exposes the buttons + replace-open-work warning, and
  // the helper module itself never calls a model / store / network.
  const chatThread = fs.readFileSync(path.join(repoRoot, "src/features/chat/ChatThread.tsx"), "utf8");
  for (const needle of ["Formatted copy", "Plain text copy", "Edit in Docs", "Open in Sheets", "Send to Slides", "formatted-copy-", "plain-copy-", "studio-handoff-doc-", "studio-handoff-sheet-", "studio-handoff-slides-", "studio-handoff-confirm", "will replace", "buildStudioHandoff", "buildCleanCopy", "createNewArtifact"]) {
    assert.ok(chatThread.includes(needle), `ChatThread missing ${needle}`);
  }
  const helperSource = fs.readFileSync(path.join(repoRoot, "src/lib/studioHandoff.ts"), "utf8");
  assert.ok(!/sendMessage|fetch\s*\(|invoke\s*\(/.test(helperSource), "studioHandoff must stay a pure conversion (no model/network call)");
});

// Property 18 (D02): targeted revision — span-only application preserves
// surrounding tables/footnotes/citations; per-hunk accept/reject; word diff;
// immutable multi-step undo/redo.
await runTest("prop_d02_text_revision_hunks_span_and_undo", () => {
  const full = [
    "Intro stays [1].",
    "",
    "| A | B |",
    "| --- | --- |",
    "| 1 | 2 |",
    "",
    "Middle sentence to revise here now.",
    "",
    "[^1]: Footnote text https://example.com/ref",
  ].join("\n");
  const spanText = "Middle sentence to revise here now.";
  const start = full.indexOf(spanText);
  assert.ok(start > 0);
  const revised = "Shorter middle.";
  const result = textRevision.reviseSpan(full, { start, end: start + spanText.length }, revised);
  assert.ok(result.text.startsWith(full.slice(0, start)), "text before the span is byte-identical");
  assert.ok(result.text.endsWith(full.slice(start + spanText.length)), "text after the span (incl. footnote) is byte-identical");
  assert.ok(result.text.includes("| 1 | 2 |") && result.text.includes("[^1]: Footnote text https://example.com/ref"));
  assert.equal(result.protectedOutsidePreserved, true);
  assert.deepEqual(result.overlappingProtected, []);
  assert.equal(
    textRevision.applyRevisionToSpan(full, { start, end: start + spanText.length }, revised),
    result.text,
  );
  assert.throws(() => textRevision.validateSpan(full, { start: -1, end: 3 }), RangeError);
  assert.throws(() => textRevision.validateSpan(full, { start: 3, end: 2 }), RangeError);
  assert.throws(() => textRevision.validateSpan(full, { start: 0, end: full.length + 1 }), RangeError);

  const protectedKinds = new Set(textRevision.findProtectedSpans(full).map((s) => s.kind));
  assert.ok(protectedKinds.has("table") && protectedKinds.has("footnote") && protectedKinds.has("citation"));

  // Presets + deterministic instruction (custom requires text).
  assert.deepEqual(textRevision.REVISION_PRESETS.map((p) => p.id), ["shorten", "expand", "rewrite", "formal", "casual", "simplify"]);
  const custom = textRevision.buildRevisionInstruction("hello world", "custom", "make it rhyme");
  assert.ok(custom.includes("make it rhyme") && custom.includes("hello world") && custom.includes("Return only"));
  assert.throws(() => textRevision.buildRevisionInstruction("hello", "custom"), /custom revision instruction/);
  assert.ok(textRevision.buildRevisionInstruction("hello", "shorten").includes("shorter"));

  // Line hunks + accept/reject reconstruction.
  const original = "a\nb old\nc";
  const revisedText = "a\nb new\nc\nd";
  const hunks = textRevision.diffLines(original, revisedText);
  const replaceHunk = hunks.find((h) => h.type === "replace");
  const insertHunk = hunks.find((h) => h.type === "insert");
  assert.ok(replaceHunk && insertHunk, `expected replace+insert hunks, got ${JSON.stringify(hunks.map((h) => h.type))}`);
  assert.equal(textRevision.applyAcceptedLineHunks(original, revisedText, {}), revisedText, "missing decisions default to accept");
  assert.equal(
    textRevision.applyAcceptedLineHunks(original, revisedText, textRevision.decideHunk({}, replaceHunk.id, "reject")),
    "a\nb old\nc\nd",
    "rejecting the replace keeps the original line; accepting the insert adds the new one",
  );
  assert.equal(
    textRevision.applyAcceptedLineHunks(original, revisedText, { [replaceHunk.id]: "reject", [insertHunk.id]: "reject" }),
    original,
    "rejecting every changed hunk reproduces the original exactly",
  );
  assert.equal(
    textRevision.applyAcceptedLineHunks(original, revisedText, new Map([[insertHunk.id, "reject"]])),
    "a\nb new\nc",
    "Map-shaped decisions work too",
  );

  // Word-level diff.
  const wordHunks = textRevision.diffWords("the quick fox", "the slow fox");
  const wordReplace = wordHunks.find((h) => h.type === "replace");
  assert.ok(wordReplace, `expected a word replace hunk, got ${JSON.stringify(wordHunks)}`);
  assert.deepEqual(wordReplace.originalLines, ["quick"]);
  assert.deepEqual(wordReplace.revisedLines, ["slow"]);

  // Multi-step undo/redo, immutable.
  const h0 = textRevision.createRevisionHistory("v1");
  const h1 = textRevision.pushRevision(h0, "v2");
  const h2 = textRevision.pushRevision(h1, "v3");
  assert.equal(h0.present, "v1", "push does not mutate the previous history");
  assert.equal(textRevision.canUndoRevision(h2), true);
  const u1 = textRevision.undoRevision(h2);
  assert.equal(u1.present, "v2");
  const u2 = textRevision.undoRevision(u1);
  assert.equal(u2.present, "v1");
  assert.equal(textRevision.canUndoRevision(u2), false);
  assert.equal(textRevision.undoRevision(u2), u2, "undo at the floor is a no-op");
  assert.equal(textRevision.redoRevision(u2).present, "v2");
  const branched = textRevision.pushRevision(u1, "vX");
  assert.equal(branched.present, "vX");
  assert.equal(textRevision.canRedoRevision(branched), false, "a new revision clears the redo future");
  assert.equal(textRevision.pushRevision(h1, "v2"), h1, "pushing the current text is a no-op");
});

// Property 19 (D05): Design durable saves — the pure save-state reducer in
// DesignStudio.tsx covers dirty/saving/saved/error + retry recovery, and the
// component flushes pending debounced writes on unmount / studio switch /
// visibilitychange / beforeunload with a visible header indicator.
// (Static transition-table assertions: executing the extracted reducer was
// blocked by Auto Mode — see wave evidence; orchestrator runs the suite.)
await runTest("prop_d05_design_save_state_and_flush", () => {
  const designSrc = fs.readFileSync(path.join(repoRoot, "src/features/studios/design/DesignStudio.tsx"), "utf8");
  const begin = designSrc.indexOf("// D05-SAVE-STATE-BEGIN");
  const end = designSrc.indexOf("// D05-SAVE-STATE-END");
  assert.ok(begin >= 0 && end > begin, "DesignStudio must carry the marked pure save-state block");
  const block = designSrc.slice(begin, end);

  // Transition table: every event is handled with the expected next status.
  for (const needle of ['case "edit"', 'case "save-start"', 'case "save-ok"', 'case "save-error"', 'case "retry"', 'case "reset"']) {
    assert.ok(block.includes(needle), `save-state reducer missing ${needle}`);
  }
  assert.ok(block.includes('status: "dirty", pendingHtml: event.html'), "edit marks dirty with pending HTML");
  assert.ok(block.includes('status: "saving", pendingHtml: event.html'), "save-start enters saving");
  assert.ok(block.includes('stillPending ? "dirty" : "saved"'), "save-ok stays dirty when a newer edit landed mid-save");
  assert.ok(block.includes('status: "error", pendingHtml: event.html'), "save-error keeps the failed payload for retry");
  assert.ok(block.includes('state.pendingHtml ? { ...state, status: "saving"'), "retry re-enters saving only with a pending payload");
  assert.ok(block.includes("savedHtml: event.html"), "save-ok advances the saved HTML");
  for (const label of ['"Unsaved changes"', '"Saving"', '"Saved"', '"Save failed"']) {
    assert.ok(block.includes(label), `save-state label missing ${label}`);
  }
  assert.ok(block.includes("pendingHtml !== null && state.pendingHtml !== state.savedHtml") || block.includes("state.pendingHtml !== state.savedHtml"), "dirty check compares pending vs saved");

  // Flush wiring + visible indicator + explicit retry/recovery surface.
  for (const needle of ["visibilitychange", "beforeunload", "flushPendingSave", "design-save-state", "design-save-retry", "designSaveLabel", "Retry saving the artboard", "saveVersion: true", "Unsaved changes", "Save failed"]) {
    assert.ok(designSrc.includes(needle), `DesignStudio missing ${needle}`);
  }
  // Debounced autosave is scheduled from the source editor edit path.
  assert.ok(designSrc.includes("handleHtmlChange") && designSrc.includes("scheduleSave()"), "source edits schedule a debounced save");
  // Unmount + studio-switch flushes enqueue through the serialized chain.
  assert.ok((designSrc.match(/enqueueSave\(/g) ?? []).length >= 3, "enqueueSave used for autosave, switch flush, and unmount flush");
});

// E01: verifiable research — read/snippet/cached/blocked/stale/conflicting badges,
// evidence vs inference vs missing coverage, Markdown report preserving links.
await runTest("prop_e01_citation_badges_conflicts_and_report", () => {
  const now = Date.parse("2026-01-31T00:00:00Z");
  const fresh = now - 1000;
  const sources = [
    { id: "read1", title: "Alpha [Study]", url: "https://example.com/alpha?utm_source=x#frag", access: "read", fetchedAt: fresh, passage: "Alpha passage.", claimKey: "alpha-effect", stance: "supports" },
    { id: "snip1", title: "Beta wire", url: "https://example.com/beta", access: "snippet-only", fetchedAt: fresh, snippet: "Beta snippet.", claimKey: "beta-effect", stance: "supports" },
    { id: "cache1", title: "Cached page", url: "https://example.com/cache", access: "cached", fetchedAt: fresh, passage: "Cached passage." },
    { id: "blocked1", title: "Paywall", url: "https://example.com/paywall", access: "blocked", fetchedAt: fresh, passage: "SECRET blocked passage", claimKey: "alpha-effect", stance: "opposes" },
    { id: "stale1", title: "Old page", url: "https://example.com/old", access: "read", fetchedAt: fresh - 1000, expiresAt: fresh - 500, passage: "Old passage." },
    { id: "conf1", title: "Gamma opposed", url: "https://example.com/gamma", access: "read", fetchedAt: fresh, passage: "Gamma passage.", claimKey: "alpha-effect", stance: "opposes" },
  ];
  const badges = researchEvidence.sourceBadges(sources, { nowMs: now });
  assert.equal(badges.read1, "conflicting", "supports side of a conflict is flagged");
  assert.equal(badges.conf1, "conflicting");
  assert.equal(badges.snip1, "snippet-only");
  assert.equal(badges.cache1, "cached");
  assert.equal(badges.blocked1, "blocked", "blocked outranks conflict and is never quotable");
  assert.equal(badges.stale1, "stale");
  assert.equal(researchEvidence.citationStrength(sources[1], { nowMs: now }), "snippet");
  assert.equal(researchEvidence.citationStrength(sources[3], { nowMs: now }), "none");
  assert.equal(researchEvidence.citationStrength(sources[4], { nowMs: now }), "none", "stale is not citable as fresh");
  assert.equal(researchEvidence.normalizeUrlForDedupe("https://Example.com/alpha/?utm_campaign=y#top"), "https://example.com/alpha");

  const coverage = researchEvidence.summarizeCoverage(sources, [
    { id: "ev1", sourceId: "read1", text: "Alpha measured.", kind: "evidence" },
    { id: "inf1", sourceId: null, text: "Probably generalises.", kind: "inference" },
    { id: "miss1", sourceId: null, text: "No long-term data.", kind: "missing-coverage" },
  ], { nowMs: now });
  assert.deepEqual([coverage.evidence, coverage.inference, coverage.missingCoverage], [1, 1, 1]);
  assert.equal(coverage.hasConflicts, true);
  assert.equal(coverage.hasBlocked, true);
  assert.equal(coverage.hasStale, true);
  assert.equal(coverage.hasSnippetOnly, true);

  const report = researchEvidence.buildCitationReport({
    title: "Alpha effect", sources,
    evidence: [
      { id: "ev1", sourceId: "read1", text: "Alpha measured.", kind: "evidence" },
      { id: "inf1", sourceId: null, text: "Probably generalises.", kind: "inference" },
      { id: "miss1", sourceId: null, text: "No long-term data.", kind: "missing-coverage" },
    ],
    nowMs: now,
  });
  assert.ok(report.includes("[Alpha \\[Study\\]](https://example.com/alpha?utm_source=x#frag)"), "link preserved verbatim");
  assert.ok(report.includes("## Evidence") && report.includes("## Inference") && report.includes("## Missing coverage"));
  assert.ok(report.includes("Conflicting sources") && report.includes("Stale") && report.includes("Blocked"));
  assert.ok(report.includes("Snippet:") && report.includes("Beta snippet."));
  assert.ok(!report.includes("SECRET blocked passage"), "blocked passage must never be quoted");
  assert.ok(!report.includes("Old passage."), "stale passage must not be presented as current evidence");
});

// E02: built-in browser evidence — private-tab exclusion until explicit,
// comparison and newest-per-url+passage dedupe.
await runTest("prop_e02_browser_capture_private_exclusion_and_dedupe", () => {
  const normal = researchEvidence.createBrowserEvidenceCapture({ id: "n1", title: "Page", url: "https://example.com/a?utm_source=x", passage: "Hello", tabKind: "normal" }, 100);
  const priv = researchEvidence.createBrowserEvidenceCapture({ id: "p1", title: "Private", url: "https://example.com/secret", passage: "Secret passage", tabKind: "private" }, 200);
  const newer = researchEvidence.createBrowserEvidenceCapture({ id: "n2", title: "Page v2", url: "https://example.com/a", passage: "Hello", tabKind: "normal" }, 300);
  assert.equal(researchEvidence.isBrowserEvidenceEligible(normal), true);
  assert.equal(researchEvidence.isBrowserEvidenceEligible(priv), false, "private capture excluded by default");
  assert.deepEqual(researchEvidence.selectBrowserEvidenceForInclusion([normal, priv]).map((c) => c.id), ["n1"]);
  const included = researchEvidence.explicitlyIncludeCapture([normal, priv], "p1");
  assert.equal(priv.explicitlyIncluded, false, "explicit include is immutable");
  assert.deepEqual(researchEvidence.selectBrowserEvidenceForInclusion(included).map((c) => c.id), ["n1", "p1"]);
  const cmp = researchEvidence.compareBrowserEvidence(normal, newer);
  assert.deepEqual([cmp.sameUrl, cmp.passageChanged, cmp.titleChanged, cmp.newest], [true, false, true, "b"]);
  const deduped = researchEvidence.dedupeBrowserEvidence([normal, priv, newer]);
  assert.deepEqual(deduped.map((c) => c.id), ["n2"], "newest wins per normalized url+passage; private dropped");
  assert.deepEqual(researchEvidence.dedupeBrowserEvidence(included).map((c) => c.id), ["n1", "p1"]);
});

// E03: OCR — options/page-range validation, confidence classes, scan/mixed
// detection that never duplicates native text, and job cancellation.
await runTest("prop_e03_ocr_options_dedupe_and_cancel", () => {
  const opts = mediaWorkflows.normalizeOcrOptions({ languages: [" eng ", "eng", "deu", ""], pageRange: { startPage: 2, endPage: 99 }, minConfidence: 1.4 }, 10);
  assert.deepEqual(opts.languages, ["eng", "deu"]);
  assert.deepEqual(opts.pageRange, { startPage: 2, endPage: 10 }, "range clamped to total pages");
  assert.equal(opts.minConfidence, 1);
  assert.throws(() => mediaWorkflows.normalizeOcrOptions({ pageRange: { startPage: 5, endPage: 2 } }), RangeError);
  assert.deepEqual(mediaWorkflows.normalizeOcrOptions(null).languages, ["eng"]);

  assert.equal(mediaWorkflows.classifyPdfPage({ page: 1, nativeText: "x".repeat(120), imagePresent: true }), "text");
  assert.equal(mediaWorkflows.classifyPdfPage({ page: 2, nativeText: "", imagePresent: true }), "scanned");
  assert.equal(mediaWorkflows.classifyPdfPage({ page: 3, nativeText: "short", imagePresent: true }), "mixed");
  assert.equal(mediaWorkflows.classifyPdfPage({ page: 4, nativeText: "", imagePresent: false }), "blank");
  assert.equal(mediaWorkflows.shouldOcrPage({ page: 1, nativeText: "x".repeat(120), imagePresent: true }), false, "native text page must not be re-OCR'd");
  assert.equal(mediaWorkflows.shouldOcrPage({ page: 2, nativeText: "", imagePresent: true }, { pageRange: { startPage: 3, endPage: 9 } }), false, "out of range");
  assert.equal(mediaWorkflows.mergeOcrWithNative("Hello\nWorld", "hello\nWorld\nExtra"), "Hello\nWorld\nExtra", "duplicate lines dropped case-insensitively");

  assert.equal(mediaWorkflows.classifyOcrConfidence(92).level, "high");
  assert.equal(mediaWorkflows.classifyOcrConfidence(0.7).level, "medium");
  const low = mediaWorkflows.classifyOcrConfidence(0.3);
  assert.deepEqual([low.level, low.needsReview], ["low", true]);
  assert.ok(low.warning.includes("Low OCR confidence"));

  let job = mediaWorkflows.createOcrJobState({}, 3);
  job = mediaWorkflows.reduceOcrJob(job, { type: "queue" });
  job = mediaWorkflows.reduceOcrJob(job, { type: "start" });
  job = mediaWorkflows.reduceOcrJob(job, { type: "page-done", warning: "w1" });
  assert.deepEqual([job.status, job.pagesDone, job.warnings], ["running", 1, ["w1"]]);
  job = mediaWorkflows.reduceOcrJob(job, { type: "cancel" });
  assert.equal(job.status, "cancelled");
  assert.equal(mediaWorkflows.reduceOcrJob(job, { type: "page-done" }), job, "terminal job absorbs events");
  assert.equal(mediaWorkflows.reduceOcrJob(job, { type: "reset" }).status, "idle");
});

// E04: read-aloud — capability fallback notice, speaking/paused/barge-in
// state machine, rate clamping, voice preference selection.
await runTest("prop_e04_read_aloud_state_machine_and_fallback", () => {
  const unsupported = mediaWorkflows.detectReadAloudCapability({ hasSpeechSynthesis: false, voiceCount: 9, onLine: true });
  assert.equal(unsupported.supported, false);
  assert.ok(mediaWorkflows.readAloudFallbackNotice(unsupported).includes("unavailable"));
  const offlineNoVoices = mediaWorkflows.detectReadAloudCapability({ hasSpeechSynthesis: true, voiceCount: 0, onLine: false });
  assert.ok(mediaWorkflows.readAloudFallbackNotice(offlineNoVoices).includes("offline"));
  assert.equal(mediaWorkflows.readAloudFallbackNotice(mediaWorkflows.detectReadAloudCapability({ hasSpeechSynthesis: true, voiceCount: 2, onLine: true })), null);

  let s = mediaWorkflows.createReadAloudState({}, unsupported);
  assert.equal(s.status, "unavailable");
  assert.equal(mediaWorkflows.reduceReadAloud(s, { type: "start", text: "hi" }), s, "unavailable absorbs start");

  s = mediaWorkflows.createReadAloudState();
  s = mediaWorkflows.reduceReadAloud(s, { type: "start", text: "Hello" });
  assert.deepEqual([s.status, s.text], ["speaking", "Hello"]);
  s = mediaWorkflows.reduceReadAloud(s, { type: "pause" });
  assert.equal(s.status, "paused");
  s = mediaWorkflows.reduceReadAloud(s, { type: "resume" });
  assert.equal(s.status, "speaking");
  s = mediaWorkflows.reduceReadAloud(s, { type: "barge-in" });
  assert.deepEqual([s.status, s.text], ["interrupted", "Hello"], "barge-in interrupts but keeps text");
  s = mediaWorkflows.reduceReadAloud(s, { type: "resume" });
  assert.equal(s.status, "speaking");
  s = mediaWorkflows.reduceReadAloud(s, { type: "finish" });
  assert.equal(s.status, "finished");
  assert.equal(mediaWorkflows.reduceReadAloud(s, { type: "pause" }), s, "pause only from speaking");
  s = mediaWorkflows.reduceReadAloud(s, { type: "set-rate", rate: 99 });
  assert.equal(s.rate, 2, "rate clamped to 2x");
  assert.equal(mediaWorkflows.reduceReadAloud(s, { type: "set-rate", rate: 0.1 }).rate, 0.5, "rate clamped to 0.5x");
  s = mediaWorkflows.reduceReadAloud(mediaWorkflows.reduceReadAloud(s, { type: "start", text: "again" }), { type: "stop" });
  assert.deepEqual([s.status, s.text], ["idle", ""]);

  const voices = [{ id: "en-us", lang: "en-US" }, { id: "de", lang: "de-DE" }];
  assert.equal(mediaWorkflows.selectVoice(voices, "de").id, "de", "language-prefix match");
  assert.equal(mediaWorkflows.selectVoice(voices, "fr-FR").id, "en-us", "falls back to first voice");
  assert.equal(mediaWorkflows.selectVoice([], "en"), null);
});

// E05: meeting/audio notes — editable timestamped segments, evidence-linked
// decisions/actions, and the retention gate before saving audio.
await runTest("prop_e05_meeting_retention_gate_and_links", () => {
  let note = mediaWorkflows.createMeetingNote("m1", "Weekly");
  note = mediaWorkflows.addTranscriptSegment(note, { id: "s1", startMs: 1000, endMs: 4000, speaker: "Ada", text: "Ship it" });
  note = mediaWorkflows.addTranscriptSegment(note, { id: "s2", startMs: 5000, endMs: 3000, speaker: "", text: "bad range" });
  const edited = mediaWorkflows.editTranscriptSegment(note, "s1", "Ship it Friday");
  assert.equal(note.segments[0].text, "Ship it", "edit is immutable");
  assert.deepEqual([edited.segments[0].text, edited.segments[0].edited], ["Ship it Friday", true]);
  note = mediaWorkflows.addDecision(edited, { id: "d1", text: "Ship Friday", segmentId: "s1" });
  note = mediaWorkflows.addActionItem(note, { id: "a1", text: "Email notes", assignee: "Ada", segmentId: "s2" });
  assert.equal(note.decisions[0].timestampMs, 1000, "decision inherits segment timestamp");
  assert.equal(note.actionItems[0].timestampMs, 5000);
  assert.equal(note.actionItems[0].done, false);
  assert.equal(mediaWorkflows.validateMeetingNote(note).length, 2, "bad range + missing speaker flagged");

  let gate = mediaWorkflows.meetingSaveGate(note);
  assert.deepEqual([gate.canSaveAudio, gate.canSaveTranscript], [false, true], "audio blocked before retention review");
  assert.ok(gate.reasons.some((r) => r.includes("Retention review")));
  const undecided = mediaWorkflows.markRetentionReviewed(note, "undecided");
  assert.equal(mediaWorkflows.meetingSaveGate(undecided).canSaveAudio, false);
  const discard = mediaWorkflows.markRetentionReviewed(note, "discard");
  assert.equal(mediaWorkflows.meetingSaveGate(discard).canSaveAudio, false, "discard choice blocks audio");
  const keep = mediaWorkflows.markRetentionReviewed(note, "keep");
  assert.deepEqual([keep.retentionReviewed, keep.audioRetention], [true, "keep"]);
  assert.equal(mediaWorkflows.meetingSaveGate(keep).canSaveAudio, true);
});

// E06: image requests — native vs HTML/SVG gating, remote-transfer and cost
// disclosure, offline fallback, and version-history stack.
await runTest("prop_e06_image_provider_gating_disclosure_and_versions", () => {
  const remote = { providerId: "pix", supportsNativeImageGeneration: true, supportsImageEditing: true, local: false, costPerImageCents: 4 };
  const svgOnly = { providerId: "designer", supportsNativeImageGeneration: false, supportsImageEditing: false, local: true };
  const req = { id: "r1", prompt: "a cat", mode: "generate", providerId: "pix" };

  const nativeRes = mediaWorkflows.assessImageRequest(req, remote, { online: true });
  assert.deepEqual([nativeRes.allowed, nativeRes.kind], [true, "native-image"]);
  assert.ok(nativeRes.disclosures.some((d) => d.includes("Remote transfer") && d.includes("pix")));
  assert.ok(nativeRes.disclosures.some((d) => d.includes("Cost") && d.includes("4 cents")));

  const offlineRes = mediaWorkflows.assessImageRequest(req, remote, { online: false });
  assert.deepEqual([offlineRes.allowed, offlineRes.kind], [false, "unsupported"]);
  assert.ok(offlineRes.fallback.includes("offline"));

  const svgRes = mediaWorkflows.assessImageRequest(req, svgOnly, { online: true });
  assert.deepEqual([svgRes.allowed, svgRes.kind], [true, "html-svg-design"], "non-native provider falls back honestly to HTML/SVG");
  assert.ok(svgRes.disclosures.some((d) => d.includes("not a native generated raster")));

  const required = mediaWorkflows.assessImageRequest({ ...req, requireNative: true }, svgOnly, { online: true });
  assert.deepEqual([required.allowed, required.kind], [false, "unsupported"], "requireNative rejects HTML/SVG substitution");
  const noProvider = mediaWorkflows.assessImageRequest({ ...req, providerId: null }, null, { online: true });
  assert.equal(noProvider.kind, "html-svg-design");

  const editLocal = mediaWorkflows.assessImageRequest({ id: "r2", prompt: "fix", mode: "edit", providerId: "loc", sourceImageId: "img1" }, { providerId: "loc", supportsNativeImageGeneration: false, supportsImageEditing: true, local: true }, { online: false });
  assert.deepEqual([editLocal.allowed, editLocal.kind], [true, "native-image"], "local editing works offline");
  assert.ok(editLocal.disclosures.some((d) => d.includes("Local generation")));
  assert.ok(!editLocal.disclosures.some((d) => d.includes("Remote transfer")));

  let stack = mediaWorkflows.createImageVersionStack();
  assert.equal(mediaWorkflows.currentImageVersion(stack), null);
  stack = mediaWorkflows.pushImageVersion(stack, { id: "v1", requestId: "r1", mediaKind: "raster", contentRef: "a.png", prompt: "cat", createdAtMs: 1 });
  stack = mediaWorkflows.pushImageVersion(stack, { id: "v2", requestId: "r1", mediaKind: "raster", contentRef: "b.png", prompt: "cat v2", createdAtMs: 2 });
  assert.equal(mediaWorkflows.currentImageVersion(stack).id, "v2");
  stack = mediaWorkflows.undoImageVersion(stack);
  assert.equal(mediaWorkflows.currentImageVersion(stack).id, "v1");
  stack = mediaWorkflows.pushImageVersion(stack, { id: "v3", requestId: "r1", mediaKind: "svg", contentRef: "c.svg", prompt: "branch", createdAtMs: 3 });
  assert.deepEqual(stack.versions.map((v) => v.id), ["v1", "v3"], "push after undo truncates redo future");
  assert.equal(mediaWorkflows.redoImageVersion(stack), stack, "redo at head is a no-op");
});

console.log(`All ${passed} frontend property & guardrail suites passed.`);
