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

console.log(`All ${passed} frontend property & guardrail suites passed.`);
