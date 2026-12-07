/**
 * Typed wrappers for the 14 work-harness Tauri commands the UI actually calls.
 *
 * Inside Tauri every function delegates to `@tauri-apps/api/core`'s `invoke`.
 * In a browser/Vite QA session (no `__TAURI_INTERNALS__`) the same functions
 * run against a stateful in-memory harness so the UI can be exercised without
 * the Rust backend.
 *
 * Every export here has at least one caller in `src/`. Wrappers with zero
 * callers (overview, policy evaluation, bound approvals, evidence ingest,
 * skill verification, MCP pinning, Office safety, VRAM profiles, legal-hold
 * writes) were removed together with their browser-mock helpers; re-add them
 * only together with a real UI caller.
 */
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import type {
  AdvanceKernelStageInput,
  AuditChainStatus,
  AuditEvent,
  BundleSummary,
  ClaimBinding,
  ClaimLedgerInput,
  ClaimLedgerReport,
  ClaimVerification,
  DlpScanResult,
  DeploymentProfile,
  DeploymentProfileView,
  EvidenceSourceView,
  HarnessStage,
  KernelStateSummary,
  KernelTaskView,
  LegalHold,
  McpPinView,
  SignedCheckpoint,
  SignedSkillView,
  StageTransition,
} from "./harnessTypes";

type TauriWindow = Window & { __TAURI_INTERNALS__?: unknown };

function isTauri(): boolean {
  return typeof window !== "undefined" && (window as TauriWindow).__TAURI_INTERNALS__ !== undefined;
}

async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return tauriInvoke<T>(command, args);
}

/** Accepts the Rust wire shape or a camelCase shape used by React controls. */
export type AdvanceKernelStageArgs =
  | AdvanceKernelStageInput
  | {
      taskId: string;
      matterId?: string | null;
      targetStage: HarnessStage;
      idempotencyKey: string;
    };

// ---------------------------------------------------------------------------
// Browser/QA harness state
// ---------------------------------------------------------------------------

const GENESIS_HASH = "0".repeat(64);
const BUILTIN_SKILL_ROOT_ID = "kotoba-builtin-skills-v1";
const MOCK_AUDIT_PUBLIC_KEY = digest("kotoba-mock-audit-ed25519-public-key");

function digest(seed: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x1000193;
  for (let i = 0; i < seed.length; i += 1) {
    const code = seed.charCodeAt(i);
    h1 = Math.imul(h1 ^ code, 0x01000193) >>> 0;
    h2 = Math.imul(h2 + code + i, 0x85ebca6b) >>> 0;
  }
  let out = "";
  for (let i = 0; i < 8; i += 1) {
    h1 = Math.imul(h1 ^ (h2 >>> ((i * 3) % 17)), 0x01000193) >>> 0;
    h2 = Math.imul(h2 + h1 + i, 0xc2b2ae35) >>> 0;
    out += h1.toString(16).padStart(8, "0");
  }
  return out;
}

function now(): string {
  return new Date().toISOString();
}

function cloneAuditEvent(event: AuditEvent): AuditEvent {
  return {
    ...event,
    input_hashes: [...event.input_hashes],
    output_hashes: [...event.output_hashes],
  };
}

function cloneEvidence(source: EvidenceSourceView): EvidenceSourceView {
  return { ...source };
}

function cloneSkill(skill: SignedSkillView): SignedSkillView {
  return { ...skill };
}

function cloneMcpPin(pin: McpPinView): McpPinView {
  return {
    ...pin,
    network_policy: pin.network_policy ? { allowed_hosts: [...pin.network_policy.allowed_hosts] } : null,
    allowed_paths: [...pin.allowed_paths],
  };
}

function cloneHold(hold: LegalHold): LegalHold {
  return { ...hold };
}

function cloneKernelSummary(summary: KernelStateSummary): KernelStateSummary {
  return { ...summary, staged_revision_sha256: [...summary.staged_revision_sha256] };
}

function profileView(profile: DeploymentProfile): DeploymentProfileView {
  return {
    profile,
    policy_engine: profile,
    airgap_guard: profile,
    mcp_broker: profile,
    hard_zero_egress: profile === "defense_airgap",
    dlp_required: profile === "healthcare_hipaa" || profile === "defense_airgap",
  };
}

