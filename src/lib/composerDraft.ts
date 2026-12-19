export const COMPOSER_DRAFT_KEY_PREFIX = "apsis:composer-draft:";
export const COMPOSER_DRAFT_META_KEY_PREFIX = "apsis:composer-draft-meta:";
export const HOME_DRAFT_KEY = "home";

export interface DraftStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface ComposerDraftMeta {
  selectionStart: number | null;
  selectionEnd: number | null;
  selectedProjectId: string | null;
  deepResearch: boolean;
  planMode: boolean;
}

export interface ComposerDraftSnapshot extends ComposerDraftMeta {
  text: string;
}

export interface TransferComposerDraftOptions {
  /**
   * When true, refuses to overwrite a target key that already has stored text
   * or metadata (defensive guard against clobbering an existing conversation).
   */
  preserveExistingTarget?: boolean;
}

export interface TransferComposerDraftResult {
  transferred: boolean;
  snapshot: ComposerDraftSnapshot;
}

export function getDraftStorageKey(key: string): string {
  return `${COMPOSER_DRAFT_KEY_PREFIX}${key}`;
}

export function getDraftMetaStorageKey(key: string): string {
  return `${COMPOSER_DRAFT_META_KEY_PREFIX}${key}`;
}

export function createEmptyDraftSnapshot(): ComposerDraftSnapshot {
  return {
    text: "",
    selectionStart: null,
    selectionEnd: null,
    selectedProjectId: null,
    deepResearch: false,
    planMode: false,
  };
}

export function clampDraftSelection(
  start: number | null | undefined,
  end: number | null | undefined,
  textLength: number,
): { selectionStart: number | null; selectionEnd: number | null } {
  const max = Math.max(0, Number.isFinite(textLength) ? Math.floor(textLength) : 0);
  const validStart = typeof start === "number" && Number.isFinite(start);
  const validEnd = typeof end === "number" && Number.isFinite(end);
  if (!validStart && !validEnd) {
    return { selectionStart: null, selectionEnd: null };
  }
  const rawStart = validStart ? Math.floor(start) : Math.floor(end as number);
  const rawEnd = validEnd ? Math.floor(end) : rawStart;
  const clampedStart = Math.min(Math.max(rawStart, 0), max);
  const clampedEnd = Math.min(Math.max(rawEnd, 0), max);
  return clampedStart <= clampedEnd
    ? { selectionStart: clampedStart, selectionEnd: clampedEnd }
    : { selectionStart: clampedEnd, selectionEnd: clampedStart };
}

export function normalizeDraftSnapshot(snapshot: Partial<ComposerDraftSnapshot>): ComposerDraftSnapshot {
  const text = typeof snapshot.text === "string" ? snapshot.text : "";
  const { selectionStart, selectionEnd } = clampDraftSelection(
    snapshot.selectionStart,
    snapshot.selectionEnd,
    text.length,
  );
  return {
    text,
    selectionStart,
    selectionEnd,
    selectedProjectId:
      typeof snapshot.selectedProjectId === "string" && snapshot.selectedProjectId.length > 0
        ? snapshot.selectedProjectId
        : null,
    deepResearch: Boolean(snapshot.deepResearch),
    planMode: Boolean(snapshot.planMode),
  };
}

export function hasComposerDraftContent(snapshot: ComposerDraftSnapshot): boolean {
  return (
    snapshot.text.length > 0 ||
    snapshot.selectedProjectId !== null ||
    snapshot.deepResearch ||
    snapshot.planMode
  );
}

export function hasComposerDraftMeta(snapshot: ComposerDraftSnapshot): boolean {
  const hasSelection =
    snapshot.text.length > 0 &&
    (snapshot.selectionStart !== null || snapshot.selectionEnd !== null);
  return (
    hasSelection ||
    snapshot.selectedProjectId !== null ||
    snapshot.deepResearch ||
    snapshot.planMode
  );
}

