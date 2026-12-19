/**
 * Per-file attachment feedback for the composer (ROADMAP A03/A04).
 *
 * Pure, dependency-free logic so `scripts/test-frontend-props.mjs` can
 * transpile this module standalone and exercise it deterministically in
 * Node. Limits mirror the backend (`src-tauri/src/knowledge/mod.rs` and
 * `src-tauri/src/commands/mod.rs`):
 * - images: 4 MiB chat payload limit (`MAX_IMAGE_BYTES`)
 * - chat documents/PDFs: 16 MiB extraction read cap (`MAX_TEXT_READ_BYTES`),
 *   checked from `File.size` BEFORE any base64 read
 * - PDF Studio (`read_local_pdf`): 30 MiB limit
 *
 * Validation uses only `{ name, size, type }`, so a huge file is rejected
 * (or routed) without reading a single byte into memory.
 */

/** Chat image payload limit: 4 MiB. Keep in sync with `imageResize.ts`. */
export const IMAGE_MAX_BYTES = 4 * 1024 * 1024;
/** Chat PDF/document extraction limit: 16 MiB. */
export const CHAT_FILE_MAX_BYTES = 16 * 1024 * 1024;
/** Chat PDF limit specifically (same 16 MiB cap, named for the user-facing copy). */
export const CHAT_PDF_MAX_BYTES = 16 * 1024 * 1024;
/** PDF Studio limit (`read_local_pdf`): 30 MiB. */
export const PDF_STUDIO_MAX_BYTES = 30 * 1024 * 1024;

