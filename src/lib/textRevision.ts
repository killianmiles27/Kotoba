/**
 * Pure targeted-selection revision helpers (D02).
 *
 * The model produces a revised version of *only the selected span*; this
 * module owns everything around that call so the surrounding document can
 * never be disturbed by accident:
 *  - revision presets (shorten / expand / rewrite / tone / reading level /
 *    custom instruction) rendered as a deterministic instruction string;
 *  - line- and word-level diff hunks between original and revised text;
 *  - accept/reject per hunk, reconstructed back into the original line order;
 *  - apply-only-selected-span splicing, so tables, footnotes and citations
 *    outside the span are byte-for-byte untouched;
 *  - a pure multi-step undo/redo stack over applied revisions.
 *
 * No I/O, no model calls, no mutation of inputs — every function returns
 * new values, which keeps the regression tests deterministic.
 */

// ---------------------------------------------------------------------------
// Presets
// ---------------------------------------------------------------------------

export type RevisionPresetId =
  | "shorten"
  | "expand"
  | "rewrite"
  | "formal"
  | "casual"
  | "simplify"
  | "custom";

export interface RevisionPreset {
  id: RevisionPresetId;
  label: string;
  instruction: string;
}

export const REVISION_PRESETS: readonly RevisionPreset[] = [
  {
    id: "shorten",
    label: "Shorten",
    instruction: "Make it shorter and tighter. Keep every number, name, link and citation, and drop only filler and repetition.",
  },
  {
    id: "expand",
    label: "Expand",
    instruction: "Expand it with helpful detail and clearer connections between ideas. Do not invent facts, numbers or citations that are not in the selection.",
  },
  {
    id: "rewrite",
    label: "Rewrite",
    instruction: "Rewrite it clearly in fresh wording. Keep the same meaning, structure, numbers, links and citations, and match the surrounding tone.",
  },
  {
    id: "formal",
    label: "Formal tone",
    instruction: "Rewrite it in a formal, professional tone. Keep the same meaning, numbers, links and citations.",
  },
  {
    id: "casual",
    label: "Casual tone",
    instruction: "Rewrite it in a relaxed, conversational tone. Keep the same meaning, numbers, links and citations, and avoid slang.",
  },
  {
    id: "simplify",
    label: "Simpler reading level",
    instruction: "Rewrite it at a simpler reading level: short plain sentences and everyday words. Keep every number, link and citation exactly.",
  },
] as const;

export function getRevisionPreset(id: RevisionPresetId): RevisionPreset | null {
  return REVISION_PRESETS.find((p) => p.id === id) ?? null;
}

/**
 * Deterministic instruction for revising only `selection`. The caller sends
 * this (plus the selection) to whatever model/revision endpoint it uses;
 * this helper itself never calls a model.
 */
export function buildRevisionInstruction(
  selection: string,
  presetId: RevisionPresetId,
  customInstruction?: string,
): string {
  const custom = (customInstruction ?? "").trim();
  let directive: string;
  if (presetId === "custom") {
    if (!custom) throw new Error("A custom revision instruction is required for the custom preset.");
    directive = custom;
  } else {
    const preset = getRevisionPreset(presetId);
    if (!preset) throw new Error(`Unknown revision preset: ${presetId}`);
    directive = custom ? `${preset.instruction} Additional instruction: ${custom}` : preset.instruction;
  }
  return [
    "Revise ONLY the selected text below. Return only the revised selected text — no preamble, no explanation, no code fences.",
    "Preserve every number, proper name, link, footnote and citation exactly as written unless the instruction says otherwise.",
    `Instruction: ${directive}`,
    "",
    "--- Selected text ---",
    selection,
  ].join("\n");
}

// ---------------------------------------------------------------------------
// Spans + protected regions (tables / footnotes / citations outside a span)
// ---------------------------------------------------------------------------

export interface TextSpan {
  start: number;
  end: number;
}

