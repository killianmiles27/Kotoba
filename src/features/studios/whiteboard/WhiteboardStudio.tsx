import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Excalidraw,
  exportToBlob,
  exportToSvg,
  getNonDeletedElements,
  getSceneVersion,
  serializeAsJSON,
} from "@excalidraw/excalidraw";
import "@excalidraw/excalidraw/index.css";
import type { ExcalidrawImperativeAPI } from "@excalidraw/excalidraw/types";
import type { BinaryFiles } from "@excalidraw/excalidraw/types";
import type { ExcalidrawElement } from "@excalidraw/excalidraw/element/types";
import {
  PenTool,
  Maximize2,
  Minimize2,
  X,
  Download,
  ChevronDown,
  Scan,
  Check,
  ImageDown,
  FileCode2,
  FileJson2,
} from "lucide-react";
import { useKotobaStore } from "../../../lib/store";
import type { Artifact } from "../../../lib/types";
import { AgentCursorOverlay } from "../../../components/AgentCursorOverlay";
import { useMenuKeyboard } from "../../../app/useMenuKeyboard";

interface WhiteboardStudioProps {
  artifact: Artifact;
  fullscreen: boolean;
  onToggleFullscreen: () => void;
  onClose: () => void;
}

type SaveState = "idle" | "saving" | "saved" | "error";

/**
 * Board payload — `elements` stays the first-class key so existing boards and
 * the Rust raw-text exporter keep working unchanged.
 */
function parseBoard(contentJson: string): { elements: ExcalidrawElement[] } {
  try {
    const parsed = JSON.parse(contentJson) as { elements?: unknown };
    if (Array.isArray(parsed.elements)) {
      return { elements: parsed.elements as ExcalidrawElement[] };
    }
  } catch {
    // empty canvas
  }
  return { elements: [] };
}

/**
 * Scoped Excalidraw chassis: remaps the engine's neutral grays to Apsis
 * Orbital Void surfaces, chalk-gold tool states, and 4/6px instrument radii.
 * Scoped to `.ap-board` so the rest of the app is untouched.
 */