export const MIB = 1024 * 1024;

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < MIB) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / MIB).toFixed(1)} MB`;
}

export interface AttachmentFileLike {
  name: string;
  size: number;
  type?: string;
}

export function extensionOf(filename: string): string {
  const parts = filename.split(".");
  if (parts.length < 2) return "";
  return (parts.pop() ?? "").toLowerCase().trim();
}

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "webp"]);
const DOC_EXTENSIONS = new Set([
  "txt", "md", "csv", "tsv", "json", "xml", "html", "htm", "docx", "xlsx", "pptx", "pdf",
]);
export const SUPPORTED_ATTACHMENT_EXTENSIONS = [
  ...DOC_EXTENSIONS,
  ...IMAGE_EXTENSIONS,
] as const;

export function isSupportedImageExtension(ext: string): boolean {
  return IMAGE_EXTENSIONS.has(ext.toLowerCase());
}

export function isImageAttachmentFile(file: AttachmentFileLike): boolean {
  if (file.type && file.type.toLowerCase().startsWith("image/")) {
    const subtype = file.type.toLowerCase().slice("image/".length);
    return subtype === "png" || subtype === "jpeg" || subtype === "jpg" || subtype === "webp";
  }
  return IMAGE_EXTENSIONS.has(extensionOf(file.name));
}

/** MIME guess from extension (mirrors the composer's historical mapping). */
export function guessMimeTypeForFile(file: AttachmentFileLike): string {
  if (file.type) return file.type;
  const known: Record<string, string> = {
    pdf: "application/pdf",
    docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    pptx: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    csv: "text/csv",
    tsv: "text/tab-separated-values",
    md: "text/markdown",
    txt: "text/plain",
    json: "application/json",
    xml: "application/xml",
    html: "text/html",
    htm: "text/html",
    png: "image/png",
    jpg: "image/jpeg",
    jpeg: "image/jpeg",
    webp: "image/webp",
  };
  return known[extensionOf(file.name)] ?? "application/octet-stream";
}

// ---------------------------------------------------------------------------
// Vision capability (mirrors backend `model_vision_explicitly_unsupported`)
// ---------------------------------------------------------------------------

/** Parse a stored `Model.capabilities` string the way the backend does. */
export function parseModelCapabilities(capabilities: string | null | undefined): string[] {
  if (!capabilities) return [];
  const trimmed = capabilities.trim();
  if (!trimmed) return [];
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (Array.isArray(parsed)) {
      return parsed
        .filter((v): v is string => typeof v === "string")
        .map((v) => v.trim())
        .filter(Boolean);
    }
  } catch {
    // fall through to token parsing
  }
  return trimmed
    .split(/[^A-Za-z0-9_-]+/)
    .map((t) => t.trim())
    .filter(Boolean);
}

/**
 * True only when the model declares explicit non-empty capabilities that do
 * not include `vision`. Empty/unknown capabilities mean "unknown" and are
 * treated as vision-capable, exactly like the backend gate.
 */
export function modelVisionExplicitlyUnsupported(
  capabilities: string | null | undefined,
): boolean {
  const parsed = parseModelCapabilities(capabilities);
  return parsed.length > 0 && !parsed.some((cap) => cap.toLowerCase() === "vision");
}

export function visionUnsupportedWarning(modelName?: string | null): string {
  const who = modelName ? `“${modelName}”` : "The selected model";
  return (
    `${who} has no vision capability, so it cannot see attached images. ` +
    "The image is attached but will be omitted from what the model receives — " +
    "switch to a vision-capable model to have it analysed."
  );
}

// ---------------------------------------------------------------------------
// Pre-read validation
// ---------------------------------------------------------------------------

export type AttachmentVerdictCode =
  | "ok"
  | "empty"
  | "image-too-large"
  | "pdf-too-large-for-chat"
  | "file-too-large"
  | "unsupported-type";

export type AttachmentFeedbackAction = "resize-image" | "open-pdf-studio" | "convert" | null;

export interface AttachmentVerdict {
  ok: boolean;
  code: AttachmentVerdictCode;
  kind: "image" | "pdf" | "document" | "other";
  /** Disposition when `ok` is false: `failed` = actionable error, `skipped` = intentionally not attached. */
  disposition: "failed" | "skipped" | null;
  action: AttachmentFeedbackAction;
  message: string;
}

const CONVERSION_ADVICE: Record<string, string> = {
  doc: "Convert the legacy Word file to .docx (Word: File → Save As → Word Document (.docx)), then attach it again.",
  xls: "Convert the legacy Excel file to .xlsx (Excel: File → Save As → Excel Workbook (.xlsx)), then attach it again.",
  ppt: "Convert the legacy PowerPoint file to .pptx (PowerPoint: File → Save As → PowerPoint Presentation (.pptx)), then attach it again.",
  rtf: "Convert the RTF file to .docx or plain .txt, then attach it again.",
  odt: "Convert the OpenDocument file to .docx or .pdf, then attach it again.",
  ods: "Convert the OpenDocument spreadsheet to .xlsx or .csv, then attach it again.",
  odp: "Convert the OpenDocument presentation to .pptx or .pdf, then attach it again.",
  epub: "Convert the ebook to .pdf or .txt, then attach it again.",
  gif: "Convert the GIF to PNG, JPG or WebP, then attach it again.",
  bmp: "Convert the BMP image to PNG, JPG or WebP, then attach it again.",
  tiff: "Convert the TIFF image to PNG, JPG or WebP, then attach it again.",
  tif: "Convert the TIFF image to PNG, JPG or WebP, then attach it again.",
  svg: "Export the SVG as PNG or JPG, then attach it again.",
  heic: "Convert the HEIC photo to JPG, then attach it again.",
  heif: "Convert the HEIF photo to JPG, then attach it again.",
  zip: "Unzip the archive first, then attach the extracted files.",
  rar: "Extract the archive first, then attach the extracted files.",
  "7z": "Extract the archive first, then attach the extracted files.",
  mp3: "Chat attachments cannot transcribe audio — paste a transcript as .txt, or use dictation/voice-to-text for audio.",
  wav: "Chat attachments cannot transcribe audio — paste a transcript as .txt, or use dictation/voice-to-text for audio.",
  m4a: "Chat attachments cannot transcribe audio — paste a transcript as .txt, or use dictation/voice-to-text for audio.",
  mp4: "Chat attachments cannot read video — attach a screenshot as PNG/JPG or a transcript as .txt instead.",
  mov: "Chat attachments cannot read video — attach a screenshot as PNG/JPG or a transcript as .txt instead.",
};

export function conversionAdviceFor(file: AttachmentFileLike): string {
  const ext = extensionOf(file.name);
  const specific = CONVERSION_ADVICE[ext];
  if (specific) return specific;
  return (
    `Convert “${file.name}” to a supported format ` +
    `(${SUPPORTED_ATTACHMENT_EXTENSIONS.join(", ")}) and attach it again.`
  );
}

/**
 * Validate type and size from metadata only — call this BEFORE any base64
 * read so oversized/unsupported files never get read into memory.
 */
export function classifyAttachmentFile(file: AttachmentFileLike): AttachmentVerdict {
  const ext = extensionOf(file.name);
  const isImage = isImageAttachmentFile(file);
  const kind: AttachmentVerdict["kind"] = isImage
    ? "image"
    : ext === "pdf" || file.type === "application/pdf"
      ? "pdf"
      : DOC_EXTENSIONS.has(ext)
        ? "document"
        : "other";

  if (!file.name.trim()) {
    return {
      ok: false, code: "empty", kind, disposition: "failed", action: "convert",
      message: "This file has no filename, so its type cannot be checked. Rename it (keeping its extension) and try again.",
    };
  }
  if (file.size <= 0) {
    return {
      ok: false, code: "empty", kind, disposition: "failed", action: null,
      message: `“${file.name}” is empty (0 bytes), so there is nothing to attach.`,
    };
  }

  if (isImage) {
    if (file.size > IMAGE_MAX_BYTES) {
      return {
        ok: false, code: "image-too-large", kind, disposition: "failed", action: "resize-image",
        message:
          `Image “${file.name}” is ${formatByteSize(file.size)}, over the 4 MiB chat image limit — ` +
          "it was not attached. Use “Resize & attach” to shrink it locally, or compress it yourself and try again.",
      };
    }
    return { ok: true, code: "ok", kind, disposition: null, action: null, message: "Attached." };
  }

  if (kind === "pdf") {
    if (file.size > CHAT_PDF_MAX_BYTES) {
      const studioRoute =
        file.size <= PDF_STUDIO_MAX_BYTES
          ? "Open it in PDF Studio instead (PDF Studio accepts PDFs up to 30 MiB), or split/compress it to 16 MiB or less and attach it here."
          : "It also exceeds the 30 MiB PDF Studio limit, so split or compress it first — then open the smaller file in PDF Studio (up to 30 MiB) or attach it here (up to 16 MiB).";
      return {
        ok: false, code: "pdf-too-large-for-chat", kind, disposition: "skipped",
        action: file.size <= PDF_STUDIO_MAX_BYTES ? "open-pdf-studio" : null,
        message:
          `PDF “${file.name}” is ${formatByteSize(file.size)}. Chat attachments accept PDFs up to 16 MiB; ` +
          `PDF Studio accepts up to 30 MiB. ${studioRoute}`,
      };
    }
    return { ok: true, code: "ok", kind, disposition: null, action: null, message: "Attached." };
  }

  if (kind === "document") {
    if (file.size > CHAT_FILE_MAX_BYTES) {
      return {
        ok: false, code: "file-too-large", kind, disposition: "skipped", action: null,
        message:
          `“${file.name}” is ${formatByteSize(file.size)}, over the 16 MiB chat file limit — it was not read. ` +
          "Split it, remove unneeded sheets/pages, or compress it and try again.",
      };
    }
    return { ok: true, code: "ok", kind, disposition: null, action: null, message: "Attached." };
  }

  return {
    ok: false, code: "unsupported-type", kind, disposition: "skipped", action: "convert",
    message:
      `Unsupported file type${ext ? ` (.${ext})` : ""} for “${file.name}” — it was not attached. ` +
      conversionAdviceFor(file),
  };
}

// ---------------------------------------------------------------------------
// Per-file feedback state machine + batch processing
// ---------------------------------------------------------------------------

export type AttachmentFileState = "pending" | "ready" | "partial" | "skipped" | "failed";

export interface AttachmentFeedbackEntry {
  id: string;
  filename: string;
  byteSize: number;
  mimeType: string;
  kind: AttachmentVerdict["kind"];
  state: AttachmentFileState;
  code: AttachmentVerdictCode | "attach-failed" | null;
  message: string;
  action: AttachmentFeedbackAction;
}

export interface AttachmentSummary {
  total: number;
  pending: number;
  ready: number;
  partial: number;
  skipped: number;
  failed: number;
  /** True when the batch is mixed (some attached, some not) — the "partial" batch outcome. */
  hasPartialOutcome: boolean;
  label: string;
}

export function summarizeAttachmentFeedback(
  entries: readonly AttachmentFeedbackEntry[],
): AttachmentSummary {
  const counts: Record<AttachmentFileState, number> = {
    pending: 0, ready: 0, partial: 0, skipped: 0, failed: 0,
  };
  for (const e of entries) counts[e.state] += 1;
  const attached = counts.ready + counts.partial;
  const notAttached = counts.skipped + counts.failed;
  const hasPartialOutcome = attached > 0 && notAttached > 0;
  const parts: string[] = [];
  if (counts.ready) parts.push(`${counts.ready} ready`);
  if (counts.partial) parts.push(`${counts.partial} attached with a warning`);
  if (counts.skipped) parts.push(`${counts.skipped} skipped`);
  if (counts.failed) parts.push(`${counts.failed} failed`);
  if (counts.pending) parts.push(`${counts.pending} pending`);
  return {
    total: entries.length,
    ...counts,
    hasPartialOutcome,
    label: entries.length === 0 ? "" : parts.join(" · "),
  };
}

let feedbackSeq = 0;
export function createFeedbackEntry(file: AttachmentFileLike, id?: string): AttachmentFeedbackEntry {
  const verdict = classifyAttachmentFile(file);
  return {
    id: id ?? `attach-${++feedbackSeq}-${Math.random().toString(36).slice(2, 8)}`,
    filename: file.name,
    byteSize: file.size,
    mimeType: guessMimeTypeForFile(file),
    kind: verdict.kind,
    state: "pending",
    code: null,
    message: "Waiting…",
    action: null,
  };
}

/**
 * When a whole batch fails pre-read validation, return the entries already
 * marked failed/skipped (so the caller can show them and stop — no
 * conversation needs creating, nothing is read). Returns `null` when at
 * least one file is attachable and processing should proceed.
 */
export function rejectedEntriesIfNoneAttachable(
  entries: readonly AttachmentFeedbackEntry[],
): AttachmentFeedbackEntry[] | null {
  const verdicts = entries.map((e) =>
    classifyAttachmentFile({ name: e.filename, size: e.byteSize, type: e.mimeType }),
  );
  if (verdicts.some((v) => v.ok)) return null;
  return entries.map((e, i) => ({
    ...e,
    state: verdicts[i].disposition ?? "skipped",
    code: verdicts[i].code,
    message: verdicts[i].message,
    action: verdicts[i].action,
  }));
}

export function transitionFeedbackEntry(
  entry: AttachmentFeedbackEntry,
  patch: Partial<AttachmentFeedbackEntry>,
): AttachmentFeedbackEntry {
  return { ...entry, ...patch };
}

export interface AttachOneDeps {
  /** Reads + attaches ONE already-validated file. Must throw on failure. */
  attach: (file: AttachmentFileLike) => Promise<{ filename?: string; mime_type?: string } | void>;
  visionUnsupported?: boolean;
  visionModelName?: string | null;
  onState?: (entry: AttachmentFeedbackEntry) => void;
}

/**
 * Process a single file: pre-read validation first, then (only when valid)
 * the caller's read+attach. Never throws — failures become a `failed`
 * entry with the raw error in `message`, so a batch can continue past
 * them. Retrying a failed file is just calling this again with the same
 * original file; no other file is touched.
 */
export async function processSingleAttachment(
  file: AttachmentFileLike,
  deps: AttachOneDeps,
  entryId?: string,
): Promise<AttachmentFeedbackEntry> {
  const entry = createFeedbackEntry(file, entryId);
  const verdict = classifyAttachmentFile(file);
  if (!verdict.ok) {
    const skipped: AttachmentFeedbackEntry = {
      ...entry,
      state: verdict.disposition ?? "skipped",
      code: verdict.code,
      message: verdict.message,
      action: verdict.action,
    };
    deps.onState?.(skipped);
    return skipped;
  }

  deps.onState?.({ ...entry, state: "pending", message: "Attaching…" });
  try {
    await deps.attach(file);
  } catch (err) {
    const failed: AttachmentFeedbackEntry = {
      ...entry,
      state: "failed",
      code: "attach-failed",
      message: err instanceof Error && err.message.trim() ? err.message.trim() : `Could not attach “${file.name}”.`,
      action: verdict.kind === "image" ? "resize-image" : null,
    };
    deps.onState?.(failed);
    return failed;
  }

  if (verdict.kind === "image" && deps.visionUnsupported) {
    const partial: AttachmentFeedbackEntry = {
      ...entry,
      state: "partial",
      code: "ok",
      message: visionUnsupportedWarning(deps.visionModelName),
      action: null,
    };
    deps.onState?.(partial);
    return partial;
  }
  const ready: AttachmentFeedbackEntry = {
    ...entry, state: "ready", code: "ok", message: "Attached.", action: null,
  };
  deps.onState?.(ready);
  return ready;
}

/**
 * Process a mixed batch strictly one file at a time, continuing past
 * failures/skips instead of aborting. Returns one entry per input file,
 * in input order.
 */
export async function processAttachmentBatch(
  files: readonly AttachmentFileLike[],
  deps: AttachOneDeps,
): Promise<AttachmentFeedbackEntry[]> {
  const results: AttachmentFeedbackEntry[] = [];
  for (const file of files) {
    results.push(await processSingleAttachment(file, deps));
  }
  return results;
}

/** An attached image row with no payload must never be shown as ready. */
export function imageAttachmentLooksReady(att: {
  mime_type?: string | null;
  image_base64?: string | null;
}): boolean {
  const mime = (att.mime_type ?? "").toLowerCase();
  if (!mime.startsWith("image/")) return true;
  return typeof att.image_base64 === "string" && att.image_base64.trim().length > 0;
}
