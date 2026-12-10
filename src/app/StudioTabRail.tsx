import React from "react";
import type { ArtifactKind } from "../lib/types";

export type StudioTabId = "chat" | "doc" | "slides" | "sheet" | "design" | "browser";
export type StudioTabKey = StudioTabId | "whiteboard";

interface StudioTabSpec {
  id: StudioTabKey;
  label: string;
  shortcut: string;
}

/**
 * Tab order follows the shortcut order so the stepped rail reads top-to-bottom
 * exactly like Alt+1..Alt+7. All color comes from `src/index.css` via
 * `.kt-fore-edge-tab[data-tab=...]` — never inline hex, so light and dark mode
 * each get their own accessible palette (including the deep enamel dark tabs).
 */
const STUDIO_TABS: readonly StudioTabSpec[] = [
  { id: "chat", label: "Chat", shortcut: "Alt+1" },
  { id: "doc", label: "Docs", shortcut: "Alt+2" },
  { id: "slides", label: "Slides", shortcut: "Alt+3" },
  { id: "sheet", label: "Sheets", shortcut: "Alt+4" },
  { id: "design", label: "Design", shortcut: "Alt+5" },
  { id: "browser", label: "Browser", shortcut: "Alt+6" },
  { id: "whiteboard", label: "Board", shortcut: "Alt+7" },
];

interface StudioTabRailProps {
  activeStudio: StudioTabKey;
  onSelectChat: () => void;
  onSelectArtifactKind: (kind: ArtifactKind) => void;
  onSelectBrowser: () => void;
}

/**
 * Stepped fore-edge colored studio tab rail — the signature Acetate Tab Binder
 * interaction on desktop viewports (>= 900px).
 */
export const StudioTabRail: React.FC<StudioTabRailProps> = ({
  activeStudio,
  onSelectChat,
  onSelectArtifactKind,
  onSelectBrowser,
}) => {
  return (
    <nav
      aria-label="Studio tabs"
      data-testid="studio-tab-rail"
      className="kt-fore-edge-rail"
    >
      {STUDIO_TABS.map((tab) => {
        const isActive = activeStudio === tab.id;
        return (
          <button
            key={tab.id}
            type="button"
            data-testid={`studio-tab-${tab.id}`}
            data-tab={tab.id}
            data-active={isActive ? "true" : "false"}
            aria-current={isActive ? "page" : undefined}
            title={`${tab.label} Studio (${tab.shortcut})`}
            onClick={() => {
              if (tab.id === "chat") onSelectChat();
              else if (tab.id === "browser") onSelectBrowser();
              else onSelectArtifactKind(tab.id);
            }}
            className="kt-fore-edge-tab"
          >
            {tab.label}
          </button>
        );
      })}
    </nav>
  );
};
