/**
 * Pure foundations for ROADMAP Phase 6 F03 (optional encrypted Kotoba sync)
 * and F04 (mobile capture inbox).
 *
 * Kept free of React / Tauri / Zustand / DOM imports so it can be tested
 * directly by `scripts/test-phase6.mjs`. Nothing here performs network I/O,
 * cryptography, or storage: callers supply records, device/key facts and
 * hashes; these helpers decide eligibility, merge deterministically, and
 * manage queue state. Encryption (at rest / in transit) is a property of
 * the transport the caller wires in — `SYNC_DESIGN` below pins the policy
 * that wiring must honour.
 *
 * Hard rules encoded here
 * - Sync is opt-in and Kotoba-only. Credentials and temporary sessions are
 *   categorically excluded — they can never become sync-eligible records,
 *   even if a caller asks. Third-party account connectors are a separate
 *   system and are not represented by capture items at all.
 * - A concurrent offline edit is never silently dropped: divergence keeps
 *   the losing side in a preserved conflict copy (see `mergeThreeWay`).
 * - With sync disabled (or blocked), the app remains fully usable on this
 *   device: local use is never gated on enrolment, key state, or sync
 *   device trust/revocation.
 * - Mobile captures carry an explicit inbox/project target. There is no
 *   implicit "current project" guessing.
 */

// ---------------------------------------------------------------------------
// F03 — Opt-in Kotoba-only sync: eligibility, key recovery, devices
// ---------------------------------------------------------------------------

export const SYNC_DESIGN = {
  /** Sync is off until the user enrols a device. */
  optInDefault: false,
  /** Transport must encrypt record payloads end-to-end (Kotoba-to-Kotoba). */
  payloadsEncrypted: true,
  /** Credentials and temporary sessions are never synced, by construction. */
  excludedCategories: ["credentials", "temporary-session"] as readonly string[],
} as const;

export type SyncRecordCategory =
  | "project"
  | "conversation"
  | "note"
  | "workflow"
  | "background-task"
  | "inbox-item"
  | "nonsecret-settings"
  | string;

export interface SyncableRecordMeta {
  id: string;
  kind: string;
  category: string;
  containsCredentials?: boolean;
  isTemporarySession?: boolean;
  /** True when the payload is already end-to-end encrypted at rest. */
  encrypted?: boolean;
}

export type SyncExclusionReason =
  | "credential"
  | "temporary-session"
  | "excluded-category"
  | "unknown-category";

export interface SyncExclusion {
  recordId: string;
  reason: SyncExclusionReason;
  message: string;
}

const SYNC_ELIGIBLE_CATEGORIES: ReadonlySet<string> = new Set([
  "project",
  "conversation",
  "note",
  "workflow",
  "background-task",
  "inbox-item",
  "nonsecret-settings",
]);

/**
 * Decide whether one record may ever leave this device through Kotoba sync.
 * Deny-by-default: unknown categories are excluded, credential-bearing or
 * temporary-session flags always win over an innocent-looking category.
 */
export function classifySyncEligibility(meta: SyncableRecordMeta): {
  eligible: boolean;
  reason: SyncExclusionReason | null;
} {
  if (meta.containsCredentials || meta.category === "credentials" || meta.kind === "credential") {
    return { eligible: false, reason: "credential" };
  }
  if (
    meta.isTemporarySession ||
    meta.category === "temporary-session" ||
    meta.kind === "temporary-session" ||
    meta.kind === "session"
  ) {
    return { eligible: false, reason: "temporary-session" };
  }
  if (SYNC_DESIGN.excludedCategories.includes(meta.category)) {
    return { eligible: false, reason: "excluded-category" };
  }
  if (!SYNC_ELIGIBLE_CATEGORIES.has(meta.category)) {
    return { eligible: false, reason: "unknown-category" };
  }
  return { eligible: true, reason: null };
}

export function isSyncEligible(meta: SyncableRecordMeta): boolean {
  return classifySyncEligibility(meta).eligible;
}

export function partitionSyncable<T extends SyncableRecordMeta>(
  records: readonly T[],
): { eligible: T[]; excluded: SyncExclusion[] } {
  const eligible: T[] = [];
  const excluded: SyncExclusion[] = [];
  for (const record of records) {
    const verdict = classifySyncEligibility(record);
    if (verdict.eligible) {
      eligible.push(record);
    } else {
      excluded.push({
        recordId: record.id,
        reason: verdict.reason ?? "unknown-category",
        message: `Record "${record.id}" is excluded from sync (${verdict.reason}).`,
      });
    }
  }
  return { eligible, excluded };
}

