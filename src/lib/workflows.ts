/**
 * Pure foundations for ROADMAP Phase 6 F01 (reusable personal workflows)
 * and F02 (background tasks & notifications).
 *
 * Kept free of React / Tauri / Zustand / DOM imports so it can be tested
 * directly by `scripts/test-phase6.mjs`. Every function is a pure function
 * of its arguments: callers inject ids, timestamps, file-existence facts and
 * the explicit schedule timezone. Nothing here reads files, schedules real
 * timers, sends prompts, or touches the OS tray/notification centre.
 *
 * Design notes
 * - F01 previews are *safe*: substitution is a single pass and values are
 *   never re-expanded, so a value containing `{{other}}` cannot inject a
 *   second placeholder. Unresolved placeholders stay visible and fail the
 *   preview instead of being silently blanked.
 * - F02 date math is calendar arithmetic in the schedule's explicit IANA
 *   timezone (via `Intl`), never fixed 24h millisecond addition across a
 *   DST boundary. A wall time inside the spring-forward gap resolves to the
 *   first valid wall time after the gap; an ambiguous fall-back wall time
 *   resolves to its earlier occurrence.
 * - Notifications are preview-only: `buildPrivateNotificationPreview` with
 *   previews hidden returns a generic string containing none of the input.
 */

// ---------------------------------------------------------------------------
// F01 — Reusable personal workflows
// ---------------------------------------------------------------------------

export interface WorkflowVariableDef {
  name: string;
  /** When true, a run must supply a value (or the def needs a default). */
  required: boolean;
  defaultValue?: string;
  description?: string;
}

/** A local source the workflow reads. The path is opaque here — this module
 *  never opens it. `..` segments are rejected by validation because a
 *  portable, re-runnable workflow must not escape its project root. */
export interface WorkflowSourceBinding {
  id: string;
  label: string;
  kind: "file" | "folder";
  path: string;
  projectId: string | null;
  required: boolean;
}

export interface PersonalWorkflow {
  id: string;
  name: string;
  description: string;
  /** Ordered prompt steps; each may contain `{{var}}` placeholders. */
  promptSequence: string[];
  /** Project instructions prepended to every run (also placeholder-aware). */
  projectInstructions: string;
  variableDefs: WorkflowVariableDef[];
  sourceBindings: WorkflowSourceBinding[];
  createdAtMs: number;
  updatedAtMs: number;
}

export interface CreateWorkflowInput {
  id?: string;
  name: string;
  description?: string;
  promptSequence: string[];
  projectInstructions?: string;
  variableDefs?: WorkflowVariableDef[];
  sourceBindings?: WorkflowSourceBinding[];
  now?: number;
}

let workflowSeq = 0;

export function makeWorkflowId(now = Date.now()): string {
  workflowSeq += 1;
  return `wf-${now.toString(36)}-${workflowSeq.toString(36)}`;
}

/** Placeholder names: letter/underscore first, then word chars, dots, dashes. */
export const PLACEHOLDER_NAME_RE = /^[A-Za-z_][A-Za-z0-9_.\-]*$/;

export interface PlaceholderOccurrence {
  name: string;
  /** Index of the opening `{{` in the source text. */
  index: number;
  raw: string;
}

/** All well-formed `{{name}}` occurrences, in order. Malformed or unclosed
 *  markers are reported by `validateWorkflow`, not returned here. */
export function extractPlaceholders(text: string): PlaceholderOccurrence[] {
  const out: PlaceholderOccurrence[] = [];
  const re = /\{\{\s*([^{}]*?)\s*\}\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    out.push({ name: m[1].trim(), index: m.index, raw: m[0] });
  }
  return out;
}

export function listPlaceholderNames(texts: readonly string[]): string[] {
  const seen = new Set<string>();
  const ordered: string[] = [];
  for (const t of texts) {
    for (const p of extractPlaceholders(t)) {
      if (!seen.has(p.name)) {
        seen.add(p.name);
        ordered.push(p.name);
      }
    }
  }
  return ordered;
}

export type WorkflowIssueCode =
  | "empty-name"
  | "empty-prompt-sequence"
  | "empty-prompt"
  | "invalid-placeholder-name"
  | "unclosed-placeholder"
  | "unknown-variable"
  | "missing-required-value"
  | "unused-variable-def"
  | "duplicate-variable-def"
  | "duplicate-binding-id"
  | "empty-binding-path"
  | "binding-path-escapes-root"
  | "empty-binding-label";

export interface WorkflowIssue {
  code: WorkflowIssueCode;
  severity: "error" | "warning";
  message: string;
  /** Variable or binding the issue refers to, when applicable. */
  subject: string | null;
}