function parseMeta(raw: string | null, textLength: number): ComposerDraftMeta {
  if (!raw) {
    return {
      selectionStart: null,
      selectionEnd: null,
      selectedProjectId: null,
      deepResearch: false,
      planMode: false,
    };
  }
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== "object") {
      return {
        selectionStart: null,
        selectionEnd: null,
        selectedProjectId: null,
        deepResearch: false,
        planMode: false,
      };
    }
    const { selectionStart, selectionEnd } = clampDraftSelection(
      typeof parsed.selectionStart === "number" ? parsed.selectionStart : null,
      typeof parsed.selectionEnd === "number" ? parsed.selectionEnd : null,
      textLength,
    );
    return {
      selectionStart,
      selectionEnd,
      selectedProjectId:
        typeof parsed.selectedProjectId === "string" && parsed.selectedProjectId.length > 0
          ? parsed.selectedProjectId
          : null,
      deepResearch: Boolean(parsed.deepResearch),
      planMode: Boolean(parsed.planMode),
    };
  } catch {
    return {
      selectionStart: null,
      selectionEnd: null,
      selectedProjectId: null,
      deepResearch: false,
      planMode: false,
    };
  }
}

export function readComposerDraft(
  storage: DraftStorageLike | null,
  key: string,
): ComposerDraftSnapshot {
  if (!storage) return createEmptyDraftSnapshot();
  try {
    const text = storage.getItem(getDraftStorageKey(key)) ?? "";
    const meta = parseMeta(storage.getItem(getDraftMetaStorageKey(key)), text.length);
    return {
      text,
      ...meta,
    };
  } catch {
    return createEmptyDraftSnapshot();
  }
}

export function writeComposerDraft(
  storage: DraftStorageLike | null,
  key: string,
  snapshot: ComposerDraftSnapshot,
): void {
  if (!storage) return;
  const normalized = normalizeDraftSnapshot(snapshot);
  try {
    if (normalized.text) {
      storage.setItem(getDraftStorageKey(key), normalized.text);
    } else {
      storage.removeItem(getDraftStorageKey(key));
    }
    if (hasComposerDraftMeta(normalized)) {
      const meta: ComposerDraftMeta = {
        selectionStart: normalized.selectionStart,
        selectionEnd: normalized.selectionEnd,
        selectedProjectId: normalized.selectedProjectId,
        deepResearch: normalized.deepResearch,
        planMode: normalized.planMode,
      };
      storage.setItem(getDraftMetaStorageKey(key), JSON.stringify(meta));
    } else {
      storage.removeItem(getDraftMetaStorageKey(key));
    }
  } catch {
    // Storage unavailable (private mode / quota) — state still lives in memory.
  }
}

export function clearComposerDraft(
  storage: DraftStorageLike | null,
  key: string,
): void {
  if (!storage) return;
  try {
    storage.removeItem(getDraftStorageKey(key));
    storage.removeItem(getDraftMetaStorageKey(key));
  } catch {
    // Storage unavailable — ignore.
  }
}

/**
 * Atomically transfer a composer draft (text, selection, project, modes) from
 * one draft key to another (typically `'home'` -> newly created conversation id).
 * Clears the source slot so the draft is never duplicated on Home.
 */
export function transferComposerDraft(
  storage: DraftStorageLike | null,
  fromKey: string,
  toKey: string,
  snapshot: ComposerDraftSnapshot,
  options?: TransferComposerDraftOptions,
): TransferComposerDraftResult {
  const normalized = normalizeDraftSnapshot(snapshot);
  if (!fromKey || !toKey || fromKey === toKey) {
    return { transferred: false, snapshot: normalized };
  }
  if (options?.preserveExistingTarget && storage) {
    const existing = readComposerDraft(storage, toKey);
    if (hasComposerDraftContent(existing)) {
      return { transferred: false, snapshot: existing };
    }
  }
  writeComposerDraft(storage, toKey, normalized);
  clearComposerDraft(storage, fromKey);
  return { transferred: true, snapshot: normalized };
}
