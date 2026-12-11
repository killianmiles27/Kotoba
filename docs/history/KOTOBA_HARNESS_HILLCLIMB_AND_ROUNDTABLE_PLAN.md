> **Archived plan.** This hillclimb/roundtable playbook (written against the v0.1.4 baseline) is retained as history and no longer describes the current release. See the [changelog](../../CHANGELOG.md) for shipped changes.

# Kotoba Pre-Finetune Harness Hillclimbing, Full Roundtable & Web/Browser Mastery Playbook

> **Target Repository:** this repository\
> **Companion Specs:**  
> - [KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md](./KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md) — Core architecture, Studios, OS sandboxing, Policy/Audit, HIPAA/Defense/Enterprise hardening, and `kotoba-cli`.\
> - `INKLING2_OFFICE_FINETUNE_PLAN.md` (external plan, not tracked in this repository) — Downstream Inkling-2-Mini fine-tuning plan (inherits every prompt, skill, tool, verifier, and trajectory forged here).\
> **Core Rule of This Phase:** **Do NOT modify model weights yet.** Apply the exact same scientific, backwards-from-gold-deliverable, blind-judged, iterative hillclimbing methodology we will later use for fine-tuning — but optimize **Kotoba itself** (system prompts, domain skills, custom tools, deterministic verifiers, studio renderers, keyless web research, and live browser control) so that **every model plugged into Kotoba** (stock `Inkling-2-Mini`, Qwen, Claude, GPT, Mistral, DeepSeek, Ollama) produces **genuinely human-grade, non-AI-slop, enterprise-caliber work**.

---

## 1. New Scope & Product Identity of Kotoba (The "Office Suite + Work Harness" Synthesis)

Before writing a single line of code, every executing agent and every Roundtable seat must align on what Kotoba is becoming:

### 1.1 What Kotoba Is
Kotoba is **the first open-source, local-first Agent Work Harness & AI Office Suite** — the knowledge-work equivalent of a top-tier coding harness (Claude Code / Codex / OpenCode), fused with the polish and everyday usability of a modern Office Suite.

### 1.2 The Dual-Audience Design Mandate (Enterprise Standards × Consumer Delight)
Kotoba must reconcile two audiences that most tools fail to combine:
1. **Regulated Professional & Enterprise Standards:**
   - Must meet the operational expectations of **hospitals, defense contractors, law firms, financial institutions, governments, researchers, and corporate teams** across the **Western Hemisphere & Europe (US, UK, Germany, EU)**.
   - Hardened trust boundaries, air-gapped local-only mode, OS-level sandboxing, tamper-evident audit trails, immutable source provenance & Claim Ledgers, native Office format fidelity (`.docx` redlining, `.xlsx` recalculated formulas, `.pptx` layout integrity, true `.pdf` redaction), and domain-authentic writing across all **20 NAICS sectors / 16 professional roles / 18 transferable core competencies**.
2. **Everyday End-User Delight & Calm Usability:**
   - An individual knowledge worker, student, analyst, or small-business owner must be able to open Kotoba and immediately **feel good, calm, fast, and in control** — like opening a beautifully crafted Office suite, *not* a cluttered developer dashboard or compliance bureaucracy.
   - **Progressive Disclosure Rule:** Keep the default (`standard`) experience clean, lightweight, fast (<1.5s launch), with split-pane collaborative Studios (Docs, Slides, Sheets, Design, Whiteboard, PDF, Live Browser), smooth live AI presence cursors, zero YAML walls, and one-click local AI. Enterprise/HIPAA/Defense controls (`enterprise`, `healthcare_hipaa`, `defense_airgap` profiles) activate cleanly via Deployment Profiles without polluting the consumer UX.

### 1.3 What "Winning" Looks Like Before We Ever Finetune
- Plugging **any** capable model (including stock `Inkling-2-Mini` running locally) into Kotoba produces essays, memos, legal analyses, financial workbooks, slide decks, and research dossiers that **pass blind human/multi-family review as real senior practitioner work** — zero AI-slop voice, zero AI-template slide/doc structure, zero hallucinated citations, verified formulas, and deep primary-source research.
- Kotoba's **local, keyless non-browser web research** beats paid API research wrappers (Tavily/Exa/Perplexity-style workflows) on depth, primary-source accuracy, and cost ($0 API fees, lightweight, runs locally on this machine).
- Kotoba's **watchable Live Browser** reaches **100% reliability & efficiency improvement** over `v0.1.4` on interactive, JS-heavy, multi-tab research and extraction tasks.

