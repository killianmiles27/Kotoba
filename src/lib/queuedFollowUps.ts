/**
 * Pure per-conversation follow-up queue helpers (A06).
 *
 * Kept free of React / Tauri / Zustand imports so it can be property-tested
 * directly by `scripts/test-frontend-props.mjs`.
 */

export type QueuedFollowUpStatus = "pending" | "paused_error" | "paused_cancelled";

export interface QueuedFollowUp {
  id: string;
  /** Text as typed by the user (without internal mode prefixes). */
  rawText: string;
  /** Prepared prompt text sent to the backend (with optional mode prefixes). */
  text: string;
  deepResearch: boolean;
  planMode: boolean;
  status: QueuedFollowUpStatus;
  /** Calm human explanation when paused after an error or cancellation. */
  reason: string | null;
  createdAt: number;
}

export type QueuedFollowUpMap = Record<string, QueuedFollowUp[]>;

/** Ignore identical rapid enqueue calls within this window (double-submit guard). */
export const FOLLOW_UP_DUPLICATE_WINDOW_MS = 400;

export interface EnqueueFollowUpInput {
  id?: string;
  rawText: string;
  text?: string;
  deepResearch?: boolean;
  planMode?: boolean;
  now?: number;
}

export interface EnqueueFollowUpResult {
  map: QueuedFollowUpMap;
  enqueued: QueuedFollowUp | null;
  ignoredReason: "empty" | "duplicate" | null;
}

let followUpSeq = 0;

export function makeFollowUpId(now = Date.now()): string {
  followUpSeq += 1;
  return `qf-${now.toString(36)}-${followUpSeq.toString(36)}`;
}

export function getQueuedFollowUps(
  map: QueuedFollowUpMap,
  conversationId: string | null | undefined,
): QueuedFollowUp[] {
  if (!conversationId) return [];
  return map[conversationId] ?? [];
}

/**
 * Append a follow-up prompt to a specific conversation's queue.
 * Rejects blank prompts and rapid duplicate submits of the same prompt text
 * in the same conversation.
 */
export function enqueueFollowUp(
  map: QueuedFollowUpMap,
  conversationId: string,
  input: EnqueueFollowUpInput,
): EnqueueFollowUpResult {
  const rawText = (input.rawText ?? "").trim();
  const text = (input.text ?? rawText).trim();
  if (!conversationId || !rawText || !text) {
    return { map, enqueued: null, ignoredReason: "empty" };
  }

  const now = input.now ?? Date.now();
  const existing = map[conversationId] ?? [];
  const tail = existing[existing.length - 1];
  if (
    tail &&
    tail.text === text &&
    tail.status === "pending" &&
    now - tail.createdAt < FOLLOW_UP_DUPLICATE_WINDOW_MS
  ) {
    return { map, enqueued: null, ignoredReason: "duplicate" };
  }

  const item: QueuedFollowUp = {
    id: input.id ?? makeFollowUpId(now),
    rawText,
    text,
    deepResearch: Boolean(input.deepResearch),
    planMode: Boolean(input.planMode),
    status: "pending",
    reason: null,
    createdAt: now,
  };

  return {
    map: {
      ...map,
      [conversationId]: [...existing, item],
    },
    enqueued: item,
    ignoredReason: null,
  };
}

/**
 * Remove one queued follow-up (by id, or head when id is omitted) from the
 * specified conversation without touching any other conversation's queue.
 */
export function removeFollowUp(
  map: QueuedFollowUpMap,
  conversationId: string,
  followUpId?: string,
): { map: QueuedFollowUpMap; removed: QueuedFollowUp | null } {
  const existing = map[conversationId];
  if (!existing || existing.length === 0) {
    return { map, removed: null };
  }

  const idx = followUpId
    ? existing.findIndex((item) => item.id === followUpId)
    : 0;
  if (idx === -1) {
    return { map, removed: null };
  }

  const removed = existing[idx];
  const nextList = [...existing.slice(0, idx), ...existing.slice(idx + 1)];
  if (nextList.length === 0) {
    const { [conversationId]: _dropped, ...rest } = map;
    return { map: rest, removed };
  }
  return {
    map: {
      ...map,
      [conversationId]: nextList,
    },
    removed,
  };
}

/**
 * Re-insert a follow-up at the front of its conversation's queue in a paused
 * state (e.g. when dispatch failed or Local AI was busy).
 */
export function requeuePausedFollowUp(
  map: QueuedFollowUpMap,
  conversationId: string,
  item: QueuedFollowUp,
  status: "paused_error" | "paused_cancelled",
  reason: string,
): QueuedFollowUpMap {
  const existing = map[conversationId] ?? [];
  if (existing.some((entry) => entry.id === item.id)) {
    return {
      ...map,
      [conversationId]: existing.map((entry) =>
        entry.id === item.id ? { ...entry, status, reason } : entry,
      ),
    };
  }
  return {
    ...map,
    [conversationId]: [{ ...item, status, reason }, ...existing],
  };
}

/**
 * Mark pending queued follow-ups in a conversation as paused after its stream
 * ended with an error or user cancellation. Never drops the prompt.
 */
export function pauseQueuedFollowUps(
  map: QueuedFollowUpMap,
  conversationId: string,
  outcome: "error" | "stopped",
  reason?: string | null,
): QueuedFollowUpMap {
  const existing = map[conversationId];
  if (!existing || existing.length === 0) return map;

  const status: QueuedFollowUpStatus =
    outcome === "stopped" ? "paused_cancelled" : "paused_error";
  const label =
    reason?.trim() ||
    (outcome === "stopped"
      ? "Stopped before sending. Ready when you are."
      : "Previous turn ended with an error.");

  let changed = false;
  const nextList = existing.map((item) => {
    if (item.status !== "pending") return item;
    changed = true;
    return { ...item, status, reason: label };
  });

  if (!changed) return map;
  return {
    ...map,
    [conversationId]: nextList,
  };
}

/**
 * Atomically claim the next `pending` follow-up for auto-dispatch when a
 * conversation's stream finishes cleanly (`done`).
 *
 * Returns null if:
 * - the conversation has no queued items
 * - the head item is paused (`paused_error` / `paused_cancelled`)
 * - the conversation already has a dispatch in flight (`dispatchingIds`)
 */
export function claimNextFollowUp(
  map: QueuedFollowUpMap,
  conversationId: string,
  dispatchingIds?: Set<string>,
): { map: QueuedFollowUpMap; item: QueuedFollowUp | null } {
  if (dispatchingIds?.has(conversationId)) {
    return { map, item: null };
  }
  const existing = map[conversationId];
  if (!existing || existing.length === 0) {
    return { map, item: null };
  }
  const head = existing[0];
  if (head.status !== "pending") {
    return { map, item: null };
  }
  const { map: nextMap, removed } = removeFollowUp(map, conversationId, head.id);
  return { map: nextMap, item: removed };
}

/** Drop a conversation's entire queue (used when deleting a conversation). */
export function clearConversationFollowUps(
  map: QueuedFollowUpMap,
  conversationId: string,
): QueuedFollowUpMap {
  if (!(conversationId in map)) return map;
  const { [conversationId]: _dropped, ...rest } = map;
  return rest;
}
