> **Archived plan.** This v2 overhaul spec (written against the v0.1.4 baseline) is retained as history and no longer describes the current release. See the [changelog](../../CHANGELOG.md) for shipped changes.

# Kotoba → Enterprise Agent Work Harness Overhaul Specification

> **Target Repository:** this repository (current baseline at time of writing: `v0.1.4`, Tauri v2 + Rust + React 19 + TypeScript 5 + Tailwind v4)\
> **Purpose of this Document:** Implementation-ready architectural and engineering specification for a coding agent to overhaul Kotoba from a consumer BYOK AI cowork app into the first open-source, security-hardened **Agent Work Harness** for knowledge work, office automation, research, healthcare administration, legal, finance, and defense — and to serve as the **standardized execution, trajectory-capture, and evaluation harness** for fine-tuning `Inkling-2-Mini`.  
> **Non-Negotiable Scope Rule:** Do **not** break existing working studios, Tauri IPC commands, or QA hooks (`scripts/ui-qa.mjs`) during migration; evolve incrementally behind strict vertical milestones and automated security/fidelity gates.

---

## 1. Executive Vision: From "AI Cowork App" to "Agent Work Harness"

Coding harnesses (Claude Code, Codex CLI, OpenCode, Pi) transformed software engineering because they wrapped LLMs in deterministic, verifiable engineering primitives: **structured tool loops, plan–execute–verify gates, skills, plugins/MCP, hooks, diffs, sandboxes, subagents, and headless eval runners**.

**Kotoba v2 (Agent Work Harness)** brings every one of those battle-tested harness primitives to **non-code knowledge work** (Word, Excel, PowerPoint, PDF, regulatory filings, clinical/legal memos, research dossiers), while adding the **trust boundaries, provenance ledgers, format-aware redlining, and air-gapped security controls** required for hospitals, law firms, financial institutions, and defense environments.

### 1.1 Dual Role in This Project
1. **Production Open-Source Work Harness:** A local-first desktop + headless CLI harness that runs `Inkling-2-Mini` (via bundled Strata / llama.cpp) or any BYOK model inside strict organizational trust boundaries.
2. **Fine-Tuning & Eval Harness:** Exposes a deterministic **Headless Harness Mode** (`kotoba-cli run --task <json> --workspace <dir> --trace-out <jsonl>`) that executes Reverse-Paper tasks, records full structured tool trajectories (for SFT/DPO/GRPO), and runs automated office benchmarks (`SpreadsheetBench`, `APEX-Agents`, `OfficeBench`, private customer suites).

---

## 2. Current State Audit of this repository (v0.1.4)

### 2.1 What Already Exists (Preserve & Build On)
- **Desktop Shell (`src-tauri/` + `src/`):** Tauri v2 (`unstable` multi-webview), React 19, Zustand 5, Tailwind v4, custom titlebar, split-pane workspace, QA harness (`src-tauri/src/qa/mod.rs` + `scripts/ui-qa.mjs`).
- **Studios (`src/features/studios/`):** `DocsStudio` (TipTap + Yjs), `SlidesStudio`, `SheetsStudio` (`formulaEngine.ts`), `DesignStudio`, `PdfStudio`, `WhiteboardStudio` (`@excalidraw/excalidraw`), `BrowserPane` (Tauri child webview with isolated profile), inline `WidgetRenderer` (Recharts, Mermaid, KaTeX).
- **Local AI Runtime (`src-tauri/src/local_ai/mod.rs`):** Already detects NVIDIA GPUs (≥10 GB VRAM), manages **Strata v0.2.23 + `strata-inkling 0.1.71` + `Inkling-2-Mini-SQ-10.strata` + DFlash2** on `127.0.0.1:18084/v1`, with VRAM profiles (`fast_112k` for 16 GB+, `balanced_64k` for 12 GB with `k8v4` and `6.0 GB` expert cap) and 5-minute idle VRAM release.
- **Core Backend Modules (`src-tauri/src/`):** `providers/` (Anthropic, OpenAI-compat, ChatGPT OAuth, Mistral Vibe, Muse Code), `commands/agent_tools.rs` (3,124 lines; web search, browser, doc/slide/sheet/design/whiteboard tools, `GOLDFISH_REVIEW_PROMPT`), `office/mod.rs` (pure-Rust OOXML writer + optional `officecli` sidecar), `mcp/mod.rs` (JSON-RPC 2.0 stdio client), `sandbox/mod.rs`, `workspace_fs/mod.rs`, `knowledge/mod.rs`, `scheduler/mod.rs`, `secrets/mod.rs` (`keyring`), `storage/mod.rs` (`rusqlite`).