function placeholderSyntaxIssues(fieldLabel: string, text: string, issues: WorkflowIssue[]): void {
  for (const p of extractPlaceholders(text)) {
    if (!PLACEHOLDER_NAME_RE.test(p.name)) {
      issues.push({
        code: "invalid-placeholder-name",
        severity: "error",
        message: `${fieldLabel} contains an invalid placeholder name "${p.name}".`,
        subject: p.name || null,
      });
    }
  }
  // Any `{{` not consumed by a well-formed occurrence is stray/unclosed.
  const withoutValid = text.replace(/\{\{\s*[^{}]*?\}\}/g, "");
  if (withoutValid.includes("{{") || withoutValid.includes("}}")) {
    issues.push({
      code: "unclosed-placeholder",
      severity: "error",
      message: `${fieldLabel} contains an unclosed or stray placeholder marker.`,
      subject: null,
    });
  }
}

export interface ValidateWorkflowOptions {
  /** Values the caller intends to supply for this run. */
  values?: Readonly<Record<string, string>>;
  /** When values are supplied, also check required-variable coverage. */
  checkValues?: boolean;
}

export function validateWorkflow(
  workflow: PersonalWorkflow,
  options: ValidateWorkflowOptions = {},
): WorkflowIssue[] {
  const issues: WorkflowIssue[] = [];
  if (!workflow.name.trim()) {
    issues.push({ code: "empty-name", severity: "error", message: "Workflow name is empty.", subject: null });
  }
  if (workflow.promptSequence.length === 0) {
    issues.push({
      code: "empty-prompt-sequence",
      severity: "error",
      message: "Workflow has no prompt steps.",
      subject: null,
    });
  }
  workflow.promptSequence.forEach((prompt, i) => {
    if (!prompt.trim()) {
      issues.push({
        code: "empty-prompt",
        severity: "error",
        message: `Prompt step ${i + 1} is empty.`,
        subject: String(i),
      });
    }
    placeholderSyntaxIssues(`Prompt step ${i + 1}`, prompt, issues);
  });
  placeholderSyntaxIssues("Project instructions", workflow.projectInstructions, issues);

  const defNames = new Set<string>();
  for (const def of workflow.variableDefs) {
    if (!PLACEHOLDER_NAME_RE.test(def.name)) {
      issues.push({
        code: "invalid-placeholder-name",
        severity: "error",
        message: `Variable definition "${def.name}" is not a valid placeholder name.`,
        subject: def.name,
      });
    }
    if (defNames.has(def.name)) {
      issues.push({
        code: "duplicate-variable-def",
        severity: "error",
        message: `Variable "${def.name}" is defined more than once.`,
        subject: def.name,
      });
    }
    defNames.add(def.name);
  }

  const usedNames = listPlaceholderNames([...workflow.promptSequence, workflow.projectInstructions]);
  const hasDefs = workflow.variableDefs.length > 0;
  for (const name of usedNames) {
    if (!PLACEHOLDER_NAME_RE.test(name)) continue; // already reported
    if (hasDefs && !defNames.has(name)) {
      issues.push({
        code: "unknown-variable",
        severity: "error",
        message: `Placeholder {{${name}}} has no variable definition.`,
        subject: name,
      });
    }
  }
  for (const def of workflow.variableDefs) {
    if (!usedNames.includes(def.name)) {
      issues.push({
        code: "unused-variable-def",
        severity: "warning",
        message: `Variable "${def.name}" is defined but never used.`,
        subject: def.name,
      });
    }
  }

  if (options.checkValues) {
    const values = options.values ?? {};
    for (const name of usedNames) {
      if (!PLACEHOLDER_NAME_RE.test(name)) continue;
      const def = workflow.variableDefs.find((d) => d.name === name);
      const supplied = values[name];
      const hasValue = typeof supplied === "string" && supplied.length > 0;
      const hasDefault = typeof def?.defaultValue === "string" && def.defaultValue.length > 0;
      const required = def ? def.required : true;
      if (required && !hasValue && !hasDefault) {
        issues.push({
          code: "missing-required-value",
          severity: "error",
          message: `No value supplied for required placeholder {{${name}}}.`,
          subject: name,
        });
      }
    }
  }

  const bindingIds = new Set<string>();
  for (const b of workflow.sourceBindings) {
    if (bindingIds.has(b.id)) {
      issues.push({
        code: "duplicate-binding-id",
        severity: "error",
        message: `Source binding id "${b.id}" is used more than once.`,
        subject: b.id,
      });
    }
    bindingIds.add(b.id);
    if (!b.label.trim()) {
      issues.push({
        code: "empty-binding-label",
        severity: "error",
        message: `Source binding "${b.id}" has no label.`,
        subject: b.id,
      });
    }
    if (!b.path.trim()) {
      issues.push({
        code: "empty-binding-path",
        severity: "error",
        message: `Source binding "${b.id}" has no local path.`,
        subject: b.id,
      });
    } else if (b.path.split(/[\\/]/).some((seg) => seg === "..")) {
      issues.push({
        code: "binding-path-escapes-root",
        severity: "error",
        message: `Source binding "${b.id}" path contains a ".." segment and escapes its root.`,
        subject: b.id,
      });
    }
  }
  return issues;
}

export function hasWorkflowErrors(issues: readonly WorkflowIssue[]): boolean {
  return issues.some((i) => i.severity === "error");
}

