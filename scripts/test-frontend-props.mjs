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

// Load src/lib/streamReducer.ts by transpiling in-memory with repo TypeScript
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

// Property 3: Wren WCAG AA Contrast Proof (Light Ivory + Dark Nocturnal Indigo)
await runTest("prop_wren_palette_wcag_aa_contrast", () => {
  const pairs = [
    ["Light ground vs primary ink", "#FDF9F0", "#1B3B82", 4.5],
    ["Light ground vs secondary ink", "#FDF9F0", "#3E5588", 4.5],
    ["Light ground vs muted ink", "#FDF9F0", "#5C6F99", 4.5],
    ["Light rail vs rail ink", "#F8F2E4", "#1B3B82", 4.5],
    ["Light CTA fill vs CTA ink", "#1B3B82", "#FDF9F0", 4.5],
    ["Light danger ink vs ground", "#FDF9F0", "#9E2A2B", 4.5],
    ["Dark ground vs primary ink", "#0D1426", "#F5EFE2", 4.5],
    ["Dark ground vs secondary ink", "#0D1426", "#B9C6E8", 4.5],
    ["Dark ground vs muted ink", "#0D1426", "#8C9CC2", 4.5],
    ["Dark rail vs rail ink", "#0A1020", "#F5EFE2", 4.5],
    ["Dark CTA fill vs CTA ink", "#2E55A8", "#F5EFE2", 4.5],
    ["Dark accent vs ground", "#0D1426", "#6B96F0", 4.5],
  ];
  for (const [label, bg, fg, min] of pairs) {
    const ratio = contrastRatio(bg, fg);
    assert.ok(ratio >= min, `${label}: contrast ${ratio.toFixed(2)} < ${min}`);
  }
});

// Property 4: Wren & Airgap Static Guardrails (zero regressions)
await runTest("prop_wren_and_airgap_static_guardrails", () => {
  const indexHtml = fs.readFileSync(path.join(repoRoot, "index.html"), "utf8");
  assert.ok(!indexHtml.includes("fonts.googleapis.com"), "index.html must not fetch Google Fonts");

  const indexCss = fs.readFileSync(path.join(repoRoot, "src/index.css"), "utf8");
  assert.ok(!/backdrop-filter\s*:/i.test(indexCss), "src/index.css must not use backdrop-filter blur");
  assert.ok(!indexCss.includes("ap-rim-spin"), "src/index.css must not contain spinning conic rim");
  assert.ok(indexCss.includes("#fdf9f0"), "src/index.css must define Wren light ivory #fdf9f0");
  assert.ok(indexCss.includes("#1b3b82"), "src/index.css must define Wren cobalt ink #1b3b82");
  assert.ok(indexCss.includes("#0d1426"), "src/index.css must define Wren nocturnal indigo #0d1426");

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

console.log(`All ${passed} frontend property & guardrail suites passed.`);