let mockProfile: DeploymentProfile = "standard";

// --- Audit chain -----------------------------------------------------------

type AuditSeed = Omit<AuditEvent, "seq" | "prev_hash" | "event_hash">;

const MOCK_AUDIT_SEEDS: AuditSeed[] = [
  {
    timestamp_utc: "2026-01-15T08:30:00.000Z",
    actor_id: "system",
    role: "harness",
    matter_id: null,
    classification: "internal",
    action: "bootstrap_harness",
    policy_decision: "allow",
    tool_name: null,
    model_id: null,
    model_digest: null,
    input_hashes: [],
    output_hashes: [],
    approval_id: null,
    outcome: "ready",
  },
  {
    timestamp_utc: "2026-01-15T08:31:12.000Z",
    actor_id: "system",
    role: "harness",
    matter_id: null,
    classification: "internal",
    action: "set_deployment_profile",
    policy_decision: "allow",
    tool_name: null,
    model_id: null,
    model_digest: null,
    input_hashes: [],
    output_hashes: [],
    approval_id: null,
    outcome: "profile=standard",
  },
  {
    timestamp_utc: "2026-01-15T08:42:04.000Z",
    actor_id: "system",
    role: "harness",
    matter_id: digest("matter-alpha"),
    classification: "internal",
    action: "create_bound_approval_request",
    policy_decision: "allow",
    tool_name: null,
    model_id: null,
    model_digest: null,
    input_hashes: [digest("matter-alpha")],
    output_hashes: [],
    approval_id: "b7e1a9f2-4c80-11f0",
    outcome: "pending",
  },
  {
    timestamp_utc: "2026-01-15T08:44:51.000Z",
    actor_id: "system",
    role: "harness",
    matter_id: digest("matter-alpha"),
    classification: "internal",
    action: "resolve_bound_approval",
    policy_decision: "allow",
    tool_name: null,
    model_id: null,
    model_digest: null,
    input_hashes: [digest("matter-alpha")],
    output_hashes: [],
    approval_id: "b7e1a9f2-4c80-11f0",
    outcome: "approved",
  },
  {
    timestamp_utc: "2026-01-15T09:02:17.000Z",
    actor_id: "system",
    role: "harness",
    matter_id: digest("matter-alpha"),
    classification: "internal",
    action: "ingest_evidence_source",
    policy_decision: "allow",
    tool_name: null,
    model_id: null,
    model_digest: null,
    input_hashes: [digest("matter-alpha")],
    output_hashes: [],
    approval_id: null,
    outcome: "ingested",
  },
];

function chainAuditEvents(seeds: AuditSeed[]): AuditEvent[] {
  let previous = GENESIS_HASH;
  return seeds.map((seed, index) => {
    const event: AuditEvent = {
      ...seed,
      seq: index + 1,
      prev_hash: previous,
      event_hash: "",
      input_hashes: [...seed.input_hashes],
      output_hashes: [...seed.output_hashes],
    };
    event.event_hash = digest(`audit:${JSON.stringify(event)}`);
    previous = event.event_hash;
    return event;
  });
}

let mockAuditEvents: AuditEvent[] = chainAuditEvents(MOCK_AUDIT_SEEDS);

function makeCheckpoint(): SignedCheckpoint {
  const tip = mockAuditEvents[mockAuditEvents.length - 1];
  const checkpoint: SignedCheckpoint = {
    up_to_seq: tip?.seq ?? 0,
    tip_hash: tip?.event_hash ?? GENESIS_HASH,
    timestamp_utc: now(),
    public_key_hex: MOCK_AUDIT_PUBLIC_KEY,
    signature_hex: "",
  };
  checkpoint.signature_hex = digest(`signature:${JSON.stringify(checkpoint)}`);
  return checkpoint;
}

let mockCheckpoints: SignedCheckpoint[] = [makeCheckpoint()];