---

## 2. Phase 0 — Mandatory Initial FULL Roundtable (6-Family Adversarial Product & Architecture Review)

Before beginning implementation or hillclimbing, the orchestrating agent **MUST** run a **Full Roundtable** (`roundtable full`, following the local Herdr roundtable workflow and roundtable skill documents) over the frozen candidate (current repository HEAD + [KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md](./KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md) + this playbook).

### 2.1 Full Roundtable Seat Roster (6 Families — Never Self-Grade)

| Seat | Family | Template | Assigned Critique Lens for Kotoba |
|---|---|---|---|
| **Core 1** | OpenAI | `oracle-sol` | Correctness, tool/state transitions, failure paths, security & browser/web edge cases |
| **Core 2** | Anthropic | `oracle-opus` | Architecture, maintainability, **what should be REMOVED or simplified** (anti-bloat), Office-suite coherence |
| **Core 3** | Google | `oracle-neon` | End-user delight, progressive disclosure (enterprise vs consumer UX), visual craft, Studios polish *(skip/label `self-family` if Neon is orchestrating)* |
| **Core 4** | Moonshot | `oracle-kimi` | Long-context & multi-file workflows, prompt/skill/tool contract mismatches, citation/evidence gaps |
| **Full +5** | StepFun | `oracle-step5` | Alternative harness/workflow design, novel custom tools, non-obvious ways to eradicate AI-structured output |
| **Full +6** | Alibaba | `oracle-qwen4` | Local systems engineering (Rust/Tauri performance, lightweight local web/scraping stack, test coverage) |

### 2.2 Required Packet Sent to Every Full Roundtable Seat
Launch all seats in one parallel batch (`hc run --bg --name rt-<seat> --cwd "<repo-root>" <template> "<brief>"`; remember Codex TUI `oracle-sol` may need `hc keys <addr> Enter` 5–8s after launch). Every seat receives the exact same packet:
1. **Repo & Frozen Spec Paths:** this repository (`HEAD` commit SHA), `KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md`, and `KOTOBA_HARNESS_HILLCLIMB_AND_ROUNDTABLE_PLAN.md`.
2. **Product Scope Brief:** Section 1 above (Dual-Audience Office Suite + Hardened Work Harness).
3. **Mandatory Questions Every Seat Must Answer (under 50 lines each):**
   - **ADD:** What critical capability, custom tool, prompt architecture, or UX pattern is missing?
   - **IMPROVE:** What existing Kotoba feature (`agent_tools.rs`, Studios, `local_ai`, `web/`, `browser/`, `office/`, `mcp/`) is structurally weak and needs redesign?
   - **REMOVE / SIMPLIFY:** What in the current app or proposed spec is bloat, over-engineering, or hurts everyday user delight and should be cut or hidden behind Deployment Profiles?
   - **ANTI-AI-SLOP & QUALITY:** What harness-level mechanisms (not weight changes) will most reliably stop models from producing AI-sounding essays, reports, and slide decks?
   - **WEB & BROWSER:** What is the single highest-leverage architectural upgrade to make Kotoba's local keyless web research beat paid APIs and make Live Browser 100% better?
   - **VERDICT:** P0 / P1 / P2 findings with `file:line` references where applicable, reported via `hc send <orchestrator-id>`.

### 2.3 Full Roundtable Synthesis Output
The orchestrator verifies every finding against this repository, merges duplicates by root cause, and writes `.herdr-evidence/FULL_ROUNDTABLE_SYNTHESIS.md` containing:
- **Consensus Table** (accepted into the build backlog immediately)
- **Disagreement Table** (resolved by repo evidence or quick spike, or flagged open for the human operator)
- **Cut / Simplify List** (explicitly pruned scope so Kotoba stays fast and delightful)
- **Prioritized Hillclimbing Roadmap** (exact order of sprints)

---

## 3. The Harness Hillclimbing Method (Finetuning-Style Optimization Without Touching Weights)

