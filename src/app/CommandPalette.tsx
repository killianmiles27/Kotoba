import React, { useState, useEffect, useMemo, useRef } from "react";
import {
  AlertTriangle,
  CornerDownLeft,
  FileText,
  FileType2,
  Globe,
  MessageSquare,
  Moon,
  Palette,
  PenTool,
  Presentation,
  Sun,
  Table2,
  TextSearch,
  X,
} from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { searchWorkspace } from "../lib/ipc";
import { useKotobaStore } from "../lib/store";
import type { SearchHit } from "../lib/types";
import type { DeploymentProfile } from "../lib/harnessTypes";
import { useDialogFocus } from "../lib/useDialogFocus";

type PaletteGroup = "Sessions" | "Files" | "Studios" | "Quick Actions";

interface PaletteItem {
  id: string;
  label: string;
  meta?: string;
  color: string;
  icon: React.ReactNode;
  /**
   * Perform the action. The runner — not the item — owns the close: a resolved
   * action closes the palette, a rejected one keeps it open with an inline
   * error, so a failed create/PDF open can never look like it worked.
   */
  run: () => void | Promise<void>;
}

interface PaletteSection {
  group: PaletteGroup;
  items: PaletteItem[];
}

interface StudioMeta {
  kindLabel: string;
  studioLabel: string;
  color: string;
  icon: React.ReactNode;
}

function studioMeta(kind: string): StudioMeta {
  switch (kind) {
    case "slides":
      return {
        kindLabel: "Slides",
        studioLabel: "Slides Studio",
        color: "var(--studio-slides)",
        icon: <Presentation className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
      };
    case "sheet":
      return {
        kindLabel: "Sheet",
        studioLabel: "Sheets Studio",
        color: "var(--studio-sheet)",
        icon: <Table2 className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
      };
    case "design":
      return {
        kindLabel: "Design",
        studioLabel: "Design Studio",
        color: "var(--studio-design)",
        icon: <Palette className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
      };
    case "whiteboard":
      return {
        kindLabel: "Whiteboard",
        studioLabel: "Whiteboard Studio",
        color: "var(--studio-whiteboard)",
        icon: <PenTool className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
      };
    default:
      return {
        kindLabel: "Doc",
        studioLabel: "Docs Studio",
        color: "var(--studio-doc)",
        icon: <FileText className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
      };
  }
}

const QUICK_STUDIOS = ["doc", "slides", "sheet", "design", "whiteboard"] as const;

function byRecency<T extends { updated_at: string }>(rows: T[]): T[] {
  return [...rows].sort((a, b) => b.updated_at.localeCompare(a.updated_at));
}

function firstMatches<T extends { title: string }>(rows: T[], query: string, limit: number) {
  if (!query) return rows.slice(0, limit);
  const matches: T[] = [];
  for (const row of rows) {
    if (!row.title.toLowerCase().includes(query)) continue;
    matches.push(row);
    if (matches.length === limit) break;
  }
  return matches;
}

interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  /** Shell owns section state: selecting a session goes Home + sets the active conversation. */
  onSelectConversation: (id: string) => void;
  /** Live deployment profile; the browser action is hidden when air-gapped. */
  deploymentProfile?: DeploymentProfile;
}

/**
 * Kotoba Command Palette (Ctrl+K): one binder index for jumping to sessions,
 * artifacts, studio workspaces, and shell actions. Full keyboard grammar
 * (↑ ↓ Home End ↵ Esc) with hairline grouped sections and tactile keycaps.
 */
