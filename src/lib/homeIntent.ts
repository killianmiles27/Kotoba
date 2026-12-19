/**
 * Pure, dependency-free helpers for the simplified Home empty state (B04)
 * and the quick-assistant companion (B01/B02/B03 frontend).
 *
 * This module is intentionally React-free and import-free so the
 * deterministic frontend test suite can load it directly (the same pattern
 * as composerDraft.ts / queuedFollowUps.ts). Everything here is a pure
 * function of its inputs: no clipboard access, no timers, no storage, no
 * network. Capture only ever happens when the user explicitly triggers it
 * in QuickAssistantPanel; these helpers merely shape the result.
 */

/* ------------------------------------------------------------------ */
/* Home intents (B04)                                                  */
/* ------------------------------------------------------------------ */

export type HomeIntentId =
  | "compare"
  | "summarize"
  | "rewrite"
  | "research"
  | "plan"
  | "analyze"
  | "create";

export type HomeIntentMode = "deep-research" | "plan";

export interface HomeIntent {
  id: HomeIntentId;
  label: string;
  /** One calm line shown on the chip tooltip / aria-label. */
  hint: string;
  /**
   * Plain-English prompt starter prefilled into the composer. Never a
   * slash command: a plain question must be obvious without knowing `/`.
   * Starters end with ": " so existing draft text reads on after them.
   */
  promptStarter: string;
  /** Optional composer mode this intent switches on (never forced). */
  mode?: HomeIntentMode;
  /** Draft keywords that raise this intent's relevance (matcher). */
  matchKeywords: readonly string[];
}

/** Canonical order — also the deterministic tie-break order. */
export const HOME_INTENTS: readonly HomeIntent[] = [
  {
    id: "compare",
    label: "Compare",
    hint: "Compare two or more things and weigh the trade-offs",
    promptStarter: "Compare these and tell me the key differences and trade-offs: ",
    matchKeywords: ["compare", "versus", " vs ", "difference between", "which is better"],
  },
  {
    id: "summarize",
    label: "Summarize",
    hint: "Summarize something into a few clear points",
    promptStarter: "Summarize this in a few clear points: ",
    matchKeywords: ["summarize", "summerise", "tldr", "key points", "condense"],
  },
  {
    id: "rewrite",
    label: "Rewrite",
    hint: "Rewrite text more clearly or concisely",
    promptStarter: "Rewrite this more clearly and concisely: ",
    matchKeywords: ["rewrite", "rephrase", "tighten", "polish", "shorten"],
  },
  {
    id: "research",
    label: "Research",
    hint: "Research a topic and synthesize cited findings",
    promptStarter: "Research this and synthesize the key findings with sources: ",
    mode: "deep-research",
    matchKeywords: ["research", "investigate", "sources", "evidence"],
  },
  {
    id: "plan",
    label: "Plan",
    hint: "Plan the work step by step before starting",
    promptStarter: "Plan this step by step, with risks and next actions: ",
    mode: "plan",
    matchKeywords: ["plan", "roadmap", "steps to", "how should i"],
  },
  {
    id: "analyze",
    label: "Analyze",
    hint: "Analyze patterns, causes, and implications",
    promptStarter: "Analyze this and explain the main patterns, causes, and implications: ",
    matchKeywords: ["analyze", "analyse", "why did", "patterns", "root cause"],
  },
  {
    id: "create",
    label: "Create",
    hint: "Create something new — a draft, document, or outline",
    promptStarter: "Create this for me: ",
    matchKeywords: ["create", "draft a", "write a", "make me"],
  },
];

export function getHomeIntent(id: HomeIntentId): HomeIntent {
  const found = HOME_INTENTS.find((i) => i.id === id);
  // HOME_INTENTS is exhaustive over HomeIntentId; the fallback keeps the
  // return type total without a non-null assertion.
  return found ?? HOME_INTENTS[HOME_INTENTS.length - 1];
}

export interface HomeIntentContext {
  /** Unsent attachments currently staged in the composer. */
  attachmentCount?: number;
  /** Captured text length in the quick assistant (explicit capture only). */
  capturedTextLength?: number;
  /** Current composer draft, used only for keyword relevance. */
  draftText?: string;
  /** Messages already in the active thread. */
  messageCount?: number;
  /** A project is selected / attached to the active conversation. */
  hasProject?: boolean;
}