Instead of updating model parameters, our "trainable parameters" are **Kotoba's Harness Artifacts**:
- **Modular System Prompts & Genre/Sector Skill Packs** (`skills/` — per competency, per industry, per locale `en-US`, `en-GB`, `de-DE`, `eu-EN`)
- **Custom Deterministic Tools** (`src-tauri/src/commands/`, `office/`, `evidence/`, `web/`, `browser/`)
- **Pre/Post Execution Hooks & Verifiers** (automated formula audit, citation-anchor verifier, anti-slop linter, slide overflow/layout verifier, independent fresh-context reviewer pass)
- **Studio Renderers & Export Templates** (human-grade typography, real corporate/academic document & slide layouts instead of generic AI card-grids)

### 3.1 Backwards-From-Gold ("Reverse-Paper / Reverse-Deliverable") Eval & Training Harness
Adapt the exact Reverse-Paper methodology from the fine-tuning plan to hillclimb Kotoba:
1. **Build a Frozen Gold Benchmark Pack (30–50 Diverse Real-World Tasks, Locked Before Hillclimbing):**
   - **Academic / Scientific (Reverse-DOI / Reverse-Paper):** Take real papers via DOI / arXiv / OpenAlex / PMC / ResearchGate-style literature questions. Withhold the paper's title, DOI, abstract, and conclusions; give Kotoba the raw problem + primary source packet (or let Kotoba's Web/Browser stack find the primary sources).
   - **Finance & Spreadsheets:** Reverse real SEC 10-K/10-Q variance analyses & multi-sheet financial models (give raw filings/tables → build reconciled XLSX + CFO memo).
   - **Law & Compliance:** Reverse real contract redlines, regulatory briefs (US Federal/HIPAA + EU GDPR/EUR-Lex + UK/DE statutory questions).
   - **Executive & Presentations:** Reverse real board decks, McKinsey/GAO/UK Green Book policy appraisals, strategy memos.
   - **Long-Form Essays & Technical Specs:** Reverse high-craft journalism, essays, engineering SOPs, and clinical/admin SBAR handoffs.
   - **Include Traps:** Missing data (must abstain / mark `[information needed]`), conflicting sources, adversarial false premises, and strict locale rules (`de-DE` formal German, `en-GB`, `en-US`).
