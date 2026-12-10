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
import { getDeploymentProfile } from "./lib/harnessIpc";
import type { DeploymentProfile, DeploymentProfileView } from "./lib/harnessTypes";
import { useKotobaStore } from "./lib/store";
import { onLocalAiStatus } from "./lib/ipc";
import { hasOpenDialog, isTopDialog } from "./lib/useDialogFocus";
import { ThemeRuntime } from "./theme/ThemeRuntime";
import { Titlebar } from "./app/Titlebar";
import { Sidebar, type SidebarSection } from "./app/Sidebar";
import { HomeView } from "./app/HomeView";
import { SplitPane } from "./app/SplitPane";
import { StudioTabRail, type StudioTabId } from "./app/StudioTabRail";
import type { ArtifactKind } from "./lib/types";
const loadRightPaneSwitcher = () =>
  import("./app/RightPaneSwitcher").then((m) => ({ default: m.RightPaneSwitcher }));
const RightPaneSwitcher = lazy(loadRightPaneSwitcher);
const MemoHomeView = React.memo(HomeView);
const MemoSidebar = React.memo(Sidebar);
const MemoTitlebar = React.memo(Titlebar);
// Shell modals are code-split and mounted only while open, so their chunks
// (and everything they pull in) stay out of the cold-start graph.
import { CommandPalette } from "./app/CommandPalette";
const OnboardingModal = lazy(() =>
  import("./features/onboarding/OnboardingModal").then((m) => ({ default: m.OnboardingModal })),
);
const WorkHarnessDrawer = lazy(() =>
  import("./features/harness/WorkHarnessDrawer").then((m) => ({ default: m.WorkHarnessDrawer })),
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
// they warm shortly after first paint so first studio click feels instant.
const loadDocsStudio = () =>
  import("./features/studios/docs/DocsStudio").then((m) => ({ default: m.DocsStudio }));
const DocsStudio = lazy(loadDocsStudio);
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
const loadBrowserPane = () =>
  import("./features/browser-pane/BrowserPane").then((m) => ({ default: m.BrowserPane }));
const BrowserPane = lazy(loadBrowserPane);
const loadPdfStudio = () => import("./features/studios/pdf/PdfStudio");
const PdfStudio = lazy(() =>
  import("./features/studios/pdf/PdfStudio").then((m) => ({ default: m.PdfStudio })),
);

type HarnessTab = "inspector" | "stepper" | "diff" | "claims";

/** Which surface owns the right pane. Precedence: artifact > pdf > browser. */
type RightPaneKind = "artifact" | "pdf" | "browser" | null;

const DEPLOYMENT_PROFILES: readonly DeploymentProfile[] = [
  "standard",
  "enterprise",
  "healthcare_hipaa",
  "defense_airgap",
];

function normalizeDeploymentProfile(value: string): DeploymentProfile {
  return DEPLOYMENT_PROFILES.includes(value as DeploymentProfile)
    ? (value as DeploymentProfile)
    : "standard";
}

/**
 * QA can deep-link straight into a harness surface:
 * `?harness=1` (or `inspector`) and `?harness=stepper|diff|claims`.
 */
function readHarnessQuery(): { open: boolean; tab: HarnessTab } {
  if (typeof window === "undefined") return { open: false, tab: "inspector" };
  const value = new URLSearchParams(window.location.search).get("harness");
  if (value === null) return { open: false, tab: "inspector" };
  if (value === "1" || value === "true" || value === "inspector") {
    return { open: true, tab: "inspector" };
  }
  if (value === "stepper" || value === "diff" || value === "claims") {
    return { open: true, tab: value };
  }
  return { open: false, tab: "inspector" };
}

/** Sleek Kotoba mono loading fallback while a studio chunk resolves. */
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
  const openPdf = useKotobaStore((s) => s.openPdf);
  const pdfOpen = useKotobaStore((s) => s.pdfOpen);
  const sidebarOpen = useKotobaStore((s) => s.sidebarOpen);
  const setSplitRatio = useKotobaStore((s) => s.setSplitRatio);
  const openArtifactById = useKotobaStore((s) => s.openArtifact);
  const openBrowserPane = useKotobaStore((s) => s.openBrowserPane);
  const createNewArtifact = useKotobaStore((s) => s.createNewArtifact);
  const closeArtifact = useKotobaStore((s) => s.closeArtifact);
  const closeBrowserPane = useKotobaStore((s) => s.closeBrowserPane);
  const closePdfPane = useKotobaStore((s) => s.closePdfPane);
  const openPdfFile = useKotobaStore((s) => s.openPdfFile);
  const sendMessage = useKotobaStore((s) => s.sendMessage);
  const newConversation = useKotobaStore((s) => s.newConversation);
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const setActiveConversation = useKotobaStore((s) => s.setActiveConversation);
  const toggleSidebar = useKotobaStore((s) => s.toggleSidebar);
  const setSidebarOpen = useKotobaStore((s) => s.setSidebarOpen);
  const loadBootstrap = useKotobaStore((s) => s.loadBootstrap);
  const updateInfo = useKotobaStore((s) => s.updateInfo);
  const updateDismissed = useKotobaStore((s) => s.updateDismissed);
  const checkingUpdate = useKotobaStore((s) => s.checkingUpdate);
  const installingUpdate = useKotobaStore((s) => s.installingUpdate);
  const updateStatus = useKotobaStore((s) => s.updateStatus);
  const checkForUpdates = useKotobaStore((s) => s.checkForUpdates);
  const installAvailableUpdate = useKotobaStore((s) => s.installAvailableUpdate);
  const dismissUpdate = useKotobaStore((s) => s.dismissUpdate);
  const installOutcome = updateInfo?.last_install?.outcome;
  const updateNeedsRestart = installOutcome === "reboot_required";
  const showInstallResult = Boolean(installOutcome && installOutcome !== "succeeded");

  const [activeSection, setActiveSection] = useState<SidebarSection>("home");
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [approvalOpen, setApprovalOpen] = useState(false);
  const [studioFullscreen, setStudioFullscreen] = useState(false);
  const [focusMode, setFocusMode] = useState(false);
  const [harnessQuery] = useState(readHarnessQuery);
  const [harnessOpen, setHarnessOpen] = useState(harnessQuery.open);
  const [harnessTab] = useState<HarnessTab>(harnessQuery.tab);
  const [deploymentProfile, setDeploymentProfile] = useState<DeploymentProfile>("standard");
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
  const openHarness = useCallback(() => {
    captureShellInvoker();
    setHarnessOpen(true);
  }, [captureShellInvoker]);
  const closeHarness = useCallback(() => setHarnessOpen(false), []);
  const handleProfileChange = useCallback((profile: DeploymentProfile) => {
    setDeploymentProfile(profile);
  }, []);
  const toggleFocusMode = useCallback(() => setFocusMode((active) => !active), []);
  // The harness drawer counts here too: `openHarness` captures the shell
  // invoker, so closing it must trigger the same focus restore (and clear
  // the ref) instead of leaking a stale invoker into the next dialog.
  const anyModalOpen = paletteOpen || onboardingOpen || settingsOpen || harnessOpen;
  const workspaceObscured = anyModalOpen || approvalOpen || harnessOpen;

  const openArtifact = openArtifactId
    ? artifacts.find((a) => a.id === openArtifactId) ?? null
    : null;

  // One right-pane precedence for the whole shell (App / Titlebar /
  // RightPaneSwitcher): artifact > PDF > browser. The store opens at most
  // one surface at a time, but every consumer must agree on which one wins
  // if they ever overlap, otherwise the pane and its toggle disagree.
  const activeRightPane: RightPaneKind = openArtifact
    ? "artifact"
    : pdfOpen
      ? "pdf"
      : browserOpen
        ? "browser"
        : null;
  const hasRightPane = activeRightPane !== null;

  const handleNewChat = useCallback(() => {
    setActiveSection("home");
    setActiveConversation(null);
    closeArtifact();
    closeBrowserPane();
    closePdfPane();
  }, [setActiveConversation, closeArtifact, closeBrowserPane, closePdfPane]);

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
    if (!openArtifact && !pdfOpen) setStudioFullscreen(false);
  }, [openArtifact, pdfOpen]);


  useEffect(() => {
    void loadBootstrap();
  }, [loadBootstrap]);

  useEffect(() => {
    let disposed = false;
    let unsubscribe: (() => void) | undefined;
    void onLocalAiStatus((status) => {
      if (disposed || !status.installed || !status.provider_id || status.downloading || status.starting) return;
      void useKotobaStore.getState().syncProviderModels(status.provider_id).catch(() => undefined);
    }).then((off) => {
      if (disposed) off();
      else unsubscribe = off;
    }).catch(() => undefined);
    return () => {
      disposed = true;
      unsubscribe?.();
    };
  }, []);

  // The titlebar pill reflects the live harness profile. Browser/Vite QA
  // uses the in-memory harness fallback; backend errors keep Standard.
  useEffect(() => {
    let cancelled = false;
    void getDeploymentProfile()
      .then((view: DeploymentProfileView) => {
        if (!cancelled) setDeploymentProfile(normalizeDeploymentProfile(view.profile));
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  // The stable update check runs at startup without blocking boot.
  // Settings shows the result when opened.
  useEffect(() => {
    void checkForUpdates();
  }, [checkForUpdates]);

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

  // Warm the highest-frequency first-click chunks shortly after first paint
  // (120ms) so cold launch stays lean while Settings, Docs, Browser, and
  // Workspace views open instantaneously on first click.
  useEffect(() => {
    let cancelled = false;
    const handle = window.setTimeout(() => {
      if (cancelled) return;
      void loadProviderSettingsModal().catch(() => {});
      void loadWorkspaceViews().catch(() => {});
      void loadRightPaneSwitcher().catch(() => {});
      void loadBrowserPane().catch(() => {});
      void loadDocsStudio().catch(() => {});
      void loadPdfStudio().catch(() => {});
    }, 120);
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

  const activeStudioKind: StudioTabId | "whiteboard" = openArtifact
    ? (openArtifact.kind as StudioTabId | "whiteboard")
    : activeRightPane === "browser"
      ? "browser"
      : "chat";

  const handleSelectStudioChat = useCallback(() => {
    setActiveSection("home");
    closeArtifact();
    closeBrowserPane();
    closePdfPane();
  }, [closeArtifact, closeBrowserPane, closePdfPane]);

  const handleSelectStudioKind = useCallback(
    async (kind: ArtifactKind) => {
      const state = useKotobaStore.getState();
      // Studio tabs are per chat: an artifact is only ever reused when it
      // belongs to the conversation that is open right now. On Home (no
      // conversation) every tab creates a fresh, unscoped artifact instead of
      // hijacking another chat's document.
      const conversationId = state.activeConversationId;
      const existing = conversationId
        ? state.artifacts.find(
            (a) => a.kind === kind && a.conversation_id === conversationId,
          )
        : undefined;
      if (existing) {
        openArtifactById(existing.id);
        return;
      }
      const titles: Record<ArtifactKind, string> = {
        doc: "Untitled Document",
        slides: "Untitled Deck",
        sheet: "Untitled Sheet",
        design: "Untitled Design",
        whiteboard: "Untitled Board",
      };
      try {
        const created = await createNewArtifact({
          kind,
          title: titles[kind],
          conversation_id: conversationId ?? undefined,
        });
        openArtifactById(created.id);
      } catch {
        // Offline/mock mode: ignore gracefully
      }
    },
    [createNewArtifact, openArtifactById],
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.repeat) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        if (
          (hasOpenDialog() && !isTopDialog("command-palette")) ||
          (anyModalOpen && !paletteOpen) ||
          harnessOpen
        ) {
          return;
        }
        e.preventDefault();
        if (paletteOpen) setPaletteOpen(false);
        else openPalette();
        return;
      }
      // Command-palette-style shortcut: Work Harness stays reachable even
      // when the consumer profile pill is intentionally hidden.
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "h") {
        if (harnessOpen || (hasOpenDialog() && !isTopDialog("command-palette"))) return;
        e.preventDefault();
        setPaletteOpen(false);
        openHarness();
        return;
      }
      if (anyModalOpen || harnessOpen || hasOpenDialog()) return;
      const editable = isEditableTarget(e.target);
      // Ctrl/Cmd+N only outside text fields: in an editor it is the browser
      // "new window" gesture and must not discard the user's place.
      if (!editable && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        handleNewChat();
      }
      // Ctrl+B / Ctrl+. toggle chrome — leave text-editing surfaces alone
      // (Ctrl+B there is conventionally bold, not a rail toggle).
      if (editable) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggleSidebar();
      }
      if ((e.ctrlKey || e.metaKey) && (e.key === "." || e.code === "Period")) {
        e.preventDefault();
        toggleFocusMode();
      }
      if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
        if (e.key === "1") { e.preventDefault(); handleSelectStudioChat(); }
        else if (e.key === "2") { e.preventDefault(); void handleSelectStudioKind("doc"); }
        else if (e.key === "3") { e.preventDefault(); void handleSelectStudioKind("slides"); }
        else if (e.key === "4") { e.preventDefault(); void handleSelectStudioKind("sheet"); }
        else if (e.key === "5") { e.preventDefault(); void handleSelectStudioKind("design"); }
        else if (e.key === "6") { e.preventDefault(); openBrowserPane(); }
        else if (e.key === "7") { e.preventDefault(); void handleSelectStudioKind("whiteboard"); }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleNewChat, toggleSidebar, toggleFocusMode, anyModalOpen, harnessOpen, paletteOpen, openPalette, openHarness, openBrowserPane, handleSelectStudioChat, handleSelectStudioKind]);

  // "Ask about this PDF" from the PDF Studio companion. If Home has no
  // active conversation yet (fresh launch, onboarding finished, PDF opened
  // before any chat), create one first — otherwise the prompt would vanish
  // with no thread to read the answer in.
  const handleAskAboutPdf = useCallback(
    async (prompt: string) => {
      const excerpt = openPdf?.textPreview
        ? `\n\n--- PDF text (excerpt from ${openPdf.name}) ---\n${openPdf.textPreview.slice(0, 12000)}`
        : "";
      let conversationId = activeConversationId;
      if (!conversationId) {
        try {
          const created = await newConversation({
            title: openPdf?.name ?? "PDF summary",
          });
          conversationId = created.id;
        } catch {
          // No conversation available (backend offline): nothing to send to.
          return;
        }
      }
      try {
        await sendMessage(conversationId, `${prompt}${excerpt}`);
      } catch {
        // Streaming error state is already surfaced in the store.
      }
    },
    [activeConversationId, newConversation, openPdf, sendMessage],
  );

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
      deploymentProfile={deploymentProfile}
    />
  );

  return (
    <div
      className="kt-binder-shell flex h-full w-full flex-col overflow-hidden"
      data-testid="kotoba-shell"
      data-studio={activeStudioKind}
      style={{ background: "var(--bg)", color: "var(--ink)" }}
    >
      <ThemeRuntime />
      <div
        className="flex min-h-0 min-w-0 flex-1 flex-col min-[900px]:flex-row overflow-hidden"
        inert={anyModalOpen || harnessOpen || approvalOpen}
      >
      <div className="flex min-h-0 min-w-0 flex-1 flex-row overflow-hidden">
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
          deploymentProfile={deploymentProfile}
          onOpenHarness={openHarness}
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
                    <StudioErrorBoundary resetKey={`${activeRightPane ?? "none"}:${openArtifact?.id ?? ""}`}>
                    <Suspense fallback={<StudioLoadingFallback />}>
                    {openArtifact?.kind === "slides" ? (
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
                    ) : activeRightPane === "pdf" ? (
                      <PdfStudio
                        doc={openPdf}
                        onOpenFile={() => void openPdfFile()}
                        onAskAboutPdf={handleAskAboutPdf}
                        onClose={closePdfPane}
                      />
                    ) : activeRightPane === "browser" ? (
                      <BrowserPane
                        fullscreen={studioFullscreen}
                        onToggleFullscreen={() => setStudioFullscreen((f) => !f)}
                        onClose={closeBrowserPane}
                        obscuredByModal={workspaceObscured}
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
      {!studioFullscreen && !focusMode && (
        <StudioTabRail
          activeStudio={activeStudioKind}
          onSelectChat={handleSelectStudioChat}
          onSelectArtifactKind={(kind) => void handleSelectStudioKind(kind)}
          onSelectBrowser={() => openBrowserPane()}
        />
      )}
      </div>

      {/* Sleek non-intrusive update pill (stable builds, silent when current) */}
      {updateInfo && (updateInfo.update_available || showInstallResult) && !updateDismissed && !settingsOpen && (
        <div
          data-testid="update-banner"
          role="status"
          className="fixed right-[16px] bottom-[16px] z-[70] flex max-w-[360px] items-center gap-[10px] rounded-[10px] px-[12px] py-[10px]"
          style={{
            backgroundColor: "var(--surface-solid)",
            border: "1px solid var(--border-strong)",
            boxShadow: "var(--shadow-floating)",
          }}
        >
          <span
            className="h-[6px] w-[6px] shrink-0 rounded-full"
            style={{ backgroundColor: "var(--presence-mint)" }}
            aria-hidden="true"
          />
          <div className="min-w-0 flex-1">
            <div
              className="truncate text-[12.5px] leading-[17px] font-semibold"
              style={{ color: "var(--ink)" }}
            >
              {showInstallResult
                ? (updateNeedsRestart ? "Restart required" : "Kotoba update interrupted")
                : `Kotoba v${updateInfo.latest_version.replace(/^v/, "")} is ready`}
            </div>
            <div
              className="text-[11.5px] leading-[16px]"
              style={{ color: "var(--muted)" }}
            >
              {updateStatus ?? "Update without losing work"}
            </div>
          </div>
          {updateInfo.update_available && !updateNeedsRestart && <button
            type="button"
            data-testid="update-banner-install-btn"
            disabled={checkingUpdate || installingUpdate}
            onClick={() => void installAvailableUpdate()}
            className="kt-btn-primary flex h-[28px] shrink-0 items-center px-[10px] text-[12px] leading-[16px] font-semibold disabled:opacity-60"
          >
            {installingUpdate ? "Updating…" : "Update"}
          </button>}
          <button
            type="button"
            data-testid="update-banner-dismiss-btn"
            onClick={dismissUpdate}
            aria-label="Dismiss update notice"
            className="kt-btn-icon flex h-[24px] w-[24px] shrink-0 items-center justify-center text-[13px] leading-[16px]"
          >
            ×
          </button>
        </div>
      )}

      <AutonomyApprovalModal onVisibilityChange={setApprovalOpen} />

      {harnessOpen && (
        <Suspense fallback={null}>
          <WorkHarnessDrawer
            open={harnessOpen}
            onClose={closeHarness}
            initialTab={harnessTab}
            onProfileChange={handleProfileChange}
          />
        </Suspense>
      )}

      {paletteOpen && (
        <Suspense fallback={null}>
          <CommandPalette
            open={paletteOpen}
            onClose={() => setPaletteOpen(false)}
            onSelectConversation={handleSelectConversationFromPalette}
            deploymentProfile={deploymentProfile}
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
            open
            onClose={() => setSettingsOpen(false)}
            onAddProvider={openOnboarding}
          />
        </Suspense>
      )}
    </div>
  );
}