export interface ProtectedSpan extends TextSpan {
  kind: "table" | "code-block" | "inline-code" | "link" | "url" | "footnote" | "citation" | "math";
}

const PROTECTED_PATTERNS: { kind: ProtectedSpan["kind"]; re: RegExp }[] = [
  { kind: "math", re: /\$\$[\s\S]+?\$\$/g },
  { kind: "inline-code", re: /`[^`\n]+`/g },
  { kind: "link", re: /!?\[[^\]]*\]\([^)]*\)/g },
  { kind: "footnote", re: /\[\^[^\]]+\]/g },
  { kind: "citation", re: /\[[^\]\n]*\d[^\]\n]*\]/g },
  { kind: "citation", re: /\([^()\n]*\b(?:19|20)\d{2}[a-z]?\)/g },
  { kind: "url", re: /https?:\/\/[^\s)\]]+/g },
];

/** Regions that must survive a targeted revision untouched. */
export function findProtectedSpans(text: string): ProtectedSpan[] {
  const spans: ProtectedSpan[] = [];
  const lines = text.split("\n");
  let offset = 0;
  let inFence = false;
  let fenceStart = 0;
  lines.forEach((line, idx) => {
    if (/^\s*```/.test(line)) {
      if (!inFence) {
        inFence = true;
        fenceStart = offset;
      } else {
        inFence = false;
        spans.push({ kind: "code-block", start: fenceStart, end: offset + line.length });
      }
    } else if (!inFence) {
      const trimmed = line.trim();
      if (trimmed.startsWith("|") || /^\[\^[^\]]+\]:/.test(trimmed)) {
        spans.push({
          kind: trimmed.startsWith("|") ? "table" : "footnote",
          start: offset,
          end: offset + line.length,
        });
      }
    }
    void idx;
    offset += line.length + 1;
  });
  if (inFence) spans.push({ kind: "code-block", start: fenceStart, end: text.length });
  for (const { kind, re } of PROTECTED_PATTERNS) {
    for (const match of text.matchAll(re)) {
      const start = match.index ?? 0;
      // Don't double-report protected regions already covered by a fence/table line.
      if (spans.some((s) => start >= s.start && start < s.end)) continue;
      spans.push({ kind, start, end: start + match[0].length });
    }
  }
  return spans.sort((a, b) => a.start - b.start || a.end - b.end);
}

export function validateSpan(text: string, span: TextSpan): TextSpan {
  if (!Number.isInteger(span.start) || !Number.isInteger(span.end)) {
    throw new RangeError(`Span bounds must be integers, got [${span.start}, ${span.end}).`);
  }
  if (span.start < 0 || span.end < span.start || span.end > text.length) {
    throw new RangeError(`Span [${span.start}, ${span.end}) is outside text of length ${text.length}.`);
  }
  return { start: span.start, end: span.end };
}

/**
 * Splice a revised selection into the full text. Only `[span.start, span.end)`
 * changes — everything before and after (including tables, footnotes and
 * citations) is preserved byte-for-byte by construction.
 */
export function applyRevisionToSpan(fullText: string, span: TextSpan, revisedSelection: string): string {
  const valid = validateSpan(fullText, span);
  return `${fullText.slice(0, valid.start)}${revisedSelection}${fullText.slice(valid.end)}`;
}

export interface SpanRevisionResult {
  text: string;
  /** Protected regions overlapping the replaced span (callers may warn). */
  overlappingProtected: ProtectedSpan[];
  /** True when every protected region outside the span survived verbatim. */
  protectedOutsidePreserved: boolean;
}