function appendAudit(
  action: string,
  outcome: string,
  matterId: string | null = null,
  approvalId: string | null = null,
): void {
  const previous = mockAuditEvents[mockAuditEvents.length - 1];
  const event: AuditEvent = {
    seq: (previous?.seq ?? 0) + 1,
    timestamp_utc: now(),
    prev_hash: previous?.event_hash ?? GENESIS_HASH,
    event_hash: "",
    actor_id: "system",
    role: "harness",
    matter_id: matterId,
    classification: "internal",
    action,
    policy_decision: "allow",
    tool_name: null,
    model_id: null,
    model_digest: null,
    input_hashes: matterId ? [digest(matterId)] : [],
    output_hashes: [],
    approval_id: approvalId,
    outcome,
  };
  event.event_hash = digest(`audit:${JSON.stringify(event)}`);
  mockAuditEvents.push(event);
}

// --- DLP -------------------------------------------------------------------

interface DlpPattern {
  label: string;
  severity: string;
  pattern: RegExp;
}

const MOCK_DLP_PATTERNS: DlpPattern[] = [
  { label: "SSN", severity: "critical", pattern: /\b\d{3}-\d{2}-\d{4}\b/g },
  { label: "PHI diagnosis", severity: "high", pattern: /\b(diagnosis|patient|ICD-10|PHI)\b/gi },
  { label: "CUI", severity: "high", pattern: /\b(CUI|controlled unclassified)\b/gi },
  { label: "Credit card", severity: "high", pattern: /\b(?:\d[ -]?){13,16}\b/g },
  { label: "Email address", severity: "low", pattern: /\b[\w.+-]+@[\w-]+\.[\w.-]+\b/g },
];

const DLP_SEVERITY_RANK: Record<string, number> = {
  none: 0,
  low: 1,
  medium: 2,
  high: 3,
  critical: 4,
};

function fallbackScanDlp(text: string): DlpScanResult {
  const kinds: string[] = [];
  let findingCount = 0;
  let severity = "none";
  let redacted = text;

  for (const item of MOCK_DLP_PATTERNS) {
    const matches = text.match(item.pattern) ?? [];
    if (matches.length === 0) continue;
    findingCount += matches.length;
    kinds.push(item.label);
    if ((DLP_SEVERITY_RANK[item.severity] ?? 0) > (DLP_SEVERITY_RANK[severity] ?? 0)) {
      severity = item.severity;
    }
    redacted = redacted.replace(item.pattern, `[REDACTED:${item.label.toUpperCase().replaceAll(" ", "_")}]`);
  }

  return {
    clean: findingCount === 0,
    finding_count: findingCount,
    kinds,
    severity,
    safe_summary: findingCount === 0
      ? "No PII, PHI or CUI patterns detected."
      : `${findingCount} sensitive pattern${findingCount === 1 ? "" : "s"} detected (${kinds.join(", ")}); redacted before egress.`,
    redacted,
  };
}

// --- Evidence / claims -----------------------------------------------------

const SLEEP_SOURCE_HASH = digest("evidence:matter-alpha:sleep-study.pdf");
const BUDGET_SOURCE_HASH = digest("evidence:matter-alpha:fy2026-budget.xlsx");

const mockEvidenceSources: EvidenceSourceView[] = [
  {
    source_hash: SLEEP_SOURCE_HASH,
    matter_id: "matter-alpha",
    classification: "confidential",
    filename: "sleep-study.pdf",
    mime_type: "application/pdf",
    ingested_at_utc: "2026-01-15T09:02:17.000Z",
    anchor_count: 18,
    content_chars: 8421,
  },
  {
    source_hash: BUDGET_SOURCE_HASH,
    matter_id: "matter-alpha",
    classification: "confidential",
    filename: "fy2026-budget.xlsx",
    mime_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ingested_at_utc: "2026-01-15T09:04:02.000Z",
    anchor_count: 24,
    content_chars: 5120,
  },
  {
    source_hash: digest("evidence:matter-beta:contract.docx"),
    matter_id: "matter-beta",
    classification: "confidential",
    filename: "master-services-agreement.docx",
    mime_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ingested_at_utc: "2026-01-14T16:21:38.000Z",
    anchor_count: 31,
    content_chars: 18942,
  },
];

