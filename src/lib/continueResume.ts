/**
 * C01 "Continue where I left off" + C02 "Find the actual passage" helpers.
 *
 * Pure and import-free on purpose (same pattern as composerDraft.ts /
 * homeIntent.ts) so scripts/test-frontend-props.mjs can load this module
 * directly and exercise it deterministically. Storage access goes through
 * a minimal storage-like interface; every read is validated so corrupt
 * JSON, a deleted last chat, an empty installation, or a restart in the
 * middle of an edit can never resurrect a broken target. Search helpers
 * here operate only on hits already returned by the local workspace
 * search (SQLite FTS projected through `searchWorkspace`) — nothing in
 * this module performs network I/O.
 */

/* ------------------------------------------------------------------ */
/* Shared minimal shapes (structural mirrors of lib/types.ts)          */
/* ------------------------------------------------------------------ */

export interface ContinueStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface ContinueConversationLike {
  id: string;
  title: string;
  project_id?: string | null;
  pinned?: boolean;
  created_at?: string;
  updated_at?: string;
}

export interface ContinueProjectLike {
  id: string;
  name: string;
  updated_at?: string;
}

export interface ContinueArtifactLike {
  id: string;
  title: string;
  kind?: string;
  conversation_id?: string | null;
  project_id?: string | null;
  updated_at?: string;
}

/** Structural mirror of SearchHit in lib/types.ts. */
export interface SearchHitLike {
  conversation_id: string;
  conversation_title: string;
  message_id: string;
  role: string;
  snippet: string;
  created_at: string;
}

/** Exact jump destination for a passage: conversation AND message. */
export interface SearchJumpTarget {
  conversation_id: string;
  message_id: string;
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function finiteNonNegative(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : 0;
}

function parseTime(value: string | undefined): number {
  if (!value) return Number.NaN;
  const t = Date.parse(value);
  return Number.isFinite(t) ? t : Number.NaN;
}

/* ------------------------------------------------------------------ */
/* C01: persisted "where I left off"                                    */
/* ------------------------------------------------------------------ */

export const CONTINUE_RESUME_KEY = "kotoba:continue-resume:v1";
export const SEARCH_JUMP_KEY = "kotoba:search-jump:v1";

export interface ContinueResumeSnapshot {
  version: 1;
  conversationId: string | null;
  /** Artifact linked to `conversationId` (validated again on read/use). */
  artifactId: string | null;
  scrollOffset: number;
  updatedAt: number;
}

export function createEmptyContinueResume(now = Date.now()): ContinueResumeSnapshot {
  return {
    version: 1,
    conversationId: null,
    artifactId: null,
    scrollOffset: 0,
    updatedAt: typeof now === "number" && Number.isFinite(now) ? now : 0,
  };
}

/**
 * Validate an unknown parsed value into a snapshot. Returns null for
 * anything that is not a plausible record (corrupt JSON already handled
 * by the caller, wrong types, missing identity) so callers can simply
 * fall back instead of trusting partial data. Scroll offsets are
 * clamped to a finite non-negative number.
 */
export function normalizeContinueResume(value: unknown): ContinueResumeSnapshot | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const raw = value as Record<string, unknown>;
  const conversationId = isNonEmptyString(raw.conversationId) ? raw.conversationId : null;
  const artifactId = isNonEmptyString(raw.artifactId) ? raw.artifactId : null;
  const updatedAt = finiteNonNegative(raw.updatedAt);
  // A record with neither a conversation nor a timestamp is not a resume
  // point worth keeping; an artifact alone cannot be reopened safely.
  if (!conversationId || updatedAt <= 0) return null;
  return {
    version: 1,
    conversationId,
    artifactId,
    scrollOffset: finiteNonNegative(raw.scrollOffset),
    updatedAt,
  };
}

/** Parse raw stored text. Corrupt JSON parses to null, never throws. */
export function parseContinueResume(raw: string | null | undefined): ContinueResumeSnapshot | null {
  if (!raw) return null;
  try {
    return normalizeContinueResume(JSON.parse(raw));
  } catch {
    return null;
  }
}

