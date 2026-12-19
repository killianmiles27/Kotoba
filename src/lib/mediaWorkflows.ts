/**
 * E03 OCR · E04 read-aloud · E05 meeting/audio notes · E06 image
 * generation/edit disclosure (pure, import-free frontend helpers).
 *
 * Nothing here touches the DOM, SpeechSynthesis, a network, or storage:
 * callers pass capability snapshots in and apply the returned transitions.
 */

/* ------------------------------------------------------------------ */
/* E03: OCR job state, options, and scan/mixed-PDF detection          */
/* ------------------------------------------------------------------ */

export type OcrJobStatus =
  | "idle" | "queued" | "running" | "cancelled" | "completed" | "failed";

export interface OcrPageRange { startPage: number; endPage: number }

export interface OcrOptions {
  languages: string[];
  pageRange: OcrPageRange | null;
  /** 0..1; pages below this are flagged for review. */
  minConfidence: number;
}

export const NATIVE_TEXT_OCR_THRESHOLD = 80;

export function normalizeOcrOptions(
  input: Partial<OcrOptions> | null | undefined,
  totalPages?: number,
): OcrOptions {
  const rawLangs = input?.languages ?? [];
  const seen = new Set<string>();
  const languages: string[] = [];
  for (const l of rawLangs) {
    const clean = l.trim();
    if (clean && !seen.has(clean.toLowerCase())) {
      seen.add(clean.toLowerCase());
      languages.push(clean);
    }
  }
  if (languages.length === 0) languages.push("eng");

  let pageRange: OcrPageRange | null = null;
  if (input?.pageRange) {
    const total = totalPages && totalPages > 0 ? Math.floor(totalPages) : null;
    let start = Math.floor(input.pageRange.startPage);
    let end = Math.floor(input.pageRange.endPage);
    if (!Number.isFinite(start) || !Number.isFinite(end) || start < 1 || end < start) {
      throw new RangeError(`Invalid OCR page range: ${input.pageRange.startPage}-${input.pageRange.endPage}`);
    }
    if (total !== null) {
      if (start > total) throw new RangeError(`OCR page range starts after last page (${total})`);
      end = Math.min(end, total);
    }
    pageRange = { startPage: start, endPage: end };
  }

  const mc = input?.minConfidence ?? 0.6;
  const minConfidence = Number.isFinite(mc) ? Math.min(1, Math.max(0, mc)) : 0.6;
  return { languages, pageRange, minConfidence };
}

export interface OcrJobState {
  status: OcrJobStatus;
  options: OcrOptions;
  pagesDone: number;
  totalPages: number;
  warnings: string[];
  error: string | null;
}

export function createOcrJobState(options?: Partial<OcrOptions>, totalPages = 0): OcrJobState {
  const total = Number.isFinite(totalPages) && totalPages > 0 ? Math.floor(totalPages) : 0;
  return {
    status: "idle",
    options: normalizeOcrOptions(options ?? null, total || undefined),
    pagesDone: 0,
    totalPages: total,
    warnings: [],
    error: null,
  };
}

export type OcrJobEvent =
  | { type: "queue" }
  | { type: "start" }
  | { type: "page-done"; warning?: string }
  | { type: "complete" }
  | { type: "fail"; error: string }
  | { type: "cancel" }
  | { type: "reset" };

const OCR_TERMINAL: ReadonlySet<OcrJobStatus> = new Set(["cancelled", "completed", "failed"]);

export function reduceOcrJob(state: OcrJobState, event: OcrJobEvent): OcrJobState {
  if (event.type === "reset") return createOcrJobState(state.options, state.totalPages);
  if (OCR_TERMINAL.has(state.status)) return state;
  switch (event.type) {
    case "queue":
      return state.status === "idle" ? { ...state, status: "queued" } : state;
    case "start":
      return state.status === "queued" || state.status === "idle"
        ? { ...state, status: "running" }
        : state;
    case "page-done": {
      if (state.status !== "running") return state;
      return {
        ...state,
        pagesDone: state.pagesDone + 1,
        warnings: event.warning ? [...state.warnings, event.warning] : state.warnings,
      };
    }
    case "complete":
      return state.status === "running" || state.status === "queued"
        ? { ...state, status: "completed" }
        : state;
    case "fail":
      return state.status === "running" || state.status === "queued"
        ? { ...state, status: "failed", error: event.error }
        : state;
    case "cancel":
      return state.status === "running" || state.status === "queued"
        ? { ...state, status: "cancelled" }
        : state;
  }
}