/** Trim/copy a workflow definition into normalized stored form. */
export function createWorkflow(input: CreateWorkflowInput): PersonalWorkflow {
  const now = input.now ?? Date.now();
  return {
    id: input.id ?? makeWorkflowId(now),
    name: input.name.trim(),
    description: (input.description ?? "").trim(),
    promptSequence: input.promptSequence.map((p) => p.trim()).filter((p) => p.length > 0),
    projectInstructions: (input.projectInstructions ?? "").trim(),
    variableDefs: (input.variableDefs ?? []).map((d) => ({
      name: d.name.trim(),
      required: d.required,
      ...(typeof d.defaultValue === "string" ? { defaultValue: d.defaultValue } : {}),
      ...(typeof d.description === "string" ? { description: d.description } : {}),
    })),
    sourceBindings: (input.sourceBindings ?? []).map((b) => ({
      id: b.id,
      label: b.label.trim(),
      kind: b.kind,
      path: b.path.trim(),
      projectId: b.projectId ?? null,
      required: b.required,
    })),
    createdAtMs: now,
    updatedAtMs: now,
  };
}

export interface WorkflowPreview {
  /** True only when every placeholder resolved and there are no errors. */
  ok: boolean;
  issues: WorkflowIssue[];
  resolvedPrompts: string[];
  resolvedProjectInstructions: string;
  /** Placeholders still present after substitution (never silently dropped). */
  unresolvedPlaceholders: string[];
  missingRequired: string[];
}

/**
 * Resolve a workflow into the exact prompts a run would send — for preview
 * only. Single-pass substitution: supplied values are inserted literally and
 * are never re-scanned for placeholders.
 */
export function resolveWorkflowPreview(
  workflow: PersonalWorkflow,
  values: Readonly<Record<string, string>> = {},
): WorkflowPreview {
  const issues = validateWorkflow(workflow, { values, checkValues: true });
  const unresolved = new Set<string>();

  const resolveText = (text: string): string =>
    text.replace(/\{\{\s*([^{}]*?)\s*\}\}/g, (raw, inner: string) => {
      const name = inner.trim();
      if (!PLACEHOLDER_NAME_RE.test(name)) return raw;
      const supplied = values[name];
      if (typeof supplied === "string" && supplied.length > 0) return supplied;
      const def = workflow.variableDefs.find((d) => d.name === name);
      if (def && typeof def.defaultValue === "string" && def.defaultValue.length > 0) {
        return def.defaultValue;
      }
      unresolved.add(name);
      return raw; // keep the marker visible; preview will report ok=false
    });

  const resolvedPrompts = workflow.promptSequence.map(resolveText);
  const resolvedProjectInstructions = resolveText(workflow.projectInstructions);
  const unresolvedPlaceholders = [...unresolved];
  const missingRequired = issues
    .filter((i) => i.code === "missing-required-value")
    .map((i) => i.subject ?? "")
    .filter((s) => s.length > 0);

  return {
    ok: !hasWorkflowErrors(issues) && unresolvedPlaceholders.length === 0,
    issues,
    resolvedPrompts,
    resolvedProjectInstructions,
    unresolvedPlaceholders,
    missingRequired,
  };
}

// --- Overwrite protection for re-runs against fresh local files -----------

/** Facts about one intended output file, supplied by the caller (the only
 *  place allowed to stat/read files). Hashes are content hashes as computed
 *  by the caller; `null` means "unknown". */
export interface WorkflowOutputPlan {
  path: string;
  exists: boolean;
  existingHash: string | null;
  /** Hash this workflow last wrote to this path (null = never / unknown). */
  lastRunHash: string | null;
}

export type WorkflowOverwritePolicy =
  | "never-overwrite"
  | "only-if-unmodified-since-last-run"
  | "allow-overwrite";

export type WorkflowOutputAction =
  | "create"
  | "overwrite-unmodified"
  | "overwrite-allowed"
  | "blocked-exists"
  | "blocked-modified"
  | "blocked-unknown-provenance";

export interface WorkflowOutputCheck {
  path: string;
  action: WorkflowOutputAction;
  reason: string;
}

export interface WorkflowOverwriteAssessment {
  decision: "allow" | "block";
  policy: WorkflowOverwritePolicy;
  checks: WorkflowOutputCheck[];
}

/**
 * Decide whether a re-run may write its outputs. Default-safe policy
 * `only-if-unmodified-since-last-run` lets a weekly report overwrite last
 * week's file only when nobody edited it since the workflow wrote it;
 * a hand-edited or mysteriously-provenance file blocks the run instead of
 * being clobbered.
 */