const MOCK_CLAIM_BINDINGS: ClaimBinding[] = [
  {
    claim_id: "claim-001",
    claim_text: "Sleep duration strongly predicts next-day recall.",
    source_hash: SLEEP_SOURCE_HASH,
    anchor: { pdf: { page: 4, paragraph_idx: 2, bbox: [72.5, 410.25, 540.0, 438.75] } },
    quoted_span: "Sleep duration strongly predicts next-day recall.",
    numeric_value: 0.42,
    unit: "correlation",
  },
  {
    claim_id: "claim-002",
    claim_text: "The program reduced readmissions by 31% (NEEDS SOURCE).",
    source_hash: digest("missing-source-readmissions"),
    anchor: { docx: { paragraph_idx: 7, section: "Findings" } },
    quoted_span: null,
    numeric_value: 31,
    unit: "%",
  },
  {
    claim_id: "claim-003",
    claim_text: "FY2026 cloud services budget is $1,840,000.",
    source_hash: BUDGET_SOURCE_HASH,
    anchor: { xlsx: { sheet: "Sheet1", cell_range: "D14" } },
    quoted_span: "$1,840,000",
    numeric_value: 1840000,
    unit: "USD",
  },
];

function fallbackVerifyClaims(input: ClaimLedgerInput): ClaimLedgerReport {
  const claims = input.claims && input.claims.length > 0 ? input.claims : MOCK_CLAIM_BINDINGS;
  const verdicts: ClaimVerification[] = claims.map((claim) => {
    const source = mockEvidenceSources.find((item) => item.source_hash === claim.source_hash);
    const verified = Boolean(source) && !claim.claim_text.includes("NEEDS SOURCE");
    return {
      claim_id: claim.claim_id,
      status: verified ? "verified" : "unsupported_claim",
      detail: verified
        ? `Anchored quote and numeric tie-out verified against ${source?.filename ?? "immutable source"}.`
        : "No matching immutable source/anchor was found for this claim.",
      source_hash: claim.source_hash,
      anchor: claim.anchor,
    };
  });
  const verified = verdicts.filter((verdict) => verdict.status === "verified").length;
  const blocking = verdicts.length - verified;

  return {
    matter_id: input.matter_id,
    total: verdicts.length,
    verified,
    blocking,
    verdicts,
    leak_report: input.output_text
      ? { clean: true, finding_count: 0, findings: [] }
      : undefined,
  };
}

// --- Signed skills / MCP pins ---------------------------------------------

const MOCK_BUILTIN_SKILLS: SignedSkillView[] = (
  [
    ["executive.decision.memo", "medium"],
    ["legal.contract.redline", "high"],
    ["finance.variance.3statement", "high"],
    ["regulatory.policy.brief", "high"],
    ["academic.literature.synthesis", "medium"],
    ["clinical.admin.handoff", "high"],
    ["sop.technical.spec", "medium"],
    ["procurement.tender.comparison", "medium"],
    ["grant.proposal", "medium"],
    ["incident.report", "medium"],
    ["board.deck.investor.memo", "medium"],
    ["ma.due.diligence.checklist", "high"],
    ["rfp.response.matrix", "medium"],
    ["audit.finding.capa", "high"],
    ["clinical.trial.protocol.summary", "high"],
    ["patent.prior.art.claim.chart", "high"],
    ["esg.sustainability.disclosure", "high"],
    ["crisis.communications.brief", "high"],
  ] as ReadonlyArray<readonly [string, string]>
).map(([skillId, riskTier]) => ({
  skill_id: skillId,
  version: "1.0.0",
  risk_tier: riskTier,
  sha256_tree: digest(`skill-tree:${skillId}`),
  signer_key_hex: MOCK_AUDIT_PUBLIC_KEY,
  verified: true,
  reason: `trusted root ${BUILTIN_SKILL_ROOT_ID}`,
}));