// --- Key recovery ----------------------------------------------------------

export type KeyRecoveryStatus =
  | "not-enrolled"
  | "ready"
  | "recovery-needed"
  | "revoked";

export interface SyncKeyState {
  status: "not-enrolled" | "enrolled" | "revoked";
  enrolledAtMs: number | null;
  lastVerifiedAtMs: number | null;
  /** User confirmed they hold the recovery phrase / backup for this key. */
  recoveryConfirmed: boolean;
}

export interface KeyRecoveryAssessment {
  status: KeyRecoveryStatus;
  canSync: boolean;
  needsRecovery: boolean;
  reasons: string[];
}

/**
 * Assess whether the sync encryption key is usable. Sync stays unavailable
 * (but local use is unaffected) until the device is enrolled, the recovery
 * backup is confirmed, and verification is fresh. A revoked key never
 * recovers in place — a new enrolment is required.
 */
export function assessKeyRecovery(
  key: SyncKeyState,
  nowMs: number,
  options: { maxVerificationAgeMs?: number } = {},
): KeyRecoveryAssessment {
  const maxAge = options.maxVerificationAgeMs ?? 30 * 24 * 60 * 60 * 1000;
  if (key.status === "revoked") {
    return {
      status: "revoked",
      canSync: false,
      needsRecovery: false,
      reasons: ["Sync key is revoked; re-enrol this device to sync again."],
    };
  }
  if (key.status === "not-enrolled" || key.enrolledAtMs === null) {
    return {
      status: "not-enrolled",
      canSync: false,
      needsRecovery: false,
      reasons: ["This device is not enrolled in Kotoba sync."],
    };
  }
  const reasons: string[] = [];
  if (!key.recoveryConfirmed) {
    reasons.push("Recovery backup for the sync key has not been confirmed.");
  }
  if (key.lastVerifiedAtMs === null) {
    reasons.push("Sync key has never been verified on this device.");
  } else if (nowMs - key.lastVerifiedAtMs > maxAge || key.lastVerifiedAtMs > nowMs) {
    reasons.push("Sync key verification is stale; verify or recover it to sync.");
  }
  if (reasons.length > 0) {
    return { status: "recovery-needed", canSync: false, needsRecovery: true, reasons };
  }
  return { status: "ready", canSync: true, needsRecovery: false, reasons: [] };
}

// --- Devices & revocation ----------------------------------------------------

export interface SyncDevice {
  deviceId: string;
  name: string;
  trusted: boolean;
  /** Epoch ms when revoked, or null while the device is in good standing. */
  revokedAtMs: number | null;
  lastSeenAtMs: number | null;
}

export function isDeviceAuthorized(device: SyncDevice): boolean {
  return device.trusted && device.revokedAtMs === null;
}

export function filterAuthorizedDevices(devices: readonly SyncDevice[]): SyncDevice[] {
  return devices.filter(isDeviceAuthorized);
}

export interface SyncMasterState {
  enabled: boolean;
  key: SyncKeyState;
  devices: readonly SyncDevice[];
  /** The device this assessment is for. */
  thisDeviceId: string;
}

export type SyncReadinessStatus = "disabled-local-only" | "blocked" | "ready";

export interface SyncReadiness {
  status: SyncReadinessStatus;
  canSync: boolean;
  /** Local single-device use is available. Always true: sync never gates it. */
  localUsable: boolean;
  reasons: string[];
  keyRecovery: KeyRecoveryAssessment;
}

/**
 * Overall readiness for this device. Disabled sync is a normal state, not
 * an error: `status: "disabled-local-only"` with full local usability.
 * Revocation blocks *syncing* from a device, never local use.
 */