export function assessWorkflowOutputs(
  plans: readonly WorkflowOutputPlan[],
  policy: WorkflowOverwritePolicy = "only-if-unmodified-since-last-run",
): WorkflowOverwriteAssessment {
  const checks: WorkflowOutputCheck[] = plans.map((p) => {
    if (!p.exists) {
      return { path: p.path, action: "create", reason: "Output does not exist yet." };
    }
    if (policy === "never-overwrite") {
      return { path: p.path, action: "blocked-exists", reason: "Output already exists and the policy forbids overwriting." };
    }
    if (policy === "allow-overwrite") {
      return { path: p.path, action: "overwrite-allowed", reason: "Output exists; the caller explicitly allows overwriting." };
    }
    // only-if-unmodified-since-last-run
    if (p.lastRunHash === null) {
      return {
        path: p.path,
        action: "blocked-unknown-provenance",
        reason: "Output exists but was not recorded as written by a previous run; refusing to clobber it.",
      };
    }
    if (p.existingHash !== null && p.existingHash === p.lastRunHash) {
      return {
        path: p.path,
        action: "overwrite-unmodified",
        reason: "Output is unchanged since the last run wrote it.",
      };
    }
    return {
      path: p.path,
      action: "blocked-modified",
      reason: "Output was modified since the last run wrote it; refusing to overwrite local edits.",
    };
  });
  return {
    decision: checks.some((c) => c.action.startsWith("blocked")) ? "block" : "allow",
    policy,
    checks,
  };
}

/** First free variant of `path` (`report.md` -> `report-2.md` -> …) using a
 *  caller-supplied existence predicate. Pure given the predicate. */
export function nextUniqueOutputPath(path: string, exists: (candidate: string) => boolean): string {
  if (!exists(path)) return path;
  const slash = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const dir = slash >= 0 ? path.slice(0, slash + 1) : "";
  const base = slash >= 0 ? path.slice(slash + 1) : path;
  const dot = base.lastIndexOf(".");
  const stem = dot > 0 ? base.slice(0, dot) : base;
  const ext = dot > 0 ? base.slice(dot) : "";
  for (let n = 2; n <= 9999; n += 1) {
    const candidate = `${dir}${stem}-${n}${ext}`;
    if (!exists(candidate)) return candidate;
  }
  return `${dir}${stem}-10000${ext}`;
}

export interface WorkflowRunPlan {
  preview: WorkflowPreview;
  overwrite: WorkflowOverwriteAssessment;
  /** Ready to run only when the preview resolves AND outputs may be written. */
  ready: boolean;
}

export function buildWorkflowRunPlan(
  workflow: PersonalWorkflow,
  values: Readonly<Record<string, string>>,
  outputPlans: readonly WorkflowOutputPlan[],
  policy: WorkflowOverwritePolicy = "only-if-unmodified-since-last-run",
): WorkflowRunPlan {
  const preview = resolveWorkflowPreview(workflow, values);
  const overwrite = assessWorkflowOutputs(outputPlans, policy);
  return { preview, overwrite, ready: preview.ok && overwrite.decision === "allow" };
}

// ---------------------------------------------------------------------------
// F02 — Background tasks & schedules
// ---------------------------------------------------------------------------

export type ScheduleKind = "once" | "daily" | "weekly" | "interval";

export interface BackgroundSchedule {
  kind: ScheduleKind;
  /** Explicit IANA timezone, e.g. "America/New_York". Never inferred. */
  timezone: string;
  /** "HH:mm" wall-clock time in `timezone` (daily/weekly). */
  timeOfDay?: string;
  /** 0=Sunday … 6=Saturday in `timezone` (weekly). */
  weekdays?: readonly number[];
  /** Epoch ms of the single run (once). */
  runAtMs?: number;
  /** Anchor epoch ms + spacing for interval schedules. */
  anchorMs?: number;
  intervalMinutes?: number;
}

export interface BackgroundTaskDef {
  id: string;
  label: string;
  workflowId: string | null;
  schedule: BackgroundSchedule;
  missedRunPolicy: MissedRunPolicy;
  maxAttempts: number;
}

export type MissedRunPolicy = "run_once" | "skip" | "ask";

// --- Timezone helpers (Intl-based, DST-safe) --------------------------------

interface ZonedParts {
  year: number;
  month: number; // 1-12
  day: number; // 1-31
  hour: number; // 0-23
  minute: number;
  second: number;
  weekday: number; // 0=Sunday, computed from the calendar date
}

function zonedParts(timezone: string, utcMs: number): ZonedParts {
  const fmt = new Intl.DateTimeFormat("en-US", {
    timeZone: timezone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hourCycle: "h23",
  });
  const parts: Record<string, string> = {};
  for (const p of fmt.formatToParts(new Date(utcMs))) {
    if (p.type !== "literal") parts[p.type] = p.value;
  }
  const year = Number(parts.year);
  const month = Number(parts.month);
  const day = Number(parts.day);
  const weekday = new Date(Date.UTC(year, month - 1, day)).getUTCDay();
  return {
    year,
    month,
    day,
    hour: Number(parts.hour) % 24,
    minute: Number(parts.minute),
    second: Number(parts.second),
    weekday,
  };
}

/** Offset (wall − UTC) in ms for `timezone` at instant `utcMs`. */
function timeZoneOffsetMs(timezone: string, utcMs: number): number {
  const p = zonedParts(timezone, utcMs);
  const asUtc = Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute, p.second);
  return asUtc - Math.floor(utcMs / 1000) * 1000;
}