const MOCK_MCP_PINS: McpPinView[] = [
  {
    server_id: "filesystem",
    binary_path: "C:\\Tools\\mcp\\filesystem.exe",
    binary_sha256: digest("mcp-binary-filesystem"),
    tool_schema_sha256: digest("mcp-schema-filesystem"),
    network_policy: null,
    allowed_paths: ["C:\\Cases", "C:\\Workspaces"],
    approved_at_utc: "2026-01-10T10:12:00.000Z",
    blocked: false,
    block_reason: null,
  },
  {
    server_id: "office-tools",
    binary_path: "C:\\Tools\\mcp\\office-tools.exe",
    binary_sha256: digest("mcp-binary-office"),
    tool_schema_sha256: digest("mcp-schema-office"),
    network_policy: { allowed_hosts: [] },
    allowed_paths: ["C:\\Cases", "C:\\Temp\\kotoba-office"],
    approved_at_utc: "2026-01-11T14:40:00.000Z",
    blocked: false,
    block_reason: null,
  },
  {
    server_id: "research",
    binary_path: "C:\\Tools\\mcp\\research.exe",
    binary_sha256: digest("mcp-binary-research"),
    tool_schema_sha256: digest("mcp-schema-research"),
    network_policy: { allowed_hosts: ["api.crossref.org", "pubmed.ncbi.nlm.nih.gov"] },
    allowed_paths: ["C:\\Cases\\research"],
    approved_at_utc: "2026-01-12T08:05:00.000Z",
    blocked: false,
    block_reason: null,
  },
];

const mockMcpPins = new Map<string, McpPinView>(MOCK_MCP_PINS.map((pin) => [pin.server_id, pin]));

// --- Kernel tasks ----------------------------------------------------------

const KERNEL_STAGE_ORDER: HarnessStage[] = [
  "classify",
  "plan",
  "policy_gate",
  "execute",
  "verify",
  "review_commit",
  "completed",
];

interface MockKernelState {
  summary: KernelStateSummary;
  history: StageTransition[];
  idempotencyKeys: Set<string>;
}

const mockKernelTasks = new Map<string, MockKernelState>();

function seedKernelTask(): void {
  const taskId = "harness-demo-task";
  const history: StageTransition[] = [
    { from: "classify", to: "classify", at_utc: "2026-01-15T08:20:00.000Z", idempotency_key: "seed-init", reason: "Task classified" },
    { from: "classify", to: "plan", at_utc: "2026-01-15T08:23:00.000Z", idempotency_key: "seed-plan", reason: "Plan accepted" },
    { from: "plan", to: "policy_gate", at_utc: "2026-01-15T08:28:00.000Z", idempotency_key: "seed-policy", reason: "Policy gate passed" },
    { from: "policy_gate", to: "execute", at_utc: "2026-01-15T08:34:00.000Z", idempotency_key: "seed-execute", reason: "Deterministic tools executed" },
    { from: "execute", to: "verify", at_utc: "2026-01-15T08:52:00.000Z", idempotency_key: "seed-verify", reason: "Checks + reviewer passed" },
  ];
  mockKernelTasks.set(taskId, {
    summary: {
      task_id: taskId,
      matter_id: "matter-alpha",
      stage: "verify",
      plan_sha256: digest("seed-plan-sha"),
      executed_steps: 4,
      consumed_tokens: 18420,
      staged_revision_sha256: [digest("seed-staged-revision")],
      verification_report_sha256: digest("seed-verification-report"),
      human_signoff: false,
      idempotency_keys: history.length,
    },
    history,
    idempotencyKeys: new Set(history.map((transition) => transition.idempotency_key)),
  });
}

seedKernelTask();

function mockKernelStateFor(taskId: string): MockKernelState {
  const existing = mockKernelTasks.get(taskId);
  if (existing) return existing;
  const created: MockKernelState = {
    summary: {
      task_id: taskId,
      matter_id: "",
      stage: "classify",
      plan_sha256: null,
      executed_steps: 0,
      consumed_tokens: 0,
      staged_revision_sha256: [],
      verification_report_sha256: null,
      human_signoff: false,
      idempotency_keys: 0,
    },
    history: [],
    idempotencyKeys: new Set<string>(),
  };
  mockKernelTasks.set(taskId, created);
  return created;
}

function normalizeKernelInput(input: AdvanceKernelStageArgs): AdvanceKernelStageInput {
  if ("task_id" in input) return input;
  return {
    task_id: input.taskId,
    matter_id: input.matterId,
    target_stage: input.targetStage,
    idempotency_key: input.idempotencyKey,
  };
}

// --- Legal holds -----------------------------------------------------------