export function assessSyncReadiness(
  state: SyncMasterState,
  nowMs: number,
  options: { maxVerificationAgeMs?: number } = {},
): SyncReadiness {
  const keyRecovery = assessKeyRecovery(state.key, nowMs, options);
  if (!state.enabled) {
    return {
      status: "disabled-local-only",
      canSync: false,
      localUsable: true,
      reasons: ["Kotoba sync is disabled; everything stays on this device."],
      keyRecovery,
    };
  }
  const reasons = [...keyRecovery.reasons];
  const thisDevice = state.devices.find((d) => d.deviceId === state.thisDeviceId);
  if (!thisDevice) {
    reasons.push("This device is not registered for sync.");
  } else if (thisDevice.revokedAtMs !== null) {
    reasons.push("This device has been revoked and cannot sync.");
  } else if (!thisDevice.trusted) {
    reasons.push("This device is not trusted for sync.");
  }
  if (reasons.length > 0 || !keyRecovery.canSync) {
    return { status: "blocked", canSync: false, localUsable: true, reasons, keyRecovery };
  }
  return { status: "ready", canSync: true, localUsable: true, reasons: [], keyRecovery };
}

/** Local use is usable in every sync state — including disabled, blocked,
 *  and revoked-device states. Revocation only stops syncing, by design. */
export function canUseLocally(_state: SyncMasterState): boolean {
  void _state;
  return true;
}

// --- Three-way / LWW merge with conflict preservation ------------------------

export interface VersionedRecord<V> {
  id: string;
  value: V;
  updatedAtMs: number;
  updatedByDeviceId: string;
  /** Tombstone: this record was deleted at `updatedAtMs` by that device. */
  deleted?: boolean;
}

export type MergeOutcomeKind =
  | "created-local"
  | "created-remote"
  | "local"
  | "remote"
  | "converged"
  | "deleted"
  | "conflict-preserved";

export interface PreservedConflict<V> {
  recordId: string;
  base: VersionedRecord<V> | null;
  local: VersionedRecord<V>;
  remote: VersionedRecord<V>;
  /** Which side won last-writer-wins for the primary slot. */
  winner: "local" | "remote";
  /** The losing side, preserved verbatim — never silently dropped. */
  preserved: VersionedRecord<V>;
  reason: "concurrent-edits" | "edit-vs-delete" | "concurrent-create";
}

export interface MergeResult<V> {
  kind: MergeOutcomeKind;
  /** Primary record after the merge (a tombstone when deleted). */
  primary: VersionedRecord<V> | null;
  conflict: PreservedConflict<V> | null;
}

/** Deterministic JSON encoding with sorted object keys, for deep equality
 *  and total ordering. Only defined for JSON-shaped values. */
export function stableStringify(value: unknown): string {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value) ?? "null";
  }
  if (Array.isArray(value)) {
    return `[${value.map(stableStringify).join(",")}]`;
  }
  const entries = Object.entries(value as Record<string, unknown>).sort(([a], [b]) =>
    a < b ? -1 : a > b ? 1 : 0,
  );
  return `{${entries.map(([k, v]) => `${JSON.stringify(k)}:${stableStringify(v)}`).join(",")}}`;
}

export function recordsEqual<V>(a: VersionedRecord<V> | null, b: VersionedRecord<V> | null): boolean {
  if (a === null || b === null) return a === b;
  return (
    Boolean(a.deleted) === Boolean(b.deleted) &&
    stableStringify(a.value) === stableStringify(b.value)
  );
}

/** Total deterministic order: newer wins; ties break on device id, then on
 *  the encoded value so the result never depends on argument order. */
export function compareVersioned<V>(a: VersionedRecord<V>, b: VersionedRecord<V>): number {
  if (a.updatedAtMs !== b.updatedAtMs) return a.updatedAtMs < b.updatedAtMs ? -1 : 1;
  if (a.updatedByDeviceId !== b.updatedByDeviceId) {
    return a.updatedByDeviceId < b.updatedByDeviceId ? -1 : 1;
  }
  const av = stableStringify(a.value);
  const bv = stableStringify(b.value);
  if (av === bv) return 0;
  return av < bv ? -1 : 1;
}

function lwwWinner<V>(local: VersionedRecord<V>, remote: VersionedRecord<V>): "local" | "remote" {
  return compareVersioned(local, remote) >= 0 ? "local" : "remote";
}

/**
 * Three-way merge of one record. `base` is the last commonly-synced version
 * (null = never synced). Rules:
 * - Only one side changed vs base → that side (including a lone deletion).
 * - Both changed to the same value → converged (deterministic LWW pick).
 * - Both changed differently, one edited while the other deleted, or both
 *   created the same id independently → `conflict-preserved`: the LWW side
 *   becomes primary and the other side is returned verbatim in
 *   `conflict.preserved` for the caller to surface/store. Nothing is dropped.
 */