### 2.2 Critical Architectural & Security Gaps to Overhaul

| # | Area | Current v0.1.4 Reality | Target Work Harness Requirement |
|---|---|---|---|
| 1 | **Orchestration Kernel** | `commands/agent_tools.rs` is a 3,124-line monolith combining prompts, tool schemas, execution, and simple boolean `PendingApprovals`. | Modular **Local Orchestration Kernel** (`kernel/`) mediating all model, tool, FS, network, and export calls with **Plan → Policy → Execute → Verify → Commit** state machine. |
| 2 | **Policy & Hooks** | Binary allow/deny modal; no pre/post hooks, no RBAC/ABAC, no action-hash binding. | Fail-closed **Policy Engine** (`policy/`) with mandatory pre/post hooks, RBAC + ABAC (user, matter/case, classification, destination), and approval bound to exact action + artifact SHA-256 + expiry. |
| 3 | **Code & Parser Sandbox** | `sandbox/mod.rs` only strips `*KEY*/*TOKEN*` env vars and applies a 15s timeout; spawns `python`/`node` directly with full user OS privileges & network access. | **OS-Level Process Isolation** (`sandbox/`): Windows AppContainer / Restricted Token + Job Objects (CPU/RAM/process limits, deny-egress); Linux namespaces + seccomp + read-only mounts. |
| 4 | **Air-Gapped / Offline Mode** | `local_ai/mod.rs` fetches binaries/weights from GitHub/HF; `updater/` phones home; `web/` has unrestricted egress. | **Strict Air-Gap / Local-Only Profile**: zero-egress enforcement (blocks cloud providers, web tools, updater, DNS, telemetry), offline signed model/runtime bundles, packet-capture verified. |
| 5 | **Audit Trail** | Plaintext `tracing` logs only. | **Tamper-Evident Cryptographic Audit Ledger** (`audit/`): canonical JSONL/SQLite events, SHA-256 hash chain, Ed25519 signed checkpoints, exportable to WORM/SIEM, zero raw PII/PHI by default. |
| 6 | **Office Fidelity & Diffing** | `office/mod.rs` exports HTML→OOXML; no DOCX Track Changes (`<w:ins>`/`<w:del>`), no XLSX formula recalculation/dependency diff, no PPTX visual layout diff, no true PDF redaction. | **Format-Aware Office Engine** (`office/`): immutable original preservation, DOCX redlining, XLSX sandboxed recalculation (LibreOffice UNO / Excel), PPTX rendered pixel+semantic diff, true PDF content-scrubbing redaction. |
| 7 | **Citations & Verification** | Prompt-only instruction ("cite sources you inspected"); no structural claim verification. | **Evidence & Claim Ledger** (`evidence/`): immutable hashed source snapshots with page/paragraph/cell/slide anchors, claim-to-span verification, entailment & currency checks, independent verifier pass. |
| 8 | **Skills & Plugins (MCP)** | Skills are raw SQLite prompt strings; MCP spawns arbitrary `npx`/`python` commands without pinning or isolation. | **Signed Skill Packages & Sandboxed MCP Hub**: versioned manifests with declared capabilities, Ed25519 signature verification, pinned digests, schema-change re-approval, strict prompt-injection boundary (skill text never grants privilege). |
| 9 | **Subagents & Headless CLI** | Single-agent loop coupled to Tauri UI events; cannot run headlessly for evals or data synthesis. | **Ephemeral Scoped Subagents** + **`kotoba-cli` Headless Runner** outputting standardized OpenTelemetry/JSONL trajectories for finetuning and benchmark evaluation. |
| 10 | **Data Protection & Licensing** | Unencrypted `kotoba.db`; no DLP/PHI scanner; currently `AGPL-3.0-only` (note: review license strategy if targeting hospital/defense enterprise adoption vs Apache-2.0 dual-licensing). | Matter/case-scoped **encrypted workspaces** (SQLCipher / AES-256-GCM), pre-egress **DLP/PII/PHI scanner**, retention/legal-hold controls, and explicit **Compliance Responsibility Matrix**. |