2. **Run Kotoba Headlessly (`kotoba-cli`) on Two Fixed Models Each Round:**
   - **Local Model:** Stock `Inkling-2-Mini` (via Kotoba's local Strata/llama.cpp runtime) — proves the harness elevates a small local model.
   - **Reference Model:** One fast cloud/frontier model — proves the harness also maximizes frontier models and separates *harness bottlenecks* from *model bottlenecks*.
3. **Deterministic Gate First (Free, Instant, Automated):**
   - XLSX recalculation (`0` `#REF!/#DIV/0!/#VALUE!/#NAME?`, numeric tie-outs match source tables).
   - Citation & Claim Ledger audit (`0` fabricated DOIs/URLs, every quoted claim anchored to an inspected source span).
   - Slide & Doc layout check (`0` DOM overflows `scrollHeight > 720`, zero broken HTML/images, clean `.docx/.xlsx/.pptx/.pdf` export round-trip).
   - Anti-Slop Diagnostic Linter (flags lexical clichés, `"not just X, but Y"` spam, empty scene-setting openers, hollow conclusions, mechanical 3-bullet parallelism, markdown bloat — **audited in context**, never dumb global word-bans).

### 3.2 The Iterative SMALL Roundtable Loop (Run After EVERY Hillclimbing Round!)
After every round of prompt/tool/verifier upgrades, run a **Small Roundtable (3-Family Blind Diagnostic Council)** — fast, cheap, and immune to self-grading:
- **Seats (3 distinct families, excluding orchestrator's own family):** `oracle-sol` (GPT 6.2 Sol) + `oracle-opus` (Claude Opus 5.5) + `oracle-kimi` (Kimi K3.1 Pro). *(Fallback to `oracle-neon` if one of the 3 is orchestrating.)*
- **Strict Blinding:** Anonymize outputs as `Candidate A` (previous champion harness) vs `Candidate B` (new harness revision) vs `Human Gold Reference` (real paper/report/deck). Never show judges which harness produced which output.
- **6-Dimension Blind Rubric (1–10 each + Hard Fail Flags):**
  1. **Human Craft & Anti-Slop Voice** (reads like a senior human practitioner, zero AI cadence/clichés/throat-clearing)
  2. **Non-AI Document / Slide / Essay Structure** (genre-authentic structure — BLUF/Pyramid/IRAC/IMRaD/SBAR — zero formulaic AI headings or bullet-dump slides)
  3. **Substantive Depth & Domain Intangibles** (trade-offs, materiality, counterarguments, calibrated uncertainty, locale accuracy)
  4. **Evidence Grounding & Research Thoroughness** (primary sources actually inspected, verified numbers, zero fabricated texture)
  5. **Artifact Fidelity & Visual Polish** (clean editable DOCX/XLSX/PPTX/PDF, visual hierarchy, working formulas)
  6. **End-User Smoothness & Speed** (tool efficiency, no wasted loops, crisp handoff)
- **Root-Cause Diagnosis Output (from Small Roundtable):** Every defect must be tagged to one of 4 harness layers:
  - `[PROMPT/SKILL]` → fix in domain skill or system prompt
  - `[TOOL]` → build or upgrade a custom deterministic tool
  - `[WEB/BROWSER]` → fix in local search, extraction, or live browser stack
  - `[STUDIO/RENDER]` → fix in Docs/Slides/Sheets/Design template or exporter
- **Strict Hillclimbing Rule:** **Commit ONLY if** the new harness beats the previous champion on blind Small Roundtable score **AND** passes 100% of deterministic gates with zero regressions. Roll back any change that hurts another domain or adds bloat. Stop a track when 2 consecutive rounds gain `< +0.15` points.

---

## 4. Custom Tools, Prompt Architecture & Anti-AI-Slop Engineering

Build these harness upgrades iteratively through the hillclimbing loop:

### 4.1 Modular System Prompts & Skill Injection (Kill the 3,124-Line Monolith)
Replace the giant one-size-fits-all `SYSTEM_PROMPT` in `src-tauri/src/commands/agent_tools.rs` with a **layered, lean prompt composer**:
1. **Core Kernel Prompt (Short, Model-Agnostic):** Tool discipline, truthfulness, source-as-data (anti-injection), pacing, concise chat handoff.
2. **Dynamic Genre & Sector Skill (`skills/`):** Auto-selected (or user-picked) per task:
   - Encodes the **16-sector intangibles** (Finance GAAP/IFRS tie-out, Legal IRAC/CREAC + `shall/may/must`, Gov/Diplomacy UK Green Book/options matrix, Exec BLUF/Pyramid, Academia IMRaD, Clinical SBAR, Engineering tolerances/SOPs, etc.) and **explicit locale conditioning** (`en-US`, `en-GB`, `de-DE`, `eu-EN`).
   - Encodes **Anti-AI-Structure Rules**:
     - *Essays & Memos:* Prose paragraphs for connected argument; no repetitive `### Heading` + 3 bold-lead bullets; open with the claim/decision, never *"In today's rapidly evolving..."*; close on implication/risk/action, never *"In conclusion, by embracing..."*.
     - *Presentations (Slides):* Real executive slide craft — **action titles** (the takeaway *is* the headline, not "Overview" or "Key Findings"), varied visual archetypes (data chart, 2-column comparison, timeline, quote/callout, table, clean diagram) instead of 10 identical 3-bullet cards, high whitespace, strict word-count caps per slide.
     - *Spreadsheets:* Separate `Inputs / Assumptions`, `Calculations / Model`, and `Summary / Dashboard` tabs; live Excel formulas only (zero hardcoded calculated totals); explicit units, periods, and source notes.
3. **House Style & Example Anchoring:** Allow users/teams to attach 1–2 real reference docs/decks so Kotoba matches their exact house voice and template automatically.

### 4.2 High-Leverage Custom Tools to Build Inside Kotoba
Give every model deterministic tools that eliminate LLM weaknesses:
- **`verify_claims_and_citations`:** Checks every citation/DOI/URL/quote in a draft against Kotoba's immutable `evidence/` store; flags unverified claims, broken links, or number mismatches *before* showing the user.
- **`lint_prose_and_structure`:** Deterministic local analyzer measuring sentence-length variance, repeated openers, AI-cliché density, bullet-to-prose ratio, section-redundancy (n-gram overlap across intro/body/conclusion), and buried decisions — returns surgical edit targets to the agent (never blindly auto-rewrites).
- **`recalculate_and_audit_sheet`:** Runs sandboxed LibreOffice headless recalculation on `.xlsx`, returns all formula errors, hardcoded-total warnings, and cross-sheet tie-out checks.
- **`audit_slide_deck_layout`:** Renders every slide at `1280×720`, measures DOM overflow (`scrollHeight > 720 || scrollWidth > 1280`), text density, and repeated-layout monotony, forcing a targeted fix before presentation.
- **`resolve_academic_and_regulatory_ids`:** Native Rust tool querying OpenAlex, Crossref, PubMed/PMC, arXiv, SEC EDGAR CIK/accession, EUR-Lex CELEX, and legislation.gov.uk to return verified bibliographic metadata, exact dates, and official full-text URLs (eliminates hallucinated citations).
- **`diff_and_redline_doc`:** Produces native OOXML tracked changes (`<w:ins>/<w:del>`) and structured redline diffs against the original immutable document.
- **`independent_review_pass` (Upgraded Goldfish Reviewer):** Replaces the tiny `GOLDFISH_REVIEW_PROMPT` with a fresh-context, genre-aware reviewer that receives *only* the brief, the Evidence Ledger, the deterministic audit report, and the draft — checking for AI-slop, buried decisions, missing counterarguments, and unsupported claims.

---

## 5. Dedicated Track: Web Research & Live Browser Hillclimbing (Self-Researched & Self-Planned by Agent)

> **Explicit Agent Directive:** The implementing agent MUST **research SOTA techniques and plan the exact engineering design itself** for both tracks below before coding, then hillclimb iteratively using real benchmark suites until both exit gates are decisively cleared.

### 5.1 Track A — Non-Browser Web Research (`web_search`, `read_urls_batch`, `deep_research`, Local Scraping/Extraction)
**Goal:** Build a **lightweight, 100% local, zero-API-key** Rust web research engine running on this machine that achieves **professional research quality and beats paid API research tools** (e.g., Tavily, Exa, Perplexity-style APIs) on depth, primary-source accuracy, freshness, and token efficiency.

**What the Agent Must Research & Plan Itself:**
1. **Multi-Source Keyless Search Federation:** Research the best reliable, keyless, low-latency general + specialist search backends (general web engines + vertical primary-source APIs: Crossref, OpenAlex, Semantic Scholar, arXiv, PubMed/PMC, SEC EDGAR, EUR-Lex, legislation.gov.uk, GovInfo, Wikipedia/Wikidata, Hacker News/technical indexes) with smart query routing (automatically invoking academic/regulatory/financial endpoints when the prompt demands primary evidence).
2. **Local Hybrid Reranking & Deduplication:** Design a fast, lightweight local ranking pipeline in Rust (RRF fusion + BM25 + optional tiny local reranker/embedding or lexical-semantic scoring + canonical URL dedup + primary-source authority boosting + freshness decay).
3. **High-Fidelity Local Extraction & Scraping (No Heavy Headless Browser Unless Needed):**
   - Research and benchmark the best lightweight extraction stack for HTML articles, **structured data** (JSON-LD, OpenGraph, embedded tables, CSV/JSON feeds), **PDFs** (preserving tables, footnotes, headings, and page numbers via local extractor / Docling sidecar), and **XML/iXBRL** (PMC JATS, SEC filings, EUR-Lex).
   - Smart anti-boilerplate stripping, exact passage chunking with provenance coordinates, respectful caching + conditional `ETag`/`If-Modified-Since`, and fast escalation to Live Browser *only* when a page genuinely requires JS rendering or interactive controls.
4. **Iterative Multi-Hop `deep_research` v2:** Autonomous query decomposition → parallel batch fetch → evidence-gap detection → targeted follow-up hops (including citation-chasing from DOIs/references) → contradiction detection → deduplicated, citation-anchored Dossier output.
5. **Head-to-Head Benchmark & Hillclimb Gate:**
   - Build a 25–30 query **Professional Web Research Benchmark** (multi-hop regulatory lookup, financial filing numbers, scientific paper verification, current market/technical comparison, European/German + US sources, conflicting-claim resolution).
   - Benchmark Kotoba's local keyless stack head-to-head against `v0.1.4` AND (if API keys are available for eval only) paid API baselines (Tavily / Brave / Exa).
   - **Exit Gate:** Beats `v0.1.4` and matches or beats paid API baselines on **primary-source recall, factual accuracy, citation precision, latency (<3s single search, <15s deep dossier), and token efficiency**, while staying lightweight on this machine.

### 5.2 Track B — Watchable In-App Live Browser (`browser_*`) — 100% Better Hillclimb
**Goal:** Hillclimb Kotoba's Tauri v2 child-webview Live Browser (`src-tauri/src/browser/mod.rs` + `src/features/browser-pane/`) until interactive browsing success rate, speed, and token efficiency are **100% better** than `v0.1.4`.

**What the Agent Must Research & Plan Itself:**
1. **SOTA Browser-Agent Observation & Action Primitives:** Research the best accessibility-tree + DOM pruning representations (compact numbered interactive refs, shadow DOM & iframe piercing, viewport-aware scrolling, table/list structured extraction, minimal token footprint per step, visual Set-of-Marks / coordinate fallback for canvas/charts).
2. **Reliability & State Management:** Deterministic wait-for-network-idle / DOM-mutation settlement (eliminating blind `browser_wait` guessing), resilient selector/ref recovery after SPA re-renders, clean cookie-banner dismissal, reliable multi-tab state tracking, and crisp `browser_request_human_help` handoff for logins/2FA/CAPTCHAs (never bypassing CAPTCHAs).
3. **Delightful Watchability:** Smooth, lag-free AI presence cursor & action status pills, instant user "Take Control / Pause AI" override, and clean visual capture embedding (`capture://`) into Docs/Slides/Design.
4. **Live Browser Benchmark & Hillclimb Gate:**
   - Build a 20-task **Interactive Browser Benchmark** (JS-heavy SPAs, interactive filters/search forms, paginated data tables, multi-tab cross-referencing, dynamic charts/screenshots, PDF-in-browser, cookie walls, shadow-DOM controls).
   - Measure `v0.1.4` baseline: **Task Completion Rate (%)**, **Actions-to-Success**, **Tokens-per-Task**, **Failure/Timeout Rate (%)**, and **Visual/UX Smoothness**.
   - Hillclimb iteratively with Small Roundtable diagnostics after each round until completion rate, reliability, and efficiency achieve **≥ 2× (100%+ improvement)** over `v0.1.4` baseline (or ≥90% absolute pass rate on the suite) with zero regressions.

---

## 6. Execution Sequence & Handoff to Fine-Tuning

Execute in this exact order inside this repository (logging every round's scores, diffs, and Roundtable reports in `.herdr-evidence/`):

| Step | Action | Gate to Advance |
|---|---|---|
| **1. Initial Full Roundtable** | Run 6-family `roundtable full` on this repository + both specs + Section 1 scope. | `FULL_ROUNDTABLE_SYNTHESIS.md` approved; bloat pruned; backlog locked. |
| **2. Core Harness & Studio Overhaul** | Execute prioritized milestones from [KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md](./KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md) (modular kernel, skills, `kotoba-cli`, office fidelity, Deployment Profiles). | `cargo test`, `npm run typecheck`, `ui-qa audit`, and `kotoba-cli` green. |
| **3. Web & Live Browser Self-Research + Hillclimb** | Agent researches & plans Track A (local keyless web) + Track B (Live Browser), builds both benchmarks, runs baseline, hillclimbs with Small Roundtable each round. | Track A matches/beats paid APIs locally; Track B achieves 100%+ improvement over `v0.1.4`. |
| **4. Prompt, Custom Tools & Anti-Slop Hillclimb** | Freeze 30–50 Reverse-Paper / Reverse-Deliverable gold tasks across all 16 sectors & US/UK/DE/EU; run `kotoba-cli` on stock `Inkling-2-Mini` + frontier control; iterate prompts, skills, custom tools, and studio templates with **Small Roundtable** every round. | Blind 3-family score plateaus high with zero AI-slop tells, 100% deterministic verifier pass, and crisp consumer-delight UX. |
| **5. Freeze Harness v2 → Launch Inkling-2-Mini Fine-Tune** | Lock Kotoba v2 prompts, tool schemas, skills, and `kotoba-cli` trajectories; begin `INKLING2_OFFICE_FINETUNE_PLAN.md` (external plan, not tracked in this repository) with 100% train/serve parity. | Every trajectory collected during hillclimbing is immediately reusable as seed SFT/DPO data! |