export function mergeThreeWay<V>(
  base: VersionedRecord<V> | null,
  local: VersionedRecord<V> | null,
  remote: VersionedRecord<V> | null,
): MergeResult<V> {
  // Absent on both sides.
  if (local === null && remote === null) return { kind: "converged", primary: base, conflict: null };
  // Only one side exists.
  if (remote === null && local !== null) {
    return { kind: base === null ? "created-local" : "local", primary: local, conflict: null };
  }
  if (local === null && remote !== null) {
    return { kind: base === null ? "created-remote" : "remote", primary: remote, conflict: null };
  }
  const l = local as VersionedRecord<V>;
  const r = remote as VersionedRecord<V>;

  const localChanged = !recordsEqual(base, l);
  const remoteChanged = !recordsEqual(base, r);

  if (!localChanged && !remoteChanged) return { kind: "converged", primary: base, conflict: null };
  if (localChanged && !remoteChanged) {
    return { kind: l.deleted ? "deleted" : base === null ? "created-local" : "local", primary: l, conflict: null };
  }
  if (remoteChanged && !localChanged) {
    return { kind: r.deleted ? "deleted" : base === null ? "created-remote" : "remote", primary: r, conflict: null };
  }

  // Both changed.
  if (recordsEqual(l, r)) {
    const winner = lwwWinner(l, r);
    return { kind: "converged", primary: winner === "local" ? l : r, conflict: null };
  }
  const winner = lwwWinner(l, r);
  const reason: PreservedConflict<V>["reason"] =
    base === null
      ? "concurrent-create"
      : Boolean(l.deleted) !== Boolean(r.deleted)
        ? "edit-vs-delete"
        : "concurrent-edits";
  return {
    kind: "conflict-preserved",
    primary: winner === "local" ? l : r,
    conflict: {
      recordId: l.id,
      base,
      local: l,
      remote: r,
      winner,
      preserved: winner === "local" ? r : l,
      reason,
    },
  };
}

export interface MergeRecordSetsResult<V> {
  /** Primary records keyed by id, tombstones retained so deletions propagate. */
  records: Record<string, VersionedRecord<V>>;
  conflicts: PreservedConflict<V>[];
  /** Ids whose primary is a tombstone. */
  tombstoneIds: string[];
}

/** Merge whole record sets (base/local/remote keyed by id) deterministically:
 *  ids are processed in sorted order. */
export function mergeRecordSets<V>(
  base: Readonly<Record<string, VersionedRecord<V>>>,
  local: Readonly<Record<string, VersionedRecord<V>>>,
  remote: Readonly<Record<string, VersionedRecord<V>>>,
): MergeRecordSetsResult<V> {
  const ids = [...new Set([...Object.keys(base), ...Object.keys(local), ...Object.keys(remote)])].sort();
  const records: Record<string, VersionedRecord<V>> = {};
  const conflicts: PreservedConflict<V>[] = [];
  const tombstoneIds: string[] = [];
  for (const id of ids) {
    const merged = mergeThreeWay(base[id] ?? null, local[id] ?? null, remote[id] ?? null);
    if (merged.primary !== null) records[id] = merged.primary;
    if (merged.conflict !== null) conflicts.push(merged.conflict);
    if (merged.primary?.deleted) tombstoneIds.push(id);
  }
  return { records, conflicts, tombstoneIds };
}

/** Drop tombstones deleted before `beforeMs`. Callers must only prune once
 *  every device is known to have seen the deletion — this helper is pure
 *  and makes no such assumption itself. */
export function pruneTombstones<V>(
  records: ReadonlyRecordset<V>,
  beforeMs: number,
): Record<string, VersionedRecord<V>> {
  const out: Record<string, VersionedRecord<V>> = {};
  for (const [id, record] of Object.entries(records)) {
    if (record.deleted && record.updatedAtMs < beforeMs) continue;
    out[id] = record;
  }
  return out;
}

type ReadonlyRecordset<V> = Readonly<Record<string, VersionedRecord<V>>>;

// ---------------------------------------------------------------------------
// F04 — Mobile capture inbox
// ---------------------------------------------------------------------------

export type CaptureKind = "text" | "photo" | "document" | "voice";
export type CaptureStatus = "queued" | "syncing" | "review" | "imported" | "failed";

