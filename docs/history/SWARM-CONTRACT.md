> **Archived process document.** This swarm contract governed the v0.1.4 → v2 work-harness wave and is retained as history.

# Kotoba v2 Enterprise Agent Work Harness — SWARM CONTRACT

> **Base Spec:** [`KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md`](./KOTOBA_WORK_HARNESS_OVERHAUL_SPEC.md)
> **Non-Negotiable Rule:** Do **not** break existing working studios, Tauri IPC commands, or QA hooks (`scripts/ui-qa.mjs`). Evolve incrementally with zero regressions.
> **Disjoint Ownership Rule:** Every worker edits **only** its assigned files in the ownership table below. Do NOT edit `Cargo.toml`, `src-tauri/src/lib.rs`, or any file owned by another unit. Do NOT spawn subagents or nested `hc` workers.

---

## Wave 1 — Core Rust Work Harness Subsystems (10 Disjoint Units)

All crates needed are already declared in `src-tauri/Cargo.toml`:
`serde`, `serde_json`, `serde_yaml`, `tokio`, `rusqlite`, `uuid`, `chrono`, `thiserror`, `tracing`, `base64`, `sha2`, `rand`, `url`, `zip`, `flate2`, `ed25519-dalek`, `hex`, `regex`, `aes-gcm`, `clap`, `windows-sys` (on Windows).

### Ownership Table (Wave 1)

| Unit | Owned Files (EXCLUSIVE) | Verification Command | Evidence Path |
|---|---|---|---|
| `w1-policy` | `src-tauri/src/policy/mod.rs`, `src-tauri/src/policy/rules.rs`, `src-tauri/src/policy/hooks.rs`, `src-tauri/src/policy/dlp.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib policy` | `qa/wave/w1-policy.md` |
| `w1-audit` | `src-tauri/src/audit/mod.rs`, `src-tauri/src/audit/chain.rs`, `src-tauri/src/audit/export.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib audit` | `qa/wave/w1-audit.md` |
| `w1-kernel` | `src-tauri/src/kernel/mod.rs`, `src-tauri/src/kernel/state_machine.rs`, `src-tauri/src/kernel/subagent.rs`, `src-tauri/src/kernel/trajectory.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib kernel` | `qa/wave/w1-kernel.md` |
| `w1-evidence` | `src-tauri/src/evidence/mod.rs`, `src-tauri/src/evidence/ingest.rs`, `src-tauri/src/evidence/verifier.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib evidence` | `qa/wave/w1-evidence.md` |
| `w1-sandbox` | `src-tauri/src/sandbox/mod.rs`, `src-tauri/src/sandbox/windows.rs`, `src-tauri/src/sandbox/unix.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib sandbox` | `qa/wave/w1-sandbox.md` |
| `w1-office` | `src-tauri/src/office/mod.rs`, `src-tauri/src/office/docx_redline.rs`, `src-tauri/src/office/xlsx_engine.rs`, `src-tauri/src/office/pptx_engine.rs`, `src-tauri/src/office/pdf_engine.rs`, `src-tauri/src/office/safety.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib office` | `qa/wave/w1-office.md` |
| `w1-skills` | `src-tauri/src/skills/mod.rs`, `src-tauri/src/skills/manifest.rs`, `src-tauri/src/skills/verify.rs`, `src-tauri/src/skills/builtins.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib skills` | `qa/wave/w1-skills.md` |
| `w1-mcp` | `src-tauri/src/mcp/mod.rs`, `src-tauri/src/mcp/broker.rs`, `src-tauri/src/mcp/creds.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib mcp` | `qa/wave/w1-mcp.md` |
| `w1-local-ai` | `src-tauri/src/local_ai/mod.rs`, `src-tauri/src/local_ai/profiles.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib local_ai` | `qa/wave/w1-local-ai.md` |
| `w1-storage-net` | `src-tauri/src/storage/encryption.rs`, `src-tauri/src/storage/mod.rs`, `src-tauri/src/providers/airgap.rs`, `src-tauri/src/providers/mod.rs` | `cargo test --manifest-path src-tauri/Cargo.toml --lib storage` and `--lib providers` | `qa/wave/w1-storage-net.md` |