function sameWall(a: Omit<ZonedParts, "weekday">, b: Omit<ZonedParts, "weekday">): boolean {
  return (
    a.year === b.year && a.month === b.month && a.day === b.day &&
    a.hour === b.hour && a.minute === b.minute && a.second === b.second
  );
}

type WallTime = { year: number; month: number; day: number; hour: number; minute: number; second: number };

/** One bounded offset-iteration attempt; `matched` is false inside a DST gap. */
function tryWallTimeToUtcMs(wanted: WallTime, timezone: string): { utcMs: number; matched: boolean } {
  let guess = Date.UTC(wanted.year, wanted.month - 1, wanted.day, wanted.hour, wanted.minute, wanted.second);
  for (let i = 0; i < 4; i += 1) {
    const utc = guess - timeZoneOffsetMs(timezone, guess);
    guess = utc;
    if (sameWall(zonedParts(timezone, utc), wanted)) return { utcMs: utc, matched: true };
  }
  return { utcMs: guess, matched: false };
}

/**
 * Convert a wall-clock time in `timezone` to a UTC epoch ms.
 * Nonexistent times (spring-forward gap) advance to the first valid wall
 * time after the gap; ambiguous times (fall-back) use the earlier instant.
 * The gap search steps the wall clock (never recurses), bounded at 48h so
 * even a skipped calendar day terminates.
 */
export function zonedWallTimeToUtcMs(
  wall: { year: number; month: number; day: number; hour?: number; minute?: number; second?: number },
  timezone: string,
): number {
  const wanted: WallTime = {
    year: wall.year,
    month: wall.month,
    day: wall.day,
    hour: wall.hour ?? 0,
    minute: wall.minute ?? 0,
    second: wall.second ?? 0,
  };
  const direct = tryWallTimeToUtcMs(wanted, timezone);
  if (direct.matched) return direct.utcMs;
  for (let step = 1; step <= 48; step += 1) {
    const shiftedDate = new Date(
      Date.UTC(wanted.year, wanted.month - 1, wanted.day, wanted.hour + step, wanted.minute, wanted.second),
    );
    const shifted: WallTime = {
      year: shiftedDate.getUTCFullYear(),
      month: shiftedDate.getUTCMonth() + 1,
      day: shiftedDate.getUTCDate(),
      hour: shiftedDate.getUTCHours(),
      minute: shiftedDate.getUTCMinutes(),
      second: shiftedDate.getUTCSeconds(),
    };
    const attempt = tryWallTimeToUtcMs(shifted, timezone);
    if (attempt.matched) return attempt.utcMs;
  }
  return direct.utcMs;
}

function parseTimeOfDay(timeOfDay: string | undefined): { hour: number; minute: number } {
  if (!timeOfDay) return { hour: 9, minute: 0 };
  const m = /^(\d{1,2}):(\d{2})$/.exec(timeOfDay.trim());
  if (!m) return { hour: 9, minute: 0 };
  const hour = Math.min(23, Math.max(0, Number(m[1])));
  const minute = Math.min(59, Math.max(0, Number(m[2])));
  return { hour, minute };
}

/** Add calendar days to a zoned date (calendar arithmetic, DST-safe). */
function addCalendarDays(
  date: { year: number; month: number; day: number },
  days: number,
): { year: number; month: number; day: number } {
  const d = new Date(Date.UTC(date.year, date.month - 1, date.day + days));
  return { year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate() };
}

export function isValidTimeZone(timezone: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: timezone });
    return timezone.trim().length > 0;
  } catch {
    return false;
  }
}

/** Next scheduled run strictly after `afterMs`, or null (past `once`). */
export function nextScheduledRunMs(schedule: BackgroundSchedule, afterMs: number): number | null {
  if (!isValidTimeZone(schedule.timezone)) return null;
  switch (schedule.kind) {
    case "once":
      return typeof schedule.runAtMs === "number" && schedule.runAtMs > afterMs ? schedule.runAtMs : null;
    case "interval": {
      const anchor = schedule.anchorMs ?? afterMs;
      const step = Math.max(1, Math.floor(schedule.intervalMinutes ?? 0)) * 60_000;
      if (!(step > 0)) return null;
      if (anchor > afterMs) return anchor;
      const k = Math.floor((afterMs - anchor) / step) + 1;
      return anchor + k * step;
    }
    case "daily":
    case "weekly": {
      const { hour, minute } = parseTimeOfDay(schedule.timeOfDay);
      const here = zonedParts(schedule.timezone, afterMs);
      const wantedWeekdays =
        schedule.kind === "weekly" && schedule.weekdays && schedule.weekdays.length > 0
          ? new Set(schedule.weekdays)
          : null;
      for (let delta = 0; delta <= 8; delta += 1) {
        const date = addCalendarDays(here, delta);
        if (wantedWeekdays) {
          const wd = new Date(Date.UTC(date.year, date.month - 1, date.day)).getUTCDay();
          if (!wantedWeekdays.has(wd)) continue;
        }
        const candidate = zonedWallTimeToUtcMs({ ...date, hour, minute }, schedule.timezone);
        if (candidate > afterMs) return candidate;
        if (schedule.kind === "daily") {
          const tomorrow = addCalendarDays(here, 1);
          return zonedWallTimeToUtcMs({ ...tomorrow, hour, minute }, schedule.timezone);
        }
      }
      return null;
    }
  }
}