function attachmentCountOf(ctx: HomeIntentContext): number {
  const n = ctx.attachmentCount;
  return typeof n === "number" && Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
}

/**
 * Deterministic relevance score for one intent in one context.
 * Multiple files make Compare/Summarize most relevant; a single file
 * favors Summarize/Analyze; captured or drafted prose favors Rewrite;
 * an established thread favors Summarize/Analyze.
 */
export function scoreHomeIntent(intent: HomeIntent, ctx: HomeIntentContext): number {
  const base: Record<HomeIntentId, number> = {
    compare: 4,
    summarize: 8,
    rewrite: 8,
    research: 10,
    plan: 10,
    analyze: 10,
    create: 12,
  };
  let score = base[intent.id];

  const attachments = attachmentCountOf(ctx);
  if (attachments >= 2) {
    if (intent.id === "compare") score += 60;
    else if (intent.id === "summarize") score += 35;
    else if (intent.id === "analyze") score += 25;
  } else if (attachments === 1) {
    if (intent.id === "summarize") score += 50;
    else if (intent.id === "analyze") score += 35;
    else if (intent.id === "compare") score += 25;
  } else if (intent.id === "compare") {
    score -= 6;
  }

  const capturedLength =
    typeof ctx.capturedTextLength === "number" && ctx.capturedTextLength > 0
      ? ctx.capturedTextLength
      : 0;
  if (capturedLength > 0) {
    if (intent.id === "rewrite") score += 40;
    else if (intent.id === "summarize") score += 20;
    else if (intent.id === "analyze") score += 10;
  }

  const draft = (ctx.draftText ?? "").trim();
  if (draft.length >= 20 && capturedLength === 0) {
    if (intent.id === "rewrite") score += 15;
    else if (intent.id === "summarize") score += 10;
  }
  if (draft.length > 0) {
    const haystack = ` ${draft.toLowerCase()} `;
    if (intent.matchKeywords.some((kw) => haystack.includes(kw))) score += 30;
  }

  const messageCount =
    typeof ctx.messageCount === "number" && ctx.messageCount > 0 ? ctx.messageCount : 0;
  if (messageCount > 0) {
    if (intent.id === "summarize") score += 20;
    else if (intent.id === "analyze") score += 15;
  }

  if (ctx.hasProject) {
    if (intent.id === "plan") score += 5;
    else if (intent.id === "analyze") score += 5;
  }

  return score;
}

/** Ranked intents: relevance descending, canonical order breaking ties. */
export function rankHomeIntents(
  ctx: HomeIntentContext,
  intents: readonly HomeIntent[] = HOME_INTENTS,
): HomeIntent[] {
  return intents
    .map((intent, index) => ({ intent, index, score: scoreHomeIntent(intent, ctx) }))
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .map((row) => row.intent);
}

/**
 * Prefill text for an intent applied to the current draft. Never emits a
 * slash command and never duplicates a starter already present.
 */
export function prefillDraftForIntent(currentDraft: string, intent: HomeIntent): string {
  const starter = intent.promptStarter;
  const draft = currentDraft ?? "";
  if (draft.trim().length === 0) return starter;
  if (draft.startsWith(starter) || draft.includes(starter.trim())) return draft;
  return starter.endsWith(" ") ? `${starter}${draft}` : `${starter}\n${draft}`;
}

/* ------------------------------------------------------------------ */
/* Unfinished-work priority (B04)                                      */
/* ------------------------------------------------------------------ */

export interface HomeConversationLike {
  id: string;
  title: string;
  project_id?: string | null;
  pinned?: boolean;
  updated_at?: string;
  created_at?: string;
  /** Known message count, when the caller has it cheaply. */
  messageCount?: number;
}

export interface HomeConversationRankOptions {
  /** Saved (non-empty) composer draft text by conversation id. */
  draftTextById?: Readonly<Record<string, string>>;
  streamingConversationIds?: Iterable<string>;
  now?: number;
}

const PLACEHOLDER_TITLES = new Set(["", "new chat", "new conversation", "untitled"]);