const BOARD_CHASSIS_CSS = `
.ap-board .excalidraw,
.ap-board .excalidraw.theme--dark {
  --ui-font: var(--font-ui);
  --text-primary-color: var(--ink);
  --icon-fill-color: var(--ink-secondary);
  --color-on-surface: var(--ink);
  --color-icon-white: var(--bg);
  --color-gray-10: var(--ink);
  --color-gray-20: var(--border);
  --color-gray-30: var(--border-strong);
  --color-gray-40: var(--muted);
  --color-gray-50: var(--muted);
  --color-gray-60: var(--ink-secondary);
  --color-gray-70: var(--ink-secondary);
  --color-gray-80: var(--border-strong);
  --color-gray-85: var(--border);
  --color-gray-90: var(--surface-2);
  --color-gray-100: var(--bg);
  --island-bg-color: var(--surface-solid);
  --default-bg-color: var(--bg-elevated);
  --color-surface-lowest: var(--bg-elevated);
  --color-surface-low: var(--surface-2);
  --color-surface-mid: var(--surface-solid);
  --color-surface-high: var(--surface-hover);
  --color-surface-primary-container: color-mix(in srgb, var(--studio-whiteboard) 20%, transparent);
  --color-on-primary-container: var(--studio-whiteboard);
  --color-primary: var(--studio-whiteboard);
  --color-primary-darker: var(--studio-whiteboard);
  --color-primary-darkest: var(--studio-whiteboard);
  --color-primary-hover: var(--studio-whiteboard);
  --color-primary-light: color-mix(in srgb, var(--studio-whiteboard) 18%, transparent);
  --color-primary-light-darker: color-mix(in srgb, var(--studio-whiteboard) 26%, transparent);
  --color-brand-hover: var(--studio-whiteboard);
  --color-brand-active: var(--studio-whiteboard);
  --color-selection: color-mix(in srgb, var(--studio-whiteboard) 46%, transparent);
  --select-highlight-color: var(--studio-whiteboard);
  --color-border-outline: var(--border-strong);
  --color-border-outline-variant: var(--border);
  --default-border-color: var(--border);
  --dialog-border-color: var(--border-strong);
  --input-bg-color: var(--surface-2);
  --input-border-color: var(--border-strong);
  --input-hover-bg-color: var(--surface-hover);
  --input-label-color: var(--ink-secondary);
  --keybinding-color: var(--muted);
  --link-color: var(--accent);
  --popup-bg-color: var(--surface-solid);
  --popup-secondary-bg-color: var(--surface-2);
  --popup-text-color: var(--ink);
  --popup-text-inverted-color: var(--bg);
  --button-hover-bg: var(--surface-hover);
  --button-active-bg: var(--surface-2);
  --button-active-border: var(--studio-whiteboard);
  --button-gray-1: var(--surface-2);
  --button-gray-2: var(--surface-hover);
  --button-gray-3: var(--border-strong);
  --scrollbar-thumb: var(--border-strong);
  --scrollbar-thumb-hover: var(--muted);
  --shadow-island: var(--shadow-floating);
  --sidebar-bg-color: var(--surface-solid);
  --sidebar-border-color: var(--border);
  --dialog-border-color: var(--border-strong);
  --border-radius-lg: 6px;
  --border-radius-md: 4px;
  --border-radius-sm: 4px;
}

.ap-board .excalidraw {
  background: transparent;
}

/* Borrowed promo chrome stays out of the Apsis chassis. The engine keeps its
   own toolbar, menu, zoom and drawing controls (restyled below). */
.ap-board .excalidraw .welcome-screen-center,
.ap-board .excalidraw .welcome-screen-decor,
.ap-board .excalidraw .welcome-screen-decor-hint,
.ap-board .excalidraw .help-icon {
  display: none !important;
}

.ap-board .excalidraw .main-menu-trigger {
  box-shadow: 0 0 0 1px var(--border-strong);
  background-color: var(--surface-solid);
  color: var(--ink-secondary);
  border-radius: 4px;
}

.ap-board .excalidraw .main-menu-trigger:hover {
  background-color: var(--surface-hover);
  color: var(--ink);
}

.ap-board .excalidraw .Island {
  border: 1px solid var(--border);
  border-radius: 6px;
}

.ap-board .excalidraw .App-toolbar {
  border-radius: 6px;
}

.ap-board .excalidraw .App-toolbar__divider {
  background-color: var(--border);
}

.ap-board .excalidraw .ToolIcon__icon {
  border-radius: 4px;
}

.ap-board .excalidraw .ToolIcon__keybinding {
  color: var(--muted);
  font-family: var(--font-mono);
  font-size: 9px;
  letter-spacing: 0.02em;
}

.ap-board .excalidraw .ToolIcon .ToolIcon_type_radio:checked + .ToolIcon__icon,
.ap-board .excalidraw .ToolIcon .ToolIcon_type_checkbox:checked + .ToolIcon__icon {
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--studio-whiteboard) 46%, transparent);
}

.ap-board .excalidraw .dropdown-menu,
.ap-board .excalidraw .Modal,
.ap-board .excalidraw .Dialog,
.ap-board .excalidraw .popover {
  border-radius: 6px;
}

.ap-board .excalidraw .dropdown-menu-item,
.ap-board .excalidraw .context-menu-item {
  border-radius: 4px;
}

.ap-board .excalidraw .dropdown-menu-item:hover,
.ap-board .excalidraw .context-menu-item:hover {
  background-color: var(--surface-hover);
}

.ap-board .excalidraw .sidebar {
  border-left: 1px solid var(--border);
}

.ap-board .excalidraw .scroll-back-to-content {
  border-radius: 4px;
  border: 1px solid var(--border-strong);
  background-color: var(--surface-solid);
  color: var(--ink-secondary);
  font-family: var(--font-ui);
  font-size: 11px;
}

.ap-board .excalidraw .scroll-back-to-content:hover {
  background-color: var(--surface-hover);
  color: var(--ink);
}

.ap-board .excalidraw .reset-zoom-button,
.ap-board .excalidraw .zoom-actions {
  font-family: var(--font-mono);
}

.ap-board .excalidraw input[type="text"],
.ap-board .excalidraw textarea:not(.excalidraw-wysiwyg) {
  border-radius: 4px;
  border-color: var(--border-strong);
  background-color: var(--surface-2);
  color: var(--ink);
}

.ap-board .excalidraw .ExcTextField__input {
  background-color: var(--surface-2) !important;
}

.ap-board .excalidraw .Toast {
  border-radius: 6px;
  background-color: var(--surface-solid);
  border: 1px solid var(--border-strong);
  color: var(--ink);
}

.ap-board .excalidraw .Toast .Toast__message {
  color: var(--ink);
  font-size: 12px;
}
`;