/** Explicit destination. There is deliberately no implicit default. */
export type CaptureTarget = { type: "inbox" } | { type: "project"; projectId: string };

/** Captures come only from the user's own mobile device. Third-party
 *  account connectors are a separate system and cannot be represented. */
export interface MobileCaptureSource {
  type: "mobile-device";
  deviceId: string;
}

export interface CaptureItem {
  id: string;
  kind: CaptureKind;
  /** For text captures: the captured text. For files: an opaque local ref/id. */
  text: string | null;
  contentRef: string | null;
  mimeType: string | null;
  byteSize: number;
  /** Content hash for deduplication (see `computeContentHash`). */
  contentHash: string;
  target: CaptureTarget;
  status: CaptureStatus;
  source: MobileCaptureSource;
  createdAtMs: number;
  updatedAtMs: number;
  attempts: number;
  maxAttempts: number;
  /** 0..1 fraction transferred; reset to 0 when an interrupted transfer restarts. */
  transferProgress: number;
  interrupted: boolean;
  lastError: string | null;
  /** Set when the producing device has been revoked; item is held, not imported. */
  heldReason: "device-revoked" | null;
  importedAtMs: number | null;
}

export interface CreateCaptureInput {
  id: string;
  kind: CaptureKind;
  text?: string;
  contentRef?: string;
  mimeType?: string;
  byteSize?: number;
  contentHash?: string;
  target: CaptureTarget;
  sourceDeviceId: string;
  maxAttempts?: number;
  now?: number;
}

export type CaptureIssueCode =
  | "empty-text"
  | "missing-content-ref"
  | "invalid-byte-size"
  | "missing-target"
  | "missing-project-id"
  | "missing-device-id"
  | "missing-content-hash"
  | "invalid-transfer-progress"
  | "invalid-source-type";

export interface CaptureIssue {
  code: CaptureIssueCode;
  message: string;
}

export function validateCaptureItem(item: CaptureItem): CaptureIssue[] {
  const issues: CaptureIssue[] = [];
  if (item.kind === "text" && !(item.text && item.text.trim().length > 0)) {
    issues.push({ code: "empty-text", message: "Text capture has no text." });
  }
  if (item.kind !== "text" && !item.contentRef) {
    issues.push({ code: "missing-content-ref", message: `${item.kind} capture has no content reference.` });
  }
  if (!Number.isFinite(item.byteSize) || item.byteSize < 0) {
    issues.push({ code: "invalid-byte-size", message: "Capture byte size is invalid." });
  }
  if (!item.target) {
    issues.push({ code: "missing-target", message: "Capture has no explicit target." });
  } else if (item.target.type === "project" && !item.target.projectId) {
    issues.push({ code: "missing-project-id", message: "Project-targeted capture has no project id." });
  }
  if (!item.source?.deviceId) {
    issues.push({ code: "missing-device-id", message: "Capture has no source device id." });
  }
  if (item.source?.type !== "mobile-device") {
    issues.push({
      code: "invalid-source-type",
      message: "Capture source is not a mobile device; third-party connectors are a separate system.",
    });
  }
  if (!item.contentHash) {
    issues.push({ code: "missing-content-hash", message: "Capture has no content hash; deduplication is impossible." });
  }
  if (!(item.transferProgress >= 0 && item.transferProgress <= 1)) {
    issues.push({ code: "invalid-transfer-progress", message: "Transfer progress is outside 0..1." });
  }
  return issues;
}

/**
 * FNV-1a (32-bit) over the UTF-8 bytes, hex-encoded with the byte length.
 * A deduplication fingerprint, not a security hash — collisions are handled
 * by the queue keeping the earliest item and surfacing duplicates.
 */
export function computeContentHash(content: string): string {
  const bytes = new TextEncoder().encode(content);
  let hash = 0x811c9dc5;
  for (const byte of bytes) {
    hash ^= byte;
    hash = Math.imul(hash, 0x01000193);
  }
  return `fnv1a32:${(hash >>> 0).toString(16).padStart(8, "0")}:${bytes.length}`;
}

export function hashCaptureContent(parts: readonly string[]): string {
  return computeContentHash(parts.join("\n"));
}

/** Build a queued capture item. Throws TypeError/RangeError on invalid
 *  input rather than producing an unusable queue entry. */