export function isPlaceholderTitle(title: string | null | undefined): boolean {
  return PLACEHOLDER_TITLES.has((title ?? "").trim().toLowerCase());
}

function parseTime(value: string | undefined): number {
  if (!value) return Number.NaN;
  const t = Date.parse(value);
  return Number.isFinite(t) ? t : Number.NaN;
}

/** Score one conversation for the Home "unfinished work" ordering. */
export function scoreHomeConversation(
  conversation: HomeConversationLike,
  options: HomeConversationRankOptions = {},
): number {
  let score = 0;
  const draftText = options.draftTextById?.[conversation.id] ?? "";
  const hasDraft = draftText.trim().length > 0;
  const isStreaming = options.streamingConversationIds
    ? new Set(options.streamingConversationIds).has(conversation.id)
    : false;

  if (hasDraft) score += 100;
  if (isStreaming) score += 90;
  if (conversation.pinned) score += 10;

  const messageCount = conversation.messageCount;
  if (typeof messageCount === "number") {
    score += messageCount > 0 ? 30 : -40;
  }
  if (isPlaceholderTitle(conversation.title)) score -= 60;

  const updated = parseTime(conversation.updated_at) || parseTime(conversation.created_at);
  if (Number.isFinite(updated)) {
    const now = options.now ?? Date.now();
    const ageMs = Math.max(0, now - updated);
    const day = 24 * 60 * 60 * 1000;
    if (ageMs <= day) score += 20;
    else if (ageMs <= 7 * day) score += 12;
    else if (ageMs <= 30 * day) score += 6;
  }
  return score;
}

/**
 * True for a conversation that carries no visible work: placeholder title,
 * no saved draft, not streaming, and (when known) no messages. Such items
 * must never outrank unfinished work on Home.
 */
export function isEmptyPlaceholderConversation(
  conversation: HomeConversationLike,
  options: HomeConversationRankOptions = {},
): boolean {
  const draftText = options.draftTextById?.[conversation.id] ?? "";
  if (draftText.trim().length > 0) return false;
  if (
    options.streamingConversationIds &&
    new Set(options.streamingConversationIds).has(conversation.id)
  ) {
    return false;
  }
  if (typeof conversation.messageCount === "number" && conversation.messageCount > 0) return false;
  return isPlaceholderTitle(conversation.title);
}

/**
 * Conversations ordered for Home: saved drafts and actively streaming /
 * recent threads first, placeholder empties last. Pure — returns a new
 * array and never mutates the input. Ties break by updated_at descending,
 * then id ascending, so ordering is fully deterministic.
 */
export function rankConversationsForHome<T extends HomeConversationLike>(
  conversations: readonly T[],
  options: HomeConversationRankOptions = {},
): T[] {
  const updatedOf = (c: T): number => {
    const t = parseTime(c.updated_at) || parseTime(c.created_at);
    return Number.isFinite(t) ? t : Number.NEGATIVE_INFINITY;
  };
  return [...conversations]
    .map((conversation) => ({
      conversation,
      score: scoreHomeConversation(conversation, options),
      updated: updatedOf(conversation),
    }))
    .sort(
      (a, b) =>
        b.score - a.score ||
        b.updated - a.updated ||
        (a.conversation.id < b.conversation.id ? -1 : a.conversation.id > b.conversation.id ? 1 : 0),
    )
    .map((row) => row.conversation);
}

/* ------------------------------------------------------------------ */
/* Quick-assistant capture (B01/B02) — explicit capture only           */
/* ------------------------------------------------------------------ */

export type CapturedItemKind = "text" | "file";

export interface CapturedItem {
  id: string;
  kind: CapturedItemKind;
  label: string;
  /** Captured text (kind "text" only). */
  text?: string;
  /** Original file name (kind "file" only). */
  fileName?: string;
  size?: number;
  mimeType?: string;
}

export interface CapturedFileLike {
  name: string;
  size?: number;
  type?: string;
}

function stableCaptureId(seedText: string): string {
  let hash = 0;
  for (let i = 0; i < seedText.length; i++) {
    hash = ((hash << 5) - hash + seedText.charCodeAt(i)) | 0;
  }
  return `capture-${seedText.length}-${(hash >>> 0).toString(36)}`;
}