export function getDefaultContinueStorage(): ContinueStorageLike | null {
  try {
    if (typeof localStorage === "undefined") return null;
    return localStorage;
  } catch {
    return null;
  }
}

export function readContinueResume(
  storage: ContinueStorageLike | null | undefined = getDefaultContinueStorage(),
): ContinueResumeSnapshot | null {
  if (!storage) return null;
  try {
    return parseContinueResume(storage.getItem(CONTINUE_RESUME_KEY));
  } catch {
    return null;
  }
}

export interface ContinueResumeInput {
  conversationId?: string | null;
  artifactId?: string | null;
  scrollOffset?: number;
}

/**
 * Persist the latest active position. Switching conversations drops the
 * previous conversation's linked artifact and scroll offset (they belong
 * to the old thread); staying in the same conversation preserves any
 * field the caller did not mention, so a restart mid-edit keeps the
 * scroll position and linked artifact intact.
 */
export function recordContinueResume(
  storage: ContinueStorageLike | null,
  input: ContinueResumeInput,
  now: number = Date.now(),
): ContinueResumeSnapshot {
  const previous = readContinueResume(storage);
  const conversationId = isNonEmptyString(input.conversationId) ? input.conversationId : null;
  const sameConversation =
    previous !== null && conversationId !== null && previous.conversationId === conversationId;
  const artifactId = isNonEmptyString(input.artifactId)
    ? input.artifactId
    : sameConversation
      ? previous?.artifactId ?? null
      : null;
  const scrollOffset =
    typeof input.scrollOffset === "number" && Number.isFinite(input.scrollOffset)
      ? finiteNonNegative(input.scrollOffset)
      : sameConversation
        ? previous?.scrollOffset ?? 0
        : 0;
  const snapshot: ContinueResumeSnapshot = {
    version: 1,
    conversationId,
    artifactId,
    scrollOffset,
    updatedAt: typeof now === "number" && Number.isFinite(now) && now > 0 ? now : Date.now(),
  };
  if (storage) {
    try {
      storage.setItem(CONTINUE_RESUME_KEY, JSON.stringify(snapshot));
    } catch {
      // Storage unavailable (quota/private mode) — in-memory state wins.
    }
  }
  return snapshot;
}

export function clearContinueResume(storage: ContinueStorageLike | null): void {
  if (!storage) return;
  try {
    storage.removeItem(CONTINUE_RESUME_KEY);
  } catch {
    // Storage unavailable — ignore.
  }
}

/* ------------------------------------------------------------------ */
/* C01: smart auto-titles that respect manual renames                   */
/* ------------------------------------------------------------------ */

const PLACEHOLDER_TITLES = new Set(["", "new chat", "new conversation", "untitled", "untitled doc"]);

export function isPlaceholderConversationTitle(title: string | null | undefined): boolean {
  return PLACEHOLDER_TITLES.has((title ?? "").trim().toLowerCase());
}

/**
 * Derive a calm, bounded title from the first user text. Markdown
 * furniture (headings, fences, emphasis, links) is stripped, whitespace
 * collapses, and long text truncates at a word boundary. Returns null
 * when nothing usable remains.
 */
