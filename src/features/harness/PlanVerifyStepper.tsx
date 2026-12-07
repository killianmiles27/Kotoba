import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  ArrowRight,
  Bot,
  Check,
  CircleDot,
  Clock,
  Coins,
  FileText,
  Fingerprint,
  GitCommitHorizontal,
  Link2,
  ListChecks,
  LockKeyhole,
  Monitor,
  RefreshCw,
  ScanSearch,
  ShieldAlert,
  ShieldCheck,
  type LucideIcon,
} from "lucide-react";
import { advanceKernelStage, getKernelTaskState } from "../../lib/harnessIpc";
import { HashChip, SectionHeader, truncateHash } from "./harnessUi";

type StageId =
  | "classify"
  | "plan"
  | "policy_gate"
  | "execute"
  | "verify"
  | "review_commit"
  | "completed"
  | "aborted";

type StageStatus = "complete" | "current" | "pending" | "blocked";

type CheckStatus = "pass" | "running" | "pending" | "blocked";

interface StageDefinition {
  id: Exclude<StageId, "completed" | "aborted">;
  label: string;
  shortLabel: string;
  description: string;
  gate: string;
  artifact: string;
  signals: string[];
}

interface StageTransitionView {
  from: StageId;
  to: StageId;
  atUtc: string;
  reason: string | null;
  idempotencyKey: string | null;
}

interface TaskSnapshot {
  taskId: string;
  matterId: string;
  stage: StageId;
  planSha256: string | null;
  executedSteps: number;
  consumedTokens: number;
  stagedRevisionSha256: string[];
  verificationReportSha256: string | null;
  humanSignoff: boolean;
  history: StageTransitionView[];
  source: "ipc" | "local";
}

type UnknownRecord = Record<string, unknown>;

const DEFAULT_TASK_ID = "harness-demo-task";
const MAX_STEPS = 24;
const MAX_TOKENS = 120_000;

const STAGES: StageDefinition[] = [
  {
    id: "classify",
    label: "Classify",
    shortLabel: "Classify",
    description:
      "Route the request by domain, risk tier, and data classification before any model or tool call is admitted.",
    gate: "Classification recorded",
    artifact: "Request classification envelope",
    signals: ["Domain + locale", "Risk tier", "Data classification"],
  },
  {
    id: "plan",
    label: "Plan",
    shortLabel: "Plan",
    description:
      "Produce a structured plan with required sources, target deliverables, acceptance invariants, and explicit budgets.",
    gate: "Plan digest bound to task",
    artifact: "Structured plan artifact",
    signals: ["Step list", "Evidence sources", "Acceptance invariants"],
  },
  {
    id: "policy_gate",
    label: "Policy Gate",
    shortLabel: "Policy",
    description:
      "Evaluate every requested action with the deterministic, fail-closed policy engine; bound human approvals to an exact diff hash.",
    gate: "Allow decision + bound approvals",
    artifact: "Policy evaluation record",
    signals: ["Fail-closed evaluator", "Bound approvals", "Hook-point audit"],
  },
  {
    id: "execute",
    label: "Execute",
    shortLabel: "Execute",
    description:
      "Run policy-mediated tool calls. Every write creates a staged revision and never mutates the immutable source artifact.",
    gate: "Staged revision SHA-256",
    artifact: "Content-addressed staged revision",
    signals: ["Mediated tool calls", "Idempotency keys", "Immutable originals"],
  },
  {
    id: "verify",
    label: "Verify",
    shortLabel: "Verify",
    description:
      "Pass both verification layers: deterministic machine checks and an independent reviewer working from fresh context.",
    gate: "Verification report digest",
    artifact: "Two-layer verification report",
    signals: ["Deterministic checks", "Fresh-context reviewer", "No chain-of-thought"],
  },
  {
    id: "review_commit",
    label: "Review & Commit",
    shortLabel: "Review",
    description:
      "Present the format-aware diff, claim ledger, and verification report for explicit human sign-off before commitment.",
    gate: "Human sign-off required",
    artifact: "Signed review + commit record",
    signals: ["Format-aware diff", "Claim ledger", "Human sign-off"],
  },
];

const CHECKS: {
  id: string;
  label: string;
  detail: string;
  icon: LucideIcon;
}[] = [
  { id: "formula-recalc", label: "Formula Recalc", detail: "0 #REF! / #DIV/0! / #VALUE!", icon: FileText },
  { id: "citation-anchors", label: "Citation Anchors", detail: "4/4 quote spans bound", icon: Link2 },
  { id: "render-overflow", label: "Render Overflow", detail: "scrollHeight ≤ 720px", icon: Monitor },
  { id: "dlp-scan", label: "DLP Scan", detail: "0 blocked findings", icon: ShieldCheck },
];

function asRecord(value: unknown): UnknownRecord | null {
  return typeof value === "object" && value !== null ? (value as UnknownRecord) : null;
}