/**
 * Add explicitly captured text. Blank text is ignored and text already
 * captured is never duplicated. Capture is a pure append — nothing here
 * reads the clipboard or any other ambient source.
 */
export function addCapturedText(
  items: readonly CapturedItem[],
  text: string,
  id?: string,
): CapturedItem[] {
  const trimmed = (text ?? "").trim();
  if (!trimmed) return [...items];
  if (items.some((item) => item.kind === "text" && item.text?.trim() === trimmed)) {
    return [...items];
  }
  const item: CapturedItem = {
    id: id && id.length > 0 ? id : stableCaptureId(trimmed),
    kind: "text",
    label: "Captured text",
    text: trimmed,
  };
  return [...items, item];
}

/** Add explicitly dropped/picked files, de-duplicated by name + size. */
export function addCapturedFiles(
  items: readonly CapturedItem[],
  files: readonly CapturedFileLike[],
): CapturedItem[] {
  const next = [...items];
  for (const file of files) {
    const name = (file.name ?? "").trim();
    if (!name) continue;
    const size = typeof file.size === "number" && Number.isFinite(file.size) ? file.size : undefined;
    const duplicate = next.some(
      (item) => item.kind === "file" && item.fileName === name && item.size === size,
    );
    if (duplicate) continue;
    next.push({
      id: stableCaptureId(`${name}:${size ?? ""}`),
      kind: "file",
      label: name,
      fileName: name,
      size,
      mimeType: file.type && file.type.length > 0 ? file.type : undefined,
    });
  }
  return next;
}

/** Remove one captured item by id; unknown ids leave the list unchanged. */
export function removeCapturedItem(
  items: readonly CapturedItem[],
  id: string,
): CapturedItem[] {
  return items.filter((item) => item.id !== id);
}

export function clearCapturedItems(): CapturedItem[] {
  return [];
}

export interface CapturedPreview {
  label: string;
  preview: string;
  truncated: boolean;
  charCount: number;
}

/** Bounded preview text for one captured item (never the whole payload). */
export function getCapturedPreview(item: CapturedItem, maxChars = 280): CapturedPreview {
  const limit = Math.max(1, Math.floor(maxChars));
  if (item.kind === "file") {
    const detail = [item.fileName ?? item.label, item.size ? `${item.size} bytes` : null]
      .filter(Boolean)
      .join(" · ");
    return { label: item.label, preview: detail, truncated: false, charCount: detail.length };
  }
  const text = item.text ?? "";
  const truncated = text.length > limit;
  return {
    label: item.label,
    preview: truncated ? `${text.slice(0, limit)}…` : text,
    truncated,
    charCount: text.length,
  };
}

/** All captured text items joined for explicit insert/send. */
export function combineCapturedText(items: readonly CapturedItem[]): string {
  return items
    .filter((item) => item.kind === "text" && (item.text ?? "").trim().length > 0)
    .map((item) => (item.text ?? "").trim())
    .join("\n\n");
}

/** Append captured text to a draft explicitly; never duplicates it. */
export function applyCapturedTextToDraft(draft: string, capturedText: string): string {
  const captured = (capturedText ?? "").trim();
  if (!captured) return draft ?? "";
  const current = draft ?? "";
  if (current.includes(captured)) return current;
  return current.trim().length === 0 ? captured : `${current}\n\n${captured}`;
}

/* ------------------------------------------------------------------ */
/* Quick handoff to the full workspace (B03 frontend)                  */
/* ------------------------------------------------------------------ */

export const QUICK_HANDOFF_EVENT = "kotoba:quick-handoff";
export const QUICK_HANDOFF_STORAGE_KEY = "kotoba:quick-handoff";

/** True when the URL asks for the lightweight quick assistant (?mode=quick). */
export function isQuickModeSearch(search: string): boolean {
  try {
    return new URLSearchParams(search).get("mode") === "quick";
  } catch {
    return false;
  }
}

export interface QuickHandoffInput {
  conversationId?: string | null;
  draft?: string;
  selectionStart?: number | null;
  selectionEnd?: number | null;
  projectId?: string | null;
  modelId?: string | null;
  /** Active thread being continued — same thread, never a duplicate turn. */
  activeThreadId?: string | null;
  isStreaming?: boolean;
  deepResearch?: boolean;
  planMode?: boolean;
  capturedItems?: readonly CapturedItem[];
}