const CommandPaletteInner: React.FC<CommandPaletteProps> = ({
  open,
  onClose,
  onSelectConversation,
  deploymentProfile,
}) => {
  const {
    conversations,
    artifacts,
    openArtifact,
    activeConversationId,
    colorMode,
    setColorMode,
    createNewArtifact,
    openBrowserPane,
    openPdfFile,
  } = useKotobaStore(
    useShallow((s) => ({
      conversations: s.conversations,
      artifacts: s.artifacts,
      openArtifact: s.openArtifact,
      activeConversationId: s.activeConversationId,
      colorMode: s.colorMode,
      setColorMode: s.setColorMode,
      createNewArtifact: s.createNewArtifact,
      openBrowserPane: s.openBrowserPane,
      openPdfFile: s.openPdfFile,
    })),
  );

  const [query, setQuery] = useState("");
  const [workspaceHits, setWorkspaceHits] = useState<{ query: string; hits: SearchHit[] }>();
  const [activeIndex, setActiveIndex] = useState(0);
  // Async quick-actions: stay open with a crisp inline error on failure, and
  // show a spinner on the row that is actually starting.
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const busyRef = useRef(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const itemRefs = useRef<Record<string, HTMLButtonElement | null>>({});

  // Topmost-only Escape + Tab trap + focus restore (shared dialog stack).
  // Must run before the input-focus effect below so the invoker is saved first.
  useDialogFocus("command-palette", panelRef, { open, onEscape: onClose });

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setActiveIndex(0);
    setActionError(null);
    setBusyId(null);
    busyRef.current = false;
    inputRef.current?.focus();
  }, [open]);

  /**
   * Single entry point for every row, keyboard or mouse. Re-entrancy is
   * guarded synchronously so Enter-mashing cannot start the same create twice;
   * rejection keeps the palette mounted and reports the real backend message.
   */
  const runItem = (item: PaletteItem) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusyId(item.id);
    setActionError(null);
    void (async () => {
      try {
        await item.run();
        busyRef.current = false;
        setBusyId(null);
        onClose();
      } catch (e) {
        busyRef.current = false;
        setBusyId(null);
        const detail = e instanceof Error ? e.message.trim() : String(e).trim();
        setActionError(
          `${item.label} could not start.${detail ? ` ${detail}` : " Please try again."}`,
        );
        inputRef.current?.focus();
      }
    })();
  };

  const trimmedQuery = query.trim();
  useEffect(() => {
    if (!open || trimmedQuery.length < 2) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void searchWorkspace(trimmedQuery).then(
        (hits) => { if (!cancelled) setWorkspaceHits({ query: trimmedQuery, hits }); },
        () => { if (!cancelled) setWorkspaceHits(undefined); },
      );
    }, 150);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, trimmedQuery]);

  const recentConversations = useMemo(() => byRecency(conversations), [conversations]);
  const recentArtifacts = useMemo(() => byRecency(artifacts), [artifacts]);
  const latestByKind = useMemo(() => {
    const latest = new Map<string, (typeof artifacts)[number]>();
    for (const artifact of recentArtifacts) {
      if (!latest.has(artifact.kind)) latest.set(artifact.kind, artifact);
    }
    return latest;
  }, [recentArtifacts]);
  const q = trimmedQuery.toLowerCase();
  const matches = (text: string) => q.length === 0 || text.toLowerCase().includes(q);

  // --- Build grouped, keyboard-navigable items -----------------------------
  const sessionItems: PaletteItem[] = [];
  const seenConversationIds = new Set<string>();

  if (q.length >= 2 && workspaceHits?.query === trimmedQuery) {
    workspaceHits.hits.slice(0, 4).forEach((hit) => {
      if (seenConversationIds.has(hit.conversation_id)) return;
      seenConversationIds.add(hit.conversation_id);
      sessionItems.push({
        id: `hit-${hit.message_id}`,
        label: hit.conversation_title,
        meta: hit.snippet,
        color: "var(--presence-cyan)",
        icon: <TextSearch className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
        run: () => onSelectConversation(hit.conversation_id),
      });
    });
  }

  firstMatches(recentConversations, q, q.length >= 2 ? 4 : 6)
    .forEach((c) => {
      if (seenConversationIds.has(c.id)) return;
      seenConversationIds.add(c.id);
      sessionItems.push({
        id: `session-${c.id}`,
        label: c.title,
        meta: c.id === activeConversationId ? "active now" : "session",
        color: c.id === activeConversationId ? "var(--presence-cyan)" : "var(--ink-secondary)",
        icon: <MessageSquare className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
        run: () => onSelectConversation(c.id),
      });
    });

  const artifactItems: PaletteItem[] = firstMatches(recentArtifacts, q, 5)
    .map((a) => {
      const studio = studioMeta(a.kind);
      return {
        id: `artifact-${a.id}`,
        label: a.title,
        meta: studio.kindLabel,
        color: studio.color,
        icon: studio.icon,
        run: () => openArtifact(a.id),
      };
    });

  const studioItems: PaletteItem[] = QUICK_STUDIOS.flatMap((kind) => {
    const studio = studioMeta(kind);
    const latest = latestByKind.get(kind);
    if (!latest) return [];
    if (!matches(studio.studioLabel) && !matches(latest.title)) return [];
    return [
      {
        id: `studio-${kind}`,
        label: studio.studioLabel,
        meta: latest.title,
        color: studio.color,
        icon: studio.icon,
        run: () => openArtifact(latest.id),
      },
    ];
  });

  const quickActions: PaletteItem[] = [
    ...QUICK_STUDIOS.map((kind) => {
      const studio = studioMeta(kind);
      return {
        id: `new-${kind}`,
        label: `New ${studio.kindLabel}`,
        meta: "Studio",
        color: studio.color,
        icon: studio.icon,
        // Store creates the row and opens the pane; the runner closes only
        // after that resolves. A failure keeps the palette open (audit P1-10).
        run: async () => {
          await createNewArtifact({
            conversation_id: activeConversationId,
            kind,
            title: `Untitled ${studio.kindLabel}`,
          });
        },
      };
    }),
    {
      id: "open-pdf",
      label: "Open PDF",
      meta: "PDF Studio",
      color: "var(--studio-doc)",
      icon: <FileType2 className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
      run: () => openPdfFile(),
    },
    {
      id: "open-browser",
      label: "Open Browser",
      meta: "Live pane",
      color: "var(--presence-mint)",
      icon: <Globe className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />,
      run: () => openBrowserPane(),
    },
    {
      id: "toggle-appearance",
      label: `Switch to ${colorMode === "dark" ? "Light" : "Dark"} mode`,
      meta: `Appearance · ${colorMode === "dark" ? "Dark" : "Light"}`,
      color: "var(--accent)",
      icon:
        colorMode === "dark" ? (
          <Sun className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
        ) : (
          <Moon className="h-[14px] w-[14px]" strokeWidth={1.75} aria-hidden="true" />
        ),
      run: () => setColorMode(colorMode === "dark" ? "light" : "dark"),
    },
  // Air-gapped deployments have no live browser: never offer the action.
  ].filter(
    (action) =>
      matches(action.label) &&
      !(deploymentProfile === "defense_airgap" && action.id === "open-browser"),
  );

  const sections: PaletteSection[] = [
    { group: "Sessions", items: sessionItems },
    { group: "Files", items: artifactItems },
    { group: "Studios", items: studioItems },
    { group: "Quick Actions", items: quickActions },
  ].filter((section) => section.items.length > 0) as PaletteSection[];

  const flat = sections.flatMap((section) => section.items);
  const safeIndex = flat.length > 0 ? Math.min(activeIndex, flat.length - 1) : -1;

  useEffect(() => {
    if (!open) return;
    const item = flat[safeIndex];
    if (!item) return;
    itemRefs.current[item.id]?.scrollIntoView({ block: "nearest" });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [safeIndex, query, open]);

  // Tab trap and Escape are handled by useDialogFocus (topmost only);
  // this handler only owns palette list navigation.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (flat.length === 0) return;
      setActiveIndex((i) => (Math.min(i, flat.length - 1) + 1) % flat.length);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (flat.length === 0) return;
      setActiveIndex((i) => (Math.min(i, flat.length - 1) - 1 + flat.length) % flat.length);
    } else if (e.key === "Home") {
      e.preventDefault();
      setActiveIndex(0);
    } else if (e.key === "End") {
      e.preventDefault();
      if (flat.length > 0) setActiveIndex(flat.length - 1);
    } else if (e.key === "Enter") {
      const item = flat[safeIndex];
      if (item) {
        e.preventDefault();
        runItem(item);
      }
    }
  };

  if (!open) return null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Command palette"
      data-testid="command-palette"
      className="fixed inset-0 z-[60] flex items-start justify-center px-[24px] pb-[24px] pt-[min(80px,12vh)]"
      style={{ backgroundColor: "var(--modal-scrim)", animation: "kt-palette-in 140ms ease-out" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      onKeyDown={onKeyDown}
    >
      <style>{`@keyframes kt-palette-in{from{opacity:0}to{opacity:1}}@keyframes kt-palette-panel-in{from{opacity:0;transform:translateY(-6px) scale(.98)}to{opacity:1;transform:none}}`}</style>
      <div
        ref={panelRef}
        className="relative z-[61] flex w-full max-w-[560px] flex-col overflow-hidden rounded-[var(--radius-modal)] border border-[var(--border-strong)] focus-within:border-[var(--accent)]"
        style={{
          backgroundColor: "var(--surface-solid)",
          boxShadow: "var(--shadow-floating)",
          fontSize: "13px",
          animation: "kt-palette-panel-in 160ms ease-out",
          transition: "border-color 120ms ease-out",
        }}
      >
              {/* Binder rim tick — shell accent, matches every other dialog */}
              <span
                aria-hidden="true"
                className="pointer-events-none absolute top-0 left-[16px] h-[2px] w-[26px]"
                style={{ backgroundColor: "var(--accent)" }}
              />

              {/* Prompt row */}
              <div
                className="flex h-[50px] shrink-0 items-center gap-[10px] px-[14px]"
                style={{ borderBottom: "1px solid var(--border)" }}
              >
                <span
                  aria-hidden="true"
                  className="font-mono-code shrink-0 select-none text-[15px] leading-none font-semibold"
                  style={{ color: "var(--accent)" }}
                >
                  &gt;
                </span>
                <input
                  ref={inputRef}
                  type="text"
                  value={query}
                  onChange={(e) => {
                    const next = e.target.value;
                    setQuery(next);
                    setActiveIndex(0);
                  }}
                  placeholder="Search sessions, artifacts, or run a command…"
                  aria-label="Search sessions, artifacts, and commands"
                  role="combobox"
                  aria-expanded="true"
                  aria-controls="kotoba-palette-list"
                  aria-autocomplete="list"
                  autoComplete="off"
                  spellCheck={false}
                  aria-activedescendant={
                    safeIndex >= 0 ? `kotoba-palette-item-${flat[safeIndex].id}` : undefined
                  }
                  data-testid="command-palette-input"
                  className="h-full min-w-0 flex-1 bg-transparent focus:outline-none"
                  style={{ color: "var(--ink)", fontSize: "14px", lineHeight: "20px" }}
                />
                {query.length > 0 && (
                  <button
                    type="button"
                    onClick={() => {
                      setQuery("");
                      setActiveIndex(0);
                      inputRef.current?.focus();
                    }}
                    aria-label="Clear search"
                    title="Clear"
                    className="kt-btn-icon flex h-[24px] w-[24px] shrink-0 items-center justify-center"
                  >
                    <X className="h-[13px] w-[13px]" strokeWidth={1.75} />
                  </button>
                )}
                <button
                  type="button"
                  onClick={onClose}
                  aria-label="Close command palette"
                  title="Close (Esc)"
                  className="kt-btn-secondary font-mono-code flex h-[22px] shrink-0 items-center rounded-[var(--radius-control)] px-[6px] text-[10px] leading-[14px] tracking-[0.08em]"
                  style={{
                    backgroundColor: "var(--surface-2)",
                    border: "1px solid var(--border)",
                    borderBottomWidth: 2,
                    color: "var(--ink-secondary)",
                  }}
                >
                  ESC
                </button>
              </div>

              {/* Grouped results */}
              <div
                id="kotoba-palette-list"
                role="listbox"
                tabIndex={-1}
                aria-label="Palette results"
                aria-busy={busyId !== null}
                className="min-h-0 overflow-y-auto px-[8px] py-[8px]"
                style={{ maxHeight: "min(360px, calc(100vh - 220px))" }}
              >
                {sections.length === 0 ? (
                  <div className="flex flex-col items-center gap-[8px] px-[12px] py-[28px] text-center">
                    <span
                      aria-hidden="true"
                      className="flex h-[30px] w-[30px] items-center justify-center rounded-full"
                      style={{
                        backgroundColor: "var(--surface-2)",
                        border: "1px solid var(--border)",
                        color: "var(--muted)",
                      }}
                    >
                      <TextSearch className="h-[14px] w-[14px]" strokeWidth={1.75} />
                    </span>
                    <span
                      className="font-mono-code text-[10.5px] leading-[15px] tracking-[0.14em] uppercase"
                      style={{ color: "var(--muted)" }}
                    >
                      {trimmedQuery ? "No matching results" : "Nothing here yet"}
                    </span>
                    <span className="max-w-[38ch] text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>
                      {trimmedQuery
                        ? `Nothing in this workspace matches “${trimmedQuery}”.`
                        : "Start a chat or create a Studio — everything you make lands in this index."}
                    </span>
                  </div>
                ) : (
                  sections.map((section) => (
                    <section key={section.group} aria-label={section.group} className="mb-[8px] last:mb-0">
                      <div className="mb-[4px] flex items-center gap-[8px] px-[8px]">
                        <span
                          className="font-mono-code shrink-0 text-[10px] leading-[16px] tracking-[0.16em] uppercase"
                          style={{ color: "var(--muted)" }}
                        >
                          {section.group}
                        </span>
                        <span
                          className="h-px flex-1"
                          style={{ backgroundColor: "var(--border)" }}
                          aria-hidden="true"
                        />
                        <span
                          className="font-mono-code tabular-nums shrink-0 text-[10px] leading-[16px]"
                          style={{ color: "var(--muted)" }}
                        >
                          {String(section.items.length).padStart(2, "0")}
                        </span>
                      </div>
                      {section.items.map((item) => {
                        const index = flat.findIndex((f) => f.id === item.id);
                        const active = index === safeIndex;
                        return (
                          <button
                            key={item.id}
                            ref={(el) => {
                              itemRefs.current[item.id] = el;
                            }}
                            id={`kotoba-palette-item-${item.id}`}
                            type="button"
                            role="option"
                            tabIndex={-1}
                            aria-selected={active}
                            aria-busy={busyId === item.id}
                            disabled={busyId !== null}
                            onMouseMove={() => setActiveIndex(index)}
                            onClick={() => runItem(item)}
                            className="relative flex h-[34px] w-full items-center gap-[9px] rounded-[var(--radius-control)] px-[8px] text-left disabled:cursor-progress"
                            style={{
                              backgroundColor: active ? "var(--surface-hover)" : "transparent",
                            }}
                          >
                            {active && (
                              <span
                                aria-hidden="true"
                                className="absolute top-[9px] bottom-[9px] left-0 w-[2px] rounded-[1px]"
                                style={{ backgroundColor: "var(--accent)" }}
                              />
                            )}
                            <span
                              className="flex h-[16px] w-[16px] shrink-0 items-center justify-center"
                              style={{ color: item.color }}
                              aria-hidden="true"
                            >
                              {item.icon}
                            </span>
                            <span
                              className="min-w-0 flex-1 truncate text-[13px] leading-[18px]"
                              style={{ color: active ? "var(--ink)" : "var(--ink-secondary)" }}
                            >
                              {item.label}
                            </span>
                            {item.meta && (
                              <span
                                className="font-mono-code min-w-0 max-w-[46%] shrink-0 truncate text-[10.5px] leading-[14px]"
                                style={{ color: active ? "var(--ink-secondary)" : "var(--muted)" }}
                              >
                                {item.meta}
                              </span>
                            )}
                            {busyId === item.id ? (
                              <span
                                aria-hidden="true"
                                className="h-[11px] w-[11px] shrink-0 animate-spin rounded-full"
                                style={{
                                  border: "1.5px solid var(--border-strong)",
                                  borderTopColor: "var(--accent)",
                                }}
                              />
                            ) : active ? (
                              <span
                                aria-hidden="true"
                                className="flex shrink-0 items-center gap-[3px]"
                                style={{ color: "var(--accent)" }}
                              >
                                <CornerDownLeft className="h-[10px] w-[10px]" strokeWidth={2} />
                              </span>
                            ) : null}
                          </button>
                        );
                      })}
                    </section>
                  ))
                )}
              </div>

              {/* Failed quick-action: keep the palette open, state the reason. */}
              {actionError && (
                <div
                  role="alert"
                  data-testid="command-palette-error"
                  className="flex items-start gap-[7px] px-[12px] py-[8px]"
                  style={{
                    backgroundColor: "var(--danger-bg)",
                    borderTop: "1px solid var(--border)",
                    color: "var(--danger)",
                  }}
                >
                  <AlertTriangle
                    className="mt-[1px] h-[13px] w-[13px] shrink-0"
                    strokeWidth={1.9}
                    aria-hidden="true"
                  />
                  <span className="min-w-0 flex-1 text-[11.5px] leading-[16px]">{actionError}</span>
                  <button
                    type="button"
                    onClick={() => setActionError(null)}
                    aria-label="Dismiss error"
                    title="Dismiss"
                    className="kt-btn-icon flex h-[18px] w-[18px] shrink-0 items-center justify-center"
                  >
                    <X className="h-[11px] w-[11px]" strokeWidth={2} />
                  </button>
                </div>
              )}

              {/* Keyboard grammar footer */}
              <div
                className="flex h-[30px] shrink-0 items-center justify-between gap-[10px] px-[12px]"
                style={{
                  borderTop: "1px solid var(--border)",
                  backgroundColor: "var(--bg-elevated)",
                }}
              >
                <div className="flex min-w-0 items-center gap-[10px]">
                  <PaletteHint keys="↑↓" label="navigate" />
                  <PaletteHint keys="↵" label="open" />
                  <PaletteHint keys="esc" label="close" />
                </div>
                <span
                  className="font-mono-code tabular-nums shrink-0 text-[10px] leading-[14px] tracking-[0.08em]"
                  style={{ color: "var(--muted)" }}
                >
                  {String(flat.length).padStart(2, "0")}{" "}
                  {flat.length === 1 ? "action" : "actions"}
                </span>
              </div>
      </div>
    </div>
  );
};

/**
 * Outer gate: returns null immediately when closed, so no store selectors,
 * item building, or DOM work runs while the palette is shut. (App also only
 * mounts this chunk while open.)
 */
export const CommandPalette: React.FC<CommandPaletteProps> = (props) => {
  if (!props.open) return null;
  return <CommandPaletteInner {...props} />;
};

const PaletteHint: React.FC<{ keys: string; label: string }> = ({ keys, label }) => (
  <span className="flex shrink-0 items-center gap-[5px]">
    <span
      className="font-mono-code rounded-[3px] px-[4px] py-[1px] text-[9.5px] leading-[13px]"
      style={{
        backgroundColor: "var(--surface-2)",
        border: "1px solid var(--border)",
        borderBottomWidth: 2,
        color: "var(--ink-secondary)",
      }}
    >
      {keys}
    </span>
    <span className="font-mono-code text-[9.5px] leading-[13px]" style={{ color: "var(--muted)" }}>
      {label}
    </span>
  </span>
);