function readString(record: UnknownRecord | null, keys: string[]): string | null {
  if (!record) return null;
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "string" && value.trim()) return value;
  }
  return null;
}

function readNumber(record: UnknownRecord | null, keys: string[]): number | null {
  if (!record) return null;
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "number" && Number.isFinite(value)) return value;
    if (typeof value === "string" && value.trim() !== "" && Number.isFinite(Number(value))) {
      return Number(value);
    }
  }
  return null;
}

function readBoolean(record: UnknownRecord | null, keys: string[]): boolean | null {
  if (!record) return null;
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "boolean") return value;
  }
  return null;
}

function readStringArray(record: UnknownRecord | null, keys: string[]): string[] {
  if (!record) return [];
  for (const key of keys) {
    const value = record[key];
    if (Array.isArray(value)) {
      return value.filter((item): item is string => typeof item === "string" && item.length > 0);
    }
  }
  return [];
}

function normalizeStage(raw: unknown): StageId {
  const compact = String(raw ?? "")
    .trim()
    .toLowerCase()
    .replace(/[\s_-]+/g, "");
  switch (compact) {
    case "classify":
      return "classify";
    case "plan":
      return "plan";
    case "policygate":
      return "policy_gate";
    case "execute":
      return "execute";
    case "verify":
      return "verify";
    case "reviewcommit":
      return "review_commit";
    case "completed":
      return "completed";
    case "aborted":
      return "aborted";
    default:
      return "classify";
  }
}

function normalizeHistory(raw: unknown): StageTransitionView[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((entry) => {
    const record = asRecord(entry);
    if (!record) return [];
    return [
      {
        from: normalizeStage(record.from),
        to: normalizeStage(record.to),
        atUtc: readString(record, ["at_utc", "atUtc", "timestamp"]) ?? "—",
        reason: readString(record, ["reason"]),
        idempotencyKey: readString(record, ["idempotency_key", "idempotencyKey"]),
      },
    ];
  });
}

function normalizeTask(raw: unknown, fallbackTaskId: string): TaskSnapshot {
  const root = asRecord(raw);
  const summary = asRecord(root?.summary) ?? root;
  return {
    taskId: readString(summary, ["task_id", "taskId"]) ?? fallbackTaskId,
    matterId: readString(summary, ["matter_id", "matterId"]) ?? "MATTER-1042",
    stage: normalizeStage(summary?.stage),
    planSha256: readString(summary, ["plan_sha256", "planSha256"]),
    executedSteps: readNumber(summary, ["executed_steps", "executedSteps"]) ?? 0,
    consumedTokens: readNumber(summary, ["consumed_tokens", "consumedTokens"]) ?? 0,
    stagedRevisionSha256: readStringArray(summary, [
      "staged_revision_sha256",
      "stagedRevisionSha256",
    ]),
    verificationReportSha256: readString(summary, [
      "verification_report_sha256",
      "verificationReportSha256",
    ]),
    humanSignoff: readBoolean(summary, ["human_signoff", "humanSignoff"]) ?? false,
    history: normalizeHistory(root?.history),
    source: "ipc",
  };
}