/** Last scheduled run at or before `beforeMs`, or null. */
export function lastScheduledRunMs(schedule: BackgroundSchedule, beforeMs: number): number | null {
  if (!isValidTimeZone(schedule.timezone)) return null;
  switch (schedule.kind) {
    case "once":
      return typeof schedule.runAtMs === "number" && schedule.runAtMs <= beforeMs ? schedule.runAtMs : null;
    case "interval": {
      const anchor = schedule.anchorMs ?? beforeMs;
      const step = Math.max(1, Math.floor(schedule.intervalMinutes ?? 0)) * 60_000;
      if (!(step > 0) || beforeMs < anchor) return null;
      const k = Math.floor((beforeMs - anchor) / step);
      return anchor + k * step;
    }
    case "daily":
    case "weekly": {
      const { hour, minute } = parseTimeOfDay(schedule.timeOfDay);
      const here = zonedParts(schedule.timezone, beforeMs);
      const wantedWeekdays =
        schedule.kind === "weekly" && schedule.weekdays && schedule.weekdays.length > 0
          ? new Set(schedule.weekdays)
          : null;
      for (let delta = 0; delta <= 8; delta += 1) {
        const date = addCalendarDays(here, -delta);
        if (wantedWeekdays) {
          const wd = new Date(Date.UTC(date.year, date.month - 1, date.day)).getUTCDay();
          if (!wantedWeekdays.has(wd)) continue;
        }
        const candidate = zonedWallTimeToUtcMs({ ...date, hour, minute }, schedule.timezone);
        if (candidate <= beforeMs) return candidate;
      }
      return null;
    }
  }
}

export interface MissedRunAssessment {
  decision: "none" | "run_once" | "skip" | "ask";
  missedCount: number;
  /** Missed scheduled instants, oldest first, capped at the scan limit. */
  missedScheduledMs: number[];
  missedScanCapped: boolean;
  /** For `run_once`: the single latest missed run to execute now. */
  dueRunMs: number | null;
  /** Watermark the caller should persist so these runs are not re-assessed. */
  advanceHandledThroughMs: number;
}

export const MISSED_RUN_SCAN_CAP = 366;

/**
 * Assess runs that were due after `handledThroughMs` (the last run the
 * caller already completed or accounted for) up to `nowMs`.
 * - `run_once`: execute exactly the most recent missed run, once.
 * - `skip`: execute none; advance the watermark past `nowMs`.
 * - `ask`: execute none yet; the UI asks the user (watermark still advances
 *   only if the caller chooses — returned value is `handledThroughMs`).
 */
export function assessMissedRuns(
  schedule: BackgroundSchedule,
  input: { handledThroughMs: number; nowMs: number; policy: MissedRunPolicy },
): MissedRunAssessment {
  const missed: number[] = [];
  let cursor = input.handledThroughMs;
  let capped = false;
  for (;;) {
    const next = nextScheduledRunMs(schedule, cursor);
    if (next === null || next > input.nowMs) break;
    if (missed.length >= MISSED_RUN_SCAN_CAP) {
      capped = true;
      break;
    }
    missed.push(next);
    cursor = next;
  }
  if (missed.length === 0) {
    return {
      decision: "none",
      missedCount: 0,
      missedScheduledMs: [],
      missedScanCapped: false,
      dueRunMs: null,
      advanceHandledThroughMs: input.handledThroughMs,
    };
  }
  const latest = missed[missed.length - 1];
  switch (input.policy) {
    case "run_once":
      return {
        decision: "run_once",
        missedCount: missed.length,
        missedScheduledMs: missed,
        missedScanCapped: capped,
        dueRunMs: latest,
        advanceHandledThroughMs: input.nowMs,
      };
    case "skip":
      return {
        decision: "skip",
        missedCount: missed.length,
        missedScheduledMs: missed,
        missedScanCapped: capped,
        dueRunMs: null,
        advanceHandledThroughMs: input.nowMs,
      };
    case "ask":
      return {
        decision: "ask",
        missedCount: missed.length,
        missedScheduledMs: missed,
        missedScanCapped: capped,
        dueRunMs: null,
        advanceHandledThroughMs: input.handledThroughMs,
      };
  }
}

/** Stable duplicate-suppression key for one scheduled slot of one task. */
export function makeRunDeduplicationKey(input: {
  taskId: string;
  scheduledForMs: number;
  payloadHash?: string;
}): string {
  const safeTask = input.taskId.replace(/[^A-Za-z0-9_.\-]/g, "_") || "task";
  const hash = input.payloadHash ? `:${input.payloadHash.replace(/[^A-Za-z0-9_.\-]/g, "_")}` : "";
  return `${safeTask}:${Math.floor(input.scheduledForMs)}${hash}`;
}

