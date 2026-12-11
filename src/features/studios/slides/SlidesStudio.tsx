import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, MotionConfig, motion, useReducedMotion } from "framer-motion";
import {
  Presentation,
  Plus,
  Play,
  Download,
  Maximize2,
  Minimize2,
  X,
  ChevronLeft,
  ChevronRight,
  Copy,
  ExternalLink,
} from "lucide-react";
import { useKotobaStore } from "../../../lib/store";
import type { Artifact, ExportResult } from "../../../lib/types";
import { openPathInDefaultApp } from "../../../lib/ipc";
import { AgentCursorOverlay } from "../../../components/AgentCursorOverlay";
import { ConfirmDeleteButton } from "../../../components/ConfirmDeleteButton";

interface SlideItem {
  id: string;
  title: string;
  subtitle?: string;
  bullets?: string[];
  notes?: string;
  html: string;
}

interface SlidesToast {
  message: string;
  path?: string;
}

/** Last path segment of an exported file, for the toast label. */
function exportFileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

interface DeckPayload {
  theme?: string;
  slides: SlideItem[];
}

/**
 * Slide markup is untrusted (model-generated or imported), and the filmstrip
 * and stage inject it with dangerouslySetInnerHTML. Sanitize before it ever
 * reaches the DOM: drop script/iframe/object/embed/link/meta/base elements,
 * every on* event attribute, and javascript:/vbscript:/data:text/html URLs.
 *
 * DOMParser is used when available because it never executes what it parses;
 * the regex fallback only runs in non-DOM environments (unit tests, SSR).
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

function sanitizeSlideHtml(raw: string): string {
  if (!raw) return "";
  if (typeof DOMParser === "undefined") return stripWithRegex(raw);
  const doc = new DOMParser().parseFromString(`<div id="kotoba-slide-root">${raw}</div>`, "text/html");
  const root = doc.getElementById("kotoba-slide-root") ?? doc.body;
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

function parseDeck(contentJson: string, fallbackTitle: string): DeckPayload {
  try {
    const parsed = JSON.parse(contentJson) as Partial<DeckPayload>;
    if (Array.isArray(parsed.slides) && parsed.slides.length > 0) {
      return {
        theme: parsed.theme ?? "saturn",
        slides: parsed.slides.map((slide) => ({ ...slide, html: sanitizeSlideHtml(slide.html ?? "") })),
      };
    }
  } catch {
    // fallback below
  }
  return {
    theme: "saturn",
    slides: [
      {
        id: "slide-1",
        title: fallbackTitle,
        subtitle: "Click to start building your deck",
        html: `<div style="width:1280px;height:720px;background:#FDF9F0;color:#1B3B82;padding:64px;box-sizing:border-box;display:flex;flex-direction:column;justify-content:center;gap:20px"><h1 style="font-size:60px;margin:0;font-family:Georgia,serif">${fallbackTitle}</h1><p style="font-size:24px;color:#3E5588;margin:0">New presentation deck</p></div>`,
      },
    ],
  };
}

interface SlidesStudioProps {
  artifact: Artifact;
  fullscreen: boolean;
  onToggleFullscreen: () => void;
  onClose: () => void;
}

interface SlideThumbProps {
  slide: SlideItem;
  index: number;
  selected: boolean;
  reduceMotion: boolean;
  onSelect: (index: number) => void;
}

/**
 * One filmstrip thumbnail. Memoized so deck-wide renders (stage resize,
 * toasts, agent ticks) skip every thumb whose slide, position, and
 * selection are unchanged — only the previously/next selected thumb
 * re-renders on navigation. The comparator compares the rendered fields
 * (id/title/html) rather than slide-object identity, so a re-parsed deck
 * with identical content still bails out.
 */