/**
 * Exact handoff payload carried from the quick assistant back into the
 * full workspace. Field names are part of the contract with HomeView.
 */
export interface QuickHandoffPayload {
  conversation_id: string | null;
  draft: string;
  selectionStart: number | null;
  selectionEnd: number | null;
  project_id: string | null;
  model_id: string | null;
  active_thread_id: string | null;
  is_streaming: boolean;
  deep_research: boolean;
  plan_mode: boolean;
  captured_texts: string[];
  captured_file_names: string[];
}

function clampSelectionLocal(
  start: number | null | undefined,
  end: number | null | undefined,
  textLength: number,
): { selectionStart: number | null; selectionEnd: number | null } {
  const valid = (v: number | null | undefined): v is number =>
    typeof v === "number" && Number.isFinite(v);
  if (!valid(start) && !valid(end)) return { selectionStart: null, selectionEnd: null };
  const max = Math.max(0, Math.floor(textLength));
  const rawStart = valid(start) ? Math.floor(start) : Math.floor(end as number);
  const rawEnd = valid(end) ? Math.floor(end) : rawStart;
  const clampedStart = Math.min(Math.max(rawStart, 0), max);
  const clampedEnd = Math.min(Math.max(rawEnd, 0), max);
  return clampedStart <= clampedEnd
    ? { selectionStart: clampedStart, selectionEnd: clampedEnd }
    : { selectionStart: clampedEnd, selectionEnd: clampedStart };
}

function nonEmptyOrNull(value: string | null | undefined): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

/**
 * Build an immutable handoff snapshot. The draft is carried verbatim
 * (never trimmed); only the selection is clamped to it. Continuing opens
 * the same conversation/thread — no turn is sent or duplicated here.
 */
export function buildQuickHandoff(input: QuickHandoffInput): QuickHandoffPayload {
  const draft = typeof input.draft === "string" ? input.draft : "";
  const { selectionStart, selectionEnd } = clampSelectionLocal(
    input.selectionStart,
    input.selectionEnd,
    draft.length,
  );
  const capturedItems = input.capturedItems ?? [];
  return {
    conversation_id: nonEmptyOrNull(input.conversationId),
    draft,
    selectionStart,
    selectionEnd,
    project_id: nonEmptyOrNull(input.projectId),
    model_id: nonEmptyOrNull(input.modelId),
    active_thread_id: nonEmptyOrNull(input.activeThreadId ?? input.conversationId),
    is_streaming: Boolean(input.isStreaming),
    deep_research: Boolean(input.deepResearch),
    plan_mode: Boolean(input.planMode),
    captured_texts: capturedItems
      .filter((item) => item.kind === "text" && (item.text ?? "").trim().length > 0)
      .map((item) => (item.text ?? "").trim()),
    captured_file_names: capturedItems
      .filter((item) => item.kind === "file" && (item.fileName ?? "").length > 0)
      .map((item) => item.fileName as string),
  };
}

/** Validate/normalize an untrusted payload back into the exact shape. */
export function normalizeQuickHandoff(raw: unknown): QuickHandoffPayload {
  const record = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const str = (v: unknown): string | null =>
    typeof v === "string" && v.length > 0 ? v : null;
  const strArray = (v: unknown): string[] =>
    Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  const numOrNull = (v: unknown): number | null =>
    typeof v === "number" && Number.isFinite(v) ? v : null;
  const draft = typeof record.draft === "string" ? record.draft : "";
  const { selectionStart, selectionEnd } = clampSelectionLocal(
    numOrNull(record.selectionStart),
    numOrNull(record.selectionEnd),
    draft.length,
  );
  return {
    conversation_id: str(record.conversation_id),
    draft,
    selectionStart,
    selectionEnd,
    project_id: str(record.project_id),
    model_id: str(record.model_id),
    active_thread_id: str(record.active_thread_id) ?? str(record.conversation_id),
    is_streaming: record.is_streaming === true,
    deep_research: record.deep_research === true,
    plan_mode: record.plan_mode === true,
    captured_texts: strArray(record.captured_texts),
    captured_file_names: strArray(record.captured_file_names),
  };
}