export type OcrConfidenceLevel = "high" | "medium" | "low";

export function normalizeConfidence(c: number): number {
  if (!Number.isFinite(c)) return 0;
  // Accept 0..100 percentages as well as 0..1 fractions.
  const v = c > 1 ? c / 100 : c;
  return Math.min(1, Math.max(0, v));
}

export function classifyOcrConfidence(
  confidence: number,
  minConfidence = 0.6,
): { level: OcrConfidenceLevel; value01: number; needsReview: boolean; warning: string | null } {
  const value01 = normalizeConfidence(confidence);
  const level: OcrConfidenceLevel = value01 >= 0.85 ? "high" : value01 >= 0.6 ? "medium" : "low";
  const needsReview = value01 < minConfidence || level === "low";
  return {
    level,
    value01,
    needsReview,
    warning: needsReview
      ? `Low OCR confidence (${Math.round(value01 * 100)}%) — review recommended`
      : null,
  };
}

export interface OcrPageInput {
  page: number;
  nativeText: string;
  /** True when the page carries a raster image worth OCR-ing. */
  imagePresent?: boolean;
}

export type PdfPageKind = "text" | "scanned" | "mixed" | "blank";

/**
 * Scan/mixed detection: a page with enough embedded text is "text" and must
 * NOT be OCR'd again (that would duplicate the native layer). Some native
 * text plus an image is "mixed" and is OCR'd then merged with dedupe.
 */
export function classifyPdfPage(
  page: OcrPageInput,
  threshold = NATIVE_TEXT_OCR_THRESHOLD,
): PdfPageKind {
  const nativeLen = page.nativeText.trim().length;
  const image = Boolean(page.imagePresent);
  if (nativeLen >= threshold) return "text";
  if (nativeLen > 0 && image) return "mixed";
  if (nativeLen === 0 && image) return "scanned";
  if (nativeLen > 0) return "mixed";
  return "blank";
}

export function shouldOcrPage(
  page: OcrPageInput,
  opts?: { pageRange?: OcrPageRange | null; threshold?: number },
): boolean {
  if (opts?.pageRange && (page.page < opts.pageRange.startPage || page.page > opts.pageRange.endPage)) {
    return false;
  }
  const kind = classifyPdfPage(page, opts?.threshold);
  return kind === "scanned" || kind === "mixed";
}

/** Merge OCR output over preserved native text, dropping duplicate lines. */
export function mergeOcrWithNative(nativeText: string, ocrText: string): string {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const line of [...nativeText.split("\n"), ...ocrText.split("\n")]) {
    const key = line.trim().toLowerCase();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    out.push(line);
  }
  return out.join("\n");
}

/* ------------------------------------------------------------------ */
/* E04: Read-aloud playback state (Web Speech capability snapshot)    */
/* ------------------------------------------------------------------ */

export type ReadAloudStatus =
  | "idle" | "speaking" | "paused" | "interrupted" | "finished" | "unavailable";

export interface ReadAloudCapability {
  supported: boolean;
  voiceCount: number;
  online: boolean;
}

export interface ReadAloudEnvSnapshot {
  hasSpeechSynthesis?: boolean;
  voiceCount?: number;
  onLine?: boolean;
}

/** Pure capability detection from a snapshot the caller took of the platform. */
export function detectReadAloudCapability(env: ReadAloudEnvSnapshot | null | undefined): ReadAloudCapability {
  const supported = Boolean(env?.hasSpeechSynthesis);
  return {
    supported,
    voiceCount: supported ? Math.max(0, Math.floor(env?.voiceCount ?? 0)) : 0,
    online: env?.onLine ?? false,
  };
}