const SlideThumb = memo(
  function SlideThumb({ slide, index, selected, reduceMotion, onSelect }: SlideThumbProps) {
    return (
      <motion.button
        type="button"
        onClick={() => onSelect(index)}
        aria-current={selected ? "true" : undefined}
        aria-label={`Slide ${index + 1}: ${slide.title}`}
        className="flex shrink-0 flex-col gap-[6px] text-left"
        whileHover={reduceMotion ? undefined : { scale: 1.02 }}
        whileTap={reduceMotion ? undefined : { scale: 0.98 }}
        transition={{ duration: 0.15 }}
      >
        <span
          data-scaled-canvas="true"
          className="relative block aspect-video w-full overflow-hidden rounded-[8px]"
          style={{
            backgroundColor: "var(--bg)",
            outline: selected ? "none" : "1px solid var(--border)",
            outlineOffset: "0px",
            boxShadow: selected
              ? "0 0 0 2px var(--studio-slides), 0 10px 22px -10px rgb(0 0 0 / 0.6)"
              : "0 2px 8px -4px rgb(0 0 0 / 0.35)",
          }}
        >
          <span
            className="pointer-events-none absolute inset-0 origin-top-left"
            style={{
              width: 1280,
              height: 720,
              transform: "scale(0.085)",
            }}
            dangerouslySetInnerHTML={{ __html: slide.html }}
          />
          <span
            aria-hidden="true"
            className="font-mono-code tabular-nums absolute top-[5px] left-[5px] rounded-full px-[6px] py-[1px] text-[10px] leading-[14px] font-bold"
            style={{
              backgroundColor: selected
                ? "var(--studio-slides)"
                : "color-mix(in srgb, var(--surface-solid) 82%, transparent)",
              color: selected ? "#1a120b" : "var(--muted)",
              border: selected ? "none" : "1px solid var(--border)",
            }}
          >
            {String(index + 1).padStart(2, "0")}
          </span>
          {selected && (
            <motion.span
              layoutId="slides-active-indicator"
              aria-hidden="true"
              className="absolute right-0 bottom-0 left-0"
              style={{ height: 3, backgroundColor: "var(--studio-slides)" }}
              transition={
                reduceMotion
                  ? { duration: 0 }
                  : { type: "spring", stiffness: 420, damping: 32 }
              }
            />
          )}
        </span>
        <span className="flex min-w-0 items-center gap-[6px] px-[2px]">
          <span
            className="min-w-0 flex-1 overflow-hidden text-ellipsis text-[11px] leading-[16px] whitespace-nowrap"
            style={{
              color: selected ? "var(--ink)" : "var(--muted)",
              fontWeight: selected ? 600 : 400,
            }}
          >
            {slide.title}
          </span>
        </span>
      </motion.button>
    );
  },
  (prev, next) =>
    prev.slide.id === next.slide.id &&
    prev.slide.title === next.slide.title &&
    prev.slide.html === next.slide.html &&
    prev.index === next.index &&
    prev.selected === next.selected &&
    prev.reduceMotion === next.reduceMotion &&
    prev.onSelect === next.onSelect,
);

interface FilmstripProps {
  slides: SlideItem[];
  activeIdx: number;
  reduceMotion: boolean;
  onSelect: (index: number) => void;
}

/**
 * The whole filmstrip rail (count header + thumbnails). Memoized on the
 * slides-array/active-index identities: stage resizes (stageScale), toasts,
 * and agent ticks re-render the studio but leave these props untouched, so
 * the rail — including its map over every slide — is skipped entirely.
 * Per-thumb memoization still applies when the deck or selection changes.
 */
const Filmstrip = memo(
  function Filmstrip({ slides, activeIdx, reduceMotion, onSelect }: FilmstripProps) {
    return (
      <>
        <div className="flex shrink-0 items-center gap-[6px] px-[2px]">
          <span
            aria-hidden="true"
            className="inline-block h-[6px] w-[6px] rounded-full"
            style={{ backgroundColor: "var(--studio-slides)" }}
          />
          <span
            className="font-mono-code tabular-nums text-[10px] leading-[14px] font-semibold tracking-[0.14em] whitespace-nowrap uppercase"
            style={{ color: "var(--muted)" }}
          >
            Film · {slides.length}
          </span>
        </div>
        {slides.map((slide, index) => (
          <SlideThumb
            key={slide.id}
            slide={slide}
            index={index}
            selected={index === activeIdx}
            reduceMotion={reduceMotion}
            onSelect={onSelect}
          />
        ))}
      </>
    );
  },
  (prev, next) =>
    prev.slides === next.slides &&
    prev.activeIdx === next.activeIdx &&
    prev.reduceMotion === next.reduceMotion &&
    prev.onSelect === next.onSelect,
);

type SlidesSaveState = "idle" | "saving" | "saved" | "error";

/** Per-artifact serialized save queue surviving component unmount/remount. */
const slideSaveChains = new Map<string, Promise<void>>();

