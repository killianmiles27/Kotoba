import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, MotionConfig, motion, useReducedMotion } from "framer-motion";
import {
  Palette,
  ZoomIn,
  ZoomOut,
  Download,
  Code2,
  Maximize2,
  Minimize2,
  X,
  Scan,
  ChevronDown,
  Printer,
  Image as ImageIcon,
  FileCode2,
} from "lucide-react";
import { useKotobaStore } from "../../../lib/store";
import type { Artifact, ExportResult } from "../../../lib/types";
import { openPathInDefaultApp } from "../../../lib/ipc";
import { AgentCursorOverlay } from "../../../components/AgentCursorOverlay";
import { useMenuKeyboard } from "../../../app/useMenuKeyboard";

interface DesignToast {
  message: string;
  path?: string;
}

/** Last path segment of an exported file, for the toast label. */
function exportFileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

interface DesignPayload {
  width: number;
  height: number;
  palette?: string;
  title?: string;
  html: string;
}

/**
 * Artboard markup is untrusted (model-generated, imported, or hand-edited in
 * the source editor) and the preview injects it with dangerouslySetInnerHTML.
 * Sanitize before it reaches the DOM: drop script/iframe/object/embed/link/
 * meta/base elements, every on* event attribute, and javascript:/vbscript:/
 * data:text/html URLs. DOMParser never executes what it parses; the regex
 * fallback only runs where there is no DOM (unit tests, SSR).
 */