export const WhiteboardStudio: React.FC<WhiteboardStudioProps> = ({
  artifact,
  fullscreen,
  onToggleFullscreen,
  onClose,
}) => {
  // Granular selectors keep chat streaming (messages/streaming maps, updated on
  // every delta) from re-rendering the mounted Excalidraw instance.
  const colorMode = useKotobaStore((s) => s.colorMode);
  const saveArtifact = useKotobaStore((s) => s.saveArtifact);
  const agentActive = useKotobaStore((s) => s.agentActivity.active);
  const agentLabel = useKotobaStore((s) => s.agentActivity.label);
  const agentTargetKind = useKotobaStore((s) => s.agentActivity.targetKind);
  const agentOnBoard = agentActive && agentTargetKind === "whiteboard";
  const initialBoard = useMemo(() => parseBoard(artifact.content_json), [artifact.content_json]);

  const [saveState, setSaveState] = useState<SaveState>("idle");
  const [elementCount, setElementCount] = useState(
    initialBoard.elements.filter((element) => !element.isDeleted).length,
  );
  const [exportOpen, setExportOpen] = useState(false);
  const [busyFormat, setBusyFormat] = useState<"png" | "svg" | "scene" | null>(null);
  const [toast, setToast] = useState<{ kind: "ok" | "error"; msg: string; detail?: string } | null>(
    null,
  );

  const apiRef = useRef<ExcalidrawImperativeAPI | null>(null);
  const elementsRef = useRef<readonly ExcalidrawElement[]>(initialBoard.elements);
  const filesRef = useRef<BinaryFiles>({});
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingSaveRef = useRef<readonly ExcalidrawElement[] | null>(null);
  // Serializes every write (debounced autosave + unmount flush) so an older
  // scene can never land after a newer one.
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());
  const sceneVersionRef = useRef<number>(getSceneVersion(initialBoard.elements));
  const lastSavedJsonRef = useRef<string>(JSON.stringify({ elements: initialBoard.elements }));
  const exportMenuRef = useRef<HTMLDivElement | null>(null);
  const exportTriggerRef = useRef<HTMLButtonElement | null>(null);
  // APG menu-button behaviour (roving tabindex, arrows/typeahead, focus
  // return) shared with the composer menus.
  const exportMenu = useMenuKeyboard({
    open: exportOpen,
    containerRef: exportMenuRef,
    triggerRef: exportTriggerRef,
    onRequestOpen: () => setExportOpen(true),
    onRequestClose: () => setExportOpen(false),
  });
  const syncedJsonRef = useRef<string>(artifact.content_json);
  const activeArtifactRef = useRef<string>(artifact.id);


  const showToast = useCallback((next: { kind: "ok" | "error"; msg: string; detail?: string }) => {
    setToast(next);
    if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    toastTimerRef.current = setTimeout(() => setToast(null), 4200);
  }, []);

  /** Append one write to the chain; the chain keeps accepting writes after a failure. */
  const enqueueSave = useCallback(
    (artifactId: string, contentJson: string): Promise<void> => {
      const next: Promise<void> = saveChainRef.current.then(async () => {
        await saveArtifact(artifactId, { content_json: contentJson, save_version: false });
      });
      saveChainRef.current = next.catch(() => undefined);
      return next;
    },
    [saveArtifact],
  );

  const persist = useCallback(
    (elements: readonly ExcalidrawElement[]) => {
      const contentJson = JSON.stringify({ elements });
      if (contentJson === lastSavedJsonRef.current) return;
      const previousJson = lastSavedJsonRef.current;
      const previousSynced = syncedJsonRef.current;
      lastSavedJsonRef.current = contentJson;
      syncedJsonRef.current = contentJson;
      setSaveState("saving");
      void enqueueSave(artifact.id, contentJson)
        .then(() => setSaveState("saved"))
        .catch((e: unknown) => {
          // The backend still holds the old scene: put both markers back so the
          // next stroke retries this scene and nothing reloads over the canvas.
          lastSavedJsonRef.current = previousJson;
          syncedJsonRef.current = previousSynced;
          setSaveState("error");
          showToast({
            kind: "error",
            msg: `Could not save your latest drawing: ${e instanceof Error ? e.message : String(e)}`,
          });
        });
    },
    [artifact.id, enqueueSave, showToast],
  );

  const flushPendingSave = useCallback(() => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const pending = pendingSaveRef.current;
    pendingSaveRef.current = null;
    if (pending) persist(pending);
  }, [persist]);

  useEffect(
    () => () => {
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
      const pending = pendingSaveRef.current;
      pendingSaveRef.current = null;
      const artifactId = activeArtifactRef.current;
      if (pending) {
        void enqueueSave(artifactId, JSON.stringify({ elements: pending })).catch(() => {});
      }
    },
    [enqueueSave],
  );

  // External writes (agent edits, version restore) reload the scene; local
  // autosaves echo back through the store and must not reset the canvas.
  useEffect(() => {
    const artifactSwitched = activeArtifactRef.current !== artifact.id;
    if (!artifactSwitched && artifact.content_json === syncedJsonRef.current) return;
    activeArtifactRef.current = artifact.id;
    syncedJsonRef.current = artifact.content_json;
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    pendingSaveRef.current = null;
    const board = parseBoard(artifact.content_json);
    elementsRef.current = board.elements;
    sceneVersionRef.current = getSceneVersion(board.elements);
    lastSavedJsonRef.current = JSON.stringify({ elements: board.elements });
    setElementCount(board.elements.filter((element) => !element.isDeleted).length);
    setSaveState("idle");
    setExportOpen(false);
    if (artifactSwitched) {
      // A keyed Excalidraw remount picks `initialData` up; the old imperative
      // API is already torn down, so never call into it here.
      apiRef.current = null;
    } else {
      apiRef.current?.updateScene({ elements: board.elements });
    }
  }, [artifact.content_json, artifact.id]);

  const handleFit = useCallback(() => {
    const api = apiRef.current;
    if (!api) return;
    if (getNonDeletedElements(elementsRef.current).length === 0) {
      api.updateScene({ appState: { scrollX: 0, scrollY: 0 } });
      return;
    }
    api.scrollToContent(undefined, { fitToContent: true, animate: true, duration: 260 });
  }, []);

  const downloadBlob = (blob: Blob, filename: string) => {
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = filename;
    anchor.rel = "noopener";
    document.body.appendChild(anchor);
    anchor.click();
    anchor.remove();
    setTimeout(() => URL.revokeObjectURL(url), 4000);
  };

  const safeFilename = (extension: string) => {
    const base = artifact.title.trim().replace(/[\\/:*?"<>|]+/g, "-").slice(0, 60) || "board";
    return `${base}.${extension}`;
  };

  const exportElements = () => getNonDeletedElements(elementsRef.current);

  /**
   * Excalidraw stores theme-agnostic stroke hex values and inverts them at
   * paint time. Exporting on a white sheet with `exportWithDarkMode` on keeps
   * that inversion honest: dark boards land on the void, light boards on
   * paper — never a double-inverted gray wash.
   */
  const exportAppState = () => ({
    viewBackgroundColor: "#ffffff",
    exportBackground: true,
    exportWithDarkMode: colorMode === "dark",
  });

  const handleExportPng = async () => {
    setExportOpen(false);
    setBusyFormat("png");
    try {
      const elements = exportElements();
      if (elements.length === 0) {
        showToast({ kind: "error", msg: "Nothing to export yet — draw something first." });
        return;
      }
      const blob = await exportToBlob({
        elements,
        appState: exportAppState(),
        files: filesRef.current,
        mimeType: "image/png",
        exportPadding: 24,
        quality: 1,
      });
      downloadBlob(blob, safeFilename("png"));
      showToast({ kind: "ok", msg: "Exported .png", detail: safeFilename("png") });
    } catch (error) {
      showToast({
        kind: "error",
        msg: `PNG export failed: ${error instanceof Error ? error.message : String(error)}`,
      });
    } finally {
      setBusyFormat(null);
    }
  };

  const handleExportSvg = async () => {
    setExportOpen(false);
    setBusyFormat("svg");
    try {
      const elements = exportElements();
      if (elements.length === 0) {
        showToast({ kind: "error", msg: "Nothing to export yet — draw something first." });
        return;
      }
      const svg = await exportToSvg({
        elements,
        appState: exportAppState(),
        files: filesRef.current,
        exportPadding: 24,
      });
      const markup = new XMLSerializer().serializeToString(svg);
      downloadBlob(new Blob([markup], { type: "image/svg+xml" }), safeFilename("svg"));
      showToast({ kind: "ok", msg: "Exported .svg", detail: safeFilename("svg") });
    } catch (error) {
      showToast({
        kind: "error",
        msg: `SVG export failed: ${error instanceof Error ? error.message : String(error)}`,
      });
    } finally {
      setBusyFormat(null);
    }
  };

  const handleExportScene = () => {
    setExportOpen(false);
    setBusyFormat("scene");
    try {
      const elements = exportElements();
      const api = apiRef.current;
      const json = serializeAsJSON(
        elements,
        api?.getAppState() ?? {},
        filesRef.current,
        "local",
      );
      downloadBlob(new Blob([json], { type: "application/json" }), safeFilename("excalidraw"));
      showToast({
        kind: "ok",
        msg: "Exported editable scene",
        detail: safeFilename("excalidraw"),
      });
    } catch (error) {
      showToast({
        kind: "error",
        msg: `Scene export failed: ${error instanceof Error ? error.message : String(error)}`,
      });
    } finally {
      setBusyFormat(null);
    }
  };

  const hasElements = elementCount > 0;

  // Stable prop identities: Excalidraw re-runs its prop diffing on every
  // parent render, so keep the config objects out of the render churn.
  const uiOptions = useMemo(
    () =>
      ({
        canvasActions: {
          // Apsis owns export, save and theme; keep clear/reset only.
          changeViewBackgroundColor: false,
          clearCanvas: true,
          export: false,
          loadScene: false,
          saveAsImage: false,
          saveToActiveFile: false,
          toggleTheme: null,
        },
      }) as const,
    [],
  );

  const initialData = useMemo(
    () => ({
      elements: initialBoard.elements,
      appState: {
        showWelcomeScreen: false,
        viewBackgroundColor: "transparent" as const,
      },
    }),
    [initialBoard],
  );

  const handleExcalidrawApi = useCallback((api: ExcalidrawImperativeAPI) => {
    apiRef.current = api;
    if (getNonDeletedElements(elementsRef.current).length > 0) {
      window.setTimeout(() => {
        api.scrollToContent(undefined, {
          fitToContent: true,
          animate: false,
        });
      }, 0);
    }
  }, []);

  return (
    <section
      aria-label={`Whiteboard Studio — ${artifact.title}`}
      data-testid="whiteboard-studio"
      className="ap-board relative flex h-full min-w-0 flex-1 flex-col overflow-hidden"
      style={{ backgroundColor: "var(--bg-elevated)" }}
    >
      <style>{BOARD_CHASSIS_CSS}</style>

      {/* Docked 44px Studio Header */}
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
            style={{ backgroundColor: "var(--studio-whiteboard)" }}
          />
          <PenTool
            className="h-[18px] w-[18px] shrink-0"
            strokeWidth={1.75}
            style={{ color: "var(--studio-whiteboard)" }}
            aria-hidden="true"
          />
          <span
            className="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap text-[14px] leading-[20px] font-semibold"
            style={{ color: "var(--ink)" }}
          >
            {artifact.title}
          </span>
          <span
            className="font-mono-code hidden shrink-0 text-[10px] leading-[14px] font-semibold tracking-[0.16em] uppercase sm:inline"
            style={{ color: "var(--studio-whiteboard)" }}
          >
            Whiteboard
          </span>
          {saveState !== "idle" && (
            <span
              className="font-mono-code flex shrink-0 items-center gap-[5px] text-[10px] leading-[14px] tracking-[0.08em] whitespace-nowrap"
              style={{
                color:
                  saveState === "saved"
                    ? "var(--presence-mint)"
                    : saveState === "error"
                      ? "var(--danger)"
                      : "var(--muted)",
              }}
              aria-live="polite"
            >
              <span
                aria-hidden="true"
                className="h-[5px] w-[5px] shrink-0 rounded-full"
                style={{
                  backgroundColor:
                    saveState === "saved"
                      ? "var(--presence-mint)"
                      : saveState === "error"
                        ? "var(--danger)"
                        : "var(--presence)",
                }}
              />
              {saveState === "saved" ? "saved" : saveState === "error" ? "save failed" : "saving"}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-[4px]">
          <button
            type="button"
            onClick={handleFit}
            aria-label="Fit drawing to view"
            title="Fit to content"
            className="kt-btn-secondary flex h-[28px] shrink-0 items-center gap-[6px] px-[8px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
            style={{ border: "1px solid var(--border-strong)" }}
          >
            <Scan className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
            <span className="hidden sm:inline">Fit</span>
          </button>

          <div ref={exportMenuRef} className="relative flex items-center" onBlur={exportMenu.onWrapperBlur}>
            <button
              type="button"
              ref={exportTriggerRef}
              onClick={exportMenu.onTriggerClick}
              onKeyDown={exportMenu.onTriggerKeyDown}
              aria-label="Export whiteboard"
              aria-haspopup="menu"
              aria-expanded={exportOpen}
              aria-controls="whiteboard-export-menu"
              className="kt-btn-secondary flex h-[28px] shrink-0 items-center gap-[6px] px-[8px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Download className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
              <span>{busyFormat ? "Exporting…" : "Export"}</span>
              <ChevronDown className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
            </button>

            {exportOpen && (
              <div
                id="whiteboard-export-menu"
                role="menu"
                aria-label="Export formats"
                onKeyDown={exportMenu.onMenuKeyDown}
                className="absolute top-[32px] right-0 z-50 w-[248px] rounded-[6px] p-[4px]"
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
                  Export board
                </div>
                <button
                  {...exportMenu.getItemProps(0)}
                  type="button"
                  role="menuitem"
                  onClick={() => void handleExportPng()}
                  className="kt-transition flex h-[34px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span className="flex items-center gap-[8px]">
                    <ImageDown
                      className="h-[14px] w-[14px]"
                      strokeWidth={1.75}
                      style={{ color: "var(--studio-whiteboard)" }}
                      aria-hidden="true"
                    />
                    <span>PNG image</span>
                  </span>
                  <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                    .png
                  </span>
                </button>
                <button
                  {...exportMenu.getItemProps(1)}
                  type="button"
                  role="menuitem"
                  onClick={() => void handleExportSvg()}
                  className="kt-transition flex h-[34px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span className="flex items-center gap-[8px]">
                    <FileCode2
                      className="h-[14px] w-[14px]"
                      strokeWidth={1.75}
                      style={{ color: "var(--ink-secondary)" }}
                      aria-hidden="true"
                    />
                    <span>SVG vector</span>
                  </span>
                  <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                    .svg
                  </span>
                </button>
                <button
                  {...exportMenu.getItemProps(2)}
                  type="button"
                  role="menuitem"
                  onClick={handleExportScene}
                  className="kt-transition flex h-[34px] w-full items-center justify-between gap-[8px] rounded-[4px] px-[8px] text-left text-[12.5px] leading-[18px] hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <span className="flex items-center gap-[8px]">
                    <FileJson2
                      className="h-[14px] w-[14px]"
                      strokeWidth={1.75}
                      style={{ color: "var(--ink-secondary)" }}
                      aria-hidden="true"
                    />
                    <span>Editable scene</span>
                  </span>
                  <span className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                    .json
                  </span>
                </button>
              </div>
            )}
          </div>

          <span
            className="mx-[4px] h-[16px] w-px"
            style={{ backgroundColor: "var(--border)" }}
            aria-hidden="true"
          />

          <button
            type="button"
            onClick={onToggleFullscreen}
            aria-label={fullscreen ? "Exit fullscreen" : "Expand fullscreen"}
            title={fullscreen ? "Exit fullscreen" : "Fullscreen"}
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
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
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>
      </header>

      {/* Seamless void canvas chassis */}
      <div className="relative min-h-0 flex-1" style={{ backgroundColor: "var(--bg-elevated)" }}>
        {agentOnBoard && (
          <span
            data-testid="whiteboard-agent-status"
            title={agentLabel || "Apsis is drawing on this board"}
            className="font-mono-code pointer-events-none absolute top-[8px] left-1/2 z-[60] flex -translate-x-1/2 items-center gap-[6px] rounded-full px-[10px] py-[3px] text-[10px] leading-[14px] font-semibold tracking-[0.14em] uppercase"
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
            Apsis · live
          </span>
        )}
        {/* Presence layer: sits above Excalidraw's own layer UI so the live
            co-editing cursor is never hidden behind the board chrome. */}
        <div className="pointer-events-none absolute inset-0 z-[120]">
          <AgentCursorOverlay
            active={agentOnBoard}
            label={agentLabel || "Drawing on whiteboard…"}
          />
        </div>
        <Excalidraw
          key={artifact.id}
          theme={colorMode}
          UIOptions={uiOptions}
          initialData={initialData}
          excalidrawAPI={handleExcalidrawApi}
          onChange={(elements, _appState, files) => {
            elementsRef.current = elements;
            filesRef.current = files;
            const sceneVersion = getSceneVersion(elements);
            if (sceneVersion === sceneVersionRef.current) return;
            sceneVersionRef.current = sceneVersion;
            setElementCount(
              elements.reduce((count, element) => (element.isDeleted ? count : count + 1), 0),
            );
            pendingSaveRef.current = elements;
            // Nothing is in flight yet — the debounce window is not "saving".
            setSaveState("idle");
            if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
            saveTimerRef.current = setTimeout(() => {
              saveTimerRef.current = null;
              flushPendingSave();
            }, 900);
          }}
        />

        {!hasElements && (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-0 z-[1] flex flex-col items-center justify-center gap-[10px] text-center select-none"
          >
            <span
              className="font-mono-code flex items-center gap-[8px] text-[10px] leading-[14px] tracking-[0.24em] uppercase"
              style={{ color: "var(--studio-whiteboard)" }}
            >
              <span
                className="h-[5px] w-[5px] rounded-full"
                style={{ backgroundColor: "var(--studio-whiteboard)" }}
              />
              empty orbit
            </span>
            <span className="text-[13px] leading-[20px]" style={{ color: "var(--ink-secondary)" }}>
              Draw with the toolbar · press <kbd className="font-mono-code">1</kbd>–
              <kbd className="font-mono-code">9</kbd> for tools
            </span>
            <span
              className="font-mono-code text-[10.5px] leading-[16px] tracking-[0.06em]"
              style={{ color: "var(--muted)" }}
            >
              space + drag to pan · cmd/ctrl + scroll to zoom
            </span>
          </div>
        )}

        {toast && (
          <div
            role="status"
            aria-live="polite"
            className="absolute right-[14px] bottom-[14px] z-40 flex max-w-[380px] items-start gap-[8px] rounded-[8px] px-[12px] py-[9px]"
            style={{
              backgroundColor: "var(--surface-solid)",
              border: "1px solid var(--border-strong)",
              boxShadow: "var(--shadow-floating)",
            }}
          >
            {toast.kind === "ok" ? (
              <Check
                className="mt-[1px] h-[14px] w-[14px] shrink-0"
                strokeWidth={2}
                style={{ color: "var(--presence-mint)" }}
                aria-hidden="true"
              />
            ) : (
              <span
                className="font-mono-code mt-[1px] shrink-0 text-[12px] leading-[16px] font-semibold"
                style={{ color: "var(--danger)" }}
                aria-hidden="true"
              >
                !
              </span>
            )}
            <div className="min-w-0">
              <div
                className="text-[12.5px] leading-[18px] font-medium"
                style={{ color: toast.kind === "ok" ? "var(--ink)" : "var(--danger)" }}
              >
                {toast.msg}
              </div>
              {toast.detail && (
                <div
                  className="font-mono-code mt-[2px] truncate text-[10.5px] leading-[15px]"
                  style={{ color: "var(--muted)" }}
                  title={toast.detail}
                >
                  {toast.detail}
                </div>
              )}
            </div>
          </div>
        )}
      </div>

      {/* Bottom 26px Instrument Strip */}
      <footer
        className="flex h-[26px] shrink-0 items-center justify-between gap-[10px] px-[12px]"
        style={{
          backgroundColor: "var(--surface)",
          borderTop: "1px solid var(--border)",
        }}
      >
        <div
          className="font-mono-code tabular-nums flex min-w-0 items-center gap-[8px] text-[10px] leading-[14px] tracking-[0.06em] whitespace-nowrap"
          style={{ color: "var(--muted)" }}
        >
          <span
            aria-hidden="true"
            className="h-[5px] w-[5px] shrink-0 rounded-full"
            style={{ backgroundColor: "var(--studio-whiteboard)" }}
          />
          <span style={{ color: "var(--studio-whiteboard)" }}>
            {elementCount} {elementCount === 1 ? "mark" : "marks"}
          </span>
          <span aria-hidden="true">·</span>
          <span>{colorMode === "dark" ? "void board" : "daylight board"}</span>
        </div>
        <div
          className="font-mono-code hidden min-w-0 items-center gap-[8px] text-[10px] leading-[14px] tracking-[0.06em] whitespace-nowrap sm:flex"
          style={{ color: "var(--muted)" }}
        >
          <span>double-click to label</span>
          <span aria-hidden="true">·</span>
          <span
            style={{
              color:
                saveState === "saved"
                  ? "var(--presence-mint)"
                  : saveState === "error"
                    ? "var(--danger)"
                    : "var(--muted)",
            }}
          >
            {saveState === "saving"
              ? "saving…"
              : saveState === "saved"
                ? "saved"
                : saveState === "error"
                  ? "save failed"
                  : "auto-save on"}
          </span>
        </div>
      </footer>
    </section>
  );
};