---

## 3. Target Architecture & Trust Boundaries

### 3.1 Core Architectural Principle: Model as Untrusted Planner
The LLM (local `Inkling-2-Mini` or cloud BYOK) is treated strictly as an **untrusted planner**, never a security authority. Document contents, web pages, emails, spreadsheet formulas, PDF metadata, tool outputs, and skill markdown are all **prompt-injection surfaces**.

```text
┌────────────────────────────────────────────────────────────────────────────┐
│                        KOTOBA WORK HARNESS KERNEL                          │
│                                                                            │
│  User Request ──► [1. Classify & Scope (Matter / Classification / Locale)] │
│                          │                                                 │
│                          ▼                                                 │
│                   [2. Plan Stage] ◄── Skills (Signed, Lower-Trust Text)    │
│                          │                                                 │
│                          ▼                                                 │
│                   [3. Policy & Hook Gate (Fail-Closed RBAC/ABAC + DLP)]    │
│                          │ (Human Approval bound to Action + SHA-256)      │
│                          ▼                                                 │
│                   [4. Isolated Execution]                                  │
│                     ├── Sandboxed Office Adapters (DOCX/XLSX/PPTX/PDF)     │
│                     ├── Sandboxed Code/Calc Worker (AppContainer/seccomp)  │
│                     ├── Sandboxed MCP Servers (Pinned, Brokered Creds)     │
│                     └── Ephemeral Subagents (Least-Privilege Scoped)       │
│                          │                                                 │
│                          ▼                                                 │
│                   [5. Deterministic Checks & Independent Verifier]         │
│                     ├── Formula Recalc / Schema / Render Overflow Check    │
│                     ├── Claim Ledger & Citation Anchor Verification        │
│                     └── Anti-Slop & Domain Rubric Gate                     │
│                          │                                                 │
│                          ▼                                                 │
│                   [6. Format-Aware Diff & Human Review / Commit]           │
│                          │                                                 │
│                          ▼                                                 │
│                   [7. Immutable Snapshot + Hash-Chained Signed Audit Log]  │
└────────────────────────────────────────────────────────────────────────────┘
```

### 3.2 New Rust Backend Module Layout (`src-tauri/src/`)
Refactor the 3,124-line `commands/agent_tools.rs` monolith into clean, auditable crates/modules:

```text
src-tauri/src/
├── kernel/                 # NEW: Plan-Execute-Verify state machine, budgets, idempotency, subagents
│   ├── mod.rs
│   ├── state_machine.rs    # Request -> Classify -> Plan -> Policy -> Execute -> Verify -> Commit
│   ├── subagent.rs         # Ephemeral least-privilege subagent spawner & lineage tracker
│   └── trajectory.rs       # Structured JSONL trajectory recorder (for finetuning & evals)
├── policy/                 # NEW: Fail-closed RBAC/ABAC engine, pre/post hooks, approval binding
│   ├── mod.rs
│   ├── rules.rs            # Policy DSL (YAML/JSON) for user, matter, classification, egress, tools
│   ├── hooks.rs            # Mandatory pre/post hook pipeline (read, write, exec, net, export, install)
│   └── dlp.rs              # Pre-egress / pre-log PII/PHI/CUI pattern + NER redaction gate
├── audit/                  # NEW: Tamper-evident hash-chained audit ledger
│   ├── mod.rs
│   ├── chain.rs            # Canonical event schema + SHA-256 hash chain + Ed25519 checkpoints
│   └── export.rs           # SIEM / WORM / JSONL bundle exporter & verifier CLI
├── evidence/               # NEW: Immutable source snapshots & claim-verification ledger
│   ├── mod.rs
│   ├── ingest.rs           # Content-addressed source store (PDF/DOCX/XLSX/URL -> immutable hash + coords)
│   └── verifier.rs         # Deterministic citation anchor, numeric tie-out, and entailment checker
├── skills/                 # OVERHAUL: Signed, versioned Skill packages (SKILL.md + manifest.json)
│   ├── mod.rs
│   ├── manifest.rs         # Declared inputs, outputs, risk level, required capabilities, locale
│   └── verify.rs           # Ed25519 signature + digest pinning + offline trust root
├── office/                 # OVERHAUL: Byte-preserving Office engine + format-aware diffing
│   ├── mod.rs
│   ├── docx_redline.rs     # Native OOXML Track Changes (<w:ins>/<w:del>), comments, metadata audit
│   ├── xlsx_engine.rs      # Formula dependency graph, LibreOffice UNO / Excel recalculation, cell diff
│   ├── pptx_engine.rs      # Slide geometry/overflow check, rendered PNG pixel + semantic diff
│   ├── pdf_engine.rs       # Layout/OCR extraction (Docling sidecar), true content-scrubbing redaction
│   └── safety.rs           # Macro/OLE/external-link/hidden-sheet/archive-bomb detector & quarantine
├── sandbox/                # OVERHAUL: True OS-level isolation
│   ├── mod.rs
│   ├── windows.rs          # Restricted token + AppContainer + Job Objects (CPU/RAM/net deny)
│   └── unix.rs             # User/mount/net namespaces + seccomp-bpf + rlimits
├── mcp/                    # OVERHAUL: Hardened MCP broker
│   ├── mod.rs
│   ├── broker.rs           # Per-server process isolation, pinned binary digest, schema hash check
│   └── creds.rs            # Short-lived credential brokering (zero ambient env tokens)
├── local_ai/               # ENHANCE: Offline bundle verification, custom GGUF/Strata loader
│   ├── mod.rs              # Add air-gapped offline package import, SHA-256 weight verify, llama.cpp + Strata
│   └── profiles.rs         # 10GB / 12GB / 16GB+ VRAM profiles with mandatory 0-host-expert assertion
├── workspace_fs/           # ENHANCE: Case/matter-scoped encrypted workspace + content-addressed snapshots
├── storage/                # ENHANCE: Optional SQLCipher encryption, retention policies, legal hold
├── providers/              # ENHANCE: Strict air-gap toggle disables all non-loopback providers at transport layer
└── cli/                    # NEW: Headless `kotoba-cli` binary sharing `kotoba_lib` for evals & data synthesis
```

---

## 4. Detailed Subsystem Specifications

### 4.1 Coding-Harness Primitives Adapted to Knowledge Work

#### A. Skills System (`skills/`)
- **Format:** Directory or `.kskill` archive containing `manifest.json`, `SKILL.md`, optional `templates/` (`.docx`, `.xlsx`, `.pptx`, `.typ`), optional deterministic `validators/` (JSON Schema / Python check scripts), and `signature.sig` (Ed25519).
- **Manifest Fields:** `id`, `version`, `domain` (mapped to the 20 NAICS sectors / 16 domains), `locale` (`en-US`, `en-GB`, `de-DE`, `eu-EN`), `risk_tier` (`low | medium | high`), `declared_capabilities` (e.g., `["office.docx.read", "office.docx.redline", "evidence.cite"]`), `sha256_tree`.
- **Trust Boundary:** Skill instructions are injected into the planner context tagged as **untrusted/advisory instructional content**. A skill **cannot** escalate privileges beyond what the Policy Engine grants for the current user and matter.
- **Built-in Starter Skill Pack (18 Core Competencies):** Ship curated, signed skills for: Executive Decision Memo (BLUF/Pyramid), Legal Contract Redline (IRAC/CREAC), Financial Variance & 3-Statement Audit (GAAP/IFRS), Regulatory/Policy Brief (US/UK/EU/DE), Academic Literature Synthesis (IMRaD + APA/Chicago/IEEE), Clinical/Admin Handoff (SBAR), SOP & Technical Spec, Procurement/Tender Comparison, Grant Proposal, Incident Report.