const BLOCKED_ELEMENTS = "script,iframe,object,embed,link,meta,base";
const URL_ATTRIBUTES = new Set(["href", "src", "xlink:href", "action", "formaction", "poster", "srcset"]);
const DANGEROUS_URL = /^(javascript:|vbscript:|data:text\/html)/;
const DANGEROUS_STYLE = /expression\(|javascript:|url\(\s*['"]?\s*(javascript|data:text\/html)/i;

function isDangerousUrl(value: string): boolean {
  return DANGEROUS_URL.test(value.replace(/[\u0000- ]+/g, "").toLowerCase());
}

function stripWithRegex(raw: string): string {
  return raw
    .replace(/<\s*(script|iframe|object|embed|link|meta|base)\b[\s\S]*?<\s*\/\s*\1\s*>/gi, "")
    .replace(/<\s*(script|iframe|object|embed|link|meta|base)\b[^>]*\/?>/gi, "")
    .replace(/\son[a-z]+\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi, "")
    .replace(
      /\s(href|src|xlink:href|action|formaction|poster|srcset)\s*=\s*("|')?\s*(javascript|vbscript|data:text\/html)[^"'\s>]*/gi,
      "",
    );
}

function sanitizeDesignHtml(raw: string): string {
  if (!raw) return "";
  if (typeof DOMParser === "undefined") return stripWithRegex(raw);
  const doc = new DOMParser().parseFromString(`<div id="kotoba-design-root">${raw}</div>`, "text/html");
  const root = doc.getElementById("kotoba-design-root") ?? doc.body;
  for (const blocked of Array.from(root.querySelectorAll(BLOCKED_ELEMENTS))) blocked.remove();
  for (const element of Array.from(root.querySelectorAll("*"))) {
    for (const attr of Array.from(element.attributes)) {
      const name = attr.name.toLowerCase();
      if (name.startsWith("on")) {
        element.removeAttribute(attr.name);
      } else if (URL_ATTRIBUTES.has(name) && isDangerousUrl(attr.value)) {
        element.removeAttribute(attr.name);
      } else if (name === "style" && DANGEROUS_STYLE.test(attr.value)) {
        element.removeAttribute(attr.name);
      }
    }
  }
  return root.innerHTML;
}

function parseDesign(contentJson: string, fallbackTitle: string): DesignPayload {
  try {
    const parsed = JSON.parse(contentJson) as Partial<DesignPayload>;
    if (typeof parsed.html === "string" && parsed.html.trim()) {
      return {
        width: parsed.width ?? 800,
        height: parsed.height ?? 1120,
        palette: parsed.palette ?? "saturn",
        title: parsed.title ?? fallbackTitle,
        html: parsed.html,
      };
    }
  } catch {
    // fallback
  }
  return {
    width: 800,
    height: 1000,
    palette: "studio-desk",
    title: fallbackTitle,
    html: `<div style="width:800px;min-height:1000px;background:#F2F4F7;color:#111827;padding:48px;box-sizing:border-box;font-family:'Golos Text','Segoe UI',sans-serif"><h1 style="font-family:'Literata',Georgia,serif;font-size:42px;margin:0">${fallbackTitle}</h1><p style="color:#5A6577;margin-top:12px">Design artboard ready.</p></div>`,
  };
}

// D05-SAVE-STATE-BEGIN
/** Pure save-state machine for the Design artboard (dirty/saving/saved/error). */
export type DesignSaveStatus = "idle" | "dirty" | "saving" | "saved" | "error";

export interface DesignSaveState {
  status: DesignSaveStatus;
  savedHtml: string;
  pendingHtml: string | null;
  error: string | null;
}

export type DesignSaveEvent =
  | { type: "edit"; html: string }
  | { type: "save-start"; html: string }
  | { type: "save-ok"; html: string }
  | { type: "save-error"; html: string; error: string }
  | { type: "retry" }
  | { type: "reset"; html: string };

export function createDesignSaveState(savedHtml: string): DesignSaveState {
  return { status: "idle", savedHtml, pendingHtml: null, error: null };
}

export function isDesignSaveDirty(state: DesignSaveState): boolean {
  return state.pendingHtml !== null && state.pendingHtml !== state.savedHtml;
}

export function designSaveLabel(status: DesignSaveStatus): string {
  switch (status) {
    case "dirty": return "Unsaved changes";
    case "saving": return "Saving";
    case "saved": return "Saved";
    case "error": return "Save failed";
    default: return "";
  }
}

export function designSaveReducer(state: DesignSaveState, event: DesignSaveEvent): DesignSaveState {
  switch (event.type) {
    case "reset":
      return createDesignSaveState(event.html);
    case "edit": {
      if (event.html === state.savedHtml) {
        return { ...state, status: state.savedHtml ? "saved" : "idle", pendingHtml: null, error: null };
      }
      return { ...state, status: "dirty", pendingHtml: event.html, error: null };
    }
    case "save-start":
      return { ...state, status: "saving", pendingHtml: event.html, error: null };
    case "save-ok": {
      const stillPending = state.pendingHtml !== null && state.pendingHtml !== event.html ? state.pendingHtml : null;
      return { status: stillPending ? "dirty" : "saved", savedHtml: event.html, pendingHtml: stillPending, error: null };
    }
    case "save-error":
      return { ...state, status: "error", pendingHtml: event.html, error: event.error };
    case "retry":
      return state.pendingHtml ? { ...state, status: "saving", error: null } : state;
    default:
      return state;
  }
}
// D05-SAVE-STATE-END

interface DesignStudioProps {
  artifact: Artifact;
  fullscreen: boolean;
  onToggleFullscreen: () => void;
  onClose: () => void;
}

const DEFAULT_ZOOM = 0.68;
const MIN_ZOOM = 0.35;
const MAX_ZOOM = 1.5;

interface DesignPreviewHtmlProps {
  html: string;
  zoom: number;
  width: number;
  height: number;
  reduceMotion: boolean;
}

/**
 * Heavy artboard preview (scaled, dangerously-injected HTML). Memoized on
 * primitive props so unrelated studio renders (toasts, export menu, agent
 * label ticks) skip reconciling this subtree; it re-renders only when the
 * html, zoom, or artboard size actually changes. Zoom transition is derived
 * here from the reduceMotion flag instead of being passed as a fresh object
 * prop, which would defeat the memo.
 */
const DesignPreviewHtml = memo(function DesignPreviewHtml({
  html,
  zoom,
  width,
  height,
  reduceMotion,
}: DesignPreviewHtmlProps) {
  const zoomTransition = reduceMotion
    ? { duration: 0 }
    : { duration: 0.22, ease: [0.32, 0.72, 0, 1] as const };
  return (
    <motion.div
      className="origin-top-left"
      animate={{ scale: zoom }}
      transition={zoomTransition}
      style={{
        width,
        height,
      }}
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
});

export const DesignStudio: React.FC<DesignStudioProps> = ({
  artifact,
  fullscreen,
  onToggleFullscreen,
  onClose,
}) => {
  const saveArtifact = useKotobaStore((s) => s.saveArtifact);
  const exportCurrentArtifact = useKotobaStore((s) => s.exportCurrentArtifact);
  // Granular selectors (same pattern as Slides/Whiteboard studios): the whole
  // agentActivity object is replaced on every agent update, so selecting it
  // wholesale re-rendered the studio even when active/label/targetKind were
  // unchanged. Primitives bail out unless one of these fields changes.
  const agentActive = useKotobaStore((s) => s.agentActivity.active);
  const agentLabel = useKotobaStore((s) => s.agentActivity.label);
  const agentTargetKind = useKotobaStore((s) => s.agentActivity.targetKind);
  const agentOnDesign = agentActive && (agentTargetKind === "design" || agentTargetKind === null);
  const prefersReducedMotion = useReducedMotion();
  const initial = useMemo(
    () => parseDesign(artifact.content_json, artifact.title),
    [artifact.content_json, artifact.title],
  );
  const [html, setHtml] = useState(initial.html);
  // D05 durable saves: visible dirty/saving/saved/error state (matching
  // Sheets/Slides), a debounced autosave, and flushed pending writes on
  // unmount / studio switch / tab hide / window unload. A failed save keeps
  // its pending HTML so the header Retry can land it later.
  const [saveState, setSaveState] = useState<DesignSaveState>(() => createDesignSaveState(initial.html));
  const saveStateRef = useRef<DesignSaveState>(saveState);
  const htmlRef = useRef(initial.html);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());
  const artifactBaseRef = useRef<{ id: string; payload: DesignPayload }>({ id: artifact.id, payload: initial });
  const prevArtifactBaseRef = useRef<{ id: string; payload: DesignPayload }>({ id: artifact.id, payload: initial });

  const applySaveEvent = (event: DesignSaveEvent) => {
    const next = designSaveReducer(saveStateRef.current, event);
    saveStateRef.current = next;
    setSaveState(next);
  };

  const showToast = (message: string, path?: string) => {
    setToast({ message, path });
    setTimeout(() => setToast((c) => (c?.message === message ? null : c)), path ? 9000 : 3000);
  };

  /** Append one write to the chain; the chain keeps accepting writes after a failure. */
  const enqueueSave = useCallback(
    (artifactId: string, contentJson: string, saveVersion: boolean): Promise<void> => {
      const next: Promise<void> = saveChainRef.current.then(async () => {
        await saveArtifact(artifactId, { content_json: contentJson, save_version: saveVersion });
      });
      saveChainRef.current = next.catch(() => undefined);
      return next;
    },
    [saveArtifact],
  );

  const flushPendingSave = async (opts?: { saveVersion?: boolean; force?: boolean }): Promise<boolean> => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const state = saveStateRef.current;
    const htmlToSave = state.pendingHtml ?? htmlRef.current;
    const base = artifactBaseRef.current;
    if (!htmlToSave) return true;
    if (htmlToSave === state.savedHtml && !opts?.force) return true;
    applySaveEvent({ type: "save-start", html: htmlToSave });
    try {
      await enqueueSave(base.id, JSON.stringify({ ...base.payload, html: htmlToSave }), opts?.saveVersion ?? false);
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      if (artifactBaseRef.current.id !== base.id) return false;
      applySaveEvent({ type: "save-error", html: htmlToSave, error: message });
      showToast(`Could not save your artboard: ${message}`);
      return false;
    }
    if (artifactBaseRef.current.id !== base.id) return true;
    applySaveEvent({ type: "save-ok", html: htmlToSave });
    // A newer edit landed while this write was in flight: keep autosaving it.
    if (isDesignSaveDirty(saveStateRef.current)) {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => {
        saveTimerRef.current = null;
        void flushRef.current();
      }, 700);
    }
    return true;
  };
  const flushRef = useRef(flushPendingSave);
  flushRef.current = flushPendingSave;

  const scheduleSave = () => {
    if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    saveTimerRef.current = setTimeout(() => {
      saveTimerRef.current = null;
      void flushRef.current();
    }, 700);
  };

  const handleHtmlChange = (value: string) => {
    htmlRef.current = value;
    setHtml(value);
    applySaveEvent({ type: "edit", html: value });
    if (value !== saveStateRef.current.savedHtml) scheduleSave();
  };

  const handleRetrySave = () => {
    applySaveEvent({ type: "retry" });
    void flushRef.current();
  };
  // The source editor keeps the raw markup; only the injected preview is sanitized.
  const safeHtml = useMemo(() => sanitizeDesignHtml(html), [html]);
  const [zoom, setZoom] = useState(DEFAULT_ZOOM);
  const [editingCode, setEditingCode] = useState(false);
  const [toast, setToast] = useState<DesignToast | null>(null);
  const [exportOpen, setExportOpen] = useState(false);
  const exportMenuRef = useRef<HTMLDivElement | null>(null);
  const exportTriggerRef = useRef<HTMLButtonElement | null>(null);
  // APG menu-button behaviour (roving tabindex, arrows/typeahead, focus
  // return) shared with the composer menus. The format menu hangs off the
  // split button's chevron, not the primary "Export" button.
  const exportMenu = useMenuKeyboard({
    open: exportOpen,
    containerRef: exportMenuRef,
    triggerRef: exportTriggerRef,
    onRequestOpen: () => setExportOpen(true),
    onRequestClose: () => setExportOpen(false),
  });

  // Studio switch / external update: flush the outgoing artboard's pending
  // edit first, then reset. Same-artifact external updates (agent writes,
  // version restores, save echoes) are adopted only when there are no local
  // unsaved edits, so an echo can never clobber typing in the source editor.
  useEffect(() => {
    const prev = prevArtifactBaseRef.current;
    if (prev.id !== artifact.id) {
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const pending = saveStateRef.current.pendingHtml;
      if (pending !== null && pending !== saveStateRef.current.savedHtml) {
        void enqueueSave(prev.id, JSON.stringify({ ...prev.payload, html: pending }), false).catch(() => undefined);
      }
      htmlRef.current = initial.html;
      setHtml(initial.html);
      applySaveEvent({ type: "reset", html: initial.html });
      setEditingCode(false);
    } else if (initial.html !== saveStateRef.current.savedHtml) {
      const state = saveStateRef.current;
      if (!isDesignSaveDirty(state) && htmlRef.current === state.savedHtml) {
        htmlRef.current = initial.html;
        setHtml(initial.html);
        applySaveEvent({ type: "reset", html: initial.html });
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [artifact.id, initial.html]);

  // Track the previous artifact's payload only after the switch effect above
  // has had its chance to flush pending edits for it.
  useEffect(() => {
    prevArtifactBaseRef.current = { id: artifact.id, payload: initial };
    artifactBaseRef.current = { id: artifact.id, payload: initial };
  }, [artifact.id, initial]);

  // D05: flush pending debounced writes when the tab hides or the window
  // unloads (best-effort fire-and-forget through the same serialized chain).
  useEffect(() => {
    const onVisibility = () => {
      if (document.visibilityState === "hidden") void flushRef.current();
    };
    const onBeforeUnload = () => {
      void flushRef.current();
    };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("beforeunload", onBeforeUnload);
    };
  }, []);

  // D05: unmount flush (studio switch away / pane close).
  useEffect(
    () => () => {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      const state = saveStateRef.current;
      const pending = state.pendingHtml;
      if (pending !== null && pending !== state.savedHtml) {
        const base = artifactBaseRef.current;
        void enqueueSave(base.id, JSON.stringify({ ...base.payload, html: pending }), false).catch(() => undefined);
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  const zoomIn = () => setZoom((z) => Math.min(MAX_ZOOM, Number((z + 0.1).toFixed(2))));
  const zoomOut = () => setZoom((z) => Math.max(MIN_ZOOM, Number((z - 0.1).toFixed(2))));

  // Keyboard +/- zoom (ignored while typing or editing source)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const isTyping = Boolean(
        target &&
          (target.tagName === "INPUT" ||
            target.tagName === "TEXTAREA" ||
            target.tagName === "SELECT" ||
            target.isContentEditable),
      );
      if (isTyping) return;
      if (editingCode) return;
      const mod = e.metaKey || e.ctrlKey || e.altKey;
      if (mod) return;
      if (e.key === "+" || e.key === "=") {
        e.preventDefault();
        zoomIn();
      } else if (e.key === "-" || e.key === "_") {
        e.preventDefault();
        zoomOut();
      } else if (e.key === "0") {
        e.preventDefault();
        setZoom(DEFAULT_ZOOM);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editingCode]);

  const showExportToast = (res: ExportResult) => {
    showToast(`Exported ${exportFileName(res.path)}`, res.path);
  };

  const revealInFolder = async (path: string) => {
    const sep = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
    const folder = sep > 0 ? path.slice(0, sep) : path;
    try {
      await openPathInDefaultApp(folder);
    } catch (e) {
      showToast(`Could not open folder: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handleSaveHtml = async () => {
    const ok = await flushPendingSave({ saveVersion: true, force: true });
    if (!ok) return; // header shows "Save failed" with Retry; editor stays open
    setEditingCode(false);
    showToast("Artboard updated");
  };

  const handleExport = async (format: "html" | "svg" | "pdf") => {
    setExportOpen(false);
    try {
      const res = await exportCurrentArtifact(format);
      if (res) showExportToast(res);
    } catch (e) {
      showToast(`Export failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handleExportPng = async () => {
    setExportOpen(false);
    try {
      const w = initial.width;
      const h = initial.height;
      const scale = 2;
      const svg =
        `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">` +
        `<foreignObject x="0" y="0" width="${w}" height="${h}">` +
        `<div xmlns="http://www.w3.org/1999/xhtml" style="width:${w}px;height:${h}px;overflow:hidden;margin:0;padding:0;background:#ffffff;">${html}</div>` +
        `</foreignObject></svg>`;
      const svgBlob = new Blob([svg], { type: "image/svg+xml;charset=utf-8" });
      const svgUrl = URL.createObjectURL(svgBlob);
      try {
        const img = new Image();
        await new Promise<void>((resolve, reject) => {
          img.onload = () => resolve();
          img.onerror = () => reject(new Error("Failed to load artboard image"));
          img.src = svgUrl;
        });
        const canvas = document.createElement("canvas");
        canvas.width = Math.round(w * scale);
        canvas.height = Math.round(h * scale);
        const ctx = canvas.getContext("2d");
        if (!ctx) throw new Error("Canvas unavailable");
        ctx.fillStyle = "#ffffff";
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
        const pngBlob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
        if (!pngBlob) throw new Error("PNG encoding failed");
        const pngUrl = URL.createObjectURL(pngBlob);
        const a = document.createElement("a");
        a.href = pngUrl;
        a.download = `${artifact.title || "design"}.png`;
        document.body.appendChild(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(pngUrl), 1000);
        showToast("Exported .png");
      } finally {
        URL.revokeObjectURL(svgUrl);
      }
    } catch (e) {
      showToast(`PNG export failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handlePrint = () => {
    setExportOpen(false);
    try {
      const printWindow = window.open("", "_blank", "noopener,noreferrer");
      if (!printWindow) {
        window.print();
        showToast("Print dialog opened");
        return;
      }
      const doc = printWindow.document;
      doc.open();
      doc.write(
        `<!doctype html><html><head><meta charset="utf-8"><title>${artifact.title}</title><style>` +
          `html,body{margin:0;padding:0}body{font-family:'Golos Text','Segoe UI',sans-serif;-webkit-print-color-adjust:exact;print-color-adjust:exact}` +
          `@media print{html,body{margin:0} @page{margin:0}}</style></head><body>${html}` +
          `<scr` +
          `ipt>window.addEventListener('load',()=>{setTimeout(()=>{print();},50);});</scr` +
          `ipt></body></html>`,
      );
      doc.close();
      showToast("Print preview opened");
    } catch (e) {
      showToast(`Print failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const zoomTransition = prefersReducedMotion
    ? { duration: 0 }
    : { duration: 0.22, ease: [0.32, 0.72, 0, 1] as const };

  return (
    <MotionConfig reducedMotion="user">
      <section
        aria-label={`Design Studio — ${artifact.title}`}
        data-testid="design-studio"
        className="relative flex h-full min-w-0 flex-1 flex-col overflow-hidden"
        style={{ backgroundColor: "var(--bg-elevated)" }}
      >
        {/* Shared 44px Studio Header */}
        <header
          className="flex h-[44px] shrink-0 items-center justify-between gap-[8px] px-[12px]"
          style={{
            backgroundColor: "var(--surface)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          <div className="flex min-w-0 items-center gap-[8px]">
            <span
              aria-hidden="true"
              className="h-[18px] w-[3px] shrink-0 rounded-full"
              style={{ backgroundColor: "var(--studio-design)" }}
            />
            <Palette
              className="h-[18px] w-[18px] shrink-0"
              strokeWidth={1.75}
              style={{ color: "var(--studio-design)" }}
              aria-hidden="true"
            />
            <span
              className="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap text-[14px] leading-[20px] font-semibold"
              style={{ color: "var(--ink)" }}
            >
              {artifact.title}
            </span>
            <span
              className="font-mono-code hidden shrink-0 text-[10px] leading-[14px] font-semibold tracking-[0.16em] whitespace-nowrap uppercase sm:inline"
              style={{ color: "var(--studio-design)" }}
            >
              Design
            </span>
            <span
              className="font-mono-code tabular-nums hidden shrink-0 text-[11px] leading-[16px] whitespace-nowrap sm:inline"
              style={{ color: "var(--muted)" }}
            >
              {initial.width}×{initial.height}
            </span>
            {saveState.status !== "idle" && (
              <>
                <span
                  data-testid="design-save-state"
                  data-save-status={saveState.status}
                  role="status"
                  title={
                    saveState.status === "error"
                      ? `The last change could not be saved${saveState.error ? `: ${saveState.error}` : ""} — retry to save it again`
                      : saveState.status === "dirty"
                        ? "Unsaved changes — will save automatically"
                        : saveState.status === "saving"
                          ? "Saving your artboard…"
                          : "Artboard saved"
                  }
                  className="font-mono-code flex shrink-0 items-center gap-[5px] text-[10px] leading-[14px] tracking-[0.08em] whitespace-nowrap"
                  style={{
                    color:
                      saveState.status === "saved"
                        ? "var(--presence-mint)"
                        : saveState.status === "error"
                          ? "var(--danger)"
                          : "var(--muted)",
                  }}
                >
                  <span
                    aria-hidden="true"
                    className="h-[5px] w-[5px] shrink-0 rounded-full"
                    style={{
                      backgroundColor:
                        saveState.status === "saved"
                          ? "var(--presence-mint)"
                          : saveState.status === "error"
                            ? "var(--danger)"
                            : saveState.status === "dirty"
                              ? "var(--warning)"
                              : "var(--presence)",
                    }}
                  />
                  {designSaveLabel(saveState.status)}
                </span>
                {saveState.status === "error" && (
                  <button
                    type="button"
                    onClick={handleRetrySave}
                    data-testid="design-save-retry"
                    aria-label="Retry saving the artboard"
                    className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[7px] text-[11px] leading-[16px] font-medium whitespace-nowrap"
                    style={{ border: "1px solid var(--danger)", color: "var(--danger)" }}
                  >
                    Retry
                  </button>
                )}
              </>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-[4px]">
            <button
              type="button"
              onClick={() => setEditingCode((e) => !e)}
              aria-label="Toggle artboard source editor"
              aria-pressed={editingCode}
              className="kt-btn-secondary flex h-[28px] shrink-0 items-center gap-[6px] px-[8px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
              style={{
                backgroundColor: editingCode ? "var(--accent-soft)" : undefined,
                color: editingCode ? "var(--ink)" : undefined,
                border: "1px solid var(--border-strong)",
              }}
            >
              <Code2 className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
              <span>Source</span>
            </button>

            <div ref={exportMenuRef} className="relative flex items-center" onBlur={exportMenu.onWrapperBlur}>
              <button
                type="button"
                onClick={() => void handleExport("html")}
                aria-label="Export HTML artboard"
                data-testid="export-html-btn"
                className="kt-btn-secondary flex h-[28px] shrink-0 items-center gap-[6px] rounded-l-[6px] rounded-r-none px-[8px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
                style={{ border: "1px solid var(--border-strong)" }}
              >
                <Download className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
                <span>Export</span>
              </button>
              <button
                type="button"
                ref={exportTriggerRef}
                onClick={exportMenu.onTriggerClick}
                onKeyDown={exportMenu.onTriggerKeyDown}
                aria-label="Choose export format"
                aria-haspopup="menu"
                aria-expanded={exportOpen}
                aria-controls="design-export-menu"
                data-testid="export-menu-btn"
                className="kt-btn-secondary flex h-[28px] w-[24px] shrink-0 items-center justify-center rounded-l-none rounded-r-[6px]"
                style={{ border: "1px solid var(--border-strong)", borderLeft: "none" }}
              >
                <ChevronDown className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
              </button>
              {exportOpen && (
                <div
                  id="design-export-menu"
                  role="menu"
                  aria-label="Export formats"
                  onKeyDown={exportMenu.onMenuKeyDown}
                  className="absolute top-[32px] right-0 z-50 w-[228px] rounded-[6px] p-[4px]"
                  style={{
                    backgroundColor: "var(--surface-solid)",
                    border: "1px solid var(--border-strong)",
                    boxShadow: "var(--shadow-floating)",
                  }}
                >
                  <div
                    className="font-mono-code px-[8px] py-[4px] text-[10px] leading-[16px] tracking-[0.16em] uppercase"
                    style={{ color: "var(--muted)" }}
                  >
                    Export artboard
                  </div>
                  <button
                    {...exportMenu.getItemProps(0)}
                    type="button"
                    role="menuitem"
                    data-testid="export-html-item"
                    onClick={() => void handleExport("html")}
                    className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <span className="flex items-center gap-[8px]">
                      <FileCode2 className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--studio-design)" }} aria-hidden="true" />
                      <span>HTML</span>
                    </span>
                    <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                      .html
                    </span>
                  </button>
                  <button
                    {...exportMenu.getItemProps(1)}
                    type="button"
                    role="menuitem"
                    data-testid="export-svg-btn"
                    onClick={() => void handleExport("svg")}
                    className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <span className="flex items-center gap-[8px]">
                      <Download className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--studio-design)" }} aria-hidden="true" />
                      <span>SVG</span>
                    </span>
                    <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                      .svg
                    </span>
                  </button>
                  <button
                    {...exportMenu.getItemProps(2)}
                    type="button"
                    role="menuitem"
                    data-testid="export-pdf-btn"
                    onClick={() => void handleExport("pdf")}
                    className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <span className="flex items-center gap-[8px]">
                      <Download className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--studio-design)" }} aria-hidden="true" />
                      <span>PDF</span>
                    </span>
                    <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                      .pdf
                    </span>
                  </button>
                  <button
                    {...exportMenu.getItemProps(3)}
                    type="button"
                    role="menuitem"
                    data-testid="export-png-btn"
                    onClick={() => void handleExportPng()}
                    className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <span className="flex items-center gap-[8px]">
                      <ImageIcon className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--studio-design)" }} aria-hidden="true" />
                      <span>PNG image</span>
                    </span>
                    <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                      .png
                    </span>
                  </button>
                  <button
                    {...exportMenu.getItemProps(4)}
                    type="button"
                    role="menuitem"
                    data-testid="export-print-btn"
                    onClick={() => handlePrint()}
                    className="kt-transition flex h-[32px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <span className="flex items-center gap-[8px]">
                      <Printer className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--studio-design)" }} aria-hidden="true" />
                      <span>Print / PDF</span>
                    </span>
                    <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                      print
                    </span>
                  </button>
                </div>
              )}
            </div>

            <span
              className="mx-[4px] h-[16px] w-px shrink-0"
              style={{ backgroundColor: "var(--border)" }}
              aria-hidden="true"
            />

            <button
              type="button"
              onClick={onToggleFullscreen}
              aria-label={fullscreen ? "Exit fullscreen" : "Expand fullscreen"}
              title={fullscreen ? "Exit fullscreen" : "Fullscreen"}
              className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
            >
              {fullscreen ? (
                <Minimize2 className="h-4 w-4" strokeWidth={1.75} />
              ) : (
                <Maximize2 className="h-4 w-4" strokeWidth={1.75} />
              )}
            </button>
            <button
              type="button"
              onClick={onClose}
              aria-label="Close studio pane"
              title="Close"
              className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
            >
              <X className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </div>
        </header>

        {/* Docked Canvas Ribbon (never overlaps the artboard) */}
        <div
          role="toolbar"
          aria-label="Canvas zoom controls"
          className="flex h-[40px] shrink-0 items-center justify-between gap-[8px] px-[12px]"
          style={{
            backgroundColor: "var(--surface)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          <div className="flex min-w-0 items-center gap-[2px]">
            <button
              type="button"
              onClick={zoomOut}
              disabled={editingCode || zoom <= MIN_ZOOM}
              aria-label="Zoom out"
              title="Zoom out (−)"
              className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
            >
              <ZoomOut className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <span
              className="font-mono-code tabular-nums inline-block shrink-0 text-center text-[12px] leading-[16px] whitespace-nowrap"
              style={{ color: "var(--studio-design)", minWidth: 48 }}
              aria-live="polite"
            >
              {Math.round(zoom * 100)}%
            </span>
            <button
              type="button"
              onClick={zoomIn}
              disabled={editingCode || zoom >= MAX_ZOOM}
              aria-label="Zoom in"
              title="Zoom in (+)"
              className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
            >
              <ZoomIn className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              onClick={() => setZoom(DEFAULT_ZOOM)}
              disabled={editingCode || zoom === DEFAULT_ZOOM}
              aria-label="Reset zoom to fit"
              title="Reset zoom to fit (0)"
              className="kt-btn-secondary flex h-[28px] shrink-0 items-center gap-[4px] px-[8px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
              style={{ border: "1px solid var(--border)" }}
            >
              <Scan className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
              <span className="hidden sm:inline">Fit</span>
            </button>

            <span
              className="mx-[4px] h-[16px] w-px shrink-0"
              style={{ backgroundColor: "var(--border)" }}
              aria-hidden="true"
            />
            <span
              className="font-mono-code tabular-nums hidden shrink-0 text-[11px] leading-[16px] whitespace-nowrap md:inline"
              style={{ color: "var(--muted)" }}
            >
              Artboard · {initial.width}×{initial.height}
            </span>
          </div>

          <div className="flex shrink-0 items-center gap-[8px]">
            <span
              className="font-mono-code hidden text-[11px] leading-[16px] whitespace-nowrap sm:inline"
              style={{ color: "var(--muted)" }}
            >
              {editingCode ? "Editing source" : "+ / − zoom · 0 to fit"}
            </span>
            <span
              className="font-mono-code hidden text-[10px] leading-[14px] font-semibold tracking-[0.16em] whitespace-nowrap uppercase md:inline"
              style={{ color: "var(--studio-design)" }}
            >
              Kotoba·Design
            </span>
          </div>
        </div>

        {/* Canvas (with 16px guide dot grid) or Source Editor */}
        <div
          className="relative flex min-h-0 flex-1 overflow-auto p-[12px] sm:p-[24px]"
          style={
            editingCode
              ? { backgroundColor: "var(--bg-elevated)" }
              : {
                  backgroundColor: "var(--bg-elevated)",
                  backgroundImage: "radial-gradient(var(--canvas-grid) 1px, transparent 1px)",
                  backgroundSize: "16px 16px",
                }
          }
        >
          <AgentCursorOverlay
            active={agentOnDesign}
            label={agentLabel || "Designing visual…"}
          />
          <AnimatePresence mode="wait" initial={false}>
            {editingCode ? (
              <motion.div
                key="design-source"
                className="mx-auto flex w-full max-w-[760px] flex-col gap-[12px]"
                initial={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: 8 }}
                animate={{ opacity: 1, y: 0 }}
                exit={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: -8 }}
                transition={prefersReducedMotion ? { duration: 0 } : { duration: 0.2 }}
              >
                <textarea
                  value={html}
                  onChange={(e) => handleHtmlChange(e.target.value)}
                  aria-label="Artboard HTML source"
                  className="font-mono-code min-h-[420px] flex-1 rounded-[4px] p-[12px] text-[13px] leading-[20px]"
                  style={{
                    backgroundColor: "var(--code-bg)",
                    border: "1px solid var(--border-strong)",
                    color: "var(--ink)",
                  }}
                />
                <div className="flex shrink-0 justify-end gap-[8px]">
                  <button
                    type="button"
                    onClick={() => {
                      if (saveTimerRef.current) {
                        clearTimeout(saveTimerRef.current);
                        saveTimerRef.current = null;
                      }
                      const saved = saveStateRef.current.savedHtml;
                      htmlRef.current = saved;
                      setHtml(saved);
                      applySaveEvent({ type: "edit", html: saved });
                      setEditingCode(false);
                    }}
                    className="kt-btn-secondary h-[32px] shrink-0 px-[10px] text-[13px] leading-[18px] font-medium whitespace-nowrap"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleSaveHtml()}
                    className="kt-btn-primary h-[34px] shrink-0 px-[12px] text-[13px] leading-[18px] font-medium whitespace-nowrap"
                  >
                    Save artboard
                  </button>
                </div>
              </motion.div>
            ) : (
              <motion.div
                key="design-canvas"
                className="mx-auto flex items-start justify-center"
                data-scaled-canvas="true"
                initial={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: 8 }}
                animate={{ opacity: 1, y: 0 }}
                exit={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: -8 }}
                transition={prefersReducedMotion ? { duration: 0 } : { duration: 0.2 }}
              >
                <motion.div
                  className="overflow-hidden"
                  animate={{
                    width: Math.round(initial.width * zoom),
                    height: Math.round(initial.height * zoom),
                  }}
                  transition={zoomTransition}
                  style={{ border: "1px solid var(--border-strong)" }}
                >
                  <DesignPreviewHtml
                    html={safeHtml}
                    zoom={zoom}
                    width={initial.width}
                    height={initial.height}
                    reduceMotion={Boolean(prefersReducedMotion)}
                  />
                </motion.div>
              </motion.div>
            )}
          </AnimatePresence>

          <AnimatePresence>
            {toast && (
              <motion.div
                key="design-toast"
                role="status"
                initial={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: -6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: -6 }}
                transition={prefersReducedMotion ? { duration: 0 } : { duration: 0.2 }}
                className="absolute top-[16px] right-[16px] flex max-w-[min(420px,calc(100%_-_32px))] items-center gap-[10px] rounded-[6px] px-[12px] py-[8px] text-[12px] leading-[18px] font-medium"
                style={{
                  backgroundColor: "var(--surface)",
                  border: "1px solid var(--border-strong)",
                  color: "var(--ink)",
                  boxShadow: "var(--shadow-floating)",
                }}
              >
                <span className="min-w-0 truncate">{toast.message}</span>
                {toast.path && (
                  <button
                    type="button"
                    onClick={() => {
                      if (toast.path) void revealInFolder(toast.path);
                    }}
                    data-testid="design-toast-show-in-folder"
                    className="kt-btn-secondary h-[24px] shrink-0 px-[8px] text-[11px] leading-[16px] font-medium"
                    style={{ border: "1px solid var(--border-strong)", color: "var(--ink)" }}
                  >
                    Show in folder
                  </button>
                )}
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </section>
    </MotionConfig>
  );
};