export function readAloudFallbackNotice(cap: ReadAloudCapability): string | null {
  if (!cap.supported) {
    return "Read aloud is unavailable in this browser. The text remains available to read.";
  }
  if (!cap.online && cap.voiceCount === 0) {
    return "Read aloud may be unavailable offline: no local voices were detected. The text remains available to read.";
  }
  return null;
}

export interface ReadAloudState {
  status: ReadAloudStatus;
  rate: number;
  voiceId: string | null;
  text: string;
  notice: string | null;
}

export function createReadAloudState(
  opts?: Partial<ReadAloudState>,
  capability?: ReadAloudCapability,
): ReadAloudState {
  const notice = capability ? readAloudFallbackNotice(capability) : (opts?.notice ?? null);
  return {
    status: capability && !capability.supported ? "unavailable" : (opts?.status ?? "idle"),
    rate: clampRate(opts?.rate ?? 1),
    voiceId: opts?.voiceId ?? null,
    text: opts?.text ?? "",
    notice,
  };
}

export function clampRate(rate: number): number {
  if (!Number.isFinite(rate)) return 1;
  return Math.min(2, Math.max(0.5, Math.round(rate * 100) / 100));
}

export type ReadAloudEvent =
  | { type: "start"; text: string }
  | { type: "pause" }
  | { type: "resume" }
  | { type: "stop" }
  | { type: "finish" }
  | { type: "barge-in" }
  | { type: "set-rate"; rate: number }
  | { type: "set-voice"; voiceId: string | null }
  | { type: "unavailable"; notice: string };

export function reduceReadAloud(state: ReadAloudState, event: ReadAloudEvent): ReadAloudState {
  switch (event.type) {
    case "start":
      if (state.status === "unavailable") return state;
      return { ...state, status: "speaking", text: event.text, notice: null };
    case "pause":
      return state.status === "speaking" ? { ...state, status: "paused" } : state;
    case "resume":
      return state.status === "paused" || state.status === "interrupted"
        ? { ...state, status: "speaking" }
        : state;
    case "stop":
      return state.status === "unavailable"
        ? state
        : { ...state, status: "idle", text: "" };
    case "finish":
      return state.status === "speaking" ? { ...state, status: "finished" } : state;
    case "barge-in":
      // User spoke over playback: halt speaking, keep position so resume is honest.
      return state.status === "speaking" || state.status === "paused"
        ? { ...state, status: "interrupted" }
        : state;
    case "set-rate":
      return { ...state, rate: clampRate(event.rate) };
    case "set-voice":
      return { ...state, voiceId: event.voiceId };
    case "unavailable":
      return { ...state, status: "unavailable", notice: event.notice };
  }
}

export interface VoiceOption { id: string; lang: string; name?: string }

/** Exact lang match, then language-prefix match, then first voice. */
export function selectVoice(
  voices: readonly VoiceOption[],
  preferredLang: string | null,
): VoiceOption | null {
  if (voices.length === 0) return null;
  if (preferredLang) {
    const exact = voices.find((v) => v.lang.toLowerCase() === preferredLang.toLowerCase());
    if (exact) return exact;
    const prefix = preferredLang.split("-")[0]?.toLowerCase();
    const byPrefix = voices.find((v) => v.lang.toLowerCase().startsWith(prefix));
    if (byPrefix) return byPrefix;
  }
  return voices[0] ?? null;
}

/* ------------------------------------------------------------------ */
/* E05: Meeting / audio note model with retention gate                */
/* ------------------------------------------------------------------ */

export interface TranscriptSegment {
  id: string;
  startMs: number;
  endMs: number;
  speaker: string;
  text: string;
  edited: boolean;
}

export interface MeetingDecision {
  id: string;
  text: string;
  segmentId: string | null;
  timestampMs: number | null;
}

export interface MeetingActionItem {
  id: string;
  text: string;
  assignee: string | null;
  segmentId: string | null;
  timestampMs: number | null;
  done: boolean;
}

export type AudioRetentionChoice = "keep" | "discard" | "undecided";

