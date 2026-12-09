import React from "react";
import type { ArtifactKind } from "../lib/types";

export type StudioTabId = "chat" | "doc" | "slides" | "sheet" | "design" | "browser";

interface StudioTabSpec {
  id: StudioTabId;
  label: string;
  shortcut: string;
  bg: string;
  ink?: string;
}

const STUDIO_TABS: readonly StudioTabSpec[] = [
  { id: "chat", label: "Chat", shortcut: "Alt+1", bg: "#2456b8" },
  { id: "doc", label: "Docs", shortcut: "Alt+2", bg: "#0d9488" },
  { id: "slides", label: "Slides", shortcut: "Alt+3", bg: "#d99b06", ink: "#1a1404" },
  { id: "sheet", label: "Sheets", shortcut: "Alt+4", bg: "#16a34a" },
  { id: "design", label: "Design", shortcut: "Alt+5", bg: "#7c3aed" },
  { id: "browser", label: "Browser", shortcut: "Alt+6", bg: "#ea580c" },
];

interface StudioTabRailProps {
  activeStudio: StudioTabId | "whiteboard";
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
            data-active={isActive ? "true" : "false"}
            aria-current={isActive ? "page" : undefined}
            title={`${tab.label} Studio (${tab.shortcut})`}
            onClick={() => {
              if (tab.id === "chat") onSelectChat();
              else if (tab.id === "browser") onSelectBrowser();
              else onSelectArtifactKind(tab.id);
            }}
            className="kt-fore-edge-tab"
            style={{
              backgroundColor: tab.bg,
              color: tab.ink ?? "#ffffff",
            }}
          >
            {tab.label}
          </button>
        );
      })}
    </nav>
  );
};