export function deriveAutoTitle(text: string | null | undefined, maxLength = 64): string | null {
  if (!text) return null;
  const limit = Math.max(8, Math.floor(maxLength));
  let cleaned = text.replace(/```[\s\S]*?```/g, " ");
  cleaned = cleaned
    .split("\n")
    .map((line) => line.trim().replace(/^#{1,6}\s+/, "").replace(/^>\s?/, ""))
    .find((line) => line.length > 0) ?? "";
  cleaned = cleaned
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/[*_`~]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
  // Cut at the first sentence end when it leaves a usable title.
  const sentenceEnd = cleaned.search(/[.!?](\s|$)/);
  if (sentenceEnd >= 12 && sentenceEnd < limit) cleaned = cleaned.slice(0, sentenceEnd).trim();
  if (!cleaned) return null;
  if (cleaned.length <= limit) return cleaned;
  const cut = cleaned.slice(0, limit);
  const lastSpace = cut.lastIndexOf(" ");
  const truncated = (lastSpace >= 12 ? cut.slice(0, lastSpace) : cut).trim();
  return truncated ? `${truncated}…` : null;
}

/**
 * Title policy: a manual rename always wins; an existing non-placeholder
 * title is kept; only placeholder titles are auto-filled from the first
 * user text (or the saved draft). Falls back to "New chat".
 */
export function resolveConversationTitle(options: {
  currentTitle?: string | null;
  manuallyRenamed?: boolean;
  firstUserText?: string | null;
}): string {
  const current = (options.currentTitle ?? "").trim();
  if (options.manuallyRenamed) return current || "New chat";
  if (current && !isPlaceholderConversationTitle(current)) return current;
  return deriveAutoTitle(options.firstUserText) ?? current ?? "New chat";
}

/** True when applying an auto-title would not overwrite a manual name. */
export function shouldApplyAutoTitle(
  currentTitle: string | null | undefined,
  manuallyRenamed?: boolean,
): boolean {
  if (manuallyRenamed) return false;
  return isPlaceholderConversationTitle(currentTitle);
}

/* ------------------------------------------------------------------ */
/* C01: validated resume resolution + Continue list                     */
/* ------------------------------------------------------------------ */

export interface ResumeResolution {
  conversationId: string | null;
  artifactId: string | null;
  scrollOffset: number;
  updatedAt: number;
  /** Saved (unsent) draft text for the resolved conversation, if any. */
  draftText: string;
  /** "saved" = persisted point validated; "fallback" = most recent live
   *  thread; "empty" = nothing to resume (empty installation). */
  reason: "saved" | "fallback" | "empty";
  /** True when a snapshot existed but its conversation had been deleted. */
  savedConversationMissing: boolean;
}

export interface ResumeContext {
  conversations: readonly ContinueConversationLike[];
  artifacts?: readonly ContinueArtifactLike[];
  draftTextById?: Readonly<Record<string, string>>;
}

function byUpdatedDesc(a: ContinueConversationLike, b: ContinueConversationLike): number {
  const ta = parseTime(a.updated_at) || parseTime(a.created_at);
  const tb = parseTime(b.updated_at) || parseTime(b.created_at);
  const na = Number.isFinite(ta) ? ta : Number.NEGATIVE_INFINITY;
  const nb = Number.isFinite(tb) ? tb : Number.NEGATIVE_INFINITY;
  return nb - na || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}

/** A linked artifact only counts when it still exists and belongs to the
 *  resolved conversation (or is unlinked). Anything else is dropped. */
function validLinkedArtifactId(
  snapshot: ContinueResumeSnapshot | null,
  conversationId: string | null,
  artifacts: readonly ContinueArtifactLike[],
): string | null {
  if (!snapshot?.artifactId || !conversationId) return null;
  const artifact = artifacts.find((a) => a.id === snapshot.artifactId);
  if (!artifact) return null;
  if (artifact.conversation_id && artifact.conversation_id !== conversationId) return null;
  return artifact.id;
}

/**
 * Resolve what "Continue" should reopen:
 * - saved snapshot whose conversation and artifact still exist → saved;
 * - saved conversation deleted → most recent live non-placeholder thread
 *   (artifact/scroll from the dead thread are discarded);
 * - no snapshot → same fallback; no conversations at all → empty.
 * Never throws on corrupt/absent input and never invents ids.
 */
export function resolveResumeTarget(
  snapshot: ContinueResumeSnapshot | null,
  context: ResumeContext,
): ResumeResolution {
  const conversations = (context.conversations ?? []).filter((c) => isNonEmptyString(c.id));
  const artifacts = context.artifacts ?? [];
  const draftOf = (id: string) => context.draftTextById?.[id] ?? "";

  if (snapshot?.conversationId) {
    const saved = conversations.find((c) => c.id === snapshot.conversationId);
    if (saved) {
      return {
        conversationId: saved.id,
        artifactId: validLinkedArtifactId(snapshot, saved.id, artifacts),
        scrollOffset: snapshot.scrollOffset,
        updatedAt: snapshot.updatedAt,
        draftText: draftOf(saved.id),
        reason: "saved",
        savedConversationMissing: false,
      };
    }
  }

  const savedConversationMissing = Boolean(snapshot?.conversationId);
  const ordered = [...conversations].sort(byUpdatedDesc);
  const fallback = ordered.find((c) => !isPlaceholderConversationTitle(c.title)) ?? null;
  if (!fallback) {
    return {
      conversationId: null,
      artifactId: null,
      scrollOffset: 0,
      updatedAt: snapshot?.updatedAt ?? 0,
      draftText: "",
      reason: "empty",
      savedConversationMissing,
    };
  }
  return {
    conversationId: fallback.id,
    artifactId: null,
    scrollOffset: 0,
    updatedAt: snapshot?.updatedAt ?? 0,
    draftText: draftOf(fallback.id),
    reason: "fallback",
    savedConversationMissing,
  };
}

export type ContinueItemKind = "resume" | "draft" | "pinned" | "recent" | "project";

export interface ContinueItem {
  kind: ContinueItemKind;
  id: string;
  label: string;
  conversationId: string | null;
  projectId: string | null;
  artifactId: string | null;
  pinned: boolean;
  hasDraft: boolean;
  detail: string;
  updatedAt: string;
}

export interface BuildContinueItemsOptions extends ResumeContext {
  projects?: readonly ContinueProjectLike[];
  snapshot?: ContinueResumeSnapshot | null;
  /** Max conversation entries (resume/draft/pinned/recent). */
  limit?: number;
  /** Max project entries appended after conversations. */
  projectLimit?: number;
  includeProjects?: boolean;
}

/**
 * The combined Continue list: the validated resume point first, then
 * threads with saved drafts (restart-mid-edit work), then pinned, then
 * recent — each conversation exactly once — followed by projects.
 * Placeholder empties are excluded, input order is never mutated, and
 * an empty installation yields an empty list. "New chat" is deliberately
 * not an item: the shell keeps that button permanently reachable.
 */
export function buildContinueItems(options: BuildContinueItemsOptions): ContinueItem[] {
  const limit = Math.max(0, Math.floor(options.limit ?? 6));
  const projectLimit = Math.max(0, Math.floor(options.projectLimit ?? 3));
  const includeProjects = options.includeProjects ?? true;
  const conversations = (options.conversations ?? []).filter((c) => isNonEmptyString(c.id));
  const byId = new Map(conversations.map((c) => [c.id, c]));
  const ordered = [...conversations].sort(byUpdatedDesc);
  const resolution = resolveResumeTarget(options.snapshot ?? null, options);
  const draftOf = (id: string) => options.draftTextById?.[id] ?? "";

  const items: ContinueItem[] = [];
  const seen = new Set<string>();
  const pushConversation = (kind: ContinueItemKind, c: ContinueConversationLike) => {
    if (seen.has(c.id) || items.length >= limit) return;
    // Placeholder empties (“New chat” with no draft) are not unfinished
    // work and never belong in Continue; a placeholder WITH a saved
    // draft is restart-mid-edit work and does belong.
    if (isPlaceholderConversationTitle(c.title) && draftOf(c.id).trim().length === 0) return;
    seen.add(c.id);
    const label = resolveConversationTitle({ currentTitle: c.title, firstUserText: draftOf(c.id) });
    const isResume = resolution.conversationId === c.id && resolution.reason === "saved";
    items.push({
      kind: isResume ? "resume" : kind,
      id: c.id,
      label,
      conversationId: c.id,
      projectId: c.project_id ?? null,
      artifactId: isResume ? resolution.artifactId : null,
      pinned: Boolean(c.pinned),
      hasDraft: draftOf(c.id).trim().length > 0,
      detail: isResume
        ? "Continue where you left off"
        : draftOf(c.id).trim().length > 0
          ? "Saved draft"
          : c.pinned
            ? "Pinned"
            : "Recent",
      updatedAt: c.updated_at ?? c.created_at ?? "",
    });
  };

  if (resolution.conversationId && resolution.reason === "saved") {
    const saved = byId.get(resolution.conversationId);
    if (saved && !isPlaceholderConversationTitle(saved.title)) pushConversation("resume", saved);
    else if (saved && draftOf(saved.id).trim().length > 0) pushConversation("resume", saved);
  }
  for (const c of ordered) {
    if (draftOf(c.id).trim().length > 0 && !isPlaceholderConversationTitle(c.title)) {
      pushConversation("draft", c);
    }
  }
  for (const c of ordered) if (c.pinned) pushConversation("pinned", c);
  for (const c of ordered) pushConversation("recent", c);

  if (includeProjects) {
    const projects = [...(options.projects ?? [])]
      .filter((p) => isNonEmptyString(p.id) && isNonEmptyString(p.name))
      .sort((a, b) => {
        const ta = parseTime(a.updated_at);
        const tb = parseTime(b.updated_at);
        return (Number.isFinite(tb) ? tb : 0) - (Number.isFinite(ta) ? ta : 0) || (a.id < b.id ? -1 : 1);
      });
    for (const p of projects.slice(0, projectLimit)) {
      items.push({
        kind: "project",
        id: `project-${p.id}`,
        label: p.name,
        conversationId: null,
        projectId: p.id,
        artifactId: null,
        pinned: false,
        hasDraft: false,
        detail: "Project",
        updatedAt: p.updated_at ?? "",
      });
    }
  }
  return items;
}

/* ------------------------------------------------------------------ */
/* C02: local search hit hygiene — dedupe, filter, paginate             */
/* ------------------------------------------------------------------ */

export const SEARCH_HIT_PAGE_SIZE = 10;
/** Sentinel filter value for hits whose conversation has no project. */
export const NO_PROJECT_FILTER = "__no_project__";

function isSearchHit(value: unknown): value is SearchHitLike {
  if (!value || typeof value !== "object") return false;
  const h = value as Record<string, unknown>;
  return (
    isNonEmptyString(h.conversation_id) &&
    isNonEmptyString(h.message_id) &&
    typeof h.snippet === "string"
  );
}

/**
 * Deduplicate by message_id ONLY. Repeated hits inside one thread are
 * distinct passages and must survive; the same message returned twice
 * (overlap between result sets) collapses to its first occurrence.
 * Order is preserved (backend returns newest first); hits missing a
 * conversation or message id are dropped as unjumpable.
 */
export function dedupeSearchHits<T extends SearchHitLike>(hits: readonly T[] | null | undefined): T[] {
  const seen = new Set<string>();
  const out: T[] = [];
  for (const hit of hits ?? []) {
    if (!isSearchHit(hit)) continue;
    if (seen.has(hit.message_id)) continue;
    seen.add(hit.message_id);
    out.push(hit);
  }
  return out;
}

export type ConversationProjectLookup =
  | ReadonlyMap<string, string | null>
  | Readonly<Record<string, string | null>>;

export function projectIdForHit(
  hit: SearchHitLike,
  lookup: ConversationProjectLookup | null | undefined,
): string | null {
  if (!lookup) return null;
  const value =
    lookup instanceof Map
      ? lookup.get(hit.conversation_id)
      : (lookup as Readonly<Record<string, string | null>>)[hit.conversation_id];
  return isNonEmptyString(value) ? value : null;
}

/**
 * Filter hits by project. `projectId` null/undefined/"all" keeps every
 * hit; NO_PROJECT_FILTER keeps hits with no project; any other value
 * keeps only hits whose conversation belongs to that project.
 */
export function filterSearchHitsByProject<T extends SearchHitLike>(
  hits: readonly T[],
  projectId: string | null | undefined,
  lookup: ConversationProjectLookup | null | undefined,
): T[] {
  if (!projectId || projectId === "all") return [...hits];
  return hits.filter((hit) => {
    const hitProject = projectIdForHit(hit, lookup);
    return projectId === NO_PROJECT_FILTER ? hitProject === null : hitProject === projectId;
  });
}

export interface SearchHitPage<T> {
  items: T[];
  page: number;
  pageCount: number;
  pageSize: number;
  totalItems: number;
  hasNextPage: boolean;
  hasPreviousPage: boolean;
}

export function paginateSearchHits<T>(
  items: readonly T[],
  page: number,
  pageSize: number = SEARCH_HIT_PAGE_SIZE,
): SearchHitPage<T> {
  const size = Math.max(1, Math.floor(pageSize) || SEARCH_HIT_PAGE_SIZE);
  const totalItems = items.length;
  const pageCount = Math.max(1, Math.ceil(totalItems / size));
  const requested = Math.floor(page);
  const clamped = Number.isFinite(requested) ? Math.min(Math.max(requested, 0), pageCount - 1) : 0;
  const start = clamped * size;
  return {
    items: items.slice(start, start + size),
    page: clamped,
    pageCount,
    pageSize: size,
    totalItems,
    hasNextPage: clamped < pageCount - 1,
    hasPreviousPage: clamped > 0,
  };
}

/** Exact jump target for a hit — both ids, never conversation-only. */
export function buildSearchJumpTarget(hit: SearchHitLike): SearchJumpTarget {
  return { conversation_id: hit.conversation_id, message_id: hit.message_id };
}

export function normalizeSearchJumpTarget(value: unknown): SearchJumpTarget | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const raw = value as Record<string, unknown>;
  if (!isNonEmptyString(raw.conversation_id) || !isNonEmptyString(raw.message_id)) return null;
  return { conversation_id: raw.conversation_id, message_id: raw.message_id };
}

export function saveSearchJumpTarget(
  storage: ContinueStorageLike | null,
  target: SearchJumpTarget,
): void {
  if (!storage) return;
  const normalized = normalizeSearchJumpTarget(target);
  if (!normalized) return;
  try {
    storage.setItem(SEARCH_JUMP_KEY, JSON.stringify(normalized));
  } catch {
    // Storage unavailable — the callback/DOM jump still applies.
  }
}

export function readSearchJumpTarget(
  storage: ContinueStorageLike | null | undefined,
): SearchJumpTarget | null {
  if (!storage) return null;
  try {
    const raw = storage.getItem(SEARCH_JUMP_KEY);
    if (!raw) return null;
    return normalizeSearchJumpTarget(JSON.parse(raw));
  } catch {
    return null;
  }
}

export function clearSearchJumpTarget(storage: ContinueStorageLike | null): void {
  if (!storage) return;
  try {
    storage.removeItem(SEARCH_JUMP_KEY);
  } catch {
    // Storage unavailable — ignore.
  }
}

/** Locale date for a hit timestamp; "" when unparseable (never throws). */
export function formatSearchHitDate(createdAt: string | null | undefined): string {
  if (!createdAt) return "";
  const t = Date.parse(createdAt);
  if (!Number.isFinite(t)) return "";
  try {
    return new Date(t).toLocaleDateString("en-US", {
      month: "short",
      day: "numeric",
      year: "numeric",
    });
  } catch {
    return new Date(t).toISOString().slice(0, 10);
  }
}

export interface SearchSnippetSegment {
  text: string;
  highlighted: boolean;
}

/**
 * Split a snippet into plain/highlighted segments around every query
 * token (case-insensitive, whitespace-split). Pure — the panel renders
 * the segments, so snippet text is never interpreted as markup.
 */
export function splitSearchSnippet(
  snippet: string | null | undefined,
  query: string | null | undefined,
): SearchSnippetSegment[] {
  const text = snippet ?? "";
  if (!text) return [];
  const tokens = [...new Set((query ?? "").toLowerCase().split(/\s+/).filter((t) => t.length >= 2))]
    .sort((a, b) => b.length - a.length);
  if (tokens.length === 0) return [{ text, highlighted: false }];
  const lower = text.toLowerCase();
  const segments: SearchSnippetSegment[] = [];
  let cursor = 0;
  while (cursor < text.length) {
    let nextIndex = -1;
    let nextToken = "";
    for (const token of tokens) {
      const idx = lower.indexOf(token, cursor);
      if (idx >= 0 && (nextIndex === -1 || idx < nextIndex)) {
        nextIndex = idx;
        nextToken = token;
      }
    }
    if (nextIndex === -1) break;
    if (nextIndex > cursor) segments.push({ text: text.slice(cursor, nextIndex), highlighted: false });
    segments.push({ text: text.slice(nextIndex, nextIndex + nextToken.length), highlighted: true });
    cursor = nextIndex + nextToken.length;
  }
  if (cursor < text.length) segments.push({ text: text.slice(cursor), highlighted: false });
  return segments.length > 0 ? segments : [{ text, highlighted: false }];
}