const mockLegalHolds: LegalHold[] = [
  {
    id: "hold-2026-014",
    matter_id: "matter-alpha",
    artifact_id: null,
    reason: "Litigation preservation — do not delete matter",
    created_at: "2026-01-12T09:00:00.000Z",
    released_at: null,
  },
  {
    id: "hold-2026-021",
    matter_id: "matter-beta",
    artifact_id: "art-contract-7",
    reason: "FOIA request — preserve executed MSA",
    created_at: "2026-01-13T11:30:00.000Z",
    released_at: null,
  },
  {
    id: "hold-2025-188",
    matter_id: "matter-gamma",
    artifact_id: null,
    reason: "Completed records review",
    created_at: "2025-12-02T15:45:00.000Z",
    released_at: "2025-12-19T10:15:00.000Z",
  },
];

// ---------------------------------------------------------------------------
// Public API — one wrapper per Rust `#[tauri::command]`
// ---------------------------------------------------------------------------

export async function getDeploymentProfile(): Promise<DeploymentProfileView> {
  if (!isTauri()) return profileView(mockProfile);
  return invoke<DeploymentProfileView>("get_deployment_profile");
}

export async function setDeploymentProfile(profile: DeploymentProfile): Promise<DeploymentProfileView> {
  if (!isTauri()) {
    const normalized = profile
      .trim()
      .toLowerCase()
      .replaceAll("-", "_") as DeploymentProfile;
    const aliases: Record<string, DeploymentProfile> = {
      airgap: "defense_airgap",
      air_gap: "defense_airgap",
      air_gapped: "defense_airgap",
    };
    const resolved = aliases[normalized] ?? normalized;
    if (!["standard", "enterprise", "healthcare_hipaa", "defense_airgap"].includes(resolved)) {
      throw new Error(`unknown deployment profile '${profile}'`);
    }
    mockProfile = resolved;
    appendAudit("set_deployment_profile", `profile=${mockProfile}`);
    return profileView(mockProfile);
  }
  return invoke<DeploymentProfileView>("set_deployment_profile", { profile });
}

export async function scanDlpText(text: string): Promise<DlpScanResult> {
  if (!isTauri()) return fallbackScanDlp(text);
  return invoke<DlpScanResult>("scan_dlp_text", { text });
}

export async function getAuditChainStatus(): Promise<AuditChainStatus> {
  if (!isTauri()) {
    return {
      valid: true,
      events: mockAuditEvents.length,
      checkpoints: mockCheckpoints.length,
      tip_hash: mockAuditEvents[mockAuditEvents.length - 1]?.event_hash ?? GENESIS_HASH,
      public_key_hex: MOCK_AUDIT_PUBLIC_KEY,
      first_invalid_seq: null,
      errors: [],
    };
  }
  return invoke<AuditChainStatus>("get_audit_chain_status");
}

export async function listAuditEvents(limit?: number | null): Promise<AuditEvent[]> {
  if (!isTauri()) {
    const events = mockAuditEvents.map(cloneAuditEvent);
    return limit == null ? events : events.slice(0, Math.max(0, limit));
  }
  return invoke<AuditEvent[]>("list_audit_events", { limit: limit ?? null });
}

export async function createAuditCheckpoint(): Promise<SignedCheckpoint> {
  if (!isTauri()) {
    appendAudit("create_audit_checkpoint", "appended");
    const checkpoint = makeCheckpoint();
    mockCheckpoints.push(checkpoint);
    return { ...checkpoint };
  }
  return invoke<SignedCheckpoint>("create_audit_checkpoint");
}

export async function exportAuditSiemBundle(outputPath?: string | null): Promise<BundleSummary> {
  if (!isTauri()) {
    appendAudit("export_audit_siem_bundle", "exported");
    const path = outputPath?.trim() || `C:\\Audit\\kotoba-${Date.now().toString(36)}.jsonl`;
    return {
      path,
      event_count: mockAuditEvents.length,
      checkpoint_count: mockCheckpoints.length,
      bundle_digest: digest(
        `bundle:${mockAuditEvents.map((event) => event.event_hash).join("")}:${mockCheckpoints
          .map((checkpoint) => checkpoint.signature_hex)
          .join("")}`,
      ),
    };
  }
  return invoke<BundleSummary>("export_audit_siem_bundle", { outputPath: outputPath ?? null });
}