export function isDuplicateRunKey(existingKeys: ReadonlySet<string> | readonly string[], key: string): boolean {
  return typeof (existingKeys as ReadonlySet<string>).has === "function"
    ? (existingKeys as ReadonlySet<string>).has(key)
    : (existingKeys as readonly string[]).includes(key);
}

export interface ScheduleSummary {
  timezone: string;
  timezoneValid: boolean;
  kind: ScheduleKind;
  nextRunMs: number | null;
  nextRunIso: string | null;
  lastScheduledMs: number | null;
  label: string;
}

export function summarizeSchedule(schedule: BackgroundSchedule, nowMs: number): ScheduleSummary {
  const valid = isValidTimeZone(schedule.timezone);
  const next = nextScheduledRunMs(schedule, nowMs);
  const last = lastScheduledRunMs(schedule, nowMs);
  const { hour, minute } = parseTimeOfDay(schedule.timeOfDay);
  const hhmm = `${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}`;
  let cadence: string;
  switch (schedule.kind) {
    case "once":
      cadence = schedule.runAtMs ? `Once at ${new Date(schedule.runAtMs).toISOString()}` : "Once (no time set)";
      break;
    case "daily":
      cadence = `Daily at ${hhmm}`;
      break;
    case "weekly": {
      const days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
      const list = (schedule.weekdays ?? []).map((d) => days[d] ?? String(d)).join(", ");
      cadence = `Weekly (${list || "no day"}) at ${hhmm}`;
      break;
    }
    case "interval":
      cadence = `Every ${schedule.intervalMinutes ?? 0} min`;
      break;
  }
  return {
    timezone: schedule.timezone,
    timezoneValid: valid,
    kind: schedule.kind,
    nextRunMs: next,
    nextRunIso: next === null ? null : new Date(next).toISOString(),
    lastScheduledMs: last,
    label: valid
      ? `${cadence} (${schedule.timezone})`
      : `${cadence} (invalid timezone "${schedule.timezone}")`,
  };
}

// --- Run state machine: retry / cancel ---------------------------------------

export type BackgroundRunStatus =
  | "queued"
  | "scheduled"
  | "running"
  | "retry-wait"
  | "succeeded"
  | "failed"
  | "cancelled"
  | "skipped";

export type BackgroundRunEvent = "start" | "succeed" | "fail" | "cancel" | "skip";

export interface BackgroundRun {
  id: string;
  taskId: string;
  scheduledForMs: number;
  status: BackgroundRunStatus;
  attempt: number;
  maxAttempts: number;
  createdAtMs: number;
  startedAtMs: number | null;
  finishedAtMs: number | null;
  nextRetryAtMs: number | null;
  lastError: string | null;
  dedupeKey: string;
}

export function createBackgroundRun(input: {
  id: string;
  taskId: string;
  scheduledForMs: number;
  maxAttempts?: number;
  payloadHash?: string;
  now?: number;
}): BackgroundRun {
  const now = input.now ?? Date.now();
  const maxAttempts = Math.max(1, Math.floor(input.maxAttempts ?? 3));
  return {
    id: input.id,
    taskId: input.taskId,
    scheduledForMs: input.scheduledForMs,
    status: "queued",
    attempt: 0,
    maxAttempts,
    createdAtMs: now,
    startedAtMs: null,
    finishedAtMs: null,
    nextRetryAtMs: null,
    lastError: null,
    dedupeKey: makeRunDeduplicationKey({
      taskId: input.taskId,
      scheduledForMs: input.scheduledForMs,
      payloadHash: input.payloadHash,
    }),
  };
}

/** Deterministic exponential backoff (no random jitter): base, 2×, 4×, … capped. */
export function computeRetryDelayMs(
  attempt: number,
  options: { baseDelayMs?: number; maxDelayMs?: number } = {},
): number {
  const base = Math.max(1, Math.floor(options.baseDelayMs ?? 30_000));
  const cap = Math.max(base, Math.floor(options.maxDelayMs ?? 15 * 60_000));
  const exp = Math.min(20, Math.max(0, Math.floor(attempt) - 1));
  return Math.min(cap, base * 2 ** exp);
}

export interface RunTransitionResult {
  run: BackgroundRun;
  transitioned: boolean;
  reason: string | null;
}

const TERMINAL_RUN_STATUSES: ReadonlySet<BackgroundRunStatus> = new Set([
  "succeeded",
  "failed",
  "cancelled",
  "skipped",
]);