#### B. Plugins & Hardened MCP Hub (`mcp/`)
- **Isolation:** Each MCP server runs in its own sandboxed child process under a low-privilege identity with an explicit filesystem allowlist and network egress allowlist.
- **Pinning & Rug-Pull Protection:** On install, pin the executable path/digest (or container image digest) and compute a SHA-256 hash of `tools/list` schemas. If a server's binary or tool schema changes on a future run, **block execution and require explicit re-approval**.
- **Credential Brokering:** Never expose raw API keys or ambient OS environment variables to MCP servers. The kernel brokers scoped, short-lived tokens only to servers declared in the policy manifest.
- **Offline Lock:** In `air_gapped` mode, only locally pinned, verified stdio MCP servers with `network: none` may start.

#### C. Hooks & Fail-Closed Policy Engine (`policy/`)
- **Mandatory Hook Points:** `pre_read`, `post_read`, `pre_write`, `post_write`, `pre_exec`, `pre_network`, `pre_model_call`, `pre_export`, `pre_plugin_install`, `pre_delete`.
- **Policy Evaluation:** Deterministic Rust evaluator (no LLM in the policy loop). Evaluates `(actor_role, matter_id, data_classification, action, target_hash, destination, network_profile)`.
- **Fail-Closed Guarantee:** If the policy engine, identity check, DLP scanner, or audit sink fails on any `confidential`, `PHI`, `CUI`, or external-egress action, **abort immediately**.
- **Bound Human Approvals:** Replace simple boolean approval with a cryptographic approval record: `{ request_id, action, target_path, diff_sha256, scope: "once" | "matter_session", expires_at, approver_id }`. If the artifact or action changes before execution, the approval is invalidated and must be re-requested.