export interface MeetingNote {
  id: string;
  title: string;
  segments: TranscriptSegment[];
  decisions: MeetingDecision[];
  actionItems: MeetingActionItem[];
  /** Explicit retention review — saving audio is gated on this. */
  retentionReviewed: boolean;
  audioRetention: AudioRetentionChoice;
}

export function createMeetingNote(id: string, title: string): MeetingNote {
  return {
    id, title, segments: [], decisions: [], actionItems: [],
    retentionReviewed: false, audioRetention: "undecided",
  };
}

export function addTranscriptSegment(
  note: MeetingNote,
  seg: Omit<TranscriptSegment, "edited"> & { edited?: boolean },
): MeetingNote {
  return { ...note, segments: [...note.segments, { ...seg, edited: seg.edited ?? false }] };
}

export function editTranscriptSegment(note: MeetingNote, segmentId: string, text: string): MeetingNote {
  return {
    ...note,
    segments: note.segments.map((s) => (s.id === segmentId ? { ...s, text, edited: true } : s)),
  };
}

function segmentTimestamp(note: MeetingNote, segmentId: string | null): number | null {
  if (!segmentId) return null;
  return note.segments.find((s) => s.id === segmentId)?.startMs ?? null;
}

export function addDecision(
  note: MeetingNote,
  d: Omit<MeetingDecision, "timestampMs"> & { timestampMs?: number | null },
): MeetingNote {
  const decision: MeetingDecision = {
    ...d,
    timestampMs: d.timestampMs ?? segmentTimestamp(note, d.segmentId),
  };
  return { ...note, decisions: [...note.decisions, decision] };
}

export function addActionItem(
  note: MeetingNote,
  a: Omit<MeetingActionItem, "timestampMs" | "done"> & {
    timestampMs?: number | null; done?: boolean;
  },
): MeetingNote {
  const item: MeetingActionItem = {
    ...a,
    done: a.done ?? false,
    timestampMs: a.timestampMs ?? segmentTimestamp(note, a.segmentId),
  };
  return { ...note, actionItems: [...note.actionItems, item] };
}

export function markRetentionReviewed(note: MeetingNote, choice: AudioRetentionChoice): MeetingNote {
  return { ...note, retentionReviewed: true, audioRetention: choice };
}

export interface MeetingSaveGate {
  canSaveAudio: boolean;
  canSaveTranscript: boolean;
  reasons: string[];
}

export function meetingSaveGate(note: MeetingNote): MeetingSaveGate {
  const reasons: string[] = [];
  if (!note.retentionReviewed) {
    reasons.push("Retention review required before saving audio.");
  } else if (note.audioRetention === "undecided") {
    reasons.push("Choose whether to keep or discard the audio before saving it.");
  } else if (note.audioRetention === "discard") {
    reasons.push("Audio retention was set to discard; only the transcript can be saved.");
  }
  return {
    canSaveAudio: note.retentionReviewed && note.audioRetention === "keep",
    canSaveTranscript: true,
    reasons,
  };
}

export function validateMeetingNote(note: MeetingNote): string[] {
  const issues: string[] = [];
  for (const s of note.segments) {
    if (s.endMs < s.startMs) issues.push(`Segment ${s.id} ends before it starts.`);
    if (!s.speaker.trim()) issues.push(`Segment ${s.id} has no speaker label.`);
  }
  const ids = new Set(note.segments.map((s) => s.id));
  for (const d of note.decisions) {
    if (d.segmentId && !ids.has(d.segmentId)) issues.push(`Decision ${d.id} links to missing segment ${d.segmentId}.`);
  }
  for (const a of note.actionItems) {
    if (a.segmentId && !ids.has(a.segmentId)) issues.push(`Action item ${a.id} links to missing segment ${a.segmentId}.`);
  }
  return issues;
}

/* ------------------------------------------------------------------ */
/* E06: Image creation/edit request, provider gating & disclosure     */
/* ------------------------------------------------------------------ */

export interface ImageProviderCapability {
  providerId: string;
  supportsNativeImageGeneration: boolean;
  supportsImageEditing: boolean;
  /** True when inference runs locally (no remote transfer, no per-image cost). */
  local: boolean;
  costPerImageCents?: number;
}

export type ImageRequestMode = "generate" | "edit";