function isBrowserQa(): boolean {
  if (typeof window === "undefined") return true;
  return (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ === undefined;
}

function isEmptyKernelState(task: TaskSnapshot): boolean {
  return (
    task.stage === "classify" &&
    task.history.length === 0 &&
    task.executedSteps === 0 &&
    task.consumedTokens === 0 &&
    task.stagedRevisionSha256.length === 0 &&
    task.planSha256 === null
  );
}

function createLocalTask(taskId: string): TaskSnapshot {
  return {
    taskId,
    matterId: "MATTER-1042",
    stage: "verify",
    planSha256: "7c4a1d2e3f60718a9b0c2d4e5f60718293a4b5c6d7e8f90123456789abcdef01",
    executedSteps: 18,
    consumedTokens: 84_200,
    stagedRevisionSha256: [
      "9f3c8a21d4e67b0c5a8f213e6d4b790ca1f254e8b9d3a7c65021f8e4b9d3c7a2",
    ],
    verificationReportSha256:
      "2a91e6c4378b0f5d9a2c4e6f8701b3d5e7f902468ac13579b0d2f4e6a8c1357f",
    humanSignoff: false,
    history: [
      {
        from: "classify",
        to: "plan",
        atUtc: "2026-03-04T09:12:08Z",
        reason: "Healthcare administration / confidential",
        idempotencyKey: "demo-classify-plan",
      },
      {
        from: "plan",
        to: "policy_gate",
        atUtc: "2026-03-04T09:13:42Z",
        reason: "Plan digest bound",
        idempotencyKey: "demo-plan-policy",
      },
      {
        from: "policy_gate",
        to: "execute",
        atUtc: "2026-03-04T09:14:11Z",
        reason: "Policy allow; no approval required",
        idempotencyKey: "demo-policy-execute",
      },
      {
        from: "execute",
        to: "verify",
        atUtc: "2026-03-04T09:18:36Z",
        reason: "Staged revision ready; originals immutable",
        idempotencyKey: "demo-execute-verify",
      },
    ],
    source: "local",
  };
}

function mergeAdvanceResult(
  previous: TaskSnapshot,
  raw: unknown,
  targetStage: StageId,
  syntheticKey: string,
): TaskSnapshot {
  const root = asRecord(raw);
  const summary = asRecord(root?.summary) ?? root;
  const updatedHistory = normalizeHistory(root?.history);
  const history = updatedHistory.length > 0 ? updatedHistory : previous.history;
  return {
    ...previous,
    taskId: readString(summary, ["task_id", "taskId"]) ?? previous.taskId,
    matterId: readString(summary, ["matter_id", "matterId"]) ?? previous.matterId,
    stage: normalizeStage(summary?.stage ?? targetStage),
    planSha256: readString(summary, ["plan_sha256", "planSha256"]) ?? previous.planSha256,
    executedSteps: readNumber(summary, ["executed_steps", "executedSteps"]) ?? previous.executedSteps,
    consumedTokens: readNumber(summary, ["consumed_tokens", "consumedTokens"]) ?? previous.consumedTokens,
    stagedRevisionSha256:
      readStringArray(summary, ["staged_revision_sha256", "stagedRevisionSha256"]).length > 0
        ? readStringArray(summary, ["staged_revision_sha256", "stagedRevisionSha256"])
        : previous.stagedRevisionSha256,
    verificationReportSha256:
      readString(summary, ["verification_report_sha256", "verificationReportSha256"]) ??
      previous.verificationReportSha256,
    humanSignoff: readBoolean(summary, ["human_signoff", "humanSignoff"]) ?? previous.humanSignoff,
    history:
      history === previous.history
        ? [
            ...previous.history,
            {
              from: previous.stage,
              to: targetStage,
              atUtc: new Date().toISOString(),
              reason: "Advanced from Plan & Verify stepper",
              idempotencyKey: syntheticKey,
            },
          ]
        : history,
  };
}

function stageIndex(stage: StageId): number {
  const index = STAGES.findIndex((item) => item.id === stage);
  return index < 0 ? (stage === "completed" ? STAGES.length : -1) : index;
}

function stageTitle(stage: StageId): string {
  if (stage === "completed") return "Completed";
  if (stage === "aborted") return "Aborted";
  return STAGES.find((item) => item.id === stage)?.label ?? "Classify";
}

function stageStatus(task: TaskSnapshot, id: StageId): StageStatus {
  const index = stageIndex(id);
  if (index < 0) return "pending";
  if (task.stage === "completed") return "complete";
  if (task.stage === "aborted") {
    const reached = task.history.some((entry) => entry.to === id);
    return reached ? "blocked" : "pending";
  }
  const current = stageIndex(task.stage);
  if (index < current) return "complete";
  if (index === current) return "current";
  return "pending";
}

function statusLabel(status: StageStatus): string {
  switch (status) {
    case "complete":
      return "Complete";
    case "current":
      return "Active";
    case "blocked":
      return "Blocked";
    default:
      return "Pending";
  }
}

function statusColor(status: StageStatus): string {
  switch (status) {
    case "complete":
      return "var(--presence-mint)";
    case "current":
      return "var(--accent)";
    case "blocked":
      return "var(--danger)";
    default:
      return "var(--muted)";
  }
}

function checkStatus(task: TaskSnapshot): CheckStatus {
  if (task.stage === "aborted") return "blocked";
  const index = stageIndex(task.stage);
  if (task.stage === "completed" || index > 4) return "pass";
  if (index === 4) return task.verificationReportSha256 ? "pass" : "running";
  return "pending";
}

function checkStatusLabel(status: CheckStatus): string {
  if (status === "pass") return "PASS";
  if (status === "running") return "RUNNING";
  if (status === "blocked") return "BLOCKED";
  return "PENDING";
}

function checkStatusColor(status: CheckStatus): string {
  if (status === "pass") return "var(--presence-mint)";
  if (status === "running") return "var(--accent)";
  if (status === "blocked") return "var(--danger)";
  return "var(--muted)";
}

function formatTokens(value: number): string {
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}K`;
  return String(value);
}

const panelStyle: React.CSSProperties = {
  maxWidth: "100%",
  minWidth: 0,
  border: "1px solid var(--border)",
  borderRadius: "var(--radius-card)",
  backgroundColor: "var(--surface)",
  color: "var(--ink)",
  padding: "16px",
};

const cardStyle: React.CSSProperties = {
  minWidth: 0,
  border: "1px solid var(--border)",
  borderRadius: "10px",
  backgroundColor: "var(--surface-solid)",
  padding: "12px",
};

const pillStyle: React.CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: "5px",
  borderRadius: "var(--radius-pill)",
  border: "1px solid var(--border)",
  padding: "3px 8px",
  fontSize: "10.5px",
  lineHeight: "14px",
  fontWeight: 650,
  letterSpacing: "0.04em",
  textTransform: "uppercase",
  whiteSpace: "nowrap",
};

const KERNEL_HASH_FORMAT = { head: 8, tail: 6, fallback: "Not staged", maxExactLength: 16 };

/**
 * Plan → Policy → Execute → Verify → Review/Commit surface for the local
 * orchestration kernel. IPC failures degrade to a clearly-labelled local demo
 * state; the stepper never leaves a blank panel in browser QA mode.
 */
export const PlanVerifyStepper: React.FC<{ taskId?: string }> = ({ taskId }) => {
  const activeTaskId = taskId?.trim() || DEFAULT_TASK_ID;
  const [task, setTask] = useState<TaskSnapshot>(() => createLocalTask(activeTaskId));
  const [selectedStage, setSelectedStage] = useState<StageId>("verify");
  const [loading, setLoading] = useState(true);
  const [advancing, setAdvancing] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setNotice(null);
    getKernelTaskState(activeTaskId as Parameters<typeof getKernelTaskState>[0])
      .then((raw: unknown) => {
        if (cancelled) return;
        const next = normalizeTask(raw, activeTaskId);
        if (isBrowserQa() && isEmptyKernelState(next)) {
          setTask(createLocalTask(activeTaskId));
          setSelectedStage("verify");
          setNotice("Browser QA mode — showing sampled staged kernel state.");
        } else {
          setTask(next);
          setSelectedStage(
            next.stage === "completed" || next.stage === "aborted" ? "review_commit" : next.stage,
          );
        }
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setTask(createLocalTask(activeTaskId));
        setSelectedStage("verify");
        setNotice(`Kernel IPC unavailable — showing local fallback state. ${String(error)}`);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeTaskId]);

  const currentIndex = stageIndex(task.stage);
  const nextStage = useMemo<Exclude<StageId, "completed" | "aborted"> | null>(() => {
    if (task.stage === "completed" || task.stage === "aborted" || currentIndex < 0) return null;
    return currentIndex < STAGES.length - 1 ? STAGES[currentIndex + 1].id : null;
  }, [currentIndex, task.stage]);

  const selected = STAGES.find((item) => item.id === selectedStage) ?? STAGES[4];
  const selectedStatus = stageStatus(task, selected.id);
  const selectedTransition = useMemo(
    () => [...task.history].reverse().find((entry) => entry.to === selected.id) ?? null,
    [selected.id, task.history],
  );

  const stepsPct = Math.min(100, Math.round((task.executedSteps / MAX_STEPS) * 100));
  const tokensPct = Math.min(100, Math.round((task.consumedTokens / MAX_TOKENS) * 100));
  const gateState = checkStatus(task);
  const reviewerState: CheckStatus =
    task.stage === "aborted"
      ? "blocked"
      : task.verificationReportSha256 && currentIndex >= 4
        ? "pass"
        : gateState === "running"
          ? "running"
          : "pending";
  const canAdvance = Boolean(nextStage && selected.id === nextStage && !advancing && !loading);

  const handleAdvance = useCallback(async () => {
    if (!nextStage || selected.id !== nextStage || advancing) return;
    const idempotencyKey = `${task.taskId}:${nextStage}:${Date.now()}`;
    const input = {
      task_id: task.taskId,
      matter_id: task.matterId,
      target_stage: nextStage,
      idempotency_key: idempotencyKey,
    } as unknown as Parameters<typeof advanceKernelStage>[0];
    setAdvancing(true);
    setNotice(null);
    try {
      const raw = await advanceKernelStage(input);
      setTask((previous) => mergeAdvanceResult(previous, raw, nextStage, idempotencyKey));
      setSelectedStage(nextStage);
      setNotice(`Kernel advanced to ${stageTitle(nextStage)}.`);
    } catch (error: unknown) {
      if (task.source === "local") {
        setTask((previous) =>
          mergeAdvanceResult(previous, null, nextStage, `${idempotencyKey}:local`),
        );
        setNotice(`Local fallback advanced to ${stageTitle(nextStage)}; native kernel IPC was unavailable.`);
      } else {
        setNotice(`Kernel rejected the stage transition: ${String(error)}`);
      }
    } finally {
      setAdvancing(false);
    }
  }, [advancing, nextStage, selected.id, task.matterId, task.source, task.taskId]);

  return (
    <section data-testid="plan-verify-stepper" style={panelStyle} aria-label="Plan and verify kernel state">
      <style>{`
        .pvs-stage-grid { display: grid; grid-template-columns: repeat(6, minmax(0, 1fr)); gap: 0; }
        .pvs-layout { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
        .pvs-check-grid { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; }
        .pvs-connector { display: block; }
        @media (max-width: 680px) {
          .pvs-stage-grid { grid-template-columns: repeat(3, minmax(0, 1fr)); row-gap: 12px; }
          .pvs-connector { display: none; }
        }
        @media (min-width: 980px) {
          .pvs-layout-detail { grid-template-columns: minmax(0, 1.3fr) minmax(0, 1fr); }
          .pvs-layout-gate { grid-template-columns: minmax(0, 1.45fr) minmax(0, 1fr); }
          .pvs-check-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); }
        }
      `}</style>

      <header
        style={{
          display: "flex",
          flexWrap: "wrap",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: "10px",
          marginBottom: "14px",
        }}
      >
        <div style={{ minWidth: 0 }}>
          <div style={{ display: "flex", alignItems: "center", gap: "8px", minWidth: 0 }}>
            <GitCommitHorizontal className="h-[18px] w-[18px] shrink-0" strokeWidth={1.8} style={{ color: "var(--accent)" }} aria-hidden="true" />
            <SectionHeader
              as="h2"
              data-testid="plan-verify-title"
              className="m-0 text-[15px] leading-[20px] font-semibold tracking-[-0.01em]"
              style={{ color: "var(--ink)", minWidth: 0 }}
            >
              Plan &amp; Verify Kernel
            </SectionHeader>
          </div>
          <p className="m-0 mt-[4px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Deterministic state machine · every write staged · every gate evidenced
          </p>
        </div>
        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "6px", minWidth: 0 }}>
          <span
            data-testid="kernel-task-id"
            className="font-mono-code"
            style={{ ...pillStyle, color: "var(--ink-secondary)", backgroundColor: "var(--surface-solid)", overflow: "hidden", textOverflow: "ellipsis" }}
            title={task.taskId}
          >
            {task.taskId}
          </span>
          <span
            data-testid="kernel-stage-badge"
            style={{ ...pillStyle, color: statusColor(task.stage === "aborted" ? "blocked" : task.stage === "completed" ? "complete" : "current"), borderColor: "var(--border-strong)", backgroundColor: "var(--surface-solid)" }}
          >
            {loading ? <RefreshCw className="h-[11px] w-[11px] animate-spin" aria-hidden="true" /> : <CircleDot className="h-[11px] w-[11px]" aria-hidden="true" />}
            {stageTitle(task.stage)}
          </span>
          <span
            data-testid="kernel-state-source"
            style={{ ...pillStyle, color: "var(--muted)", backgroundColor: "var(--surface-solid)" }}
            title={task.source === "local" ? "Native kernel IPC was unavailable; local sample state is shown." : "State loaded from the native orchestration kernel."}
          >
            {task.source === "local" ? "Local fallback" : "Kernel IPC"}
          </span>
        </div>
      </header>

      <div
        data-testid="kernel-stage-stepper"
        className="pvs-stage-grid"
        style={{
          border: "1px solid var(--border)",
          borderRadius: "10px",
          backgroundColor: "var(--surface-solid)",
          padding: "12px 8px",
          marginBottom: "12px",
        }}
        aria-label="Six-stage kernel workflow"
      >
        {STAGES.map((stage, index) => {
          const status = stageStatus(task, stage.id);
          const isSelected = selected.id === stage.id;
          return (
            <button
              key={stage.id}
              type="button"
              data-testid={`kernel-stage-${stage.id}`}
              aria-pressed={isSelected}
              onClick={() => setSelectedStage(stage.id)}
              title={`Inspect ${stage.label}: ${statusLabel(status)}`}
              style={{
                position: "relative",
                display: "flex",
                minWidth: 0,
                flexDirection: "column",
                alignItems: "center",
                gap: "6px",
                padding: "4px 2px",
                border: "none",
                borderRadius: "8px",
                backgroundColor: isSelected ? "var(--surface-hover)" : "transparent",
                color: "var(--ink)",
                cursor: "pointer",
              }}
            >
              {index < STAGES.length - 1 && (
                <span
                  aria-hidden="true"
                  className="pvs-connector"
                  style={{
                    position: "absolute",
                    top: "14px",
                    left: "calc(50% + 15px)",
                    width: "calc(100% - 30px)",
                    height: "2px",
                    backgroundColor: status === "complete" ? "var(--accent)" : "var(--border-strong)",
                    zIndex: 0,
                  }}
                />
              )}
              <span
                data-testid={`kernel-stage-status-${stage.id}`}
                style={{
                  position: "relative",
                  zIndex: 1,
                  display: "inline-flex",
                  width: "28px",
                  height: "28px",
                  flexShrink: 0,
                  alignItems: "center",
                  justifyContent: "center",
                  borderRadius: "var(--radius-pill)",
                  border: `1px solid ${isSelected ? "var(--accent)" : statusColor(status)}`,
                  backgroundColor: "var(--surface-solid)",
                  color: statusColor(status),
                  fontSize: "11px",
                  fontWeight: 700,
                }}
              >
                {status === "complete" ? (
                  <Check className="h-[14px] w-[14px]" strokeWidth={2.4} aria-hidden="true" />
                ) : status === "blocked" ? (
                  <ShieldAlert className="h-[14px] w-[14px]" strokeWidth={1.9} aria-hidden="true" />
                ) : status === "current" ? (
                  <CircleDot className="h-[14px] w-[14px]" strokeWidth={2.2} aria-hidden="true" />
                ) : (
                  String(index + 1)
                )}
              </span>
              <span
                className="text-center text-[11px] leading-[14px] font-semibold"
                style={{
                  color: isSelected ? "var(--ink)" : "var(--ink-secondary)",
                  minWidth: 0,
                  maxWidth: "100%",
                  overflowWrap: "anywhere",
                }}
              >
                {stage.shortLabel}
              </span>
              <span
                className="text-center text-[9.5px] leading-[12px] font-semibold uppercase tracking-[0.05em]"
                style={{ color: statusColor(status), minWidth: 0 }}
              >
                {statusLabel(status)}
              </span>
            </button>
          );
        })}
      </div>

      {notice && (
        <div
          data-testid="plan-verify-notice"
          role="status"
          className="mb-[12px] rounded-[8px] px-[10px] py-[7px] text-[11.5px] leading-[16px]"
          style={{
            border: "1px solid var(--border)",
            backgroundColor: "var(--surface-solid)",
            color: "var(--ink-secondary)",
            overflowWrap: "anywhere",
          }}
        >
          {notice}
        </div>
      )}

      <div className="pvs-layout pvs-layout-detail">
        <div data-testid="stage-detail-panel" style={cardStyle}>
          <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "8px" }}>
            <span className="text-[12.5px] leading-[17px] font-semibold" style={{ color: "var(--ink)" }}>
              Stage {String(stageIndex(selected.id) + 1).padStart(2, "0")} · {selected.label}
            </span>
            <span
              style={{
                ...pillStyle,
                color: statusColor(selectedStatus),
                borderColor: statusColor(selectedStatus),
                backgroundColor: "var(--surface-solid)",
              }}
            >
              {statusLabel(selectedStatus)}
            </span>
          </div>
          <p className="m-0 mt-[8px] text-[12px] leading-[17px]" style={{ color: "var(--ink-secondary)" }}>
            {selected.description}
          </p>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(130px, 1fr))",
              gap: "8px",
              marginTop: "10px",
            }}
          >
            <div style={{ minWidth: 0 }}>
              <div className="text-[10px] leading-[14px] font-semibold uppercase tracking-[0.06em]" style={{ color: "var(--muted)" }}>
                Gate
              </div>
              <div className="mt-[2px] text-[11.5px] leading-[16px]" style={{ color: "var(--ink)", overflowWrap: "anywhere" }}>
                {selected.gate}
              </div>
            </div>
            <div style={{ minWidth: 0 }}>
              <div className="text-[10px] leading-[14px] font-semibold uppercase tracking-[0.06em]" style={{ color: "var(--muted)" }}>
                Artifact
              </div>
              <div className="mt-[2px] text-[11.5px] leading-[16px]" style={{ color: "var(--ink)", overflowWrap: "anywhere" }}>
                {selected.artifact}
              </div>
            </div>
            <div style={{ minWidth: 0 }}>
              <div className="text-[10px] leading-[14px] font-semibold uppercase tracking-[0.06em]" style={{ color: "var(--muted)" }}>
                Last transition
              </div>
              <div className="mt-[2px] text-[11.5px] leading-[16px]" style={{ color: "var(--ink)", overflowWrap: "anywhere" }}>
                {selectedTransition ? selectedTransition.atUtc : "Not entered yet"}
              </div>
            </div>
          </div>
          <div style={{ display: "flex", flexWrap: "wrap", gap: "6px", marginTop: "10px" }}>
            {selected.signals.map((signal) => (
              <span
                key={signal}
                style={{
                  ...pillStyle,
                  color: "var(--ink-secondary)",
                  backgroundColor: "var(--surface-hover)",
                  borderColor: "var(--border)",
                  textTransform: "none",
                  letterSpacing: 0,
                }}
              >
                {signal}
              </span>
            ))}
          </div>
          {selectedTransition?.reason && (
            <p className="m-0 mt-[9px] text-[11px] leading-[15px]" style={{ color: "var(--muted)", overflowWrap: "anywhere" }}>
              Reason: {selectedTransition.reason}
            </p>
          )}
          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: "8px",
              marginTop: "12px",
              paddingTop: "10px",
              borderTop: "1px solid var(--border)",
            }}
          >
            <button
              type="button"
              data-testid="advance-stage-btn"
              onClick={() => void handleAdvance()}
              disabled={!canAdvance}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: "6px",
                borderRadius: "6px",
                border: "1px solid var(--accent)",
                backgroundColor: "var(--accent-soft)",
                color: "var(--accent)",
                padding: "6px 10px",
                fontSize: "11.5px",
                fontWeight: 650,
                cursor: canAdvance ? "pointer" : "not-allowed",
                opacity: canAdvance ? 1 : 0.55,
              }}
            >
              {advancing ? <RefreshCw className="h-[13px] w-[13px] animate-spin" aria-hidden="true" /> : <ArrowRight className="h-[13px] w-[13px]" aria-hidden="true" />}
              {advancing ? "Advancing…" : nextStage ? `Advance to ${stageTitle(nextStage)}` : "Kernel complete"}
            </button>
            {nextStage && selected.id !== nextStage && (
              <span className="text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
                Select {stageTitle(nextStage)} to advance.
              </span>
            )}
          </div>
        </div>

        <div data-testid="task-budget-bar" style={cardStyle}>
          <div style={{ display: "flex", alignItems: "center", gap: "7px" }}>
            <ListChecks className="h-[15px] w-[15px]" strokeWidth={1.8} style={{ color: "var(--accent)" }} aria-hidden="true" />
            <span className="text-[12.5px] leading-[17px] font-semibold" style={{ color: "var(--ink)" }}>
              Task Budget
            </span>
          </div>
          <div style={{ marginTop: "12px" }}>
            <div style={{ display: "flex", justifyContent: "space-between", gap: "8px" }}>
              <span className="text-[11px] leading-[15px]" style={{ color: "var(--ink-secondary)" }}>Steps used</span>
              <span data-testid="budget-steps" className="font-mono-code text-[11px] leading-[15px] tabular-nums" style={{ color: "var(--ink)" }}>
                {task.executedSteps} / {MAX_STEPS}
              </span>
            </div>
            <div style={{ height: "7px", marginTop: "5px", borderRadius: "var(--radius-pill)", border: "1px solid var(--border)", backgroundColor: "var(--surface-2)", overflow: "hidden" }}>
              <div style={{ width: `${stepsPct}%`, height: "100%", backgroundColor: "var(--accent)" }} />
            </div>
          </div>
          <div style={{ marginTop: "11px" }}>
            <div style={{ display: "flex", justifyContent: "space-between", gap: "8px" }}>
              <span className="text-[11px] leading-[15px]" style={{ color: "var(--ink-secondary)" }}>Tokens used</span>
              <span data-testid="budget-tokens" className="font-mono-code text-[11px] leading-[15px] tabular-nums" style={{ color: "var(--ink)" }}>
                {formatTokens(task.consumedTokens)} / {formatTokens(MAX_TOKENS)}
              </span>
            </div>
            <div style={{ height: "7px", marginTop: "5px", borderRadius: "var(--radius-pill)", border: "1px solid var(--border)", backgroundColor: "var(--surface-2)", overflow: "hidden" }}>
              <div style={{ width: `${tokensPct}%`, height: "100%", backgroundColor: "var(--presence-mint)" }} />
            </div>
          </div>
          <div style={{ marginTop: "12px", paddingTop: "10px", borderTop: "1px solid var(--border)" }}>
            <div className="text-[10px] leading-[14px] font-semibold uppercase tracking-[0.06em]" style={{ color: "var(--muted)" }}>
              Staged revision
            </div>
            <span
              data-testid="stage-revision-sha"
              className="font-mono-code"
              style={{
                ...pillStyle,
                display: "flex",
                width: "100%",
                marginTop: "5px",
                color: "var(--presence-mint)",
                borderColor: "var(--border-strong)",
                backgroundColor: "var(--surface-hover)",
                textTransform: "none",
                letterSpacing: 0,
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
              title={task.stagedRevisionSha256[0] ?? "No staged revision"}
            >
              <Fingerprint className="h-[12px] w-[12px] shrink-0" strokeWidth={1.8} aria-hidden="true" />
              <HashChip
                as="span"
                style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
                hash={task.stagedRevisionSha256[0] ?? null}
                truncate={KERNEL_HASH_FORMAT}
                label="sha256:"
              />
            </span>
            <div className="mt-[8px] flex flex-wrap items-center gap-[10px] text-[10.5px] leading-[14px]" style={{ color: "var(--muted)" }}>
              <HashChip
                as="span"
                style={{ display: "inline-flex", alignItems: "center", gap: "4px" }}
                hash={task.planSha256}
                truncate={KERNEL_HASH_FORMAT}
                icon={<Coins className="h-[11px] w-[11px]" strokeWidth={1.8} aria-hidden="true" />}
                label={task.planSha256 ? "plan " : undefined}
                display={task.planSha256 ? undefined : "plan not bound"}
              />
              <span style={{ display: "inline-flex", alignItems: "center", gap: "4px" }}>
                <ShieldCheck className="h-[11px] w-[11px]" strokeWidth={1.8} aria-hidden="true" />
                {task.humanSignoff ? "Sign-off recorded" : "Sign-off pending"}
              </span>
            </div>
          </div>
        </div>
      </div>

      <div
        data-testid="verification-gate"
        style={{ marginTop: "12px" }}
      >
        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: "8px", marginBottom: "8px" }}>
          <div style={{ display: "flex", alignItems: "center", gap: "7px", minWidth: 0 }}>
            <ScanSearch className="h-[15px] w-[15px] shrink-0" strokeWidth={1.8} style={{ color: "var(--accent)" }} aria-hidden="true" />
            <SectionHeader as="h3" className="m-0 text-[12.5px] leading-[17px] font-semibold" style={{ color: "var(--ink)" }}>
              Verification Gate
            </SectionHeader>
          </div>
          <span style={{ ...pillStyle, color: checkStatusColor(gateState), borderColor: checkStatusColor(gateState), backgroundColor: "var(--surface-solid)" }}>
            {checkStatusLabel(gateState)}
          </span>
        </div>

        <div className="pvs-layout pvs-layout-gate">
          <div data-testid="deterministic-checks" style={cardStyle}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "8px" }}>
              <div style={{ display: "flex", alignItems: "center", gap: "7px", minWidth: 0 }}>
                <ListChecks className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} style={{ color: "var(--presence-mint)" }} aria-hidden="true" />
                <span className="text-[12px] leading-[16px] font-semibold" style={{ color: "var(--ink)" }}>
                  Deterministic Checks
                </span>
              </div>
              <span className="text-[10px] leading-[14px] font-semibold uppercase tracking-[0.06em]" style={{ color: "var(--muted)" }}>
                Layer 1
              </span>
            </div>
            <div className="pvs-check-grid" style={{ marginTop: "10px" }}>
              {CHECKS.map((check) => {
                const Icon = check.icon;
                return (
                  <div
                    key={check.id}
                    data-testid={`check-${check.id}`}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "8px",
                      minWidth: 0,
                      padding: "7px 8px",
                      borderRadius: "8px",
                      border: "1px solid var(--border)",
                      backgroundColor: "var(--surface-solid)",
                    }}
                  >
                    <Icon className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} style={{ color: checkStatusColor(gateState) }} aria-hidden="true" />
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div className="truncate text-[11.5px] leading-[15px] font-medium" style={{ color: "var(--ink)" }}>
                        {check.label}
                      </div>
                      <div className="truncate text-[10.5px] leading-[14px]" style={{ color: "var(--muted)" }}>
                        {check.detail}
                      </div>
                    </div>
                    <span
                      className="font-mono-code text-[10px] leading-[13px] font-bold"
                      style={{ color: checkStatusColor(gateState), flexShrink: 0 }}
                    >
                      {checkStatusLabel(gateState)}
                    </span>
                  </div>
                );
              })}
            </div>
            <div className="mt-[9px] text-[10.5px] leading-[15px]" style={{ color: "var(--muted)", overflowWrap: "anywhere" }}>
              Report digest: {truncateHash(task.verificationReportSha256, KERNEL_HASH_FORMAT)}
            </div>
          </div>

          <div data-testid="independent-reviewer-card" style={cardStyle}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "8px" }}>
              <div style={{ display: "flex", alignItems: "center", gap: "7px", minWidth: 0 }}>
                <Bot className="h-[15px] w-[15px] shrink-0" strokeWidth={1.8} style={{ color: "var(--presence-mint)" }} aria-hidden="true" />
                <span className="text-[12px] leading-[16px] font-semibold" style={{ color: "var(--ink)" }}>
                  Independent Reviewer
                </span>
              </div>
              <span style={{ ...pillStyle, color: checkStatusColor(reviewerState), borderColor: checkStatusColor(reviewerState), backgroundColor: "var(--surface-solid)" }}>
                {checkStatusLabel(reviewerState)}
              </span>
            </div>
            <p className="m-0 mt-[8px] text-[11px] leading-[16px]" style={{ color: "var(--ink-secondary)" }}>
              Fresh context: brief, evidence ledger, and staged artifact only — never the author&apos;s chain-of-thought.
            </p>
            <div style={{ display: "grid", gap: "6px", marginTop: "10px" }}>
              {[
                { icon: CircleDot, label: "Fresh context window", color: "var(--accent)" },
                { icon: LockKeyhole, label: "Read-only evidence scope", color: "var(--presence-mint)" },
                { icon: ShieldAlert, label: "Zero commit authority", color: "var(--danger)" },
                { icon: Clock, label: "Output untrusted until verified", color: "var(--muted)" },
              ].map((item) => {
                const Icon = item.icon;
                return (
                  <div key={item.label} style={{ display: "flex", alignItems: "center", gap: "7px", minWidth: 0 }}>
                    <Icon className="h-[12px] w-[12px] shrink-0" strokeWidth={1.9} style={{ color: item.color }} aria-hidden="true" />
                    <span className="text-[11px] leading-[15px]" style={{ color: "var(--ink-secondary)", overflowWrap: "anywhere" }}>
                      {item.label}
                    </span>
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      </div>
    </section>
  );
};

export default PlanVerifyStepper;