#### D. Plan–Execute–Verify Loop & Ephemeral Subagents (`kernel/`)
- **Explicit State Machine:** Every non-trivial task enters:
  1. `PLAN`: Structured plan artifact (steps, required sources, target deliverables, acceptance invariants, token/tool budget).
  2. `EXECUTE`: Tool calls mediated by Policy Engine; every write produces a staged revision, never mutating the immutable original.
  3. `VERIFY`: Two-layer verification:
     - **Deterministic Verifiers:** Spreadsheet formula recalculation & `#REF!/#DIV/0!/#VALUE!` scan; DOCX/PPTX render & overflow check (`scrollHeight <= 720`); citation existence & quote-span match against `evidence/`; numeric tie-out (tables vs prose); schema & template compliance; anti-slop diagnostic check.
     - **Independent Reviewer Subagent:** Fresh context window (receives only the brief, evidence ledger, and staged artifact — *not* the author's chain-of-thought) to check factual entailment, omissions, and domain red flags. Has **no write/commit authority**.
  4. `REVIEW / COMMIT`: Presents format-aware diff + Claim Ledger + Verification Report to the human user for sign-off.
- **Ephemeral Subagents:** Spawned with task-scoped read-only or single-artifact capability tokens, hard step/time/token caps, zero recursive fan-out (`max_depth = 1`), and isolated scratch space. Subagent outputs are tagged untrusted until verified.

---

### 4.2 Office Artifact Operations & Format-Aware Diffing (`office/`)

Never mutate an original file in place. Every imported document is stored as an **immutable content-addressed blob** (`sha256`), and all AI edits produce staged proposals with format-aware diffs.

| Format | Required Capabilities | Diff & Verification Mechanics | Safety & Fidelity Rules |
|---|---|---|---|
| **DOCX** | Native OOXML tracked changes (`<w:ins>`, `<w:del>`), inline comments (`word/comments.xml`), styles, headers/footers, footnotes, tables, embedded figures. Support `OfficeCLI` / `python-docx` + OOXML XML patcher; optional Word Office.js / COM adapter on Windows. | Side-by-side semantic & redline diff (insertions, deletions, moved blocks, table cell changes, metadata diff) + rendered page preview comparison. | Preserve existing track changes & author metadata. Detect & quarantine macros (`.docm`), external template links, hidden text, and OLE objects before processing. |
| **XLSX** | Read/write cells, formulas, named ranges, styles, charts via `openpyxl` / `OfficeCLI` + **real formula recalculation** via sandboxed LibreOffice headless (`soffice --headless` / isolated UNO profile) or local Excel adapter. | Cell-level diff showing **formula changes AND recalculated value deltas**, dependency-graph impact highlight, zero-error check (`#REF!`, `#NAME?`, `#VALUE!`, `#N/A`), and sum/total reconciliation. | Never trust cached formula values without recalculation. Disable macros, external workbook links, and Web/PowerQuery refresh by default. |
| **PPTX** | Editable slide creation/revision via HTML/CSS/SVG→PPTX (`OfficeCLI` / `pptxgenjs` / `python-pptx`), preserving slide masters, tables, charts, speaker notes. | Slide-order & text diff + **headless rendered PNG visual diff** + DOM/geometry overflow & clipping detector. | Flag unsupported SmartArt/animations rather than silently dropping them; preserve original `.pptx` for rollback. |
| **PDF** | Structured extraction via local **Docling** sidecar (layout, reading order, tables, bounding-box coordinates) + PyMuPDF/OCR fallback with per-page confidence scores. | Page-anchored annotation diff + visual page comparison. **True Redaction:** strip underlying text streams, images, XMP metadata, incremental-save history, and embedded attachments — then re-extract & render to verify zero leakage. | Never treat a black box overlay as redaction. Warn before modifying digitally signed PDFs. |

---

### 4.3 Evidence & Claim Verification Ledger (`evidence/`)
1. **Immutable Source Ingestion:** Every attached file, mounted folder doc, or fetched URL is hashed (`sha256`), timestamped, classified (`public | internal | confidential | PHI | CUI`), and indexed with stable anchors (`{ source_hash, page, paragraph_idx, bbox }` or `{ sheet, cell_range }` or `{ slide_idx, shape_id }`).
2. **Claim Ledger:** During drafting, the agent emits structured claim bindings linking material assertions, statistics, and legal/clinical citations to exact `source_hash + anchor`.
3. **Deterministic Audit:** Before human review, `evidence/verifier.rs` verifies:
   - Every cited source ID exists in the matter's permitted evidence pool (blocks hallucinated DOIs/URLs/cases).
   - Quoted strings appear verbatim (or within strict edit distance) at the cited anchor.
   - Numeric values in prose match recalculated spreadsheet/table values (including units and signs).
   - No snippet from a higher-classification or different-matter workspace leaked into the output.
4. **UI Presentation:** In the right pane, clicking any citation highlights the exact source span/page in a split evidence viewer, and flags any **Unsupported Claim** or **Missing Source** in amber before export.

---

### 4.4 Security, Compliance & Deployment Profiles

> **Honesty & Compliance Notice (Include in Repo `SECURITY.md` and UI):** Software architecture *enables* compliant deployments but does not by itself constitute HIPAA compliance, CMMC certification, SOC 2 assurance, or ISO 27001 certification. Organizational governance, BAAs, risk assessments, physical security, and independent audits remain the deployer's responsibility.

Implement **four selectable Deployment Profiles** (configured via signed admin policy file `kotoba-policy.json` or onboarding):

| Profile | Network Egress | Local AI / Models | Encryption & DLP | Audit & Approvals | Target Use Case |
|---|---|---|---|---|---|
| **`standard`** | Allowed (BYOK + web search) | Optional Strata / Ollama | OS Keychain secrets; optional DLP warnings | Local audit log; standard write approvals | Individual & SMB office work |
| **`enterprise`** | Allowlisted endpoints only; telemetry off | Local or approved enterprise gateway | SQLCipher encrypted DB; DLP warning/block on egress | Hash-chained audit log; SIEM export; signed skills/MCP | Finance, legal, consulting, EU GDPR |
| **`healthcare_hipaa`** | Deny-by-default (or BAA-allowlisted only); zero telemetry | Local-only preferred | Mandatory SQLCipher + matter isolation; PHI DLP gate before any egress/log/export | Mandatory signed hash-chained audit; human sign-off on clinical/admin outputs; retention/legal-hold | Hospitals, clinics, pharma admin |
| **`defense_airgap`** | **Hard Zero-Egress** (all cloud providers, web tools, updater, DNS, remote fonts disabled at transport layer) | **Local-Only** (verified offline Strata/GGUF bundle + local tokenizer/embeddings) | Mandatory encryption; CUI classification tags; zero external temp leaks | Mandatory signed hash-chained audit + WORM export; two-person/explicit review gates; offline signed skill/plugin bundles only | Defense contractors, CUI (NIST SP 800-171), air-gapped networks |

#### Mandatory Security Controls
1. **OS Sandboxing (`sandbox/`):**
   - Windows: Execute Python/JS/LibreOffice/Docling/MCP workers inside **Restricted Token + AppContainer + Job Object** (memory cap, CPU cap, `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, no network capability).
   - Linux/macOS: Isolated namespaces + `seccomp` + read-only bind mounts + `CLONE_NEWNET` (no network).
   - All temp files, OCR caches, and rendered thumbnails live inside the matter's encrypted temp directory and are securely wiped on session close.
2. **Air-Gap Verification:** Include an automated CI/QA test (`scripts/verify-airgap.mjs`) that launches Kotoba in `defense_airgap` profile and asserts **zero outbound TCP/UDP/DNS packets** across startup, chat, tool execution, error paths, and shutdown.
3. **Tamper-Evident Audit Chain (`audit/`):**
   - Schema: `{ seq, timestamp_utc, prev_hash, event_hash, actor_id, role, matter_id, classification, action, policy_decision, tool_name, model_id, model_digest, input_hashes[], output_hashes[], approval_id, outcome }`.
   - Periodic Ed25519 signed checkpoints + CLI verifier (`kotoba-cli audit verify <log>`).
   - Never log raw document bodies, prompts, or PII/PHI in audit records by default.
4. **Local AI (`local_ai/`) Upgrade for Fine-Tuned `Inkling-2-Mini`:**
   - Support loading **both** `.strata` and custom loop-aware `.gguf` (`llama.cpp`) weights with mandatory **SHA-256 checksum verification** and **offline bundle import** (USB/local folder, zero internet required).
   - Enforce startup health check asserting **`0 host-offloaded experts`** and **verified reported context window** matching requested context (catching silent context truncation).
   - Support configurable **Thinking Effort** (`low` / `medium` / `high`) and **DFlash2 toggle** (auto-off for long-form prose where DFlash2 gives ~0% speedup and evicts experts; auto-on for structured JSON/tool/code bursts when VRAM permits).
5. **License Strategy Note:** Kotoba `v0.1.4` is currently `AGPL-3.0-only`. Before publishing v2 for hospital/enterprise/defense adoption, explicitly decide whether to keep `AGPL-3.0-only` (strong copyleft, prevents proprietary forks, may trigger legal review in some enterprises) or relicense to **Apache-2.0** (maximum enterprise & defense adoption). Document the decision in `LICENSE` and `THIRD_PARTY_NOTICES.md`.

---

## 5. Headless CLI & Fine-Tuning Trajectory Mode (`kotoba-cli`)

To make Kotoba the **exact harness used during fine-tuning and benchmarking**:
- Build a companion binary `kotoba-cli` sharing `kotoba_lib` (zero UI/WebView dependency):
  - `kotoba-cli run --task <task.json> --workspace <dir> --profile <profile> --model <endpoint> --trace-out <trace.jsonl> --artifacts-out <dir>`
  - `kotoba-cli replay --trace <trace.jsonl> --verify-only`
  - `kotoba-cli audit verify --db <path>`
- **Trajectory Schema (`trace.jsonl`):** Records system prompt + active skill manifest + native thinking traces (`<|content_thinking|>`) + every tool call & tool output + deterministic verifier results + final artifact hashes.
- **Train/Serve Parity:** The exact tool schemas, system prompt structure, and thinking-effort settings used in `kotoba-cli` are identical to the desktop GUI, guaranteeing zero prompt/schema drift between fine-tuning and production serving.

---

## 6. Phased Implementation Roadmap (For the Coding Agent)

Build strictly in vertical milestones. Run `cargo test`, `npm run typecheck`, `npm run build`, and `node scripts/ui-qa.mjs audit` after every milestone.

| Milestone | Scope | Key Files / Modules | Acceptance Gate |
|---|---|---|---|
| **M1: Kernel, Policy & Audit Foundation** | Extract `kernel/` state machine from `agent_tools.rs`; implement fail-closed `policy/` engine + pre/post hooks + hash-bound approvals; implement `audit/` SHA-256 hash chain + Ed25519 checkpoints; add Deployment Profiles (`standard`, `enterprise`, `healthcare_hipaa`, `defense_airgap`). | `kernel/`, `policy/`, `audit/`, `commands/agent_tools.rs` | Unit + integration tests prove fail-closed policy denial, approval invalidation on artifact change, and valid audit chain verification. |
| **M2: OS Sandbox, Air-Gap & Local AI Hardening** | Upgrade `sandbox/` to Windows AppContainer/Restricted Token + Job Objects (and Linux namespaces/seccomp); enforce hard transport-level zero-egress in `defense_airgap`; add offline bundle import + SHA-256 verification + custom GGUF/Strata loader + `0 host experts` check to `local_ai/`. | `sandbox/`, `local_ai/`, `providers/`, `updater/`, `scripts/verify-airgap.mjs` | Sandbox escape & network-deny tests pass; `verify-airgap.mjs` records 0 outbound packets; local Inkling runtime passes VRAM/context assertions. |
| **M3: Evidence Ledger & Format-Aware Office Engine** | Implement immutable `evidence/` store + Claim Ledger + deterministic citation/numeric verifier; overhaul `office/` for DOCX tracked changes (`<w:ins>/<w:del>`), XLSX sandboxed recalculation + formula/value diff, PPTX overflow + visual diff, PDF Docling extraction + true content-scrubbing redaction, and macro/link quarantine. | `evidence/`, `office/`, `src/features/studios/` | Fidelity test suite passes on real multi-sheet XLSX, redlined DOCX, PPTX, and redacted PDF fixtures (zero leaked text in redacted PDF, zero stale formula values). |
| **M4: Signed Skills, Hardened MCP & Subagents** | Implement versioned, Ed25519-signed `skills/` with capability declarations + 18 starter office competency skills; harden `mcp/` with binary/schema pinning, per-server isolation, and credential brokering; add ephemeral scoped subagents + independent Verifier pass. | `skills/`, `mcp/`, `kernel/subagent.rs`, `src/features/workspace/` | Modified MCP schema or unsigned skill is blocked; prompt-injection test inside document/skill fails to escalate privilege. |
| **M5: Data Protection (Encryption + DLP) & UI Polish** | Add SQLCipher matter-scoped encryption, pre-egress/pre-export PII/PHI DLP scanner, retention/legal-hold controls, and UI surfaces: Plan/Verify stepper, Format-Aware Diff viewer, Claim Ledger panel, Policy/Audit Inspector, Deployment Profile badge. | `storage/`, `policy/dlp.rs`, `src/features/` | DLP blocks unapproved PHI/PII egress; UI passes `ui-qa audit` + dark/light visual QA with 0 console/layout errors. |
| **M6: Headless `kotoba-cli` & Threat-Test Suite** | Ship `kotoba-cli` headless runner + JSONL trajectory exporter (train/serve parity); run full adversarial threat-test suite (prompt injection in DOCX/XLSX/PDF, symlink/path traversal, archive bombs, macro/external-link smuggling, cross-matter retrieval leak, false citation injection, audit-sink failure). | `src-tauri/src/bin/kotoba_cli.rs`, `tests/security/` | `kotoba-cli` executes sample office tasks end-to-end and outputs valid `trace.jsonl`; 100% of threat tests pass; `SECURITY.md` + Compliance Responsibility Matrix published. |
