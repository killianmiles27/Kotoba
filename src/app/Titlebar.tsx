import React, { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { PanelLeft, PanelRight, Settings2, Shield, SquarePen } from "lucide-react";
import type { DeploymentProfile } from "../lib/harnessTypes";
import { useKotobaStore } from "../lib/store";

function isTauri(): boolean {
  return (
    typeof window !== "undefined" &&
    (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ !== undefined
  );
}

import type { SidebarSection } from "./Sidebar";

interface TitlebarProps {
  onNewChat: () => void;
  activeSection?: SidebarSection;
  studioFullscreen?: boolean;
  focusMode?: boolean;
  onToggleFocusMode?: () => void;
  deploymentProfile?: DeploymentProfile;
  onOpenHarness?: () => void;
}

const DEPLOYMENT_PROFILE_LABELS: Record<DeploymentProfile, string> = {
  standard: "Standard",
  enterprise: "Enterprise",
  healthcare_hipaa: "HIPAA",
  defense_airgap: "Air-Gap",
};

/**
 * 38px flat transparent top drag strip on the desk canvas.
 * Left shows collapse/new controls (when rail is hidden) or live mission path.
 * Right holds workspace pane toggle + flush Windows 11 caption buttons.
 */
export const Titlebar: React.FC<TitlebarProps> = ({
  onNewChat,
  activeSection = "home",
  studioFullscreen = false,
  focusMode = false,
  onToggleFocusMode,
  deploymentProfile = "standard",
  onOpenHarness,
}) => {
  // Granular selectors: no streaming / agent-activity subscription here, so
  // chat deltas never re-render the titlebar.
  const sidebarOpen = useKotobaStore((s) => s.sidebarOpen);
  const conversations = useKotobaStore((s) => s.conversations);
  const projects = useKotobaStore((s) => s.projects);
  const artifacts = useKotobaStore((s) => s.artifacts);
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const openArtifactId = useKotobaStore((s) => s.openArtifactId);
  const browserOpen = useKotobaStore((s) => s.browserOpen);
  const pdfOpen = useKotobaStore((s) => s.pdfOpen);
  const lastRightPane = useKotobaStore((s) => s.lastRightPane);
  const toggleSidebar = useKotobaStore((s) => s.toggleSidebar);
  const closeArtifact = useKotobaStore((s) => s.closeArtifact);
  const closeBrowserPane = useKotobaStore((s) => s.closeBrowserPane);
  const closePdfPane = useKotobaStore((s) => s.closePdfPane);
  const reopenRightPane = useKotobaStore((s) => s.reopenRightPane);

  // Same right-pane precedence as App / RightPaneSwitcher:
  // artifact > PDF > browser. A stale openArtifactId (artifact deleted) does
  // not count, exactly as in the pane renderer.
  const openArtifact = openArtifactId
    ? artifacts.find((a) => a.id === openArtifactId) ?? null
    : null;
  const activeRightPane = openArtifact
    ? "artifact"
    : pdfOpen
      ? "pdf"
      : browserOpen
        ? "browser"
        : null;
  const hasRightPane = activeRightPane !== null;
  const convHasArtifacts = Boolean(
    activeConversationId &&
      artifacts.some((a) => a.conversation_id === activeConversationId),
  );
  // lastRightPane is a memory of the last pane, not a pane of its own: only a
  // remembered artifact that belongs to the ACTIVE conversation may enable the
  // toggle. A stale pane from another chat (or a browser tab with no owner)
  // must not promise a pane this conversation cannot reopen.
  const lastRightPaneArtifact =
    lastRightPane?.type === "artifact"
      ? artifacts.find((a) => a.id === lastRightPane.id) ?? null
      : null;
  const lastRightPaneInActiveConv = Boolean(
    lastRightPaneArtifact &&
      activeConversationId &&
      lastRightPaneArtifact.conversation_id === activeConversationId,
  );
  const canToggleRightPane = Boolean(
    hasRightPane || convHasArtifacts || lastRightPaneInActiveConv,
  );

  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauri()) return;
    const win = getCurrentWindow();
    let unlisten: (() => void) | undefined;
    // The listen IPC is async: an unmount before it resolves used to leave the
    // window listener registered forever (unlisten was still undefined at
    // cleanup time). The disposed flag makes the late resolution self-cancel.
    let disposed = false;

    const syncMaximized = () => {
      if (disposed) return;
      void win
        .isMaximized()
        .then((val) => {
          if (!disposed) setMaximized(val);
        })
        .catch(() => undefined);
    };

    syncMaximized();
    void win
      .onResized(() => {
        syncMaximized();
      })
      .then((fn) => {
        if (disposed) {
          // Already unmounted: unsubscribe now, or the listener leaks.
          fn();
          return;
        }
        unlisten = fn;
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, []);

  const activeConversation =
    conversations.find((c) => c.id === activeConversationId) ?? null;
  const activeProject = activeConversation?.project_id
    ? projects.find((p) => p.id === activeConversation.project_id) ?? null
    : null;

  const handleMinimize = async () => {
    if (!isTauri()) return;
    await getCurrentWindow().minimize().catch(() => undefined);
  };

  const handleToggleMaximize = async () => {
    if (!isTauri()) return;
    const win = getCurrentWindow();
    await win.toggleMaximize().catch(() => undefined);
    const next = await win.isMaximized().catch(() => !maximized);
    setMaximized(next);
  };

  const handleClose = async () => {
    if (!isTauri()) return;
    await getCurrentWindow().close().catch(() => undefined);
  };

  return (
    <header
      data-tauri-drag-region
      data-testid="kotoba-titlebar"
      className="relative z-30 flex h-[38px] shrink-0 items-center justify-between gap-2 pl-[16px] pr-0 select-none"
      style={{
        background: "transparent",
        // Wren: no permanent rule under the titlebar — a hairline only while
        // the split pane is open, so the two panes share one seam.
        borderBottom: hasRightPane ? "1px solid var(--border)" : "none",
      }}
    >
      <div className="flex min-w-0 flex-1 items-center gap-[8px]" data-tauri-drag-region>
        {!sidebarOpen && !studioFullscreen && !focusMode && (
          <div className="flex items-center gap-[4px]">
            <button
              type="button"
              onClick={toggleSidebar}
              aria-label="Expand sidebar"
              title="Expand sidebar"
              className="kt-btn-icon flex h-[30px] w-[30px] items-center justify-center"
            >
              <PanelLeft className="h-4 w-4" strokeWidth={1.75} />
            </button>
            <button
              type="button"
              onClick={onNewChat}
              aria-label="New session"
              title="New session (Ctrl+N)"
              className="kt-btn-icon flex h-[30px] w-[30px] items-center justify-center"
            >
              <SquarePen className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </div>
        )}

        {activeConversation && !studioFullscreen ? (
          <div className="flex min-w-0 items-center gap-[8px]" data-tauri-drag-region>
            <span
              className="font-editorial max-w-[340px] overflow-hidden text-ellipsis whitespace-nowrap text-[13px] leading-[18px] font-medium"
              style={{ color: "var(--ink)" }}
              title={activeConversation.title}
              data-tauri-drag-region
            >
              {activeConversation.title}
            </span>
            {activeProject && (
              <>
                <span
                  className="hidden h-[12px] w-px shrink-0 md:inline-block"
                  style={{ background: "var(--border-strong)" }}
                  aria-hidden="true"
                />
                <span
                  className="hidden max-w-[180px] overflow-hidden text-ellipsis whitespace-nowrap text-[12px] leading-[16px] font-medium md:inline-block"
                  style={{ color: "var(--muted)" }}
                  title={activeProject.name}
                  data-tauri-drag-region
                >
                  {activeProject.name}
                </span>
              </>
            )}
          </div>
        ) : !studioFullscreen ? (
          activeSection === "projects" || activeSection === "artifacts" ? (
            <span
              className="font-editorial text-[12.5px] leading-[18px] font-medium italic"
              style={{ color: "var(--ink-secondary)" }}
              data-tauri-drag-region
            >
              {activeSection === "projects" ? "Projects" : "Files"}
            </span>
          ) : null
        ) : null}

        {focusMode && (
          <button
            type="button"
            onClick={onToggleFocusMode}
            aria-pressed="true"
            aria-label="Exit Focus Mode"
            title="Exit Focus Mode (Ctrl+.)"
            data-testid="focus-mode-pill"
            className="kt-transition kt-press ml-[4px] flex h-[24px] shrink-0 items-center gap-[7px] rounded-full px-[10px] text-[10.5px] leading-[16px] font-medium tracking-[0.06em]"
            style={{
              color: "var(--ink-secondary)",
              border: "1px solid var(--border)",
              backgroundColor: "var(--accent-soft)",
            }}
          >
            <span
              className="inline-block h-[5px] w-[5px] rounded-full"
              style={{ backgroundColor: "var(--accent)" }}
              aria-hidden="true"
            />
            Focus · Ctrl+.
          </button>
        )}
      </div>

      {/* Right side: settings entry + deployment profile + pane toggle + caption buttons */}
      <div className="flex h-full shrink-0 items-center">
        {onOpenHarness && deploymentProfile !== "standard" && (
          <div className="mr-[6px] flex items-center">
            <button
              type="button"
              onClick={onOpenHarness}
              aria-label="Open Work Harness settings"
              title="Work Harness settings (Ctrl+Shift+H)"
              data-testid="harness-settings-entry"
              data-tauri-drag-region="false"
              className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
            >
              <Settings2 className="h-[15px] w-[15px]" strokeWidth={1.75} aria-hidden="true" />
            </button>
          </div>
        )}

        {onOpenHarness && deploymentProfile !== "standard" && (
          <div className="mr-[6px] flex items-center">
            <button
              type="button"
              onClick={onOpenHarness}
              aria-label={`Open Work Harness (${DEPLOYMENT_PROFILE_LABELS[deploymentProfile]}) deployment profile`}
              title={`Work Harness · ${DEPLOYMENT_PROFILE_LABELS[deploymentProfile]}`}
              data-testid="harness-profile-badge"
              data-tauri-drag-region="false"
              className="kt-transition kt-press flex h-[24px] max-w-[104px] shrink-0 items-center gap-[5px] rounded-full px-[8px] text-[10.5px] leading-[16px] font-medium tracking-[0.03em]"
              style={{
                color: "var(--ink)",
                backgroundColor: "var(--surface-2)",
                border: "1px solid var(--border)",
              }}
            >
              <Shield
                className="h-[12px] w-[12px] shrink-0"
                style={{ color: "var(--accent)" }}
                strokeWidth={1.75}
                aria-hidden="true"
              />
              <span className="truncate">
                {DEPLOYMENT_PROFILE_LABELS[deploymentProfile]}
              </span>
            </button>
          </div>
        )}

        {canToggleRightPane && !studioFullscreen && (
          <div className="mr-[6px] flex items-center">
            <button
              type="button"
              onClick={() => {
                if (hasRightPane) {
                  closeArtifact();
                  closePdfPane();
                  closeBrowserPane();
                } else {
                  reopenRightPane();
                }
              }}
              aria-label={hasRightPane ? "Hide workspace pane" : "Show workspace pane"}
              aria-pressed={hasRightPane}
              title={hasRightPane ? "Hide workspace pane" : "Reopen studio or browser pane"}
              data-testid="toggle-right-pane-btn"
              className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
            >
              <PanelRight className="h-4 w-4" strokeWidth={1.75} />
            </button>
          </div>
        )}

        <div className="flex h-full shrink-0 items-stretch">
          <button
            type="button"
            onClick={() => void handleMinimize()}
            aria-label="Minimize window"
            title="Minimize"
            className="kt-caption-btn"
          >
            <svg
              width="10"
              height="10"
              viewBox="0 0 10 10"
              fill="none"
              shapeRendering="crispEdges"
              aria-hidden="true"
            >
              <path d="M2 5h6" stroke="currentColor" strokeWidth="1" />
            </svg>
          </button>
          <button
            type="button"
            onClick={() => void handleToggleMaximize()}
            aria-label={maximized ? "Restore window" : "Maximize window"}
            title={maximized ? "Restore" : "Maximize"}
            className="kt-caption-btn"
          >
            {maximized ? (
              <svg
                width="10"
                height="10"
                viewBox="0 0 10 10"
                fill="none"
                shapeRendering="crispEdges"
                aria-hidden="true"
              >
                <rect x="1.5" y="3.5" width="5" height="5" stroke="currentColor" strokeWidth="1" />
                <path
                  d="M3.5 3.5V2.5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1h-1"
                  stroke="currentColor"
                  strokeWidth="1"
                />
              </svg>
            ) : (
              <svg
                width="10"
                height="10"
                viewBox="0 0 10 10"
                fill="none"
                shapeRendering="crispEdges"
                aria-hidden="true"
              >
                <rect x="1.5" y="1.5" width="7" height="7" stroke="currentColor" strokeWidth="1" />
              </svg>
            )}
          </button>
          <button
            type="button"
            onClick={() => void handleClose()}
            aria-label="Close window"
            title="Close"
            className="kt-caption-close"
          >
            <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
              <path d="M2 2l6 6M8 2l-6 6" stroke="currentColor" strokeWidth="1.1" strokeLinecap="round" />
            </svg>
          </button>
        </div>
      </div>
    </header>
  );
};