export async function listEvidenceSources(matterId?: string | null): Promise<EvidenceSourceView[]> {
  if (!isTauri()) {
    return mockEvidenceSources
      .filter((source) => !matterId?.trim() || source.matter_id === matterId)
      .map(cloneEvidence);
  }
  return invoke<EvidenceSourceView[]>("list_evidence_sources", { matterId: matterId ?? null });
}

export async function verifyClaimsLedger(input: ClaimLedgerInput): Promise<ClaimLedgerReport> {
  if (!isTauri()) return fallbackVerifyClaims(input);
  return invoke<ClaimLedgerReport>("verify_claims_ledger", { input });
}

export async function listSignedSkills(): Promise<SignedSkillView[]> {
  if (!isTauri()) return MOCK_BUILTIN_SKILLS.map(cloneSkill);
  return invoke<SignedSkillView[]>("list_signed_skills");
}

export async function listPinnedMcpServers(): Promise<McpPinView[]> {
  if (!isTauri()) {
    return [...mockMcpPins.values()]
      .sort((a, b) => a.server_id.localeCompare(b.server_id))
      .map(cloneMcpPin);
  }
  return invoke<McpPinView[]>("list_pinned_mcp_servers");
}

export async function getKernelTaskState(taskId = "harness-demo-task"): Promise<KernelTaskView> {
  if (!isTauri()) {
    const state = mockKernelStateFor(taskId);
    return {
      summary: cloneKernelSummary(state.summary),
      history: state.history.map((transition) => ({ ...transition })),
    };
  }
  return invoke<KernelTaskView>("get_kernel_task_state", { taskId });
}

export async function advanceKernelStage(input: AdvanceKernelStageArgs): Promise<KernelStateSummary> {
  const normalized = normalizeKernelInput(input);
  if (!isTauri()) {
    const state = mockKernelStateFor(normalized.task_id);
    if (state.idempotencyKeys.has(normalized.idempotency_key)) {
      return cloneKernelSummary(state.summary);
    }
    const current = state.summary.stage;
    const fromIndex = KERNEL_STAGE_ORDER.indexOf(current);
    const toIndex = KERNEL_STAGE_ORDER.indexOf(normalized.target_stage);
    const allowed =
      normalized.target_stage === "aborted" ||
      (fromIndex >= 0 && toIndex === fromIndex + 1) ||
      current === normalized.target_stage;
    if (!allowed) {
      throw new Error(`illegal harness stage transition: ${current} -> ${normalized.target_stage}`);
    }
    const previousStage = current;
    state.idempotencyKeys.add(normalized.idempotency_key);
    state.history.push({
      from: previousStage,
      to: normalized.target_stage,
      at_utc: now(),
      idempotency_key: normalized.idempotency_key,
      reason: null,
    });
    state.summary = {
      ...state.summary,
      matter_id: normalized.matter_id ?? state.summary.matter_id,
      stage: normalized.target_stage,
      executed_steps:
        state.summary.executed_steps + (normalized.target_stage === "execute" ? 1 : 0),
      consumed_tokens: state.summary.consumed_tokens + 640,
      staged_revision_sha256:
        normalized.target_stage === "execute" || normalized.target_stage === "verify"
          ? [...state.summary.staged_revision_sha256, digest(`revision:${normalized.idempotency_key}`)]
          : [...state.summary.staged_revision_sha256],
      human_signoff: normalized.target_stage === "completed" ? true : state.summary.human_signoff,
      idempotency_keys: state.idempotencyKeys.size,
    };
    appendAudit(
      "advance_kernel_stage",
      previousStage === normalized.target_stage ? "replay" : "advanced",
      normalized.matter_id ?? null,
      digest(normalized.idempotency_key),
    );
    return cloneKernelSummary(state.summary);
  }
  return invoke<KernelStateSummary>("advance_kernel_stage", { input: normalized });
}

export async function listLegalHolds(): Promise<LegalHold[]> {
  if (!isTauri()) return mockLegalHolds.map(cloneHold);
  return invoke<LegalHold[]>("list_legal_holds");
}