export function reviseSpan(fullText: string, span: TextSpan, revisedSelection: string): SpanRevisionResult {
  const valid = validateSpan(fullText, span);
  const protectedSpans = findProtectedSpans(fullText);
  const overlapping = protectedSpans.filter((s) => s.start < valid.end && valid.start < s.end);
  const text = applyRevisionToSpan(fullText, valid, revisedSelection);
  const delta = revisedSelection.length - (valid.end - valid.start);
  const preserved = protectedSpans
    .filter((s) => !(s.start < valid.end && valid.start < s.end))
    .every((s) => {
      const shiftedStart = s.start >= valid.end ? s.start + delta : s.start;
      const shiftedEnd = s.end >= valid.end ? s.end + delta : s.end;
      return text.slice(shiftedStart, shiftedEnd) === fullText.slice(s.start, s.end);
    });
  return { text, overlappingProtected: overlapping, protectedOutsidePreserved: preserved };
}

// ---------------------------------------------------------------------------
// Diff hunks (lines + words) with accept/reject
// ---------------------------------------------------------------------------

export type DiffHunkType = "equal" | "insert" | "delete" | "replace";

export interface DiffHunk {
  id: string;
  type: DiffHunkType;
  originalLines: string[];
  revisedLines: string[];
  originalStartLine: number;
  revisedStartLine: number;
}

