/**
 * TypeScript wire types for the Rust work-harness Tauri command surface in
 * `src-tauri/src/commands/harness.rs`.
 *
 * Field names and casing mirror `serde`'s JSON output: struct fields are
 * `snake_case`, Rust enums are `snake_case`, and externally tagged enums
 * (such as `SourceAnchor`) are represented as single-key objects.
 */

export type DeploymentProfile =
  | "standard"
  | "enterprise"
  | "healthcare_hipaa"
  | "defense_airgap";

export type DataClassification =
  | "public"
  | "internal"
  | "confidential"
  | "phi"
  | "cui";

export type HookPoint =
  | "pre_read"
  | "post_read"
  | "pre_write"
  | "post_write"
  | "pre_exec"
  | "pre_network"
  | "pre_model_call"
  | "pre_export"
  | "pre_plugin_install"
  | "pre_delete";

export type NetworkProfile =
  | "standard"
  | "allowlisted"
  | "baa_allowlisted"
  | "loopback_only"
  | "airgapped";

export type ApprovalScope = "once" | "matter_session";

/** `#[serde(tag = "decision", rename_all = "snake_case")] PolicyDecision`. */
export type PolicyDecision =
  | { decision: "allow" }
  | { decision: "deny"; reason: string }
  | {
      decision: "require_approval";
      reason: string;
      required_scope: ApprovalScope;
    };

export type ClaimStatus =
  | "verified"
  | "unsupported_claim"
  | "missing_source"
  | "quote_mismatch"
  | "numeric_mismatch"
  | "classification_leak";

export type HarnessStage =
  | "classify"
  | "plan"
  | "policy_gate"
  | "execute"
  | "verify"
  | "review_commit"
  | "completed"
  | "aborted";

export type RiskTier = "low" | "medium" | "high";

export type SafetyFindingKind =
  | "macro"
  | "ole_object"
  | "external_link"
  | "hidden_sheet"
  | "archive_bomb"
  | "encrypted_container"
  | "malformed_archive";

/** Externally tagged `SourceAnchor` from `evidence::mod`. */
export type SourceAnchor =
  | {
      pdf: {
        page: number;
        paragraph_idx: number;
        bbox: [number, number, number, number] | null;
      };
    }
  | {
      docx: {
        paragraph_idx: number;
        section: string | null;
      };
    }
  | {
      xlsx: {
        sheet: string;
        cell_range: string;
      };
    }
  | {
      pptx: {
        slide_idx: number;
        shape_id: string;
      };
    }
  | {
      url: {
        url: string;
        offset: number;
      };
    };

export interface ClaimBinding {
  claim_id: string;
  claim_text: string;
  source_hash: string;
  anchor: SourceAnchor;
  quoted_span: string | null;
  numeric_value: number | null;
  unit: string | null;
}

export interface ClaimVerification {
  claim_id: string;
  status: ClaimStatus;
  detail: string;
  source_hash: string;
  anchor: SourceAnchor;
}

export interface LeakFindingView {
  source_hash: string;
  matter_id: string;
  classification: string;
  reason: string;
}

export interface LeakReportView {
  clean: boolean;
  finding_count: number;
  findings: LeakFindingView[];
}

export interface NetworkPolicy {
  allowed_hosts: string[];
}

export interface SafetyFinding {
  kind: SafetyFindingKind;
  part: string;
  detail: string;
}

export interface KernelStateSummary {
  task_id: string;
  matter_id: string;
  stage: HarnessStage;
  plan_sha256: string | null;
  executed_steps: number;
  consumed_tokens: number;
  staged_revision_sha256: string[];
  verification_report_sha256: string | null;
  human_signoff: boolean;
  idempotency_keys: number;
}

export interface StageTransition {
  from: HarnessStage;
  to: HarnessStage;
  at_utc: string;
  idempotency_key: string;
  reason: string | null;
}

export interface SkillManifest {
  id: string;
  version: string;
  domain: string;
  locale: string;
  risk_tier: RiskTier;
  declared_capabilities: string[];
  sha256_tree: string;
}

export interface SkillPackage {
  manifest: SkillManifest;
  instructions_md: string;
  signature_hex: string;
  public_key_hex: string;
}

export interface HarnessOverview {
  deployment_profile: DeploymentProfile;
  policy_integrity_failure: string | null;
  approvals_granted: number;
  approvals_pending: number;
  audit_events: number;
  audit_checkpoints: number;
  audit_valid: boolean;
  evidence_sources: number;
  signed_builtin_skills: number;
  pinned_mcp_servers: number;
  kernel_tasks: number;
  active_legal_holds: number;
  dlp_ready: boolean;
}

export interface DeploymentProfileView {
  profile: DeploymentProfile;
  policy_engine: string;
  airgap_guard: string;
  mcp_broker: string;
  hard_zero_egress: boolean;
  dlp_required: boolean;
}

export interface PolicyActionInput {
  actor_id: string;
  actor_role: string;
  matter_id: string;
  classification: DataClassification;
  action: string;
  target_path?: string | null;
  target_hash?: string | null;
  destination?: string | null;
  network_profile?: NetworkProfile | null;
  hook_point: HookPoint;
  content?: string | null;
  diff_sha256?: string | null;
}

export interface PolicyEvaluation {
  request_id: string;
  profile: DeploymentProfile;
  decision: PolicyDecision;
}