export const SlidesStudio: React.FC<SlidesStudioProps> = ({
  artifact,
  fullscreen,
  onToggleFullscreen,
  onClose,
}) => {
  // Granular selectors: chat deltas rewrite messages/streaming state constantly;
  // a whole-store subscription would re-render the deck and its stage on each one.
  const saveArtifact = useKotobaStore((s) => s.saveArtifact);
  const exportCurrentArtifact = useKotobaStore((s) => s.exportCurrentArtifact);
  // @ts-ignore - previewMode / exportAndOpenCurrentArtifact are added to the store by the preview-mode worker
  const previewMode = useKotobaStore((s) => s.previewMode) ?? "true_paper";
  // @ts-ignore - previewMode / exportAndOpenCurrentArtifact are added to the store by the preview-mode worker
  const exportAndOpenCurrentArtifact = useKotobaStore((s) => s.exportAndOpenCurrentArtifact);
  const agentActive = useKotobaStore((s) => s.agentActivity.active);
  const agentLabel = useKotobaStore((s) => s.agentActivity.label);
  const agentTargetKind = useKotobaStore((s) => s.agentActivity.targetKind);
  const agentOnDeck = agentActive && agentTargetKind === "slides";
  const prefersReducedMotion = useReducedMotion();
  const initialDeck = useMemo(
    () => parseDeck(artifact.content_json, artifact.title),
    [artifact.content_json, artifact.title],
  );
  const [slides, setSlides] = useState<SlideItem[]>(initialDeck.slides);
  const [activeIdx, setActiveIdx] = useState(0);
  const [presenting, setPresenting] = useState(false);
  const [stageScale, setStageScale] = useState(0.55);
  const [overflowOk, setOverflowOk] = useState(true);
  const [toast, setToast] = useState<SlidesToast | null>(null);
  const navDirRef = useRef(1);
  const activeIdxRef = useRef(activeIdx);
  // One deck write at a time. Rapid add/duplicate/delete clicks used to fire
  // concurrent `saveArtifact` IPCs with no order guarantee, so an older deck
  // could land after a newer one; a failed write was silent and the echo effect
  // then re-parsed the *old* backend deck over the user's edit.
  const [saveState, setSaveState] = useState<SlidesSaveState>("idle");
  const saveStateTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Latest-index mirror for the stable filmstrip handler below.
  activeIdxRef.current = activeIdx;

  const stageWrapRef = useRef<HTMLDivElement | null>(null);
  const slideFrameRef = useRef<HTMLDivElement | null>(null);

  // Switching artifacts remounts the deck and starts at slide 1; live agent
  // rewrites are handled by the content-sync effect below so the viewer's
  // position survives.
  useEffect(() => {
    const deck = parseDeck(artifact.content_json, artifact.title);
    syncedDeckRef.current = artifact.content_json;
    setSlides(deck.slides);
    setActiveIdx(0);
    // A different deck must not inherit the previous one's save indicator.
    setSaveState("idle");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [artifact.id]);

  useEffect(
    () => () => {
      if (saveStateTimerRef.current) clearTimeout(saveStateTimerRef.current);
    },
    [],
  );

  const activeSlide = slides[Math.min(activeIdx, slides.length - 1)] ?? slides[0];

  useEffect(() => {
    const el = stageWrapRef.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      // Generous fit: reserve bottom room for the floating glass pill so the
      // 16:9 canvas is never covered, and keep a clean breathing margin.
      const padX = presenting ? 48 : 40;
      const padY = presenting ? 32 : 96;
      const sx = (rect.width - padX * 2) / 1280;
      const sy = (rect.height - padY) / 720;
      setStageScale(Math.max(0.2, Math.min(sx, sy, 1.35)));
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [presenting, fullscreen]);

  useEffect(() => {
    const node = slideFrameRef.current?.firstElementChild as HTMLElement | null;
    if (!node) {
      setOverflowOk(true);
      return;
    }
    const ok = node.scrollHeight <= 724 && node.scrollWidth <= 1284;
    setOverflowOk(ok);
  }, [activeSlide?.html, activeIdx]);

  // The agent rewrites this deck on its own stream; the live stage has to follow
  // the artifact instead of freezing on the deck it mounted with.
  const syncedDeckRef = useRef(artifact.content_json);
  const pendingWritesRef = useRef(0);
  useEffect(() => {
    if (pendingWritesRef.current > 0) return;
    if (artifact.content_json === syncedDeckRef.current) return;
    syncedDeckRef.current = artifact.content_json;
    const deck = parseDeck(artifact.content_json, artifact.title);
    setSlides(deck.slides);
    setActiveIdx((idx) => Math.min(idx, Math.max(0, deck.slides.length - 1)));
  }, [artifact.content_json, artifact.title]);

  // Stable for the memoized filmstrip: reads the latest index from a ref
  // instead of closing over activeIdx, so its identity never changes and
  // non-selected thumbs keep equal props across renders.
  const handleSelectThumb = useCallback((index: number) => {
    navDirRef.current = index > activeIdxRef.current ? 1 : -1;
    setActiveIdx(index);
  }, []);

  const goPrev = () => {
    navDirRef.current = -1;
    setActiveIdx((i) => Math.max(0, i - 1));
  };

  const goNext = () => {
    navDirRef.current = 1;
    setActiveIdx((i) => Math.min(slides.length - 1, i + 1));
  };

  // Let the focused studio or active presentation own slide shortcuts.
  const studioRef = useRef<HTMLElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (e.defaultPrevented || !target || target.closest('[role="dialog"], [role="alertdialog"]')) return;
      if (!presenting && !studioRef.current?.contains(target)) return;
      const isTyping = Boolean(
        target &&
          (target.tagName === "INPUT" ||
            target.tagName === "TEXTAREA" ||
            target.tagName === "SELECT" ||
            target.isContentEditable),
      );
      if (isTyping) return;
      if (e.key === "Escape" && presenting) {
        setPresenting(false);
        return;
      }
      if (e.key === "ArrowRight" || e.key === "PageDown") {
        e.preventDefault();
        goNext();
      } else if (e.key === "ArrowLeft" || e.key === "PageUp") {
        e.preventDefault();
        goPrev();
      } else if (e.key === "Home") {
        e.preventDefault();
        navDirRef.current = -1;
        setActiveIdx(0);
      } else if (e.key === "End") {
        e.preventDefault();
        navDirRef.current = 1;
        setActiveIdx(slides.length - 1);
      } else if (e.key === " " && presenting) {
        e.preventDefault();
        goNext();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [presenting, slides.length]);

  const showToast = (message: string, path?: string) => {
    setToast({ message, path });
    // Export toasts carry an action, so they stay long enough to be clicked.
    setTimeout(() => setToast((c) => (c?.message === message ? null : c)), path ? 9000 : 3000);
  };

  const showExportToast = (res: ExportResult, message?: string) => {
    showToast(message ?? `Exported ${exportFileName(res.path)}`, res.path);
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

  const persistSlides = async (next: SlideItem[]): Promise<void> => {
    setSlides(next);
    const contentJson = JSON.stringify({ theme: initialDeck.theme ?? "saturn", slides: next });
    const previousSynced = syncedDeckRef.current;
    // Guard set optimistically: a store echo carrying an older deck must not
    // clobber an edit that is still queued or being written.
    syncedDeckRef.current = contentJson;
    pendingWritesRef.current += 1;
    if (saveStateTimerRef.current) {
      clearTimeout(saveStateTimerRef.current);
      saveStateTimerRef.current = null;
    }
    setSaveState("saving");
    const prevChain = slideSaveChains.get(artifact.id) ?? Promise.resolve();
    const write: Promise<void> = prevChain.then(async () => {
      await saveArtifact(artifact.id, { content_json: contentJson, save_version: false });
    });
    // The chain keeps accepting writes after a failure (Sheets pattern) and survives remounts.
    slideSaveChains.set(artifact.id, write.catch(() => undefined));
    try {
      await write;
      pendingWritesRef.current = Math.max(0, pendingWritesRef.current - 1);
      if (pendingWritesRef.current === 0) {
        setSaveState("saved");
        saveStateTimerRef.current = setTimeout(() => {
          saveStateTimerRef.current = null;
          setSaveState("idle");
        }, 2200);
      }
    } catch (e) {
      pendingWritesRef.current = Math.max(0, pendingWritesRef.current - 1);
      // Only roll the guard back if no newer write already replaced it.
      if (syncedDeckRef.current === contentJson) syncedDeckRef.current = previousSynced;
      if (saveStateTimerRef.current) {
        clearTimeout(saveStateTimerRef.current);
        saveStateTimerRef.current = null;
      }
      setSaveState("error");
      // Never fail silently: the local deck is showing an unsaved edit.
      showToast(
        `Could not save your slides: ${e instanceof Error ? e.message : String(e)}`,
      );
    }
  };

  const handleAddSlide = () => {
    const num = slides.length + 1;
    const newSlide: SlideItem = {
      id: `slide-${Date.now()}`,
      title: `Slide ${num}`,
      subtitle: "Key point",
      bullets: ["Add your first takeaway here"],
      html: `<div style="width:1280px;height:720px;background:#FDF9F0;color:#1B3B82;padding:64px;box-sizing:border-box;display:flex;flex-direction:column;justify-content:center;gap:20px"><div style="font-size:13px;font-weight:700;letter-spacing:0.12em;color:#3E5588">SLIDE ${num}</div><h2 style="font-size:48px;margin:0;font-family:Georgia,serif">New Slide Title</h2><p style="font-size:22px;color:#3E5588;margin:0">Edit content or ask Kotoba to generate a custom visual layout.</p></div>`,
    };
    const next = [...slides, newSlide];
    void persistSlides(next);
    navDirRef.current = 1;
    setActiveIdx(next.length - 1);
  };

  const handleDuplicateSlide = () => {
    if (!activeSlide) return;
    const copy: SlideItem = {
      ...activeSlide,
      id: `slide-${Date.now()}`,
      title: `${activeSlide.title} (Copy)`,
    };
    const next = [...slides.slice(0, activeIdx + 1), copy, ...slides.slice(activeIdx + 1)];
    void persistSlides(next);
    navDirRef.current = 1;
    setActiveIdx(activeIdx + 1);
  };

  const handleDeleteSlide = () => {
    if (slides.length <= 1) return;
    const next = slides.filter((_, idx) => idx !== activeIdx);
    void persistSlides(next);
    navDirRef.current = -1;
    setActiveIdx(Math.max(0, activeIdx - 1));
  };

  const handleExportPptx = async () => {
    try {
      const res = await exportCurrentArtifact("pptx");
      if (res) {
        showExportToast(
          res,
          `Exported ${exportFileName(res.path)} · ${Math.max(1, Math.round(res.bytes_written / 1024))} KB`,
        );
      }
    } catch (e) {
      showToast(`Export failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handleExportPdf = async () => {
    try {
      const res = await exportCurrentArtifact("pdf");
      if (res) {
        showExportToast(
          res,
          `Exported ${exportFileName(res.path)} · ${Math.max(1, Math.round(res.bytes_written / 1024))} KB`,
        );
      }
    } catch (e) {
      showToast(`Export failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handleOpenInPowerPoint = async () => {
    try {
      showToast("Opening in PowerPoint…");
      if (typeof exportAndOpenCurrentArtifact === "function") {
        const res = await exportAndOpenCurrentArtifact("pptx");
        if (res) {
          showExportToast(
            res,
            `Opened ${exportFileName(res.path)} in PowerPoint · ${Math.max(1, Math.round((res.bytes_written ?? 0) / 1024))} KB`,
          );
        } else {
          showToast("Opened in PowerPoint");
        }
      } else {
        const res = await exportCurrentArtifact("pptx");
        if (res) {
          showExportToast(
            res,
            `Exported ${exportFileName(res.path)} · ${Math.max(1, Math.round(res.bytes_written / 1024))} KB — open it in PowerPoint`,
          );
        }
      }
    } catch (e) {
      showToast(`Open failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const slideTransition = prefersReducedMotion
    ? { duration: 0 }
    : { duration: 0.28, ease: [0.32, 0.72, 0, 1] as const };

  const isPaperPreview = previewMode !== "themed";

  return (
    <MotionConfig reducedMotion="user">
      <section
        ref={studioRef}
        tabIndex={-1}
        aria-label={`Slides Studio — ${artifact.title}`}
        data-testid="slides-studio"
        data-preview-mode={previewMode}
        className={
          presenting
            ? "fixed inset-0 z-50 flex flex-col overflow-hidden"
            : "relative flex h-full min-w-0 flex-1 flex-col overflow-hidden"
        }
        style={{ backgroundColor: "var(--bg-elevated)" }}
      >
        {/* Clean 1-row Studio Header */}
        <header
          className="flex h-[48px] shrink-0 items-center justify-between gap-[10px] px-[14px]"
          style={{
            backgroundColor: "var(--surface)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          <div className="flex min-w-0 items-center gap-[10px]">
            <span
              aria-hidden="true"
              className="flex h-[28px] w-[28px] shrink-0 items-center justify-center rounded-[8px]"
              style={{
                backgroundColor: "color-mix(in srgb, var(--studio-slides) 14%, transparent)",
                border: "1px solid color-mix(in srgb, var(--studio-slides) 32%, transparent)",
              }}
            >
              <Presentation
                className="h-[15px] w-[15px]"
                strokeWidth={1.75}
                style={{ color: "var(--studio-slides)" }}
                aria-hidden="true"
              />
            </span>
            <span
              className="min-w-0 max-w-[260px] overflow-hidden text-ellipsis whitespace-nowrap text-[14px] leading-[20px] font-semibold"
              style={{ color: "var(--ink)" }}
            >
              {artifact.title}
            </span>
            <span
              title={overflowOk ? "16:9 canvas — no overflow" : "Slide content overflows the 16:9 canvas"}
              className="font-mono-code hidden shrink-0 items-center gap-[6px] rounded-full px-[8px] py-[3px] text-[10px] leading-[14px] font-semibold tracking-[0.08em] whitespace-nowrap sm:inline-flex"
              style={{
                color: overflowOk ? "var(--ink-secondary)" : "var(--warning)",
                backgroundColor: "color-mix(in srgb, var(--surface-2) 72%, transparent)",
                border: "1px solid var(--border)",
              }}
            >
              <span
                aria-hidden="true"
                className="inline-block h-[5px] w-[5px] rounded-full"
                style={{ backgroundColor: overflowOk ? "var(--success)" : "var(--warning)" }}
              />
              16:9{overflowOk ? "" : " · Overflow"}
            </span>
            {saveState !== "idle" && (
              <span
                data-testid="slides-save-state"
                role="status"
                title={
                  saveState === "saving"
                    ? "Saving your deck…"
                    : saveState === "saved"
                      ? "Deck saved"
                      : "The last change could not be saved"
                }
                className="font-mono-code hidden shrink-0 items-center gap-[6px] rounded-full px-[8px] py-[3px] text-[10px] leading-[14px] font-semibold tracking-[0.08em] whitespace-nowrap sm:inline-flex"
                style={{
                  color: saveState === "error" ? "var(--danger)" : "var(--ink-secondary)",
                  backgroundColor: "color-mix(in srgb, var(--surface-2) 72%, transparent)",
                  border: `1px solid ${saveState === "error" ? "var(--danger)" : "var(--border)"}`,
                }}
              >
                <span
                  aria-hidden="true"
                  className="inline-block h-[5px] w-[5px] rounded-full"
                  style={{
                    backgroundColor:
                      saveState === "error"
                        ? "var(--danger)"
                        : saveState === "saved"
                          ? "var(--success)"
                          : "var(--muted)",
                  }}
                />
                {saveState === "saving" ? "Saving" : saveState === "saved" ? "Saved" : "Save failed"}
              </span>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-[6px]">
            <button
              type="button"
              onClick={() => void handleOpenInPowerPoint()}
              aria-label="Open in PowerPoint"
              data-testid="open-in-powerpoint-btn"
              className="kt-btn-primary flex h-[30px] shrink-0 items-center gap-[6px] px-[12px] text-[12px] leading-[16px] whitespace-nowrap"
            >
              <ExternalLink className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
              <span>Open in PowerPoint</span>
            </button>

            <button
              type="button"
              onClick={() => void handleExportPptx()}
              aria-label="Export PowerPoint"
              data-testid="export-pptx-btn"
              className="kt-btn-secondary flex h-[30px] shrink-0 items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Download className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
              <span>Export .pptx</span>
            </button>

            <button
              type="button"
              onClick={() => void handleExportPdf()}
              aria-label="Export PDF"
              data-testid="export-pdf-btn"
              className="kt-btn-secondary flex h-[30px] shrink-0 items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Download className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
              <span>Export .pdf</span>
            </button>

            <button
              type="button"
              onClick={() => setPresenting((p) => !p)}
              aria-label={presenting ? "Exit presentation" : "Present slideshow"}
              className="kt-btn-secondary flex h-[30px] shrink-0 items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Play className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
              <span>{presenting ? "Exit" : "Present"}</span>
            </button>

            {!presenting && (
              <>
                <span
                  className="mx-[2px] h-[16px] w-px shrink-0"
                  style={{ backgroundColor: "var(--border)" }}
                  aria-hidden="true"
                />
                <button
                  type="button"
                  onClick={onToggleFullscreen}
                  aria-label={fullscreen ? "Exit fullscreen" : "Expand fullscreen"}
                  title={fullscreen ? "Exit fullscreen" : "Fullscreen"}
                  className="kt-btn-icon flex h-[30px] w-[30px] shrink-0 items-center justify-center"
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
                  className="kt-btn-icon flex h-[30px] w-[30px] shrink-0 items-center justify-center"
                >
                  <X className="h-4 w-4" strokeWidth={1.75} />
                </button>
              </>
            )}
          </div>
        </header>

        {/* Body: Filmstrip Rail + Maximized 16:9 Stage */}
        <div className="relative flex min-h-0 flex-1 overflow-hidden">
          {!presenting && (
            <aside
              aria-label="Slide thumbnails"
              className="flex w-[96px] shrink-0 flex-col gap-[10px] overflow-y-auto px-[10px] py-[12px] sm:w-[136px]"
              style={{
                backgroundColor: "var(--bg-rail)",
                borderRight: "1px solid var(--border)",
              }}
            >
              <Filmstrip
                slides={slides}
                activeIdx={activeIdx}
                reduceMotion={Boolean(prefersReducedMotion)}
                onSelect={handleSelectThumb}
              />

              <button
                type="button"
                onClick={handleAddSlide}
                aria-label="Add new slide"
                className="kt-btn-secondary mt-[2px] flex h-[32px] w-full shrink-0 items-center justify-center gap-[4px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
                style={{ border: "1px dashed var(--border-strong)" }}
              >
                <Plus className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
                <span className="hidden sm:inline">Add slide</span>
              </button>
            </aside>
          )}

          {/* Main 16:9 Stage */}
          <div
            ref={stageWrapRef}
            data-preview-mode={previewMode}
            className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden px-[14px] py-[14px]"
            style={{
              backgroundColor: presenting
                ? "var(--bg)"
                : isPaperPreview
                  ? "color-mix(in srgb, var(--bg-elevated) 88%, #ffffff)"
                  : "var(--bg-elevated)",
            }}
          >
            <div className="pointer-events-none absolute inset-0 z-[60]">
              <AgentCursorOverlay
                active={agentOnDeck}
                label={agentLabel || "Building slides…"}
              />
            </div>
            {agentOnDeck && (
              <span
                data-testid="slides-agent-status"
                title={agentLabel || "Kotoba is building slides"}
                className="font-mono-code pointer-events-none absolute top-[16px] left-[16px] z-[70] flex items-center gap-[6px] rounded-full px-[10px] py-[3px] text-[10px] leading-[14px] font-semibold tracking-[0.14em] uppercase"
                style={{
                  backgroundColor: "color-mix(in srgb, var(--surface-solid) 88%, transparent)",
                  border: "1px solid color-mix(in srgb, var(--presence) 55%, transparent)",
                  color: "var(--presence)",
                  boxShadow: "var(--shadow-floating)",
                }}
              >
                <span
                  aria-hidden="true"
                  className="h-[5px] w-[5px] animate-pulse rounded-full"
                  style={{ backgroundColor: "var(--presence)" }}
                />
                Kotoba · live
              </span>
            )}
            <AnimatePresence mode="wait" initial={false}>
              {activeSlide && (
                <motion.div
                  key={activeSlide.id}
                  data-scaled-canvas="true"
                  className="overflow-hidden rounded-[4px]"
                  initial={
                    prefersReducedMotion
                      ? { opacity: 0 }
                      : { opacity: 0, x: navDirRef.current * 48, scale: 0.985 }
                  }
                  animate={{ opacity: 1, x: 0, scale: 1 }}
                  exit={
                    prefersReducedMotion
                      ? { opacity: 0 }
                      : { opacity: 0, x: navDirRef.current * -48, scale: 0.985 }
                  }
                  transition={slideTransition}
                  style={{
                    width: Math.round(1280 * stageScale),
                    height: Math.round(720 * stageScale),
                    border: "1px solid var(--border-strong)",
                    boxShadow: "0 24px 60px -18px rgb(0 0 0 / 0.65), 0 4px 16px -6px rgb(0 0 0 / 0.4)",
                  }}
                >
                  <div
                    ref={slideFrameRef}
                    className="origin-top-left"
                    style={{
                      width: 1280,
                      height: 720,
                      transform: `scale(${stageScale})`,
                    }}
                    dangerouslySetInnerHTML={{ __html: activeSlide.html }}
                  />
                </motion.div>
              )}
            </AnimatePresence>

            {/* Floating control pill — bottom-center slide controls (opaque, no backdrop blur) */}
            <div
              role="toolbar"
              aria-label="Slide controls"
              className="absolute bottom-[18px] left-1/2 z-40 flex h-[40px] -translate-x-1/2 items-center gap-[2px] rounded-full px-[8px] py-[4px]"
              style={{
                backgroundColor: "var(--surface-solid)",
                border: "1px solid var(--border-strong)",
                boxShadow: "var(--shadow-floating)",
              }}
            >
              <button
                type="button"
                onClick={goPrev}
                disabled={activeIdx === 0}
                aria-label="Previous slide"
                title="Previous slide (←)"
                className="kt-btn-icon flex h-[30px] w-[30px] shrink-0 items-center justify-center rounded-full"
              >
                <ChevronLeft className="h-4 w-4" strokeWidth={1.75} />
              </button>
              <span
                className="font-mono-code tabular-nums inline-block min-w-[52px] shrink-0 text-center text-[12px] leading-[16px] whitespace-nowrap"
                style={{ color: "var(--ink-secondary)" }}
                aria-live="polite"
              >
                {activeIdx + 1} / {slides.length}
              </span>
              <button
                type="button"
                onClick={goNext}
                disabled={activeIdx >= slides.length - 1}
                aria-label="Next slide"
                title="Next slide (→)"
                className="kt-btn-icon flex h-[30px] w-[30px] shrink-0 items-center justify-center rounded-full"
              >
                <ChevronRight className="h-4 w-4" strokeWidth={1.75} />
              </button>

              {!presenting && (
                <>
                  <span
                    className="mx-[4px] h-[16px] w-px shrink-0"
                    style={{ backgroundColor: "var(--border-strong)" }}
                    aria-hidden="true"
                  />
                  <button
                    type="button"
                    onClick={handleAddSlide}
                    aria-label="Add slide"
                    title="Add slide"
                    className="kt-btn-icon flex h-[30px] shrink-0 items-center gap-[5px] rounded-full px-[9px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
                  >
                    <Plus className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
                    <span>Add slide</span>
                  </button>
                  <button
                    type="button"
                    onClick={handleDuplicateSlide}
                    aria-label="Duplicate slide"
                    title="Duplicate slide"
                    className="kt-btn-icon flex h-[30px] shrink-0 items-center gap-[5px] rounded-full px-[9px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
                  >
                    <Copy className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                    <span className="hidden md:inline">Duplicate</span>
                  </button>
                  <ConfirmDeleteButton
                    ariaLabel="Delete slide"
                    confirmAriaLabel="Confirm delete slide"
                    title="Delete slide"
                    testId="slide-delete-btn"
                    disabled={slides.length <= 1}
                    onConfirm={handleDeleteSlide}
                    confirmLabel="Confirm"
                    className="kt-btn-icon flex h-[30px] shrink-0 items-center gap-[5px] rounded-full px-[9px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
                  >
                    <span className="hidden md:inline">Delete</span>
                  </ConfirmDeleteButton>
                </>
              )}
              {presenting && (
                <span
                  className="font-mono-code hidden pl-[6px] text-[10px] leading-[14px] whitespace-nowrap sm:inline"
                  style={{ color: "var(--muted)" }}
                >
                  Esc to exit · ← → to browse
                </span>
              )}
            </div>

            <AnimatePresence>
              {toast && (
                <motion.div
                  key="slides-toast"
                  role="status"
                  initial={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: -6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={prefersReducedMotion ? { opacity: 0 } : { opacity: 0, y: -6 }}
                  transition={prefersReducedMotion ? { duration: 0 } : { duration: 0.2 }}
                  className="absolute top-[16px] right-[16px] z-50 flex max-w-[min(420px,calc(100%_-_32px))] items-center gap-[10px] rounded-[8px] px-[12px] py-[8px] text-[12px] leading-[18px] font-medium"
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
                      data-testid="slides-toast-show-in-folder"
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
        </div>
      </section>
    </MotionConfig>
  );
};
