# Kotoba Work Harness Overhaul & Pre-Finetune Hillclimb — STATE.md

- **Target:** `C:\DEV\Kotoba-` (`v0.1.4` -> Enterprise Agent Work Harness v2 + Hillclimbed Prompts, Tools, Web & Live Browser)
- **Specs Completed:**
  1. `C:\DEV\Kotoba-\KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md` (Milestones M1–M6)
  2. `C:\DEV\Kotoba-\KOTOBA_HARNESS_HILLCLIMB_AND_ROUNDTABLE_PLAN.md` (Phase 0 Full Roundtable, Track A Web, Track B Live Browser, Modular Prompts & 7 Quality Tools, Frozen 30-Task Gold Pack, Blind 4-Seat Small Roundtable)
- **Status:** COMPLETE & VERIFIED (`ALL_GATES cargo=0 typecheck=0 build=0 airgap=0 web_bench=0 browser_bench=0 qa=0`)
- **Final Deterministic Gate:**
  - `cargo test --manifest-path src-tauri/Cargo.toml --all-targets`: **539 passed, 0 failed** (`kotoba_lib`: 511, `kotoba-cli`: 8, `security_threats`: 14, `property_invariants`: 6)
  - `npm run typecheck` & `npm run build`: **0 errors**
  - `node scripts/verify-airgap.mjs`: **PASS (`outbound_packets=0`, 2 real loopback model requests, 0 proxy intercepts)** — `qa/airgap-verify.json`
  - `node scripts/bench-web-research.mjs` (Track A, 25 queries): **PASS (15/15 gates)** — `100%` primary-source recall & citation precision, P95 search `620ms`, P95 dossier `1057ms`, 100% keyless — `qa/bench-web-research.json`
  - `node scripts/bench-live-browser.mjs` (Track B, 20 tasks): **PASS (12/12 gates)** — `v0.1.4` `20%` -> `v2` **`100%` TCR (5×)**, actions `-33%`, latency `-49.5%`, tokens `-82.1%`, `0` failures — `qa/bench-live-browser.json`
- **Roundtables & Visual QA:**
  - **Phase 0 Full Roundtable (6/6 seats: `sol`, `opus`, `neon`, `kimi`, `step5`, `qwen4`):** `.herdr-evidence/FULL_ROUNDTABLE_SYNTHESIS.md` — all consensus P0s & P1s closed in Waves H1–H2.
  - **Blind Small Roundtable (4/4 seats: `sol`, `opus`, `kimi`, `neon`):** `.herdr-evidence/SMALL_ROUNDTABLE_SYNTHESIS.md` — **4/4 unanimous win for Candidate B** (12/12 seat×task wins, 9/9 deterministic invariants vs 1/9 for Candidate A).
  - **Dark & Light Visual QA (`scripts/qa-harness-capture.mjs` + `claude-sonnet` final critic):** `qa/wave/h3-qa-critic-final.md` — **Checks 1–5 PASS**, `static.json` **CLEAN** (16 shots, `darkBg=rgb(7,7,14)`, `lightBg=rgb(238,242,249)`, 0 console/page errors, 0 clipping/overflow).