export function createCaptureItem(input: CreateCaptureInput): CaptureItem {
  const now = input.now ?? Date.now();
  if (!input.target) {
    throw new TypeError("Capture target is required: choose the inbox or a specific project.");
  }
  if (input.target.type === "project" && !input.target.projectId.trim()) {
    throw new TypeError("Project-targeted capture requires a project id.");
  }
  if (!input.sourceDeviceId.trim()) {
    throw new TypeError("Capture source device id is required.");
  }
  const text = input.kind === "text" ? (input.text ?? "").trim() : (input.text ?? null);
  if (input.kind === "text" && !text) {
    throw new TypeError("Text capture requires non-empty text.");
  }
  if (input.kind !== "text" && !input.contentRef) {
    throw new TypeError(`${input.kind} capture requires a content reference.`);
  }
  const byteSize = input.byteSize ?? 0;
  if (!Number.isFinite(byteSize) || byteSize < 0) {
    throw new RangeError("Capture byte size must be a finite, non-negative number.");
  }
  const derivedHash = hashCaptureContent([input.kind, text ?? "", input.contentRef ?? "", String(byteSize)]);
  const item: CaptureItem = {
    id: input.id,
    kind: input.kind,
    text: text ? text : null,
    contentRef: input.contentRef ?? null,
    mimeType: input.mimeType ?? null,
    byteSize,
    contentHash: input.contentHash ?? derivedHash,
    target: input.target,
    status: "queued",
    source: { type: "mobile-device", deviceId: input.sourceDeviceId },
    createdAtMs: now,
    updatedAtMs: now,
    attempts: 0,
    maxAttempts: Math.max(1, Math.floor(input.maxAttempts ?? 3)),
    transferProgress: 0,
    interrupted: false,
    lastError: null,
    heldReason: null,
    importedAtMs: null,
  };
  const issues = validateCaptureItem(item);
  if (issues.length > 0) {
    throw new TypeError(`Invalid capture item: ${issues.map((i) => i.message).join(" ")}`);
  }
  return item;
}

// --- Deduplication -----------------------------------------------------------