export interface ImageCreationRequest {
  id: string;
  prompt: string;
  mode: ImageRequestMode;
  providerId: string | null;
  sourceImageId?: string | null;
  /** When true, only a native raster provider is acceptable — no SVG fallback. */
  requireNative?: boolean;
}

export type ImageOutputKind = "native-image" | "html-svg-design" | "unsupported";

export interface ImageRequestAssessment {
  allowed: boolean;
  kind: ImageOutputKind;
  disclosures: string[];
  fallback: string | null;
  reason: string;
}

export const IMAGE_OFFLINE_FALLBACK =
  "Image generation is unavailable offline. A local HTML/SVG design can be created instead; it is not a generated raster image.";

export function assessImageRequest(
  request: ImageCreationRequest,
  provider: ImageProviderCapability | null,
  env: { online: boolean },
): ImageRequestAssessment {
  const nativeOk = provider
    ? request.mode === "generate"
      ? provider.supportsNativeImageGeneration
      : provider.supportsImageEditing
    : false;

  if (provider && nativeOk) {
    if (!provider.local && !env.online) {
      return {
        allowed: false, kind: "unsupported", disclosures: [],
        fallback: IMAGE_OFFLINE_FALLBACK,
        reason: "Remote image provider is unreachable while offline.",
      };
    }
    const disclosures: string[] = [];
    if (!provider.local) {
      disclosures.push(
        `Remote transfer: your prompt${request.mode === "edit" ? " and source image" : ""} will be sent to provider "${provider.providerId}".`,
      );
    } else {
      disclosures.push("Local generation: your prompt stays on this device.");
    }
    if (provider.costPerImageCents && provider.costPerImageCents > 0) {
      disclosures.push(
        `Cost: this ${request.mode === "edit" ? "edit" : "image"} may cost about ${provider.costPerImageCents} cents via "${provider.providerId}".`,
      );
    }
    return {
      allowed: true, kind: "native-image", disclosures, fallback: null,
      reason: `Provider "${provider.providerId}" supports native image ${request.mode === "edit" ? "editing" : "generation"}.`,
    };
  }

  // No native provider: an HTML/SVG design is a different artifact — say so.
  if (request.requireNative) {
    return {
      allowed: false, kind: "unsupported", disclosures: [],
      fallback: "A native raster image was required but no configured provider supports it.",
      reason: "No provider supports native image generation/editing for this request.",
    };
  }
  return {
    allowed: true, kind: "html-svg-design",
    disclosures: [
      "Fallback artifact: this will be an HTML/SVG design, not a native generated raster image.",
    ],
    fallback: "HTML/SVG design fallback (no native raster provider configured).",
    reason: provider
      ? `Provider "${provider.providerId}" does not support native image ${request.mode}.`
      : "No image provider is configured.",
  };
}

export interface ImageVersion {
  id: string;
  requestId: string;
  mediaKind: "raster" | "svg" | "html";
  contentRef: string;
  prompt: string;
  createdAtMs: number;
}

export interface ImageVersionStack {
  versions: ImageVersion[];
  currentIndex: number;
}

export function createImageVersionStack(first?: ImageVersion): ImageVersionStack {
  return first ? { versions: [first], currentIndex: 0 } : { versions: [], currentIndex: -1 };
}

/** Push truncates any redo future above the current version. */
export function pushImageVersion(stack: ImageVersionStack, version: ImageVersion): ImageVersionStack {
  const base = stack.versions.slice(0, stack.currentIndex + 1);
  return { versions: [...base, version], currentIndex: base.length };
}

export function currentImageVersion(stack: ImageVersionStack): ImageVersion | null {
  return stack.versions[stack.currentIndex] ?? null;
}

export function undoImageVersion(stack: ImageVersionStack): ImageVersionStack {
  return stack.currentIndex > 0 ? { ...stack, currentIndex: stack.currentIndex - 1 } : stack;
}

export function redoImageVersion(stack: ImageVersionStack): ImageVersionStack {
  return stack.currentIndex < stack.versions.length - 1
    ? { ...stack, currentIndex: stack.currentIndex + 1 }
    : stack;
}