function lcsOps<T>(a: readonly T[], b: readonly T[], eq: (x: T, y: T) => boolean): { type: "equal" | "delete" | "insert"; aIndex: number; bIndex: number }[] {
  const n = a.length;
  const m = b.length;
  if (n * m > 2_000_000) {
    // Deterministic fallback for pathological inputs: one replace hunk.
    return [
      ...a.map((_, i) => ({ type: "delete" as const, aIndex: i, bIndex: -1 })),
      ...b.map((_, j) => ({ type: "insert" as const, aIndex: -1, bIndex: j })),
    ];
  }
  const dp: number[][] = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i -= 1) {
    for (let j = m - 1; j >= 0; j -= 1) {
      dp[i][j] = eq(a[i], b[j]) ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const ops: { type: "equal" | "delete" | "insert"; aIndex: number; bIndex: number }[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (eq(a[i], b[j])) {
      ops.push({ type: "equal", aIndex: i, bIndex: j });
      i += 1;
      j += 1;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      ops.push({ type: "delete", aIndex: i, bIndex: -1 });
      i += 1;
    } else {
      ops.push({ type: "insert", aIndex: -1, bIndex: j });
      j += 1;
    }
  }
  while (i < n) { ops.push({ type: "delete", aIndex: i, bIndex: -1 }); i += 1; }
  while (j < m) { ops.push({ type: "insert", aIndex: -1, bIndex: j }); j += 1; }
  return ops;
}

function hunksFromTokens<T>(
  original: readonly T[],
  revised: readonly T[],
  eq: (x: T, y: T) => boolean,
  render: (t: T) => string,
): DiffHunk[] {
  const ops = lcsOps(original, revised, eq);
  const hunks: DiffHunk[] = [];
  let k = 0;
  const push = (type: DiffHunkType, o: T[], r: T[], oStart: number, rStart: number) => {
    hunks.push({
      id: `hunk-${hunks.length}`,
      type,
      originalLines: o.map(render),
      revisedLines: r.map(render),
      originalStartLine: oStart,
      revisedStartLine: rStart,
    });
  };
  let oPos = 0;
  let rPos = 0;
  while (k < ops.length) {
    if (ops[k].type === "equal") {
      const oStart = oPos;
      const rStart = rPos;
      const o: T[] = [];
      const r: T[] = [];
      while (k < ops.length && ops[k].type === "equal") {
        o.push(original[ops[k].aIndex]);
        r.push(revised[ops[k].bIndex]);
        oPos += 1;
        rPos += 1;
        k += 1;
      }
      push("equal", o, r, oStart, rStart);
    } else {
      const oStart = oPos;
      const rStart = rPos;
      const o: T[] = [];
      const r: T[] = [];
      while (k < ops.length && ops[k].type !== "equal") {
        if (ops[k].type === "delete") { o.push(original[ops[k].aIndex]); oPos += 1; }
        else { r.push(revised[ops[k].bIndex]); rPos += 1; }
        k += 1;
      }
      push(o.length && r.length ? "replace" : o.length ? "delete" : "insert", o, r, oStart, rStart);
    }
  }
  return hunks;
}

/** Line-level diff hunks between the original selection and its revision. */
export function diffLines(original: string, revised: string): DiffHunk[] {
  return hunksFromTokens(original.split("\n"), revised.split("\n"), (x, y) => x === y, (t) => t);
}

export interface WordToken { text: string; /** includes preceding whitespace */ }

export function tokenizeWords(text: string): string[] {
  return text.match(/\s+|\S+/g) ?? [];
}

/** Word-level diff hunks (whitespace tokens kept verbatim for reconstruction). */
export function diffWords(original: string, revised: string): DiffHunk[] {
  const a = tokenizeWords(original);
  const b = tokenizeWords(revised);
  return hunksFromTokens(a, b, (x, y) => x === y, (t) => t).map((h) => ({
    ...h,
    originalLines: [h.originalLines.join("")],
    revisedLines: [h.revisedLines.join("")],
  }));
}

export type HunkDecision = "accept" | "reject";

/**
 * Rebuild the selection applying only accepted hunks. Equal hunks always
 * pass through; accepted delete/insert/replace take the revised side,
 * rejected ones keep (or omit) the original side. Missing decisions
 * default to accept for changed hunks.
 */
export function applyAcceptedLineHunks(
  original: string,
  revised: string,
  decisions: ReadonlyMap<string, HunkDecision> | Record<string, HunkDecision>,
): string {
  const hunks = diffLines(original, revised);
  const decide = (id: string): HunkDecision =>
    decisions instanceof Map
      ? ((decisions as ReadonlyMap<string, HunkDecision>).get(id) ?? "accept")
      : ((decisions as Record<string, HunkDecision>)[id] ?? "accept");
  const out: string[] = [];
  for (const hunk of hunks) {
    if (hunk.type === "equal") out.push(...hunk.originalLines);
    else if (decide(hunk.id) === "accept") out.push(...hunk.revisedLines);
    else out.push(...hunk.originalLines);
  }
  return out.join("\n");
}

/** Accept/reject a single hunk id (convenience over a plain-object decision map). */
export function decideHunk(
  decisions: Readonly<Record<string, HunkDecision>>,
  hunkId: string,
  decision: HunkDecision,
): Record<string, HunkDecision> {
  return { ...decisions, [hunkId]: decision };
}

// ---------------------------------------------------------------------------
// Multi-step undo/redo stack (pure, immutable)
// ---------------------------------------------------------------------------

export interface RevisionHistory {
  past: string[];
  present: string;
  future: string[];
}

const HISTORY_LIMIT = 100;

export function createRevisionHistory(initial: string): RevisionHistory {
  return { past: [], present: initial, future: [] };
}

export function pushRevision(history: RevisionHistory, next: string): RevisionHistory {
  if (next === history.present) return history;
  return {
    past: [...history.past.slice(-(HISTORY_LIMIT - 1)), history.present],
    present: next,
    future: [],
  };
}

export function canUndoRevision(history: RevisionHistory): boolean {
  return history.past.length > 0;
}

export function canRedoRevision(history: RevisionHistory): boolean {
  return history.future.length > 0;
}

export function undoRevision(history: RevisionHistory): RevisionHistory {
  if (!history.past.length) return history;
  const previous = history.past[history.past.length - 1];
  return {
    past: history.past.slice(0, -1),
    present: previous,
    future: [history.present, ...history.future],
  };
}

export function redoRevision(history: RevisionHistory): RevisionHistory {
  if (!history.future.length) return history;
  const [next, ...rest] = history.future;
  return {
    past: [...history.past, history.present],
    present: next,
    future: rest,
  };
}
