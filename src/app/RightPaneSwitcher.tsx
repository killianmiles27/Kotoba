import React from "react";
import {
  BookOpen,
  FileText,
  Presentation,
  Table2,
  Palette,
  PenTool,
  Globe,
} from "lucide-react";
import { useKotobaStore } from "../lib/store";

function studioIcon(kind: string): { icon: React.ReactNode; color: string } {
  switch (kind) {
    case "slides":
      return {
        icon: <Presentation className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} />,
        color: "var(--studio-slides)",
      };
    case "sheet":
      return {
        icon: <Table2 className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} />,
        color: "var(--studio-sheet)",
      };
    case "design":
      return {
        icon: <Palette className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} />,
        color: "var(--studio-design)",
      };
    case "whiteboard":
      return {
        icon: <PenTool className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} />,
        color: "var(--studio-whiteboard)",
      };
    default:
      return {
        icon: <FileText className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} />,
        color: "var(--studio-doc)",
      };
  }
}

interface SwitchTabProps {
  active: boolean;
  onClick: () => void;
  title: string;
  icon: React.ReactNode;
  iconColor: string;
  label: string;
  live?: boolean;
}

const SwitchTab: React.FC<SwitchTabProps> = ({
  active,
  onClick,
  title,
  icon,
  iconColor,
  label,
  live = false,
}) => (
  <button
    type="button"
    onClick={onClick}
    aria-current={active ? "page" : undefined}
    title={title}
    data-active={active ? "true" : undefined}
    className={`kt-transition kt-press group relative flex h-[28px] max-w-[180px] shrink-0 items-center gap-[6px] rounded-t-[var(--radius-control)] px-[8px] text-[12px] leading-[16px] font-medium ${
      active
        ? "text-[var(--ink)]"
        : "text-[var(--ink-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]"
    }`}
    style={
      active
        ? {
            backgroundColor: "var(--surface)",
            borderTop: "1px solid var(--border)",
            borderLeft: "1px solid var(--border)",
            borderRight: "1px solid var(--border)",
          }
        : undefined
    }
  >
    <span
      className="shrink-0 transition-transform duration-150 group-hover:scale-110"
      style={{ color: iconColor }}
      aria-hidden="true"
    >
      {icon}
    </span>
    {live && (
      <span
        className="h-[5px] w-[5px] shrink-0 animate-pulse rounded-full"
        style={{ backgroundColor: "var(--presence-mint)" }}
        aria-hidden="true"
      />
    )}
    <span className="min-w-0 flex-1 truncate">{label}</span>
    {active && (
      <span
        className="absolute inset-x-[6px] bottom-0 h-[2px] rounded-full"
        style={{ backgroundColor: iconColor }}
        aria-hidden="true"
      />
    )}
  </button>
);

/**
 * Compact 34px workspace switcher bar at the top of the right pane so users
 * can switch between the Live Browser and any Doc, Slides, Sheet, Design, or
 * Whiteboard created in the conversation with one click.
 */
export const RightPaneSwitcher: React.FC = () => {
  // Granular selectors: chat streaming deltas (streamingByConversation) and
  // unrelated slices never re-render this switcher. Only browserTabs.length
  // is read, so tab navigations that keep the count never re-render it.
  const artifacts = useKotobaStore((s) => s.artifacts);
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const openArtifactId = useKotobaStore((s) => s.openArtifactId);
  const browserOpen = useKotobaStore((s) => s.browserOpen);
  const browserTabsLength = useKotobaStore((s) => s.browserTabs.length);
  const openPdf = useKotobaStore((s) => s.openPdf);
  const pdfOpen = useKotobaStore((s) => s.pdfOpen);
  const openArtifact = useKotobaStore((s) => s.openArtifact);
  const openBrowserPane = useKotobaStore((s) => s.openBrowserPane);
  const openPdfFile = useKotobaStore((s) => s.openPdfFile);
  const openPdfPane = useKotobaStore((s) => s.openPdfPane);

  // Same right-pane precedence as App / Titlebar:
  // artifact > PDF > browser (a stale artifact id does not claim the pane).
  const openArtifactRow = openArtifactId
    ? artifacts.find((a) => a.id === openArtifactId) ?? null
    : null;
  const activeRightPane = openArtifactRow
    ? "artifact"
    : pdfOpen
      ? "pdf"
      : browserOpen
        ? "browser"
        : null;

  const convArtifacts = activeConversationId
    ? artifacts.filter((a) => a.conversation_id === activeConversationId)
    : openArtifactId
      ? artifacts.filter((a) => a.id === openArtifactId)
      : [];

  // Ensure the currently open artifact is always present even if from another conversation
  const listedArtifacts =
    openArtifactId && !convArtifacts.some((a) => a.id === openArtifactId)
      ? [
          ...artifacts.filter((a) => a.id === openArtifactId),
          ...convArtifacts,
        ]
      : convArtifacts;

  const showBrowserTab = browserOpen || browserTabsLength > 0;
  const showPdfTab = pdfOpen || openPdf !== null;
  const totalTabs = listedArtifacts.length + (showBrowserTab ? 1 : 0) + (showPdfTab ? 1 : 0);

  // Only render the switcher when there is more than 1 surface to switch between
  if (totalTabs <= 1) return null;

  return (
    <nav
        aria-label="Workspace artifact switcher"
        data-testid="right-pane-switcher"
        className="flex h-[34px] shrink-0 items-end gap-[2px] overflow-x-auto px-[8px]"
        style={{
          backgroundColor: "var(--bg-rail)",
          borderBottom: "1px solid var(--border)",
        }}
      >
        {showPdfTab && (
          <SwitchTab
            active={activeRightPane === "pdf"}
            onClick={() => {
              if (openPdf) openPdfPane();
              else void openPdfFile();
            }}
            title={openPdf ? `PDF: ${openPdf.name}` : "Open PDF"}
            icon={
              <BookOpen
                className="h-[13px] w-[13px] shrink-0"
                strokeWidth={1.75}
                aria-hidden="true"
              />
            }
            iconColor="var(--studio-doc)"
            label={openPdf ? openPdf.name : "PDF"}
          />
        )}

        {showBrowserTab && (
          <SwitchTab
            active={activeRightPane === "browser"}
            onClick={() => openBrowserPane()}
            title="Live browser"
            icon={
              <Globe
                className="h-[13px] w-[13px] shrink-0"
                strokeWidth={1.75}
                aria-hidden="true"
              />
            }
            iconColor="var(--studio-browser)"
            label="Browser"
            live={browserOpen}
          />
        )}

        {listedArtifacts.map((art) => {
          const active = activeRightPane === "artifact" && openArtifactId === art.id;
          const { icon, color } = studioIcon(art.kind);
          return (
            <SwitchTab
              key={art.id}
              active={active}
              onClick={() => openArtifact(art.id)}
              title={art.title}
              icon={icon}
              iconColor={color}
              label={art.title}
            />
          );
        })}
    </nav>
  );
};