---

### Shared Module Interface Contracts (Wave 1 -> Wave 2 Integration)

1. **`policy/` (`w1-policy`):**
   - `pub enum DeploymentProfile { Standard, Enterprise, HealthcareHipaa, DefenseAirgap }` (serde snake_case: `"standard"`, `"enterprise"`, `"healthcare_hipaa"`, `"defense_airgap"`).
   - `pub enum DataClassification { Public, Internal, Confidential, Phi, Cui }` (ordered by sensitivity).
   - `pub enum HookPoint { PreRead, PostRead, PreWrite, PostWrite, PreExec, PreNetwork, PreModelCall, PreExport, PrePluginInstall, PreDelete }`.
   - `pub struct PolicyRequest { actor_id, actor_role, matter_id, classification, action, target_path, target_hash, destination, network_profile, hook_point }`.
   - `pub enum PolicyDecision { Allow, Deny { reason }, RequireApproval { reason, required_scope } }`.
   - `pub struct ApprovalRecord { request_id, action, target_path, diff_sha256, scope: ApprovalScope, expires_at_utc, approver_id, signature_hex }` + `ApprovalStore` that **invalidates** approvals if `diff_sha256` or `action` changes or `expires_at_utc` passes.
   - `pub struct PolicyEngine` — deterministic Rust evaluator (NO LLM), supports YAML/JSON `kotoba-policy.json` loading, **fail-closed** when policy/DLP/audit fails on `Confidential`/`Phi`/`Cui`/egress.
   - `dlp.rs`: `DlpScanner` detecting SSN, MRN, DOB+Patient patterns, credit cards, API keys/secrets, CUI markings, email/phone PII, with `scan(text) -> DlpReport` and `redact(text) -> (String, DlpReport)`.

2. **`audit/` (`w1-audit`):**
   - `pub struct AuditEvent { seq: u64, timestamp_utc: String, prev_hash: String, event_hash: String, actor_id: String, role: String, matter_id: Option<String>, classification: String, action: String, policy_decision: String, tool_name: Option<String>, model_id: Option<String>, model_digest: Option<String>, input_hashes: Vec<String>, output_hashes: Vec<String>, approval_id: Option<String>, outcome: String }`.
   - `pub struct SignedCheckpoint { up_to_seq: u64, tip_hash: String, timestamp_utc: String, public_key_hex: String, signature_hex: String }`.
   - `pub struct AuditLedger` — backed by SQLite + canonical JSONL export, computes deterministic SHA-256 hash chain (`prev_hash` -> `event_hash`), issues Ed25519 signed checkpoints, rejects raw PII/PHI fields (hashes only), and provides `verify_chain() -> Result<AuditVerificationReport, AuditError>`.
   - `export.rs`: SIEM/WORM JSONL bundle export and standalone `verify_jsonl_bundle(path, pubkey_hex)`.

3. **`kernel/` (`w1-kernel`):**
   - `pub enum HarnessStage { Classify, Plan, PolicyGate, Execute, Verify, ReviewCommit, Completed, Aborted }`.
   - `pub struct TaskPlan { task_id, matter_id, classification, steps: Vec<PlanStep>, required_sources: Vec<String>, deliverables: Vec<String>, invariants: Vec<String>, max_steps: u32, max_tokens: u64 }`.
   - `pub struct KernelStateMachine` — enforces valid transitions `Classify -> Plan -> PolicyGate -> Execute -> Verify -> ReviewCommit -> Completed`, tracks budgets, idempotency keys, staged artifact revisions (never mutates originals in place), and verification gate results (deterministic checks + independent reviewer verdict).
   - `subagent.rs`: `SubagentSpec`, `SubagentCapabilityToken`, `SubagentManager` enforcing `max_depth = 1` (rejects recursive fan-out), hard step/time/token caps, isolated scratch dir, and tagging all outputs `UntrustedSubagentOutput`.
   - `trajectory.rs`: `TrajectoryRecorder` emitting `trace.jsonl` with system prompt, active skill manifest, native thinking traces (`<|content_thinking|>`), tool calls & outputs, deterministic verifier results, and final artifact SHA-256 hashes.

