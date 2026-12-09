import React, { useEffect, useRef, useState } from "react";
import {
  Globe,
  Plus,
  X,
  RotateCw,
  BookOpen,
  Pause,
  Hand,
  Camera,
  Loader2,
  Check,
  Maximize2,
  Minimize2,
  ExternalLink,
  Orbit,
  Lock,
  Zap,
} from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import {
  browserOpen,
  browserSetBounds,
  browserHide,
  browserEval,
  browserFetchMarkdown,
} from "../../lib/ipc";
import type { PageSnapshot } from "../../lib/types";
import { AgentCursorOverlay } from "../../components/AgentCursorOverlay";

const DEMO_URL = "apsis://demo/sleep-study";
const LEGACY_DEMO_SCHEME = "kotoba://";

/** Offline demo pages may also arrive via legacy kotoba:// links (HomeView). */
function isApsisDemoUrl(url: string): boolean {
  return url.startsWith("apsis://") || url.startsWith(LEGACY_DEMO_SCHEME);
}

/** ipc answers the deterministic demo snapshot under the legacy scheme. */
function toFetchUrl(url: string): string {
  return url.startsWith("apsis://")
    ? url.replace(/^apsis:\/\//, LEGACY_DEMO_SCHEME)
    : url;
}

const CLEAR_PRESENCE_SCRIPT =
  "document.getElementById('__apsis_ai_cursor__')?.remove();" +
  "document.getElementById('__apsis_reticle__')?.remove();" +
  "document.getElementById('__kotoba_ai_cursor__')?.remove();";

/** Mirror the KOTOBA_FAST_CURSOR / BrowserPane option into the child WebView. */
function fastCursorScript(enabled: boolean): string {
  return `(() => { window.__kotobaFastCursor = ${enabled}; try { window.localStorage?.setItem('kotoba-fast-cursor', '${enabled ? "1" : "0"}'); } catch {} window.dispatchEvent(new CustomEvent('kotoba-fast-cursor', { detail: ${enabled} })); return true; })()`;
}

/** A manual takeover invalidates every numbered @e ref in the live page. */
const INVALIDATE_REFS_SCRIPT =
  "(() => { window.__invalidateKotobaRefs?.('takeover'); " +
  "window.__kotobaAgent?.invalidateRefs?.('takeover'); return true; })()";

function readFastCursorPreference(): boolean {
  try {
    return window.localStorage?.getItem("kotoba-fast-cursor") === "1";
  } catch {
    return false;
  }
}

interface CaptureInfo {
  capture_id?: string;
  width?: number;
  height?: number;
  path?: string;
}

type CaptureFeedback =
  | { status: "idle" }
  | { status: "capturing" }
  | { status: "done"; detail: string }
  | { status: "error"; detail: string };

/**
 * Manual snapshot of the live WebView2 child. The WebView2 CapturePreview path
 * is exposed to the agent as `browser_screenshot`; a dedicated
 * `browser_capture_screenshot` command wins when the backend ships one.
 */
async function requestBrowserCapture(): Promise<CaptureInfo> {
  const host = window as Window & { __TAURI_INTERNALS__?: unknown };
  if (host.__TAURI_INTERNALS__ === undefined) {
    throw new Error("Capture needs the desktop app");
  }
  const { invoke } = await import("@tauri-apps/api/core");
  const failures: string[] = [];
  for (const command of ["browser_capture_screenshot", "browser_screenshot"]) {
    try {
      const result = await invoke<CaptureInfo | null>(command);
      return result && typeof result === "object" ? result : {};
    } catch (error) {
      failures.push(error instanceof Error ? error.message : String(error));
    }
  }
  throw new Error(failures[0] || "Capture is unavailable in this build");
}

interface BrowserPaneProps {
  fullscreen: boolean;
  onToggleFullscreen: () => void;
  onClose: () => void;
  obscuredByModal?: boolean;
}

/**
 * Apsis Observation Window — flagship live browser chrome.
 * The native WebView2 child is measured from the viewport div only; the
 * violet reticle frame and corner brackets live in the surrounding bezel
 * ring, so nothing ever overlaps the child window bounds.
 */
export const BrowserPane: React.FC<BrowserPaneProps> = ({
  fullscreen,
  onToggleFullscreen,
  onClose,
  obscuredByModal = false,
}) => {
  // Granular selectors: chat streaming writes timing state on every delta, and
  // a whole-store subscription would repaint this pane (and the native child
  // WebView bounds sync) dozens of times per second.
  const browserTabs = useKotobaStore((s) => s.browserTabs);
  const browserActiveTabId = useKotobaStore((s) => s.browserActiveTabId);
  const browserAiStatus = useKotobaStore((s) => s.browserAiStatus);
  const agentActive = useKotobaStore((s) => s.agentActivity.active);
  const agentLabel = useKotobaStore((s) => s.agentActivity.label);
  const agentTargetKind = useKotobaStore((s) => s.agentActivity.targetKind);
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const splitRatio = useKotobaStore((s) => s.splitRatio);
  const sidebarOpen = useKotobaStore((s) => s.sidebarOpen);
  const navigateBrowserTab = useKotobaStore((s) => s.navigateBrowserTab);
  const addBrowserTab = useKotobaStore((s) => s.addBrowserTab);
  const closeBrowserTab = useKotobaStore((s) => s.closeBrowserTab);
  const setActiveBrowserTab = useKotobaStore((s) => s.setActiveBrowserTab);
  const setBrowserAiStatus = useKotobaStore((s) => s.setBrowserAiStatus);
  const cancelStream = useKotobaStore((s) => s.cancelStream);
  const pendingHumanHelp = useKotobaStore((s) => s.pendingHumanHelp);
  // Resolving the gate goes through the store action: it awaits the IPC and
  // puts the banner back when the agent-side oneshot could not be resolved.
  const resolvePendingHumanHelp = useKotobaStore((s) => s.resolvePendingHumanHelp);

  const activeTab =
    browserTabs.find((t) => t.id === browserActiveTabId) ?? browserTabs[0] ?? null;

  const [urlDraft, setUrlDraft] = useState(activeTab?.url || DEMO_URL);
  const [aiPaused, setAiPaused] = useState(false);
  const [fastCursor, setFastCursor] = useState(readFastCursorPreference);
  const [liveBrowserActive, setLiveBrowserActive] = useState(false);
  const [snapshot, setSnapshot] = useState<PageSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [readError, setReadError] = useState<string | null>(null);
  const [helpError, setHelpError] = useState<string | null>(null);
  const [helpPending, setHelpPending] = useState(false);
  const [capture, setCapture] = useState<CaptureFeedback>({ status: "idle" });
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const captureTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const aiPausedRef = useRef(aiPaused);
  aiPausedRef.current = aiPaused;

  useEffect(
    () => () => {
      if (captureTimerRef.current) clearTimeout(captureTimerRef.current);
    },
    [],
  );

  const activeUrl = activeTab?.url || DEMO_URL;
  const isDemoPage = isApsisDemoUrl(activeUrl);

  useEffect(() => {
    setUrlDraft(activeUrl);
  }, [activeUrl]);

  useEffect(() => {
    if (!isDemoPage) {
      setSnapshot(null);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setReadError(null);
    // A manual takeover must not be overridden by our own reader status.
    if (!aiPausedRef.current) setBrowserAiStatus("Reading page");
    void browserFetchMarkdown(toFetchUrl(activeUrl))
      .then((snap) => {
        if (!cancelled) setSnapshot(snap);
      })
      .catch((err: unknown) => {
        // A failed read leaves the stale snapshot on screen; without this it
        // looked like a successful read of the new page.
        if (!cancelled) {
          setReadError(
            err instanceof Error && err.message.trim()
              ? err.message.trim()
              : "Could not read this page.",
          );
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
          setTimeout(() => {
            if (!aiPausedRef.current) setBrowserAiStatus(null);
          }, 1200);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeUrl, isDemoPage, setBrowserAiStatus]);

  const openedRef = useRef(false);

  // Open/navigate native WebView2 child when URL or modal visibility changes
  useEffect(() => {
    if (isDemoPage || obscuredByModal) {
      openedRef.current = false;
      setLiveBrowserActive(false);
      void browserHide().catch(() => {});
      return;
    }
    const el = viewportRef.current;
    if (!el) return;

    let cancelled = false;
    const measureAndSync = (openFirst: boolean) => {
      if (cancelled) return;
      const r = el.getBoundingClientRect();
      if (r.width < 40 || r.height < 40) return;
      const x = Math.round(r.left);
      const y = Math.round(r.top);
      const w = Math.round(r.width);
      const h = Math.round(r.height);
      if (openFirst) {
        void browserOpen(activeUrl, x, y, w, h)
          .then(() => {
            if (cancelled) return;
            openedRef.current = true;
            setLiveBrowserActive(true);
            // Re-sync once layout settles in case SplitPane/sidebar shifted during open
            requestAnimationFrame(() => measureAndSync(false));
          })
          .catch(() => {});
      } else if (openedRef.current) {
        void browserSetBounds(x, y, w, h).catch(() => {});
      }
    };

    const rafId = requestAnimationFrame(() => measureAndSync(true));
    const ro = new ResizeObserver(() => measureAndSync(false));
    ro.observe(el);
    ro.observe(document.body);
    const onResize = () => measureAndSync(false);
    window.addEventListener("resize", onResize);
    return () => {
      cancelled = true;
      openedRef.current = false;
      setLiveBrowserActive(false);
      cancelAnimationFrame(rafId);
      ro.disconnect();
      window.removeEventListener("resize", onResize);
      void browserHide().catch(() => {});
    };
  }, [activeUrl, isDemoPage, obscuredByModal]);

  // Immediately re-sync native WebView2 bounds whenever SplitPane, Sidebar, or Fullscreen changes
  useEffect(() => {
    if (isDemoPage || obscuredByModal || !openedRef.current) return;
    const el = viewportRef.current;
    if (!el) return;
    const rafId = requestAnimationFrame(() => {
      const r = el.getBoundingClientRect();
      if (r.width < 40 || r.height < 40) return;
      void browserSetBounds(
        Math.round(r.left),
        Math.round(r.top),
        Math.round(r.width),
        Math.round(r.height),
      ).catch(() => {});
    });
    return () => cancelAnimationFrame(rafId);
  }, [splitRatio, sidebarOpen, fullscreen, isDemoPage, obscuredByModal]);

  // Push the instant-cursor flag into the native page whenever a live view
  // opens or the pill changes; the runtime reads it before every action.
  useEffect(() => {
    if (!liveBrowserActive || isDemoPage || obscuredByModal) return;
    void browserEval(fastCursorScript(fastCursor)).catch(() => {});
  }, [fastCursor, liveBrowserActive, isDemoPage, obscuredByModal]);

  const agentBrowserLabel = agentActive && agentTargetKind === "browser" ? agentLabel : null;
  const activeBrowserLabel = aiPaused ? null : browserAiStatus || agentBrowserLabel;

  const aiActive = Boolean(activeBrowserLabel);
  const secureUrl = activeUrl.startsWith("https://");

  // Inject live Apsis AI presence cursor + violet reticle into the native WebView2 page when active
  useEffect(() => {
    if (isDemoPage || obscuredByModal || !openedRef.current) return;
    if (!activeBrowserLabel) {
      void browserEval(CLEAR_PRESENCE_SCRIPT).catch(() => {});
      return;
    }
    const safeLabel = activeBrowserLabel.replace(/['"\\<>]/g, "");
    const script = `(() => {
      document.getElementById('__kotoba_ai_cursor__')?.remove();
      let chip = document.getElementById('__apsis_ai_cursor__');
      if (!chip) {
        chip = document.createElement('div');
        chip.id = '__apsis_ai_cursor__';
        chip.style.cssText = 'position:fixed;left:20px;bottom:20px;z-index:2147483647;pointer-events:none;display:inline-flex;align-items:center;gap:7px;padding:7px 11px;border-radius:999px;background:rgba(13,16,32,0.92);border:1px solid rgba(92,229,168,0.5);color:#ECF2FF;font:600 11px/16px "JetBrains Mono",Cascadia Mono,Consolas,monospace;letter-spacing:0.08em;box-shadow:0 8px 24px rgba(0,0,0,0.45);';
        const dot = document.createElement('span');
        dot.style.cssText = 'width:7px;height:7px;flex:none;border-radius:999px;background:#5CE5A8;box-shadow:0 0 8px rgba(92,229,168,0.9);';
        const text = document.createElement('span');
        chip.appendChild(dot);
        chip.appendChild(text);
        document.documentElement.appendChild(chip);
      }
      chip.children[1].textContent = 'REC · ${safeLabel}';
      let ret = document.getElementById('__apsis_reticle__');
      if (!ret) {
        ret = document.createElement('div');
        ret.id = '__apsis_reticle__';
        ret.style.cssText = 'position:fixed;inset:10px;z-index:2147483646;pointer-events:none;';
        const mk = (pos) => {
          const c = document.createElement('div');
          c.style.cssText = 'position:absolute;width:18px;height:18px;border:2px solid #B982F6;filter:drop-shadow(0 0 6px rgba(185,130,246,0.65));' + pos;
          ret.appendChild(c);
        };
        mk('top:0;left:0;border-right:none;border-bottom:none;border-top-left-radius:6px;');
        mk('top:0;right:0;border-left:none;border-bottom:none;border-top-right-radius:6px;');
        mk('bottom:0;left:0;border-right:none;border-top:none;border-bottom-left-radius:6px;');
        mk('bottom:0;right:0;border-left:none;border-top:none;border-bottom-right-radius:6px;');
        document.documentElement.appendChild(ret);
      }
    })();`;
    void browserEval(script).catch(() => {});
  }, [activeBrowserLabel, isDemoPage, obscuredByModal]);

  const handleGo = (e: React.FormEvent) => {
    e.preventDefault();
    const target = urlDraft.trim();
    if (!target) return;
    navigateBrowserTab(target);
  };

  /**
   * Resolve the human-help gate. The banner is cleared optimistically by the
   * store, which restores it if the IPC fails — so a failure is visible and
   * retryable instead of stranding the agent on a oneshot nobody will resolve.
   */
  const handleResolveHumanHelp = async (resumed: boolean) => {
    if (helpPending) return;
    setHelpError(null);
    setHelpPending(true);
    try {
      await resolvePendingHumanHelp(resumed);
    } catch (err) {
      setHelpError(
        err instanceof Error && err.message.trim()
          ? err.message.trim()
          : "Could not reach the agent. It is still waiting — try again.",
      );
    } finally {
      setHelpPending(false);
    }
  };

  const handleReadPage = async () => {
    setLoading(true);
    setReadError(null);
    if (!aiPaused) setBrowserAiStatus("Reading page");
    try {
      const snap = await browserFetchMarkdown(toFetchUrl(activeUrl));
      setSnapshot(snap);
    } catch (err) {
      // Never leave just a stopped spinner: the snapshot on screen is stale.
      setReadError(
        err instanceof Error && err.message.trim()
          ? err.message.trim()
          : "Could not read this page.",
      );
    } finally {
      setLoading(false);
      setTimeout(() => {
        if (!aiPausedRef.current) setBrowserAiStatus(null);
      }, 1500);
    }
  };

  /**
   * Pause / take control. Pausing is a real hard stop, not a cosmetic toggle:
   * the running agent stream is cancelled, the shared browser status is
   * cleared, and the injected presence cursor is torn out of the native page
   * so the user owns the viewport on the next click.
   */
  const handleToggleAiControl = () => {
    const nextPaused = !aiPausedRef.current;
    aiPausedRef.current = nextPaused;
    setAiPaused(nextPaused);
    if (!nextPaused) return;
    setBrowserAiStatus(null);
    void browserEval(CLEAR_PRESENCE_SCRIPT).catch(() => {});
    // Takeover invalidates all @e refs so the agent cannot act on a stale
    // snapshot once the user resumes control.
    void browserEval(INVALIDATE_REFS_SCRIPT).catch(() => {});
    if (activeConversationId) {
      void cancelStream(activeConversationId).catch(() => {});
    }
  };

  const handleToggleFastCursor = () => {
    const next = !fastCursor;
    setFastCursor(next);
    try {
      window.localStorage?.setItem("kotoba-fast-cursor", next ? "1" : "0");
    } catch {
      // Storage can be unavailable in embedded contexts; the live flag still applies.
    }
    void browserEval(fastCursorScript(next)).catch(() => {});
  };

  const scheduleCaptureReset = () => {
    if (captureTimerRef.current) clearTimeout(captureTimerRef.current);
    captureTimerRef.current = setTimeout(() => {
      captureTimerRef.current = null;
      setCapture({ status: "idle" });
    }, 4200);
  };

  const handleCapture = async () => {
    if (capture.status === "capturing") return;
    if (captureTimerRef.current) {
      clearTimeout(captureTimerRef.current);
      captureTimerRef.current = null;
    }
    if (isDemoPage) {
      setCapture({ status: "error", detail: "Live page required" });
      scheduleCaptureReset();
      return;
    }
    setCapture({ status: "capturing" });
    try {
      const info = await requestBrowserCapture();
      const size = info.width && info.height ? `${info.width}×${info.height}` : "snapshot";
      setCapture({
        status: "done",
        detail: info.capture_id ? `${size} · ${info.capture_id.slice(0, 8)}` : size,
      });
    } catch (error) {
      const reason = (error instanceof Error ? error.message : String(error))
        .replace(/\s+/g, " ")
        .trim();
      setCapture({ status: "error", detail: reason.slice(0, 64) || "Capture failed" });
    } finally {
      scheduleCaptureReset();
    }
  };

  return (
    <section
      aria-label="Apsis Observation Window"
      data-testid="browser-pane"
      className="relative flex h-full min-w-0 flex-1 flex-col overflow-hidden"
      style={{ backgroundColor: "var(--bg-elevated)" }}
    >
      {/* Sleek 36px tab strip */}
      <div
        className="flex h-[36px] shrink-0 items-center justify-between gap-[8px] px-[8px]"
        style={{
          backgroundColor: "var(--rail-bg)",
          borderBottom: "1px solid var(--border)",
        }}
      >
        <div className="flex min-w-0 flex-1 items-center gap-[6px]">
          <span
            className="font-mono-code hidden shrink-0 items-center gap-[5px] pr-[4px] text-[9px] leading-[12px] font-semibold tracking-[0.18em] lg:flex"
            style={{ color: "var(--muted)" }}
            aria-hidden="true"
          >
            <Orbit
              className="h-[11px] w-[11px]"
              strokeWidth={2}
              style={{ color: "var(--presence-cyan)" }}
            />
            OBSERVATION
          </span>
          <div className="flex min-w-0 flex-1 items-center gap-[2px] overflow-x-auto">
            {browserTabs.map((tab) => {
              const active = tab.id === activeTab?.id;
              return (
                <div
                  key={tab.id}
                  className="group relative flex h-[28px] max-w-[180px] shrink-0 items-center gap-[4px] rounded-[6px] px-[6px] transition-colors duration-150"
                  style={{
                    backgroundColor: active ? "var(--surface-2)" : "transparent",
                    boxShadow: active ? "inset 0 0 0 1px var(--border)" : undefined,
                  }}
                >
                  <button
                    type="button"
                    onClick={() => setActiveBrowserTab(tab.id)}
                    className="flex h-full min-w-0 flex-1 items-center gap-[6px] text-left text-[12px] leading-[16px] font-medium transition-colors duration-150"
                    style={{ color: active ? "var(--ink)" : "var(--ink-secondary)" }}
                  >
                    <Globe
                      className="h-[13px] w-[13px] shrink-0 transition-transform duration-150 group-hover:scale-110"
                      strokeWidth={1.75}
                      style={{ color: active ? "var(--studio-sheet)" : "var(--muted)" }}
                      aria-hidden="true"
                    />
                    <span className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap">
                      {tab.title || tab.url}
                    </span>
                  </button>
                  {browserTabs.length > 1 && (
                    <button
                      type="button"
                      onClick={() => closeBrowserTab(tab.id)}
                      aria-label={`Close tab ${tab.title}`}
                      className="kt-btn-icon flex h-[20px] w-[20px] shrink-0 items-center justify-center"
                    >
                      <X className="h-[12px] w-[12px]" strokeWidth={1.75} />
                    </button>
                  )}
                  {active && (
                    <span
                      className="absolute inset-x-[8px] bottom-0 h-[2px] rounded-full"
                      style={{
                        backgroundColor: "var(--accent)",
                        boxShadow: "0 0 8px rgba(100,184,255,0.45)",
                      }}
                      aria-hidden="true"
                    />
                  )}
                </div>
              );
            })}
            <button
              type="button"
              onClick={() => addBrowserTab(DEMO_URL)}
              aria-label="New browser tab"
              title="New tab"
              className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
            >
              <Plus className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-[4px]">
          {aiActive && (
            <span
              data-testid="browser-ai-status"
              title={activeBrowserLabel ?? undefined}
              className="font-mono-code flex items-center gap-[6px] px-[6px]"
            >
              <span className="relative flex h-[6px] w-[6px] shrink-0" aria-hidden="true">
                <span
                  className="absolute inline-flex h-full w-full animate-ping rounded-full"
                  style={{ backgroundColor: "var(--presence-mint)", opacity: 0.55 }}
                />
                <span
                  className="relative inline-flex h-[6px] w-[6px] rounded-full"
                  style={{ backgroundColor: "var(--presence-mint)" }}
                />
              </span>
              <span
                className="text-[10px] leading-[12px] font-bold tracking-[0.16em]"
                style={{ color: "var(--presence-mint)" }}
              >
                REC
              </span>
              <span
                className="hidden max-w-[180px] truncate text-[11px] leading-[14px] sm:inline"
                style={{ color: "var(--ink-secondary)" }}
              >
                {activeBrowserLabel}
              </span>
            </span>
          )}
          {aiPaused && (
            <span
              data-testid="browser-ai-paused"
              title="AI browsing is paused — you have control"
              className="font-mono-code flex items-center gap-[6px] px-[6px]"
            >
              <span
                className="h-[6px] w-[6px] shrink-0 rounded-full"
                style={{
                  backgroundColor: "var(--presence-cyan)",
                  boxShadow: "0 0 6px rgba(103,213,247,0.6)",
                }}
                aria-hidden="true"
              />
              <span
                className="text-[10px] leading-[12px] font-bold tracking-[0.16em]"
                style={{ color: "var(--presence-cyan)" }}
              >
                MANUAL
              </span>
              <span
                className="hidden max-w-[160px] truncate text-[11px] leading-[14px] sm:inline"
                style={{ color: "var(--ink-secondary)" }}
              >
                You have control
              </span>
            </span>
          )}
          <span
            className="mx-[2px] h-[16px] w-px"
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
            onClick={() => {
              void browserHide();
              onClose();
            }}
            aria-label="Close browser pane"
            title="Close"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>
      </div>

      {/* Friendly amber human-help banner when the agent needs a hand */}
      {pendingHumanHelp && (
        <div
          role="alert"
          data-testid="human-help-banner"
          className="flex shrink-0 flex-wrap items-center gap-[8px] px-[12px] py-[8px]"
          style={{
            backgroundColor: "color-mix(in srgb, var(--warning, #F5A524) 16%, var(--bg-elevated))",
            borderBottom: "1px solid color-mix(in srgb, var(--warning, #F5A524) 65%, transparent)",
          }}
        >
          <Hand
            className="h-[14px] w-[14px] shrink-0"
            strokeWidth={2}
            style={{ color: "var(--warning, #F5A524)" }}
            aria-hidden="true"
          />
          <span
            className="min-w-0 flex-1 text-[12.5px] leading-[18px]"
            style={{ color: "var(--ink)" }}
          >
            Kotoba needs a quick hand: {pendingHumanHelp.reason}
          </span>
          {helpError && (
            <span
              role="alert"
              data-testid="human-help-error"
              className="min-w-0 basis-full text-[11.5px] leading-[16px]"
              style={{ color: "var(--danger)" }}
            >
              Could not reach the agent: {helpError}
            </span>
          )}
          <button
            type="button"
            data-testid="human-help-continue"
            onClick={() => void handleResolveHumanHelp(true)}
            disabled={helpPending}
            aria-busy={helpPending}
            className="kt-btn-primary flex h-[28px] shrink-0 items-center px-[10px] text-[12px] leading-[16px] font-semibold"
          >
            {"I'm done — continue"}
          </button>
          <button
            type="button"
            data-testid="human-help-cancel"
            onClick={() => void handleResolveHumanHelp(false)}
            disabled={helpPending}
            aria-busy={helpPending}
            className="kt-btn-secondary flex h-[28px] shrink-0 items-center px-[10px] text-[12px] leading-[16px] font-medium"
          >
            Cancel
          </button>
        </div>
      )}

      {/* Page-read failure: the snapshot on screen is stale, so say so. */}
      {readError && (
        <div
          role="alert"
          data-testid="browser-read-error"
          className="flex shrink-0 items-center justify-between gap-[8px] px-[12px] py-[6px] text-[11.5px] leading-[16px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            color: "var(--danger)",
            borderBottom: "1px solid var(--danger)",
          }}
        >
          <span className="min-w-0 break-words">Could not read this page: {readError}</span>
          <button
            type="button"
            onClick={() => void handleReadPage()}
            className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[6px] text-[11px] leading-[16px] font-medium"
          >
            Retry
          </button>
        </div>
      )}

      {/* 36px mono address & control strip */}
      <div
        className="flex h-[36px] shrink-0 items-center gap-[6px] px-[8px]"
        style={{
          backgroundColor: "var(--bg-elevated)",
          borderBottom: "1px solid var(--border)",
        }}
      >
        <button
          type="button"
          onClick={() => void handleReadPage()}
          aria-label="Reload page"
          title="Reload"
          className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
        >
          <RotateCw
            className={`h-[14px] w-[14px] ${loading ? "animate-spin" : ""}`}
            strokeWidth={1.75}
          />
        </button>

        <form onSubmit={handleGo} className="flex min-w-0 flex-1 items-center">
          <div
            className="flex h-[28px] w-full items-center gap-[6px] rounded-[6px] px-[8px] transition-shadow duration-150 focus-within:shadow-[0_0_0_2px_var(--focus-ring)]"
            style={{
              backgroundColor: "var(--surface)",
              border: "1px solid var(--border-strong)",
            }}
          >
            {secureUrl ? (
              <Lock
                className="h-[12px] w-[12px] shrink-0"
                strokeWidth={1.75}
                style={{ color: "var(--presence-mint)" }}
                aria-hidden="true"
              />
            ) : (
              <Globe
                className="h-[12px] w-[12px] shrink-0"
                strokeWidth={1.75}
                style={{ color: "var(--muted)" }}
                aria-hidden="true"
              />
            )}
            <input
              type="text"
              value={urlDraft}
              onChange={(e) => setUrlDraft(e.target.value)}
              aria-label="Browser address bar"
              spellCheck={false}
              autoComplete="off"
              autoCapitalize="off"
              className="font-mono-code h-full min-w-0 flex-1 bg-transparent text-[12px] leading-[16px]"
              style={{ color: "var(--ink)", outline: "none" }}
            />
          </div>
        </form>

        <button
          type="button"
          onClick={() => void handleReadPage()}
          aria-label="Extract page markdown"
          className="kt-btn-secondary flex h-[28px] shrink-0 items-center gap-[6px] px-[8px] text-[12px] leading-[16px] font-medium"
          style={{ border: "1px solid var(--border-strong)" }}
        >
          <BookOpen
            className="h-[14px] w-[14px]"
            strokeWidth={1.75}
            style={{ color: "var(--studio-sheet)" }}
            aria-hidden="true"
          />
          <span className="hidden sm:inline">Read</span>
        </button>

        <button
          type="button"
          onClick={() => void handleCapture()}
          disabled={capture.status === "capturing"}
          data-testid="browser-capture-btn"
          aria-label="Capture page screenshot"
          title={
            capture.status === "done"
              ? `Captured · ${capture.detail}`
              : capture.status === "error"
                ? `Capture: ${capture.detail}`
                : capture.status === "capturing"
                  ? "Capturing viewport…"
                  : "Capture viewport"
          }
          className="kt-btn-icon relative flex h-[28px] w-[28px] shrink-0 items-center justify-center"
          style={{
            color: capture.status === "error" ? "var(--warning)" : undefined,
            backgroundColor:
              capture.status === "idle"
                ? undefined
                : "color-mix(in srgb, var(--studio-sheet) 14%, transparent)",
            borderRadius: 4,
          }}
        >
          {capture.status === "capturing" ? (
            <Loader2
              className="h-[14px] w-[14px] animate-spin"
              strokeWidth={1.75}
              aria-hidden="true"
            />
          ) : capture.status === "done" ? (
            <Check
              className="h-[14px] w-[14px]"
              strokeWidth={2.25}
              style={{ color: "var(--presence-mint)" }}
              aria-hidden="true"
            />
          ) : (
            <Camera
              className="h-[14px] w-[14px]"
              strokeWidth={1.75}
              style={{
                color: capture.status === "error" ? "var(--warning)" : "var(--ink-secondary)",
              }}
              aria-hidden="true"
            />
          )}
          {capture.status !== "idle" && (
            <span
              data-testid="browser-capture-feedback"
              role="status"
              className="font-mono-code absolute top-[32px] right-0 z-40 max-w-[220px] truncate rounded-[4px] px-[6px] py-[2px] text-[10px] leading-[14px] whitespace-nowrap"
              style={{
                backgroundColor: "var(--surface-solid)",
                border: "1px solid var(--border-strong)",
                color:
                  capture.status === "error"
                    ? "var(--warning)"
                    : capture.status === "done"
                      ? "var(--presence-mint)"
                      : "var(--muted)",
                boxShadow: "var(--shadow-floating)",
              }}
            >
              {capture.status === "capturing" ? "capturing…" : capture.detail}
            </span>
          )}
        </button>

        <span
          className="mx-[2px] h-[16px] w-px shrink-0"
          style={{ backgroundColor: "var(--border)" }}
          aria-hidden="true"
        />

        {liveBrowserActive && !isDemoPage && (
          <button
            type="button"
            onClick={handleToggleFastCursor}
            aria-pressed={fastCursor}
            data-testid="browser-fast-cursor-toggle"
            aria-label={fastCursor ? "Disable instant cursor" : "Enable instant cursor"}
            title="Instant cursor (KOTOBA_FAST_CURSOR) — zero cosmetic wait"
            className="font-mono-code flex h-[24px] shrink-0 items-center gap-[5px] rounded-full px-[8px] text-[10px] leading-[13px] font-bold tracking-[0.1em] transition-colors duration-150"
            style={{
              border: fastCursor
                ? "1px solid color-mix(in srgb, var(--presence-cyan) 65%, transparent)"
                : "1px solid var(--border-strong)",
              backgroundColor: fastCursor
                ? "color-mix(in srgb, var(--presence-cyan) 16%, transparent)"
                : "transparent",
              color: fastCursor ? "var(--presence-cyan)" : "var(--muted)",
            }}
          >
            <Zap className="h-[12px] w-[12px]" strokeWidth={2} aria-hidden="true" />
            <span className="hidden lg:inline">INSTANT</span>
          </button>
        )}

        <button
          type="button"
          onClick={handleToggleAiControl}
          aria-pressed={aiPaused}
          data-testid="browser-pause-btn"
          data-testid-alt="browser-take-control-pill"
          aria-label={aiPaused ? "Resume AI browsing" : "Pause AI browsing"}
          title={
            aiPaused
              ? "Resume AI browsing"
              : "Pause AI / Take Control — let the user finish login, 2FA or CAPTCHA"
          }
          className="font-mono-code flex h-[24px] shrink-0 items-center gap-[6px] rounded-full px-[9px] text-[10px] leading-[14px] font-bold tracking-[0.1em] transition-colors duration-150"
          style={{
            border: aiPaused
              ? "1px solid var(--border-strong)"
              : "1px solid color-mix(in srgb, var(--presence) 55%, transparent)",
            backgroundColor: aiPaused
              ? undefined
              : "color-mix(in srgb, var(--presence) 14%, transparent)",
            color: aiPaused ? undefined : "var(--ink)",
          }}
        >
          {aiPaused ? (
            <Hand className="h-[12px] w-[12px]" strokeWidth={1.75} aria-hidden="true" />
          ) : (
            <Pause className="h-[12px] w-[12px]" strokeWidth={1.75} aria-hidden="true" />
          )}
          <span className="hidden md:inline">{aiPaused ? "RESUME AI" : "TAKE CONTROL"}</span>
          <span
            className={`h-[5px] w-[5px] shrink-0 rounded-full ${aiPaused ? "" : "animate-pulse"}`}
            style={{
              backgroundColor: aiPaused ? "var(--presence-cyan)" : "var(--presence)",
              boxShadow: aiPaused
                ? "0 0 6px rgba(103,213,247,0.6)"
                : "0 0 6px rgba(185,130,246,0.6)",
            }}
            aria-hidden="true"
          />
        </button>
      </div>

      {/* Viewport bezel — reticle frame lives outside the measured viewport rect */}
      <div className="relative flex min-h-0 flex-1 flex-col" style={{ backgroundColor: "var(--bg)" }}>
        <div className="relative min-h-0 flex-1 p-[10px]">
          <div
            ref={viewportRef}
            data-testid="browser-viewport"
            className="relative h-full min-h-0 overflow-y-auto rounded-[6px]"
            style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
          >
            {isDemoPage && (
              <AgentCursorOverlay
                active={Boolean(activeBrowserLabel)}
                label={activeBrowserLabel ?? "Reading page…"}
                variant="pointer"
              />
            )}
            {isDemoPage && snapshot ? (
              <div className="mx-auto max-w-[656px] px-[24px] py-[28px]">
                <div
                  className="font-mono-code mb-[10px] flex items-center gap-[6px] text-[10px] leading-[14px] font-semibold tracking-[0.18em]"
                  style={{ color: "var(--studio-sheet)" }}
                >
                  <Globe className="h-[12px] w-[12px]" strokeWidth={1.75} aria-hidden="true" />
                  <span>OBSERVATION WINDOW · READER</span>
                </div>
                <h2
                  className="font-editorial text-[24px] leading-[30px] font-medium tracking-[-0.015em]"
                  style={{ color: "var(--ink)" }}
                >
                  {snapshot.title}
                </h2>
                <p
                  data-selectable="true"
                  className="mt-[16px] whitespace-pre-wrap text-[14px] leading-[22px]"
                  style={{ color: "var(--ink-secondary)" }}
                >
                  {snapshot.excerpt}
                </p>

                {snapshot.links.length > 0 && (
                  <div className="mt-[24px]">
                    <h3
                      className="font-mono-code mb-[8px] text-[10px] leading-[14px] font-semibold tracking-[0.18em]"
                      style={{ color: "var(--muted)" }}
                    >
                      DISCOVERED LINKS
                    </h3>
                    <div style={{ borderTop: "1px solid var(--border)" }}>
                      {snapshot.links.map((lk, idx) => (
                        <button
                          key={`${lk.href}-${idx}`}
                          type="button"
                          onClick={() => navigateBrowserTab(lk.href)}
                          className="kt-transition flex h-[36px] w-full items-center justify-between gap-[8px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                          style={{
                            borderBottom: "1px solid var(--border)",
                            color: "var(--ink)",
                          }}
                        >
                          <span className="truncate">{lk.text || lk.href}</span>
                          <ExternalLink
                            className="h-[14px] w-[14px] shrink-0"
                            strokeWidth={1.75}
                            style={{ color: "var(--muted)" }}
                          />
                        </button>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            ) : !isDemoPage ? (
              <div
                className="flex h-full items-center justify-center p-[24px] text-center text-[12px] leading-[18px]"
                style={{ color: "var(--muted)" }}
              >
                Live WebView2 child browser mounted at {activeUrl}
              </div>
            ) : null}
          </div>

          {/* Violet frame ring + corner reticle brackets (bezel only, zero native overlap) */}
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-[6px] z-10 rounded-[10px] transition-opacity duration-200"
            style={{
              border: "1px solid color-mix(in srgb, var(--presence) 48%, transparent)",
              opacity: aiActive ? 1 : 0,
            }}
          />
          {[
            { pos: "top-[3px] left-[3px]", d: "M1 12V5a4 4 0 0 1 4-4h7" },
            { pos: "top-[3px] right-[3px]", d: "M2 1h7a4 4 0 0 1 4 4v7" },
            { pos: "bottom-[3px] left-[3px]", d: "M1 2v7a4 4 0 0 0 4 4h7" },
            { pos: "right-[3px] bottom-[3px]", d: "M2 13h7a4 4 0 0 0 4-4V2" },
          ].map((corner, i) => (
            <svg
              key={i}
              width="14"
              height="14"
              viewBox="0 0 14 14"
              fill="none"
              aria-hidden="true"
              className={`pointer-events-none absolute ${corner.pos} z-10 transition-opacity duration-200 ${
                aiActive ? "animate-pulse" : ""
              }`}
              style={{ opacity: aiActive ? 1 : 0 }}
            >
              <path
                d={corner.d}
                stroke="var(--presence)"
                strokeWidth="2"
                strokeLinecap="round"
              />
            </svg>
          ))}
        </div>
      </div>
    </section>
  );
};