export function transitionBackgroundRun(
  run: BackgroundRun,
  event: BackgroundRunEvent,
  now: number,
  options: { error?: string } = {},
): RunTransitionResult {
  const invalid = (reason: string): RunTransitionResult => ({ run, transitioned: false, reason });
  if (TERMINAL_RUN_STATUSES.has(run.status)) {
    return invalid(`Run is already ${run.status}; no further transitions are allowed.`);
  }
  switch (event) {
    case "start": {
      if (run.status !== "queued" && run.status !== "scheduled" && run.status !== "retry-wait") {
        return invalid(`Cannot start a ${run.status} run.`);
      }
      if (run.status === "retry-wait" && run.nextRetryAtMs !== null && now < run.nextRetryAtMs) {
        return invalid("Run is waiting for its retry time.");
      }
      return {
        run: { ...run, status: "running", attempt: run.attempt + 1, startedAtMs: now, nextRetryAtMs: null },
        transitioned: true,
        reason: null,
      };
    }
    case "succeed": {
      if (run.status !== "running") return invalid(`Cannot succeed a ${run.status} run.`);
      return {
        run: { ...run, status: "succeeded", finishedAtMs: now, lastError: null, nextRetryAtMs: null },
        transitioned: true,
        reason: null,
      };
    }
    case "fail": {
      if (run.status !== "running") return invalid(`Cannot fail a ${run.status} run.`);
      const error = options.error ?? "Run failed.";
      if (run.attempt < run.maxAttempts) {
        return {
          run: {
            ...run,
            status: "retry-wait",
            lastError: error,
            nextRetryAtMs: now + computeRetryDelayMs(run.attempt),
          },
          transitioned: true,
          reason: null,
        };
      }
      return {
        run: { ...run, status: "failed", finishedAtMs: now, lastError: error, nextRetryAtMs: null },
        transitioned: true,
        reason: null,
      };
    }
    case "cancel": {
      if (run.status === "running" || run.status === "queued" || run.status === "scheduled" || run.status === "retry-wait") {
        return {
          run: { ...run, status: "cancelled", finishedAtMs: now, nextRetryAtMs: null },
          transitioned: true,
          reason: null,
        };
      }
      return invalid(`Cannot cancel a ${run.status} run.`);
    }
    case "skip": {
      if (run.status === "queued" || run.status === "scheduled") {
        return {
          run: { ...run, status: "skipped", finishedAtMs: now },
          transitioned: true,
          reason: null,
        };
      }
      return invalid(`Cannot skip a ${run.status} run.`);
    }
  }
}

// --- Private notification previews ------------------------------------------

const REDACTED = "[redacted]";

/**
 * Redact secrets and private paths from a notification preview.
 * Order matters: credential assignments first, then bearer/basic tokens,
 * then e-mail addresses and home-directory paths, then long opaque tokens.
 * Deterministic and total — safe to call on any string.
 */
export function redactSensitiveText(text: string, options: { maxLength?: number } = {}): string {
  let out = text;
  // key=value / key: value credential assignments
  out = out.replace(
    /\b(password|passwd|secret|api[_-]?key|access[_-]?token|auth[_-]?token|bearer|token)\b\s*[:=]\s*\S+/gi,
    (_m, key: string) => `${key}=${REDACTED}`,
  );
  // Bearer <token> / Basic <base64>
  out = out.replace(/\bBearer\s+\S+/gi, `Bearer ${REDACTED}`);
  out = out.replace(/\bBasic\s+[A-Za-z0-9+/=]{8,}/gi, `Basic ${REDACTED}`);
  // sk-… / ghp_… style keys
  out = out.replace(/\b(?:sk|rk)-[A-Za-z0-9\-_]{8,}/g, REDACTED);
  out = out.replace(/\bgh[pousr]_[A-Za-z0-9]{8,}\b/g, REDACTED);
  // e-mail addresses
  out = out.replace(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, REDACTED);
  // Windows user paths and POSIX home paths
  out = out.replace(/[A-Za-z]:\\Users\\[^\\\s]+(?:\\[^\s]*)?/g, REDACTED);
  out = out.replace(/\/(?:Users|home)\/[^/\s]+\/[^\s]*/g, REDACTED);
  out = out.replace(/~\/[^\s]*/g, REDACTED);
  // Long opaque hex/base64-ish tokens (likely secrets, never prose)
  out = out.replace(/\b[A-Fa-f0-9]{32,}\b/g, REDACTED);
  const max = options.maxLength ?? 160;
  if (max > 0 && out.length > max) {
    out = `${out.slice(0, Math.max(0, max - 1)).trimEnd()}…`;
  }
  return out;
}

export interface PrivateNotificationPreview {
  title: string;
  body: string;
  /** False when the caller chose to hide preview content entirely. */
  contentShown: boolean;
}

export const HIDDEN_NOTIFICATION_BODY = "Open Kotoba to view details.";

/**
 * Build a notification preview that cannot leak private content:
 * with `showContent: false` both fields are generic and contain nothing
 * from the input; otherwise both fields are still redacted.
 */
export function buildPrivateNotificationPreview(
  input: { title: string; body: string },
  options: { showContent: boolean; maxLength?: number },
): PrivateNotificationPreview {
  if (!options.showContent) {
    return { title: "Kotoba", body: HIDDEN_NOTIFICATION_BODY, contentShown: false };
  }
  return {
    title: redactSensitiveText(input.title, { maxLength: options.maxLength ?? 80 }),
    body: redactSensitiveText(input.body, { maxLength: options.maxLength ?? 160 }),
    contentShown: true,
  };
}