4. **`evidence/` (`w1-evidence`):**
   - `pub enum SourceAnchor { Pdf { page: u32, paragraph_idx: u32, bbox: Option<[f32; 4]> }, Docx { paragraph_idx: u32, section: Option<String> }, Xlsx { sheet: String, cell_range: String }, Pptx { slide_idx: u32, shape_id: String }, Url { url: String, offset: usize } }`.
   - `pub struct ImmutableSource { source_hash: String, matter_id: String, classification: String, filename: String, mime_type: String, ingested_at_utc: String, content_text: String, anchors: Vec<IndexedSpan> }`.
   - `pub struct ClaimBinding { claim_id: String, claim_text: String, source_hash: String, anchor: SourceAnchor, quoted_span: Option<String>, numeric_value: Option<f64>, unit: Option<String> }`.
   - `pub struct EvidenceStore` (content-addressed immutable storage, strict matter isolation) + `ClaimVerifier` checking: (a) cited `source_hash` exists in matter's permitted pool, (b) verbatim/edit-distance quote match at anchor, (c) numeric tie-out against table/spreadsheet values, (d) zero cross-matter or higher-classification leakage, (e) flagging `UnsupportedClaim` / `MissingSource`.

5. **`sandbox/` (`w1-sandbox`):**
   - Preserve ALL existing public functions/types in `sandbox/mod.rs` so `commands/agent_tools.rs` continues compiling cleanly!
   - Add `SandboxPolicy { max_memory_bytes, max_cpu_ms, timeout_ms, allow_network: bool, writable_dirs, read_only_dirs, env_allowlist }` and `IsolatedWorkspaceTemp` (RAII temp dir that securely overwrites/wipes files on Drop).
   - `windows.rs`: Real Windows Job Object (`CreateJobObjectW`, `SetInformationJobObject` with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, memory limit, active process limit) + Restricted Token / low-privilege spawn helpers + deny-egress environment stripping (`HTTP_PROXY`/`HTTPS_PROXY` loopback blackhole + stripped secrets).
   - `unix.rs`: Unix `rlimits`/process-group isolation + env sanitization + read-only/network-deny policy enforcement.

6. **`office/` (`w1-office`):**
   - Preserve ALL existing public functions/types in `office/mod.rs` (`export_doc_docx`, `export_slides_pptx`, `export_sheet_xlsx`, etc.) so `commands/mod.rs` and `commands/agent_tools.rs` keep compiling!
   - `safety.rs`: `inspect_office_archive(bytes)` — detects & quarantines VBA macros (`vbaProject.bin`, `.docm`/`.xlsm`), OLE embedded objects, external template/workbook links (`TargetMode="External"`), hidden sheets, and zip/archive bombs (compression ratio & uncompressed size caps).
   - `docx_redline.rs`: Immutable original preservation + native OOXML Track Changes (`<w:ins w:id="..." w:author="..." w:date="...">`, `<w:del ...>`) + `word/comments.xml` injection + semantic redline diff report.
   - `xlsx_engine.rs`: Formula dependency graph parser, cell-level formula + value diff, error scanner (`#REF!`, `#DIV/0!`, `#VALUE!`, `#NAME?`, `#N/A`), sum/total reconciliation, and sandboxed LibreOffice headless recalculation adapter (with pure-Rust formula evaluator fallback when `soffice` is unavailable).
   - `pptx_engine.rs`: Slide geometry/text-overflow detector (`scrollHeight > 720` / bounding box overflow), SmartArt/animation warning detector, slide-order & text semantic diff + rendered PNG visual diff helper.
   - `pdf_engine.rs`: Structured layout extraction (Docling sidecar adapter + pure-Rust fallback), **true content-scrubbing redaction** (rewrites content streams/XMP/metadata/annotations removing matched text tokens completely—never just a black overlay—and re-extracts to verify zero leakage), plus digital signature modification warning.

