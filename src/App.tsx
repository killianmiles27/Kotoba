import React, { lazy, Suspense, useEffect, useState, useRef, useCallback } from "react";

class StudioErrorBoundary extends React.Component<
  { resetKey: string; children: React.ReactNode },
  { error: string | null }
> {
  state = { error: null as string | null };
  static getDerivedStateFromError(err: unknown) {
    return { error: err instanceof Error ? err.message : String(err) };
  }
  componentDidUpdate(prev: { resetKey: string }) {
    if (prev.resetKey !== this.props.resetKey && this.state.error) {
      this.setState({ error: null });
    }
  }
  render() {
    if (this.state.error) {
      return (
        <div
          role="alert"
          className="flex h-full w-full flex-col items-center justify-center gap-[10px] p-[24px] text-center"
          style={{ color: "var(--ink-secondary)" }}
        >
          <span className="font-mono-code text-[12px]" style={{ color: "var(--danger)" }}>
            Studio render error: {this.state.error}
          </span>
          <button
            type="button"
            onClick={() => this.setState({ error: null })}
            className="kt-btn-secondary px-[12px] py-[6px] text-[12px]"
            style={{ border: "1px solid var(--border-strong)" }}
          >
            Retry
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}
import { AutonomyApprovalModal } from "./components/AutonomyApprovalModal";
import { useKotobaStore } from "./lib/store";
import { hasOpenDialog, isTopDialog } from "./lib/useDialogFocus";
import { applyThemeExtension, resolveThemeManifest } from "./theme/themeEngine";
import { Titlebar } from "./app/Titlebar";
import { Sidebar, type SidebarSection } from "./app/Sidebar";
import { HomeView } from "./app/HomeView";
import { SplitPane } from "./app/SplitPane";
const loadRightPaneSwitcher = () =>
  import("./app/RightPaneSwitcher").then((m) => ({ default: m.RightPaneSwitcher }));
const RightPaneSwitcher = lazy(loadRightPaneSwitcher);
const MemoHomeView = React.memo(HomeView);
const MemoSidebar = React.memo(Sidebar);
const MemoTitlebar = React.memo(Titlebar);
// Shell modals are code-split and mounted only while open, so their chunks
// (and everything they pull in) stay out of the cold-start graph.
const loadCommandPalette = () =>
  import("./app/CommandPalette").then((m) => ({ default: m.CommandPalette }));
const CommandPalette = lazy(loadCommandPalette);
const OnboardingModal = lazy(() =>
  import("./features/onboarding/OnboardingModal").then((m) => ({ default: m.OnboardingModal })),
);
const loadProviderSettingsModal = () =>
  import("./features/onboarding/ProviderSettingsModal").then((m) => ({
    default: m.ProviderSettingsModal,
  }));
const ProviderSettingsModal = lazy(loadProviderSettingsModal);
// WorkspaceViews is lazy-owned by HomeView; prefetching the same module
// here warms its chunk so the first Projects/Artifacts nav paints instantly.
const loadWorkspaceViews = () => import("./features/workspace/WorkspaceViews");
// Studios + browser pane are code-split so initial startup stays lean;
// they load on first open behind the Apsis mono Suspense fallback.
const DocsStudio = lazy(() =>
  import("./features/studios/docs/DocsStudio").then((m) => ({ default: m.DocsStudio })),
);
const SlidesStudio = lazy(() =>
  import("./features/studios/slides/SlidesStudio").then((m) => ({ default: m.SlidesStudio })),
);
const SheetsStudio = lazy(() =>
  import("./features/studios/sheets/SheetsStudio").then((m) => ({ default: m.SheetsStudio })),
);
const DesignStudio = lazy(() =>
  import("./features/studios/design/DesignStudio").then((m) => ({ default: m.DesignStudio })),
);
const WhiteboardStudio = lazy(() =>
  import("./features/studios/whiteboard/WhiteboardStudio").then((m) => ({
    default: m.WhiteboardStudio,
  })),
);
const BrowserPane = lazy(() =>
  import("./features/browser-pane/BrowserPane").then((m) => ({ default: m.BrowserPane })),
);

/** Sleek Apsis mono loading fallback while a studio chunk resolves. */
function StudioLoadingFallback() {
  return (
    <div
      role="status"
      aria-busy="true"
      aria-label="Loading studio"
      data-testid="studio-loading-fallback"
      className="flex h-full w-full items-center justify-center"
      style={{ color: "var(--muted)" }}
    >
      <span className="font-mono-code text-[12px] leading-[18px] tracking-[0.08em]">
        . : - = + = - : . loading studio
      </span>
    </div>
  );
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return (
    target.isContentEditable ||
    target.tagName === "INPUT" ||
    target.tagName === "TEXTAREA" ||
    target.tagName === "SELECT"
  );
}

export default function App() {
  // Granular selectors: streaming deltas (streamingByConversation / agentActivity)
  // are deliberately NOT subscribed to here, so text deltas never re-render App.
  const bootstrap = useKotobaStore((s) => s.bootstrap);
  const providers = useKotobaStore((s) => s.providers);
  const artifacts = useKotobaStore((s) => s.artifacts);
  const openArtifactId = useKotobaStore((s) => s.openArtifactId);
  const splitRatio = useKotobaStore((s) => s.splitRatio);
  const browserOpen = useKotobaStore((s) => s.browserOpen);
  const colorMode = useKotobaStore((s) => s.colorMode);
  const theme = useKotobaStore((s) => s.theme);
  const customThemes = useKotobaStore((s) => s.customThemes);
  const sidebarOpen = useKotobaStore((s) => s.sidebarOpen);
  const setSplitRatio = useKotobaStore((s) => s.setSplitRatio);
  const closeArtifact = useKotobaStore((s) => s.closeArtifact);
  const closeBrowserPane = useKotobaStore((s) => s.closeBrowserPane);
  const setActiveConversation = useKotobaStore((s) => s.setActiveConversation);
  const toggleSidebar = useKotobaStore((s) => s.toggleSidebar);
  const setSidebarOpen = useKotobaStore((s) => s.setSidebarOpen);
  const loadBootstrap = useKotobaStore((s) => s.loadBootstrap);

  const [activeSection, setActiveSection] = useState<SidebarSection>("home");
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [approvalOpen, setApprovalOpen] = useState(false);
  const [studioFullscreen, setStudioFullscreen] = useState(false);
  const [focusMode, setFocusMode] = useState(false);
  const autoOpenedRef = useRef(false);
  // Shell-dialog invoker for focus restore. Captured synchronously in
  // the open handlers below (before any dialog focuses itself), kept
  // across Settings -> Add provider swaps (which close one dialog and
  // open another in the same commit, so `anyModalOpen` never goes
  // false), and restored only when the last shell dialog closes.
  // Per-dialog save/restore in useDialogFocus covers stacked cases;
  // this is the final arbiter for the swap-to-empty path.
  const shellInvokerRef = useRef<HTMLElement | null>(null);
  const prevAnyModalOpenRef = useRef(false);
  const captureShellInvoker = useCallback(() => {
    const existing = shellInvokerRef.current;
    if (existing && document.contains(existing)) return;
    shellInvokerRef.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
  }, []);
  const openPalette = useCallback(() => {
    captureShellInvoker();
    setPaletteOpen(true);
  }, [captureShellInvoker]);
  const openSettings = useCallback(() => {
    captureShellInvoker();
    setSettingsOpen(true);
  }, [captureShellInvoker]);
  const openOnboarding = useCallback(() => {
    captureShellInvoker();
    setOnboardingOpen(true);
  }, [captureShellInvoker]);
  const toggleFocusMode = useCallback(() => setFocusMode((active) => !active), []);
  const anyModalOpen = paletteOpen || onboardingOpen || settingsOpen;
  const workspaceObscured = anyModalOpen || approvalOpen;

  const openArtifact = openArtifactId
    ? artifacts.find((a) => a.id === openArtifactId) ?? null
    : null;

  const handleNewChat = useCallback(() => {
    setActiveSection("home");
    setActiveConversation(null);
    closeArtifact();
    closeBrowserPane();
  }, [setActiveConversation, closeArtifact, closeBrowserPane]);

  // Command palette session jump: always land on Home (even when the
  // shell is showing Projects/Artifacts) with the chosen conversation
  // active, so the thread — not the workspace views — is what shows.
  const handleSelectConversationFromPalette = useCallback(
    (id: string) => {
      setActiveSection("home");
      setActiveConversation(id);
    },
    [setActiveConversation],
  );

  useEffect(() => {
    if (!openArtifact) setStudioFullscreen(false);
  }, [openArtifact]);

  useEffect(() => {
    const manifest = resolveThemeManifest(theme, customThemes);
    applyThemeExtension(manifest, colorMode);
  }, [theme, customThemes, colorMode]);

  useEffect(() => {
    void loadBootstrap();
  }, [loadBootstrap]);

  // Half-screen snap (e.g. ~720px beside a browser): fold the 236px rail
  // away when the window gets narrow, and bring it back on widening only
  // if we were the ones who folded it. The user can still reopen it.
  const autoCollapsedRef = useRef(false);
  useEffect(() => {
    const NARROW_PX = 900;
    let wasNarrow = window.innerWidth < NARROW_PX;
    if (wasNarrow && useKotobaStore.getState().sidebarOpen) {
      autoCollapsedRef.current = true;
      setSidebarOpen(false);
    }
    const onResize = () => {
      const narrow = window.innerWidth < NARROW_PX;
      if (narrow === wasNarrow) return;
      wasNarrow = narrow;
      const open = useKotobaStore.getState().sidebarOpen;
      if (narrow && open) {
        autoCollapsedRef.current = true;
        setSidebarOpen(false);
      } else if (!narrow && autoCollapsedRef.current) {
        autoCollapsedRef.current = false;
        if (!open) setSidebarOpen(true);
      }
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [setSidebarOpen]);

  // Idle-prefetch the first-click chunks (Settings, Command Palette,
  // workspace views) once the shell has mounted. Cold launch never waits
  // on them, but the first click no longer pays the chunk fetch/parse.
  useEffect(() => {
    let cancelled = false;
    const prefetch = () => {
      if (cancelled) return;
      void loadProviderSettingsModal().catch(() => {});
      void loadCommandPalette().catch(() => {});
      void loadWorkspaceViews().catch(() => {});
      void loadRightPaneSwitcher().catch(() => {});
    };
    const idleWindow = window as typeof window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
      cancelIdleCallback?: (handle: number) => void;
    };
    if (typeof idleWindow.requestIdleCallback === "function") {
      const handle = idleWindow.requestIdleCallback(prefetch, { timeout: 1200 });
      return () => {
        cancelled = true;
        idleWindow.cancelIdleCallback?.(handle);
      };
    }
    const handle = window.setTimeout(prefetch, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(handle);
    };
  }, []);

  useEffect(() => {
    if (bootstrap && !autoOpenedRef.current) {
      autoOpenedRef.current = true;
      if (bootstrap.providers.length === 0) {
        setOnboardingOpen(true);
      }
    }
  }, [bootstrap]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.repeat) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        if ((hasOpenDialog() && !isTopDialog("command-palette")) || (anyModalOpen && !paletteOpen)) return;
        e.preventDefault();
        if (paletteOpen) setPaletteOpen(false);
        else openPalette();
        return;
      }
      if (anyModalOpen || hasOpenDialog()) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        handleNewChat();
      }
      // Ctrl+B / Ctrl+. toggle chrome — leave text-editing surfaces alone
      // (Ctrl+B there is conventionally bold, not a rail toggle).
      if (isEditableTarget(e.target)) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggleSidebar();
      }
      if ((e.ctrlKey || e.metaKey) && (e.key === "." || e.code === "Period")) {
        e.preventDefault();
        toggleFocusMode();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleNewChat, toggleSidebar, toggleFocusMode, anyModalOpen, paletteOpen, openPalette]);

  const hasRightPane = Boolean(openArtifact || browserOpen);

  // Lets the Saturn ASCII backdrop freeze at 0% CPU while any modal is open.
  useEffect(() => {
    document.documentElement.dataset.modalOpen = workspaceObscured ? "true" : "";
  }, [workspaceObscured]);

  // Restore focus to the shell invoker when the last shell dialog
  // closes. Skips Settings -> Add provider swaps (anyModalOpen stays
  // true) and stacked closes (a dialog remains open underneath).
  useEffect(() => {
    if (prevAnyModalOpenRef.current && !anyModalOpen) {
      const invoker = shellInvokerRef.current;
      shellInvokerRef.current = null;
      if (invoker && document.contains(invoker)) {
        invoker.focus();
      }
    }
    prevAnyModalOpenRef.current = anyModalOpen;
  }, [anyModalOpen]);

  const homePane = (
    <MemoHomeView
      activeSection={activeSection}
      onSelectSection={setActiveSection}
      onOpenProviders={openSettings}
      compact={hasRightPane}
    />
  );

  return (
    <div
      className="flex h-full w-full flex-col overflow-hidden"
      data-testid="kotoba-shell"
      style={{ background: "var(--bg)", color: "var(--ink)" }}
    >
      <div className="flex min-h-0 min-w-0 flex-1 flex-row overflow-hidden" inert={anyModalOpen}>
      {/* Full-height left sidebar rail (flush to top edge) */}
      {sidebarOpen && !studioFullscreen && !focusMode && (
        <MemoSidebar
          activeSection={activeSection}
          onSelectSection={setActiveSection}
          onNewChat={handleNewChat}
          onOpenCommandPalette={openPalette}
          onOpenProviders={openSettings}
          onOpenOnboarding={openOnboarding}
        />
      )}

      {/* Right main column: transparent top drag bar + canvas / SplitPane */}
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <MemoTitlebar
          onNewChat={handleNewChat}
          activeSection={activeSection}
          studioFullscreen={studioFullscreen}
          focusMode={focusMode}
          onToggleFocusMode={toggleFocusMode}
        />

        <div className="flex min-h-0 flex-1 overflow-hidden">
          {hasRightPane ? (
            <SplitPane
              left={homePane}
              right={
                <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
                  {!studioFullscreen && (
                    <Suspense fallback={null}>
                      <RightPaneSwitcher />
                    </Suspense>
                  )}
                  <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
                    <StudioErrorBoundary resetKey={`${browserOpen ? "browser" : openArtifact?.id ?? "none"}`}>
                    <Suspense fallback={<StudioLoadingFallback />}>
                    {browserOpen ? (
                      <BrowserPane
                        fullscreen={studioFullscreen}
                        onToggleFullscreen={() => setStudioFullscreen((f) => !f)}
                        onClose={closeBrowserPane}
                        obscuredByModal={workspaceObscured}
                      />
                    ) : openArtifact?.kind === "slides" ? (
                      <SlidesStudio
                        key={openArtifact.id}
                        artifact={openArtifact}
                        fullscreen={studioFullscreen}
                        onToggleFullscreen={() => setStudioFullscreen((f) => !f)}
                        onClose={closeArtifact}
                      />
                    ) : openArtifact?.kind === "sheet" ? (
                      <SheetsStudio
                        key={openArtifact.id}
                        artifact={openArtifact}
                        fullscreen={studioFullscreen}
                        onToggleFullscreen={() => setStudioFullscreen((f) => !f)}
                        onClose={closeArtifact}
                      />
                    ) : openArtifact?.kind === "design" ? (
                      <DesignStudio
                        key={openArtifact.id}
                        artifact={openArtifact}
                        fullscreen={studioFullscreen}
                        onToggleFullscreen={() => setStudioFullscreen((f) => !f)}
                        onClose={closeArtifact}
                      />
                    ) : openArtifact?.kind === "whiteboard" ? (
                      <WhiteboardStudio
                        key={openArtifact.id}
                        artifact={openArtifact}
                        fullscreen={studioFullscreen}
                        onToggleFullscreen={() => setStudioFullscreen((f) => !f)}
                        onClose={closeArtifact}
                      />
                    ) : openArtifact ? (
                      <DocsStudio
                        key={openArtifact.id}
                        artifact={openArtifact}
                        fullscreen={studioFullscreen}
                        onToggleFullscreen={() => setStudioFullscreen((f) => !f)}
                        onClose={closeArtifact}
                      />
                    ) : null}
                    </Suspense>
                    </StudioErrorBoundary>
                  </div>
                </div>
              }
              ratio={splitRatio}
              onChangeRatio={setSplitRatio}
              rightFullscreen={studioFullscreen}
            />
          ) : (
            homePane
          )}
        </div>
      </div>
      </div>

      <AutonomyApprovalModal onVisibilityChange={setApprovalOpen} />

      {paletteOpen && (
        <Suspense fallback={null}>
          <CommandPalette
            open={paletteOpen}
            onClose={() => setPaletteOpen(false)}
            onSelectConversation={handleSelectConversationFromPalette}
          />
        </Suspense>
      )}
      {onboardingOpen && (
        <Suspense fallback={null}>
          <OnboardingModal
            open={onboardingOpen}
            onClose={() => setOnboardingOpen(false)}
            isFirstRun={providers.length === 0}
          />
        </Suspense>
      )}
      {settingsOpen && (
        <Suspense fallback={null}>
          <ProviderSettingsModal
            open={settingsOpen}
            onClose={() => setSettingsOpen(false)}
            onAddProvider={openOnboarding}
          />
        </Suspense>
      )}
    </div>
  );
}