export interface CreateBoundApprovalInput {
  actor_id: string;
  actor_role: string;
  matter_id: string;
  classification: DataClassification;
  action: string;
  target_path?: string | null;
  diff_sha256?: string | null;
  destination?: string | null;
  network_profile?: NetworkProfile | null;
  hook_point: HookPoint;
  scope?: ApprovalScope | null;
  ttl_seconds?: number | null;
  reason?: string | null;
}

export interface BoundApprovalView {
  request_id: string;
  action: string;
  target_path: string;
  diff_sha256: string;
  scope: ApprovalScope;
  expires_at_utc: string;
  requester_id: string;
  matter_id: string;
  reason: string;
}

export interface ApprovalListItem {
  request_id: string;
  status: string;
  action: string;
  target_path: string;
  diff_sha256: string;
  scope: ApprovalScope;
  expires_at_utc: string;
  approver_id: string | null;
  reason: string;
}

export interface ResolveBoundApprovalInput {
  request_id: string;
  approver_id: string;
  action: string;
  target_path: string;
  diff_sha256: string;
  approve: boolean;
}

export interface ApprovalResolution {
  request_id: string;
  status: string;
  approver_id: string;
  reason: string;
}

export interface DlpScanResult {
  clean: boolean;
  finding_count: number;
  kinds: string[];
  severity: string;
  safe_summary: string;
  redacted: string;
}

export interface AuditEvent {
  seq: number;
  timestamp_utc: string;
  prev_hash: string;
  event_hash: string;
  actor_id: string;
  role: string;
  matter_id: string | null;
  classification: string;
  action: string;
  policy_decision: string;
  tool_name: string | null;
  model_id: string | null;
  model_digest: string | null;
  input_hashes: string[];
  output_hashes: string[];
  approval_id: string | null;
  outcome: string;
}

export interface AuditChainStatus {
  valid: boolean;
  events: number;
  checkpoints: number;
  tip_hash: string;
  public_key_hex: string;
  first_invalid_seq: number | null;
  errors: string[];
}

export interface SignedCheckpoint {
  up_to_seq: number;
  tip_hash: string;
  timestamp_utc: string;
  public_key_hex: string;
  signature_hex: string;
}

export interface BundleSummary {
  path: string;
  event_count: number;
  checkpoint_count: number;
  bundle_digest: string;
}

export interface EvidenceIngestInput {
  matter_id: string;
  classification: string;
  filename: string;
  mime_type?: string | null;
  text?: string | null;
  bytes_base64?: string | null;
  url?: string | null;
  is_html?: boolean;
}

export interface EvidenceSourceView {
  source_hash: string;
  matter_id: string;
  classification: string;
  filename: string;
  mime_type: string;
  ingested_at_utc: string;
  anchor_count: number;
  content_chars: number;
}

export interface ClaimLedgerInput {
  matter_id: string;
  classification: string;
  claims?: ClaimBinding[] | null;
  output_text?: string | null;
}

export interface ClaimLedgerReport {
  matter_id: string;
  total: number;
  verified: number;
  blocking: number;
  verdicts: ClaimVerification[];
  leak_report?: LeakReportView;
}

export interface SignedSkillView {
  skill_id: string;
  version: string;
  risk_tier: string;
  sha256_tree: string;
  signer_key_hex: string;
  verified: boolean;
  reason: string;
}

export interface SkillVerificationResult {
  verified: boolean;
  skill_id: string;
  version: string;
  root_id: string | null;
  signer_key_hex: string;
  sha256_tree: string;
  admitted_capabilities: string[];
  reason: string;
}

export interface McpPinView {
  server_id: string;
  binary_path: string;
  binary_sha256: string;
  tool_schema_sha256: string;
  network_policy: NetworkPolicy | null;
  allowed_paths: string[];
  approved_at_utc: string;
  blocked: boolean;
  block_reason: string | null;
}

export interface PinMcpServerInput {
  server_id: string;
  binary_path: string;
  binary_sha256?: string | null;
  tool_schema_sha256: string;
  network_policy?: NetworkPolicy | null;
  allowed_paths?: string[] | null;
  approved_at_utc?: string | null;
}

export interface VerifyMcpPinInput {
  server_id: string;
  tools_list_json: string;
}

export interface McpPinVerification {
  server_id: string;
  profile: DeploymentProfile;
  verified: boolean;
  blocked: boolean;
  reason: string;
}

export interface OfficeSafetyInput {
  bytes_base64?: string | null;
  path?: string | null;
  filename?: string | null;
}

export interface ArchiveInspection {
  sha256: string;
  size_bytes: number;
  entries: number;
  uncompressed_bytes: number;
  compressed_bytes: number;
  max_compression_ratio: number;
  findings: SafetyFinding[];
  quarantine: boolean;
  reason: string;
}

export interface KernelTaskView {
  summary: KernelStateSummary;
  history: StageTransition[];
}

export interface AdvanceKernelStageInput {
  task_id: string;
  matter_id?: string | null;
  target_stage: HarnessStage;
  idempotency_key: string;
}

export interface VramProfileView {
  id: string;
  legacy_tuning_id: string;
  min_vram_mib: number;
  min_vram_gb: number;
  max_context: number;
  kv_format: string;
  kv_offload: string;
  vram_experts_gb: string;
  parallel: number;
}

export interface LegalHold {
  id: string;
  matter_id: string;
  artifact_id: string | null;
  reason: string;
  created_at: string;
  released_at: string | null;
}

export interface LegalHoldInput {
  hold_id?: string | null;
  matter_id: string;
  artifact_id?: string | null;
  reason?: string | null;
}

export interface LegalHoldResult {
  released: boolean;
  hold: LegalHold | null;
}