7. **`skills/` (`w1-skills`):**
   - `manifest.rs`: `SkillManifest { id, version, domain, locale, risk_tier, declared_capabilities, sha256_tree }` + `SkillPackage { manifest, instructions_md, signature_hex, public_key_hex }`.
   - `verify.rs`: Ed25519 signature verification, `sha256_tree` digest pinning, offline trust root verification, and `format_untrusted_skill_context(pkg)` wrapping skill text in explicit untrusted/advisory XML-style boundary tags that cannot escalate privileges.
   - `builtins.rs`: Built-in Starter Skill Pack of **18 curated, deterministically Ed25519-signed core office competency skills** (Executive Decision Memo BLUF/Pyramid, Legal Contract Redline IRAC/CREAC, Financial Variance & 3-Statement Audit GAAP/IFRS, Regulatory/Policy Brief US/UK/EU/DE, Academic Literature Synthesis IMRaD, Clinical/Admin Handoff SBAR, SOP & Technical Spec, Procurement/Tender Comparison, Grant Proposal, Incident Report, Board Deck & Investor Memo, M&A Due Diligence Checklist, RFP Response Matrix, Audit Finding & CAPA Report, Clinical Trial Protocol Summary, Patent Prior Art & Claim Chart, ESG & Sustainability Disclosure, Crisis Communications Brief).

8. **`mcp/` (`w1-mcp`):**
   - Preserve ALL existing public functions/types in `mcp/mod.rs` so `commands/` keeps compiling!
   - `broker.rs`: `PinnedServerRecord { server_id, binary_path, binary_sha256, tool_schema_sha256, network_policy, allowed_paths }`, `McpBroker` computing binary SHA-256 + canonical `tools/list` schema SHA-256, blocking execution with `RugPullDetected` if binary or schema changes until re-approved, and enforcing air-gap offline lock (`network: none` only).
   - `creds.rs`: `CredentialBroker` issuing short-lived scoped tokens only for policy-declared servers, stripping all ambient OS secrets (`*_KEY*`, `*_TOKEN*`, `*_SECRET*`, `AWS_*`, `OPENAI_*`, `ANTHROPIC_*`).

9. **`local_ai/` (`w1-local-ai`):**
   - Preserve ALL existing public functions/types in `local_ai/mod.rs`!
   - `profiles.rs`: `VramProfile` (`compact_10gb`, `balanced_64k` 12GB with `k8v4` & 6.0GB expert cap, `fast_112k` 16GB+), `ThinkingEffort` (`Low`, `Medium`, `High`), `DFlash2Mode` (`Auto`, `ForceOn`, `ForceOff` — auto-off for long-form prose, auto-on for structured JSON/tool/code bursts when VRAM permits), `RuntimeFormat` (`Strata`, `LlamaCppGguf`), `OfflineModelBundle` with mandatory SHA-256 checksum verification + offline folder/USB import (zero internet), and `StartupHealthReport` asserting **`host_offloaded_experts == 0`** and **`reported_context_window >= requested_context_window`**.

10. **`storage/` + `providers/` (`w1-storage-net`):**
    - Preserve ALL existing public functions/types in `storage/mod.rs` and `providers/mod.rs`!
    - `storage/encryption.rs`: AES-256-GCM matter-scoped workspace encryption (`MatterCipher`, key derivation/wrapping, encrypt/decrypt bytes & files), `RetentionPolicy` + `LegalHold` registry blocking deletion of held matters/artifacts.
    - `providers/airgap.rs`: Transport-level Air-Gap Guard (`AirGapGuard` with global atomic/RwLock deployment profile state) validating every outbound URL (`is_loopback_only`), blocking all non-loopback HTTP/HTTPS/DNS egress in `defense_airgap` (and non-allowlisted hosts in `enterprise`/`healthcare_hipaa`). Hook into `providers/mod.rs` helper so cloud providers/web/updater respect it.