/** Earliest item (createdAt, then id) sharing the candidate's content hash. */
export function findDuplicateCapture(
  candidate: Pick<CaptureItem, "contentHash">,
  existing: readonly CaptureItem[],
): CaptureItem | null {
  const matches = existing
    .filter((i) => i.contentHash === candidate.contentHash)
    .sort((a, b) => a.createdAtMs - b.createdAtMs || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  return matches[0] ?? null;
}

export interface EnqueueCaptureResult {
  queue: CaptureItem[];
  added: CaptureItem | null;
  duplicateOf: CaptureItem | null;
}

/** Append to the offline queue unless the same content is already queued,
 *  in review, or imported. Failed items do not block a fresh retry copy;
 *  use `transitionCapture(…, "retry")` for in-place retries instead. */
export function enqueueCapture(
  queue: readonly CaptureItem[],
  item: CaptureItem,
): EnqueueCaptureResult {
  const blocking = queue.filter(
    (i) => i.status === "queued" || i.status === "syncing" || i.status === "review" || i.status === "imported",
  );
  const duplicate = findDuplicateCapture(item, blocking);
  if (duplicate !== null) {
    return { queue: [...queue], added: null, duplicateOf: duplicate };
  }
  return { queue: [...queue, item], added: item, duplicateOf: null };
}

/** Partition into unique items (earliest per hash wins) and duplicates. */
export function dedupeCaptureItems(items: readonly CaptureItem[]): {
  unique: CaptureItem[];
  duplicates: CaptureItem[];
} {
  const byHash = new Map<string, CaptureItem>();
  const duplicates: CaptureItem[] = [];
  const sorted = [...items].sort(
    (a, b) => a.createdAtMs - b.createdAtMs || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
  );
  for (const item of sorted) {
    const winner = byHash.get(item.contentHash);
    if (winner) {
      duplicates.push(item);
    } else {
      byHash.set(item.contentHash, item);
    }
  }
  return { unique: [...byHash.values()], duplicates };
}

// --- Queue state machine -----------------------------------------------------

export type CaptureEvent =
  | "start-sync"
  | "sync-complete"
  | "fail"
  | "retry"
  | "interrupt"
  | "approve-import"
  | "return-to-queue";

export interface CaptureTransitionResult {
  item: CaptureItem;
  transitioned: boolean;
  reason: string | null;
}

/**
 * queued → syncing → review → imported, with fail/retry and interruption.
 * - `start-sync` requires `online: true` (offline queue simply stays queued).
 * - `interrupt` (also `recoverInterruptedTransfers`) returns a syncing item
 *   to queued with progress reset — an interrupted transfer never half-imports.
 * - `fail` leaves the item retryable until attempts reach maxAttempts.
 * - Items held for a revoked device (`heldReason`) cannot transition.
 */
export function transitionCapture(
  item: CaptureItem,
  event: CaptureEvent,
  now: number,
  options: { online?: boolean; error?: string; progress?: number } = {},
): CaptureTransitionResult {
  const invalid = (reason: string): CaptureTransitionResult => ({ item, transitioned: false, reason });
  if (item.heldReason !== null) {
    return invalid("Capture is held because its source device was revoked.");
  }
  if (item.status === "imported") {
    return invalid("Capture is already imported; no further transitions are allowed.");
  }
  switch (event) {
    case "start-sync": {
      if (item.status !== "queued") return invalid(`Cannot start sync from ${item.status}.`);
      if (options.online === false) return invalid("Offline: capture stays queued.");
      return {
        item: {
          ...item,
          status: "syncing",
          updatedAtMs: now,
          attempts: item.attempts + 1,
          interrupted: false,
          transferProgress: Math.min(1, Math.max(0, options.progress ?? item.transferProgress)),
        },
        transitioned: true,
        reason: null,
      };
    }
    case "sync-complete": {
      if (item.status !== "syncing") return invalid(`Cannot complete sync from ${item.status}.`);
      return {
        item: { ...item, status: "review", updatedAtMs: now, transferProgress: 1, lastError: null },
        transitioned: true,
        reason: null,
      };
    }
    case "fail": {
      if (item.status !== "syncing") return invalid(`Cannot fail a transfer from ${item.status}.`);
      return {
        item: {
          ...item,
          status: "failed",
          updatedAtMs: now,
          lastError: options.error ?? "Transfer failed.",
          transferProgress: 0,
        },
        transitioned: true,
        reason: null,
      };
    }
    case "interrupt": {
      if (item.status !== "syncing") return invalid(`Cannot interrupt a transfer from ${item.status}.`);
      return {
        item: {
          ...item,
          status: "queued",
          updatedAtMs: now,
          interrupted: true,
          transferProgress: 0,
          lastError: "Transfer interrupted; safe to resume.",
        },
        transitioned: true,
        reason: null,
      };
    }
    case "retry": {
      if (item.status !== "failed") return invalid(`Cannot retry from ${item.status}.`);
      if (item.attempts >= item.maxAttempts) {
        return invalid("Capture has exhausted its attempts; manual handling is required.");
      }
      return {
        item: {
          ...item,
          status: "queued",
          updatedAtMs: now,
          interrupted: false,
          transferProgress: 0,
          lastError: null,
        },
        transitioned: true,
        reason: null,
      };
    }
    case "approve-import": {
      if (item.status !== "review") return invalid(`Cannot import from ${item.status}; review comes first.`);
      return {
        item: { ...item, status: "imported", updatedAtMs: now, importedAtMs: now, lastError: null },
        transitioned: true,
        reason: null,
      };
    }
    case "return-to-queue": {
      if (item.status !== "review" && item.status !== "failed") {
        return invalid(`Cannot return to queue from ${item.status}.`);
      }
      return {
        item: { ...item, status: "queued", updatedAtMs: now, transferProgress: 0, lastError: null },
        transitioned: true,
        reason: null,
      };
    }
  }
}

/**
 * Recover transfers interrupted by a crash/close: any `syncing` item whose
 * last update is at or before `now − staleAfterMs`, plus any item already
 * flagged `interrupted`, goes back to `queued` with progress reset. Items
 * are preserved — recovery never deletes or imports partial content.
 */
export function recoverInterruptedTransfers(
  items: readonly CaptureItem[],
  now: number,
  staleAfterMs: number,
): { items: CaptureItem[]; recoveredIds: string[] } {
  const recoveredIds: string[] = [];
  const out = items.map((item) => {
    const stale = item.status === "syncing" && item.updatedAtMs <= now - Math.max(0, staleAfterMs);
    if (stale || (item.interrupted && item.status === "syncing")) {
      recoveredIds.push(item.id);
      return {
        ...item,
        status: "queued" as CaptureStatus,
        updatedAtMs: now,
        interrupted: true,
        transferProgress: 0,
        lastError: "Transfer interrupted; safe to resume.",
      };
    }
    return item;
  });
  return { items: out, recoveredIds };
}

// --- Targets, review order, summaries ----------------------------------------

/** Retarget before import (queued/review/failed only). Imported or in-flight
 *  items keep the target they were captured/synced with. */
export function retargetCaptureItem(
  item: CaptureItem,
  target: CaptureTarget,
): { item: CaptureItem; changed: boolean } {
  if (item.status === "syncing" || item.status === "imported") {
    return { item, changed: false };
  }
  if (target.type === "project" && !target.projectId.trim()) {
    return { item, changed: false };
  }
  const same =
    item.target.type === target.type &&
    (item.target.type === "inbox" || (target.type === "project" && item.target.projectId === target.projectId));
  if (same) return { item, changed: false };
  return { item: { ...item, target }, changed: true };
}

/** Deterministic queue order: oldest first, id breaks ties. */
export function sortCaptureQueue(items: readonly CaptureItem[]): CaptureItem[] {
  return [...items].sort(
    (a, b) => a.createdAtMs - b.createdAtMs || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
  );
}

export function nextReviewItem(items: readonly CaptureItem[]): CaptureItem | null {
  return sortCaptureQueue(items.filter((i) => i.status === "review"))[0] ?? null;
}

export interface InboxSummary {
  total: number;
  byStatus: Record<CaptureStatus, number>;
  byKind: Record<CaptureKind, number>;
  /** Captures targeted at the inbox (vs a specific project). */
  inboxTargetCount: number;
  projectTargetCount: number;
  heldCount: number;
  totalBytes: number;
}

export function summarizeInbox(items: readonly CaptureItem[]): InboxSummary {
  const byStatus: Record<CaptureStatus, number> = { queued: 0, syncing: 0, review: 0, imported: 0, failed: 0 };
  const byKind: Record<CaptureKind, number> = { text: 0, photo: 0, document: 0, voice: 0 };
  let inboxTargetCount = 0;
  let projectTargetCount = 0;
  let heldCount = 0;
  let totalBytes = 0;
  for (const item of items) {
    byStatus[item.status] += 1;
    byKind[item.kind] += 1;
    if (item.target.type === "inbox") inboxTargetCount += 1;
    else projectTargetCount += 1;
    if (item.heldReason !== null) heldCount += 1;
    totalBytes += Math.max(0, item.byteSize || 0);
  }
  return { total: items.length, byStatus, byKind, inboxTargetCount, projectTargetCount, heldCount, totalBytes };
}

// --- Device revocation filtering ----------------------------------------------

export interface HeldCapture {
  item: CaptureItem;
  reason: "device-revoked" | "device-unknown";
}

/**
 * Separate captures whose source device is revoked (or unknown) from those
 * still authorised. Held items are preserved with `heldReason` set — never
 * imported, never deleted — so un-revoking or manual review can recover them.
 * This filtering is about the user's own devices only; third-party
 * connectors are out of scope for the inbox entirely.
 */
export function partitionByDeviceAuthorization(
  items: readonly CaptureItem[],
  devices: readonly SyncDevice[],
): { authorized: CaptureItem[]; held: HeldCapture[] } {
  const byId = new Map(devices.map((d) => [d.deviceId, d]));
  const authorized: CaptureItem[] = [];
  const held: HeldCapture[] = [];
  for (const item of items) {
    const device = byId.get(item.source.deviceId);
    const isMobileSource = item.source?.type === "mobile-device";
    if (isMobileSource && device && isDeviceAuthorized(device)) {
      authorized.push(item.heldReason === "device-revoked" ? { ...item, heldReason: null } : item);
    } else {
      const reason = device ? "device-revoked" : "device-unknown";
      held.push({
        item: { ...item, heldReason: "device-revoked" },
        reason: reason as HeldCapture["reason"],
      });
    }
  }
  return { authorized, held };
}

export function applyDeviceRevocation(
  items: readonly CaptureItem[],
  devices: readonly SyncDevice[],
): CaptureItem[] {
  const { authorized, held } = partitionByDeviceAuthorization(items, devices);
  return sortCaptureQueue([...authorized, ...held.map((h) => h.item)]);
}
