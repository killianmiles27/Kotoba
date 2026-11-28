import React, { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { PanelLeft, PanelRight, SquarePen } from "lucide-react";
import { useKotobaStore } from "../lib/store";
import { resolveThemeManifest } from "../theme/themeEngine";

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
}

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
  const lastRightPane = useKotobaStore((s) => s.lastRightPane);
  const themeId = useKotobaStore((s) => s.theme);
  const customThemes = useKotobaStore((s) => s.customThemes);
  const activeTheme = resolveThemeManifest(themeId, customThemes);
  const toggleSidebar = useKotobaStore((s) => s.toggleSidebar);
  const closeArtifact = useKotobaStore((s) => s.closeArtifact);
  const closeBrowserPane = useKotobaStore((s) => s.closeBrowserPane);
  const reopenRightPane = useKotobaStore((s) => s.reopenRightPane);

  const hasRightPane = Boolean(openArtifactId || browserOpen);
  const convHasArtifacts = Boolean(
    activeConversationId &&
      artifacts.some((a) => a.conversation_id === activeConversationId),
  );
  const canToggleRightPane = Boolean(
    hasRightPane || lastRightPane || convHasArtifacts || artifacts.length > 0,
  );

  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauri()) return;
    const win = getCurrentWindow();
    let unlisten: (() => void) | undefined;

    const syncMaximized = () => {
      void win
        .isMaximized()
        .then((val) => setMaximized(val))
        .catch(() => undefined);
    };

    syncMaximized();
    void win
      .onResized(() => {
        syncMaximized();
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => undefined);

    return () => {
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
        borderBottom: "1px solid var(--border)",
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
              className="max-w-[340px] overflow-hidden text-ellipsis whitespace-nowrap text-[13px] leading-[18px] font-medium"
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
          activeTheme.id !== "apsis" ? (
            activeSection === "projects" || activeSection === "artifacts" ? (
              <span
                className="text-[12px] leading-[18px] font-medium"
                style={{ color: "var(--muted)" }}
                data-tauri-drag-region
              >
                {activeSection === "projects" ? "Projects" : "Artifacts"}
              </span>
            ) : null
          ) : (
            <span
              className="font-mono-code text-[11.5px] leading-[18px] font-medium"
              style={{ color: "var(--muted)" }}
              data-tauri-drag-region
            >
              {activeSection === "projects"
                ? `${(activeTheme.identity?.wordmark ?? "apsis").toLowerCase()} // projects`
                : activeSection === "artifacts"
                  ? `${(activeTheme.identity?.wordmark ?? "apsis").toLowerCase()} // artifacts`
                  : (activeTheme.identity?.deskLabel ?? "apsis // orbital desk")}
            </span>
          )
        ) : null}

        {focusMode && (
          <button
            type="button"
            onClick={onToggleFocusMode}
            aria-pressed="true"
            aria-label="Exit Focus Mode"
            title="Exit Focus Mode (Ctrl+.)"
            data-testid="focus-mode-pill"
            className="font-mono-code kt-transition ml-[4px] flex h-[24px] shrink-0 items-center gap-[7px] rounded-full px-[10px] text-[10.5px] leading-[16px] font-medium tracking-[0.06em]"
            style={{
              color: "var(--muted)",
              border: "1px solid var(--border)",
              backgroundColor: "rgba(100, 184, 255, 0.06)",
            }}
          >
            <span
              className="inline-block h-[5px] w-[5px] rounded-full"
              style={{ backgroundColor: "var(--presence-cyan)" }}
              aria-hidden="true"
            />
            Focus · Ctrl+.
          </button>
        )}
      </div>

      {/* Right side: Workspace pane toggle + flush Windows caption buttons */}
      <div className="flex shrink-0 items-center">
        {canToggleRightPane && !studioFullscreen && (
          <div className="mr-[6px] flex items-center">
            <button
              type="button"
              onClick={() => {
                if (hasRightPane) {
                  closeArtifact();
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
            className="kt-caption-btn flex items-center justify-center"
          >
            <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
              <path d="M1.5 5.5h8" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
            </svg>
          </button>
          <button
            type="button"
            onClick={() => void handleToggleMaximize()}
            aria-label={maximized ? "Restore window" : "Maximize window"}
            title={maximized ? "Restore" : "Maximize"}
            className="kt-caption-btn flex items-center justify-center"
          >
            {maximized ? (
              <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
                <rect x="1.75" y="3.25" width="6" height="6" rx="1" stroke="currentColor" strokeWidth="1.2" />
                <path d="M3.5 3.25V2.25A1 1 0 0 1 4.5 1.25h4.25a1 1 0 0 1 1 1V6.5a1 1 0 0 1-1 1h-1" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
              </svg>
            ) : (
              <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
                <rect x="1.75" y="1.75" width="7.5" height="7.5" rx="1.2" stroke="currentColor" strokeWidth="1.2" />
              </svg>
            )}
          </button>
          <button
            type="button"
            onClick={() => void handleClose()}
            aria-label="Close window"
            title="Close"
            className="kt-caption-close flex items-center justify-center"
          >
            <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
              <path d="M2 2l7 7M9 2l-7 7" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
            </svg>
          </button>
        </div>
      </div>
    </header>
  );
};
