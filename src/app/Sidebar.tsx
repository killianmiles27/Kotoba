import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  SquarePen,
  Search,
  PanelLeft,
  Folder,
  Layers,
  Settings,
  Pin,
  Pencil,
  Trash2,
  Check,
  X,
} from "lucide-react";
import { useKotobaStore } from "../lib/store";
import type { Conversation, UpdateConversationPatch } from "../lib/types";
import { KotobaLogo } from "../theme/KotobaLogo";
import { useActiveTheme } from "../theme/useActiveTheme";
import { readComposerDraft } from "../lib/composerDraft";
import {
  buildContinueItems,
  getDefaultContinueStorage,
  readContinueResume,
  recordContinueResume,
  saveSearchJumpTarget,
  type SearchJumpTarget,
} from "../lib/continueResume";
import { jumpToSearchHit, LocalSearchPanel } from "../features/search/LocalSearchPanel";

export type SidebarSection = "home" | "projects" | "artifacts";

const QUICK_ACTION_BTN =
  "flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[5px]";

/** Wren section overline: sentence-case sans, never mono/uppercase. */
const SECTION_LABEL_CLASS =
  "shrink-0 text-[11px] leading-[16px] font-semibold tracking-[0.01em]";

/**
 * Coyote time for the inline delete confirm. If the pointer slips off the row
 * for less than this, the armed confirm survives (no silent disarm under the
 * user's hand); if it stays away longer, the row disarms instead of leaving a
 * primed red trash button waiting for the next hover.
 */
const DELETE_CONFIRM_COYOTE_MS = 250;

// --- Conversation-list windowing (large lists only) -----------------------
// Small lists render exactly as before (no spacer, no absolute rows).
// Above this threshold only a fixed-height window is mounted; rows are
// 31px with a 2px gap, section headers are 16px + 5px bottom margin.
const WINDOW_THRESHOLD = 60;
const ROW_HEIGHT = 31;
const ROW_GAP = 2;
const HEADER_HEIGHT = 21;
const SECTION_GAP = 18;
const WINDOW_OVERSCAN = 8;
const WINDOW_OVERSCAN_PX = WINDOW_OVERSCAN * (ROW_HEIGHT + ROW_GAP);

interface FlatItem {
  key: string;
  index: number;
  kind: "header" | "row";
  label: string;
  conversation: Conversation | null;
  showPinIndicator: boolean;
  offset: number;
  height: number;
  /** 1-based position within its own section list (rows only). */
  posInSet: number;
  /** Total rows in its own section list (rows only). */
  setSize: number;
}

/** Binary-search the [start, end) item window for a viewport. */
function rangeForViewport(
  items: FlatItem[],
  top: number,
  viewportHeight: number,
): { start: number; end: number } {
  const viewH = viewportHeight > 0 ? viewportHeight : 600;
  const low = top - WINDOW_OVERSCAN_PX;
  const high = top + viewH + WINDOW_OVERSCAN_PX;
  let lo = 0;
  let hi = items.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    const it = items[mid];
    if (it.offset + it.height <= low) lo = mid + 1;
    else hi = mid;
  }
  const start = lo;
  lo = start;
  hi = items.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (items[mid].offset < high) lo = mid + 1;
    else hi = mid;
  }
  return { start, end: lo };
}

/**
 * One Pinned/Recent row. Sleek at rest (title only); Pin/Unpin, Rename and
 * Delete quick actions fade in on hover / keyboard focus. Rename is inline
 * (Enter commits, Escape cancels); Delete is a two-step inline confirm.
 */
interface ConversationRowProps {
  conversation: Conversation;
  isSelected: boolean;
  showPinIndicator: boolean;
  /** Stable, id-based: parent passes one callback for every row. */
  onSelect: (id: string) => void;
  /** Stable store actions passed from the parent (single subscription
   *  there) so each row adds no per-row store subscription. */
  patchConversation: (id: string, patch: UpdateConversationPatch) => Promise<void>;
  removeConversation: (id: string) => Promise<void>;
  /** Large-list windowing only; undefined in small mode (DOM unchanged).
   *  When set, the li is absolutely positioned in its section list and
   * carries validated listitem position info. */
  flatIndex?: number;
  windowOffset?: number;
  ariaPosInSet?: number;
  ariaSetSize?: number;
}

const ConversationRow = React.memo(function ConversationRow({
  conversation: c,
  isSelected,
  showPinIndicator,
  onSelect,
  patchConversation,
  removeConversation,
  flatIndex,
  windowOffset,
  ariaPosInSet,
  ariaSetSize,
}: ConversationRowProps) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(c.title);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [hovered, setHovered] = useState(false);
  const cancelRenameRef = useRef(false);
  const renameSettledRef = useRef(false);
  const deleteGraceRef = useRef<number | null>(null);

  // Coyote-time for the two-step delete: leaving the row starts a short
  // grace timer instead of disarming instantly, and re-entering cancels it.
  const cancelDeleteGrace = useCallback(() => {
    if (deleteGraceRef.current !== null) {
      window.clearTimeout(deleteGraceRef.current);
      deleteGraceRef.current = null;
    }
  }, []);
  const startDeleteGrace = useCallback(() => {
    if (!confirmingDelete) return;
    cancelDeleteGrace();
    deleteGraceRef.current = window.setTimeout(() => {
      deleteGraceRef.current = null;
      setConfirmingDelete(false);
    }, DELETE_CONFIRM_COYOTE_MS);
  }, [confirmingDelete, cancelDeleteGrace]);
  useEffect(() => cancelDeleteGrace, [cancelDeleteGrace]);

  const commitRename = () => {
    // Enter + blur can both fire for one rename — settle exactly once.
    if (renameSettledRef.current) return;
    renameSettledRef.current = true;
    if (cancelRenameRef.current) {
      cancelRenameRef.current = false;
      setEditing(false);
      return;
    }
    const trimmed = draft.trim();
    setEditing(false);
    if (trimmed && trimmed !== c.title) {
      void patchConversation(c.id, { title: trimmed });
    }
  };

  const cancelRename = () => {
    if (renameSettledRef.current) return;
    renameSettledRef.current = true;
    cancelRenameRef.current = true;
    setDraft(c.title);
    setEditing(false);
  };

  const isWindowed = windowOffset !== undefined;
  // The row owns its rest / hover / selected paper, so the floating action
  // pill can match it exactly instead of punching a --rail-bg cutout.
  const pillBackground = hovered
    ? "var(--rail-hover)"
    : isSelected
      ? "var(--rail-active)"
      : "var(--rail-bg)";
  return (
    <li
      data-flat-index={flatIndex}
      aria-posinset={ariaPosInSet}
      aria-setsize={ariaSetSize}
      onMouseEnter={() => {
        setHovered(true);
        cancelDeleteGrace();
      }}
      onMouseLeave={() => {
        setHovered(false);
        startDeleteGrace();
      }}
      className={`group rounded-[5px] transition-colors duration-100 ${
        isSelected
          ? "bg-[var(--rail-active)] hover:bg-[var(--rail-hover)]"
          : "hover:bg-[var(--rail-hover)]"
      } ${isWindowed ? "absolute left-0 right-0 top-0" : "relative"}`}
      style={isWindowed ? { transform: `translateY(${windowOffset}px)` } : undefined}
    >
      {editing ? (
        <div className="flex h-[31px] w-full items-center gap-[4px] px-[6px]">
          <input
            type="text"
            value={draft}
            autoFocus
            aria-label={`Rename ${c.title}`}
            data-testid="conversation-rename-input"
            onChange={(e) => setDraft(e.target.value)}
            onBlur={commitRename}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                commitRename();
              } else if (e.key === "Escape") {
                e.preventDefault();
                cancelRename();
              }
            }}
            onClick={(e) => e.stopPropagation()}
            className="h-[24px] min-w-0 flex-1 rounded-[5px] px-[6px] text-[13px] leading-[18px] outline-none"
            style={{
              backgroundColor: "var(--rail-surface)",
              border: "1px solid var(--border-strong)",
              color: "var(--rail-ink)",
            }}
          />
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={commitRename}
            aria-label="Save rename"
            title="Save (Enter)"
            className={`${QUICK_ACTION_BTN} transition-colors hover:text-[var(--presence-mint)]`}
            style={{ color: "var(--rail-muted)" }}
          >
            <Check className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
          </button>
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={cancelRename}
            aria-label="Cancel rename"
            title="Cancel (Escape)"
            className={`${QUICK_ACTION_BTN} hover:text-[var(--rail-ink)]`}
            style={{ color: "var(--rail-muted)" }}
          >
            <X className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
          </button>
        </div>
      ) : (
        <button
          type="button"
          onClick={() => onSelect(c.id)}
          aria-current={isSelected ? "true" : undefined}
          data-active={isSelected ? "true" : undefined}
          title={c.title}
          className={`flex h-[31px] w-full items-center gap-[7px] rounded-[5px] px-[10px] text-left text-[13px] leading-[18px] transition-colors duration-100 ${
            isSelected
              ? "font-medium text-[var(--rail-ink)]"
              : "font-normal text-[var(--rail-ink-secondary)] hover:text-[var(--rail-ink)]"
          }`}
        >
          {showPinIndicator && (
            <Pin
              className="h-[12px] w-[12px] shrink-0"
              strokeWidth={1.75}
              style={{ color: isSelected ? "var(--rail-accent)" : "var(--rail-muted)" }}
              aria-hidden="true"
            />
          )}
          <span className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap">
            {c.title}
          </span>
        </button>
      )}

      {!editing && (
        <div
          className="pointer-events-none invisible absolute top-1/2 right-[6px] flex -translate-y-1/2 items-center gap-[2px] rounded-[5px] pl-[6px] transition-colors duration-100 group-hover:visible group-hover:pointer-events-auto group-focus-within:visible group-focus-within:pointer-events-auto"
          style={{ backgroundColor: pillBackground }}
        >
          {confirmingDelete ? (
            <>
              <button
                type="button"
                onClick={() => void removeConversation(c.id)}
                aria-label={`Confirm delete ${c.title}`}
                title="Confirm delete"
                data-testid="conversation-delete-confirm-btn"
                className={`${QUICK_ACTION_BTN} transition-colors hover:text-[var(--danger)]`}
                style={{ color: "var(--danger)", backgroundColor: "var(--danger-bg)" }}
              >
                <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
              </button>
              <button
                type="button"
                onClick={() => setConfirmingDelete(false)}
                aria-label="Cancel delete"
                title="Keep conversation"
                className={`${QUICK_ACTION_BTN} hover:text-[var(--rail-ink)]`}
                style={{ color: "var(--rail-muted)" }}
              >
                <X className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                onClick={() => void patchConversation(c.id, { pinned: !c.pinned })}
                aria-label={c.pinned ? `Unpin ${c.title}` : `Pin ${c.title}`}
                title={c.pinned ? "Unpin" : "Pin"}
                data-testid="conversation-pin-btn"
                className={`${QUICK_ACTION_BTN} hover:text-[var(--rail-ink)]`}
                style={{ color: c.pinned ? "var(--rail-accent)" : "var(--rail-muted)" }}
              >
                <Pin className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
              </button>
              <button
                type="button"
                onClick={() => {
                  setDraft(c.title);
                  setConfirmingDelete(false);
                  cancelRenameRef.current = false;
                  renameSettledRef.current = false;
                  setEditing(true);
                }}
                aria-label={`Rename ${c.title}`}
                title="Rename"
                data-testid="conversation-rename-btn"
                className={`${QUICK_ACTION_BTN} hover:text-[var(--rail-ink)]`}
                style={{ color: "var(--rail-muted)" }}
              >
                <Pencil className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
              </button>
              <button
                type="button"
                onClick={() => setConfirmingDelete(true)}
                aria-label={`Delete ${c.title}`}
                title="Delete"
                data-testid="conversation-delete-btn"
                className={`${QUICK_ACTION_BTN} transition-colors hover:text-[var(--danger)]`}
                style={{ color: "var(--rail-muted)" }}
              >
                <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
              </button>
            </>
          )}
        </div>
      )}
    </li>
  );
});

interface SidebarProps {
  activeSection: SidebarSection;
  onSelectSection: (section: SidebarSection) => void;
  onNewChat: () => void;
  onOpenCommandPalette: () => void;
  onOpenProviders: () => void;
  onOpenOnboarding: () => void;
}

export const Sidebar: React.FC<SidebarProps> = ({
  activeSection,
  onSelectSection,
  onNewChat,
  onOpenCommandPalette,
  onOpenProviders,
  onOpenOnboarding: _onOpenOnboarding,
}) => {
  // Granular selectors: no streaming / agent-activity subscription here, so
  // chat deltas never re-render the sidebar.
  const providers = useKotobaStore((s) => s.providers);
  const loading = useKotobaStore((s) => s.loading);
  const conversations = useKotobaStore((s) => s.conversations);
  const artifacts = useKotobaStore((s) => s.artifacts);
  const projects = useKotobaStore((s) => s.projects);
  const openArtifactId = useKotobaStore((s) => s.openArtifactId);
  const openArtifact = useKotobaStore((s) => s.openArtifact);
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const activeTheme = useActiveTheme();
  const setActiveConversation = useKotobaStore((s) => s.setActiveConversation);
  const toggleSidebar = useKotobaStore((s) => s.toggleSidebar);
  // Select collection refs, then derive counts in useMemo so the filter
  // does not run inside a Zustand selector on every store change.
  const mcpServers = useKotobaStore((s) => s.mcpServers);
  const scheduledTasks = useKotobaStore((s) => s.scheduledTasks);
  const activeMcpCount = useMemo(() => mcpServers.filter((x) => x.enabled).length, [mcpServers]);
  const activeScheduledCount = useMemo(() => scheduledTasks.filter((t) => t.enabled).length, [scheduledTasks]);
  const hasActiveSettings = activeMcpCount > 0 || activeScheduledCount > 0;
  const settingsTitle = hasActiveSettings
    ? `Providers and settings · ${activeScheduledCount} scheduled task${activeScheduledCount === 1 ? "" : "s"} active · ${activeMcpCount} MCP server${activeMcpCount === 1 ? "" : "s"} active`
    : "Providers and settings";

  const patchConversation = useKotobaStore((s) => s.patchConversation);
  const removeConversation = useKotobaStore((s) => s.removeConversation);
  // Memoized derivations: same filter/order as before, but not recomputed
  // on unrelated re-renders (theme, ...). Rust already returns
  // conversations pinned-first by updated_at, and the partition below
  // preserves that order within Pinned and within Recent.
  const visibleConversations = useMemo(
    () => conversations.filter((c) => c.title.trim().toLowerCase() !== "new chat"),
    [conversations],
  );
  const pinned = useMemo(() => visibleConversations.filter((c) => c.pinned), [visibleConversations]);
  const recents = useMemo(() => visibleConversations.filter((c) => !c.pinned), [visibleConversations]);
  const enabledProviders = useMemo(() => providers.filter((p) => p.enabled), [providers]);
  const isAiConnected = enabledProviders.length > 0;
  // A green activity dot must never imply "AI connected" while the row still
  // reads "Connect an AI" — gate the gear badge on a live provider.
  const showSettingsActivity = isAiConnected && hasActiveSettings;
  const isLarge = visibleConversations.length > WINDOW_THRESHOLD;
  const primaryProviderLabel =
    enabledProviders.length === 0
      ? "Connect an AI"
      : enabledProviders.length === 1
        ? enabledProviders[0].name
        : `${enabledProviders.length} providers`;

  // --- C01 Continue + C02 local search ------------------------------------
  const [localSearchOpen, setLocalSearchOpen] = useState(false);
  const continueStorage = getDefaultContinueStorage();
  const draftTextById = useMemo(() => {
    const map: Record<string, string> = {};
    for (const c of conversations) {
      const text = readComposerDraft(continueStorage, c.id).text;
      if (text.trim().length > 0) map[c.id] = text;
    }
    return map;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [conversations]);
  const resumeSnapshot = readContinueResume(continueStorage);
  const continueItems = useMemo(
    () =>
      buildContinueItems({
        snapshot: resumeSnapshot,
        conversations,
        artifacts,
        projects,
        draftTextById,
        limit: 4,
        projectLimit: 2,
        includeProjects: true,
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [conversations, artifacts, projects, draftTextById, resumeSnapshot?.conversationId, resumeSnapshot?.artifactId],
  );

  // Persist the active position whenever the thread or its linked
  // artifact changes. Switching threads drops the old thread's artifact
  // (see recordContinueResume); an unsent draft survives on its own in
  // the draft store, so a restart mid-edit resumes with text intact.
  useEffect(() => {
    if (!activeConversationId) return;
    const openArtifactRow = openArtifactId ? artifacts.find((a) => a.id === openArtifactId) : null;
    const linkedArtifactId =
      openArtifactRow && (!openArtifactRow.conversation_id || openArtifactRow.conversation_id === activeConversationId)
        ? openArtifactRow.id
        : null;
    recordContinueResume(continueStorage, {
      conversationId: activeConversationId,
      artifactId: linkedArtifactId,
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeConversationId, openArtifactId, artifacts]);

  const restoreChatScroll = useCallback((offset: number) => {
    if (!offset || typeof document === "undefined") return;
    let attempts = 0;
    const tryRestore = () => {
      attempts += 1;
      const el = document.querySelector<HTMLElement>('[data-testid="chat-thread"]');
      if (!el) {
        if (attempts < 16) window.setTimeout(tryRestore, 120);
        return;
      }
      el.scrollTop = offset;
    };
    tryRestore();
  }, []);

  const handleJumpToHit = useCallback(
    (target: SearchJumpTarget) => {
      try {
        saveSearchJumpTarget(window.sessionStorage, target);
      } catch {
        // Session storage unavailable — the DOM jump below still applies.
      }
      onSelectSection("home");
      setActiveConversation(target.conversation_id);
      jumpToSearchHit(target);
    },
    [onSelectSection, setActiveConversation],
  );

  const isHomeNewChat = activeSection === "home" && activeConversationId === null;
  const isProjectsActive = activeSection === "projects" && activeConversationId === null;
  const isArtifactsActive = activeSection === "artifacts" && activeConversationId === null;

  // One stable handler for every row, so React.memo rows never re-render
  // just because the parent produced a fresh per-row closure.
  const handleSelectConversation = useCallback(
    (id: string) => {
      onSelectSection("home");
      setActiveConversation(id);
    },
    [onSelectSection, setActiveConversation],
  );

  // --- Windowing state (only used when isLarge) --------------------------
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const scrollRafRef = useRef<number | null>(null);
  const [range, setRange] = useState<{ start: number; end: number }>({ start: 0, end: 80 });
  const [focusedIndex, setFocusedIndex] = useState<number | null>(null);
  const flatItems = useMemo<FlatItem[]>(() => {
    if (!isLarge) return [];
    const items: FlatItem[] = [];
    let offset = 0;
    let prevKind: "header" | "row" | null = null;
    let pinnedPos = 0;
    let recentPos = 0;
    const add = (kind: "header" | "row", label: string, conv: Conversation | null, showPin: boolean) => {
      if (prevKind !== null) {
        if (kind === "header") offset += SECTION_GAP;
        else if (prevKind === "row") offset += ROW_GAP;
      }
      const height = kind === "header" ? HEADER_HEIGHT : ROW_HEIGHT;
      const posInSet = kind === "row" ? (showPin ? ++pinnedPos : ++recentPos) : 0;
      items.push({
        key: kind === "header" ? `h-${label}` : `r-${conv?.id ?? items.length}`,
        index: items.length,
        kind,
        label,
        conversation: conv,
        showPinIndicator: showPin,
        offset,
        height,
        posInSet,
        setSize: kind === "row" ? (showPin ? pinned.length : recents.length) : 0,
      });
      offset += height;
      prevKind = kind;
    };
    if (pinned.length > 0) {
      add("header", "Pinned", null, false);
      pinned.forEach((c) => add("row", "", c, true));
    }
    add("header", "Recent", null, false);
    recents.forEach((c) => add("row", "", c, false));
    return items;
  }, [isLarge, pinned, recents]);
  const selectedIndex = useMemo(
    () => flatItems.findIndex((it) => it.kind === "row" && it.conversation?.id === activeConversationId),
    [flatItems, activeConversationId],
  );

  // Per-section row extents for the large-list spacers (one ul per section).
  const sectionData = useMemo(() => {
    const pinnedItems = flatItems.filter((it) => it.kind === "row" && it.showPinIndicator);
    const recentItems = flatItems.filter((it) => it.kind === "row" && !it.showPinIndicator);
    const pinnedOffset = pinnedItems.length > 0 ? pinnedItems[0].offset : 0;
    const recentOffset = recentItems.length > 0 ? recentItems[0].offset : 0;
    const pinnedHeight = pinnedItems.length > 0 ? pinnedItems[pinnedItems.length - 1].offset + pinnedItems[pinnedItems.length - 1].height - pinnedOffset : 0;
    const recentHeight = recentItems.length > 0 ? recentItems[recentItems.length - 1].offset + recentItems[recentItems.length - 1].height - recentOffset : 0;
    return { pinnedItems, recentItems, pinnedOffset, recentOffset, pinnedHeight, recentHeight };
  }, [flatItems]);
  // Windowed rows per section, plus the focused row as a single extra
  // positioned row when mouse scroll moves it outside the window, so
  // focus and any in-progress rename are not unmounted. The extra row
  // is keyed by conversation id in the same sorted section map order.
  const windowedItems = flatItems.slice(range.start, range.end);
  let renderedPinned = windowedItems.filter((it) => it.kind === "row" && it.showPinIndicator);
  let renderedRecents = windowedItems.filter((it) => it.kind === "row" && !it.showPinIndicator);
  if (isLarge && focusedIndex !== null) {
    const extra = flatItems[focusedIndex];
    if (extra && extra.kind === "row" && extra.conversation && !windowedItems.some((it) => it.index === focusedIndex)) {
      const insertSorted = (list: FlatItem[]) => {
        const at = list.findIndex((it) => it.index > extra.index);
        return at === -1 ? [...list, extra] : [...list.slice(0, at), extra, ...list.slice(at)];
      };
      if (extra.showPinIndicator) renderedPinned = insertSorted(renderedPinned);
      else renderedRecents = insertSorted(renderedRecents);
    }
  }

  const handleListScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el || flatItems.length === 0) return;
    // Coalesce to one binary search per frame: a trackpad or wheel scroll
    // fires several events per frame and each one used to run a full range
    // search plus a re-render of both section lists.
    if (scrollRafRef.current !== null) return;
    scrollRafRef.current = requestAnimationFrame(() => {
      scrollRafRef.current = null;
      const node = scrollRef.current;
      if (!node) return;
      const next = rangeForViewport(flatItems, node.scrollTop, node.clientHeight);
      setRange((prev) => (prev.start === next.start && prev.end === next.end ? prev : next));
    });
  }, [flatItems]);

  useEffect(
    () => () => {
      if (scrollRafRef.current !== null) {
        cancelAnimationFrame(scrollRafRef.current);
        scrollRafRef.current = null;
      }
    },
    [],
  );

  // Measure + keep the window correct on resize / list changes.
  useEffect(() => {
    if (!isLarge) return;
    const el = scrollRef.current;
    if (!el) return;
    let raf = 0;
    const sync = () => {
      if (raf) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        const next = rangeForViewport(flatItems, el.scrollTop, el.clientHeight);
        setRange((prev) => (prev.start === next.start && prev.end === next.end ? prev : next));
      });
    };
    sync();
    if (typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(sync);
      ro.observe(el);
      return () => {
        if (raf) cancelAnimationFrame(raf);
        ro.disconnect();
      };
    }
    window.addEventListener("resize", sync);
    return () => {
      if (raf) cancelAnimationFrame(raf);
      window.removeEventListener("resize", sync);
    };
  }, [isLarge, flatItems]);

  // Keep the selected row rendered and visible when the selection itself
  // changes (e.g. selected via palette / external state): scroll to it
  // and move the window there. Guarded by the last handled id so that
  // unrelated list updates (rename, pin, new message) never yank the
  // scroll position away from where the user is browsing.
  const lastSelectedScrollRef = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (!isLarge || selectedIndex < 0) return;
    if (lastSelectedScrollRef.current === activeConversationId) return;
    lastSelectedScrollRef.current = activeConversationId;
    const el = scrollRef.current;
    const item = flatItems[selectedIndex];
    if (!el || !item) return;
    const viewTop = el.scrollTop;
    const viewBottom = viewTop + el.clientHeight;
    if (item.offset >= viewTop && item.offset < viewBottom) return;
    const targetTop = Math.max(0, item.offset - el.clientHeight / 2);
    el.scrollTop = targetTop;
    const next = rangeForViewport(flatItems, targetTop, el.clientHeight);
    setRange((prev) => (prev.start === next.start && prev.end === next.end ? prev : next));
  }, [isLarge, selectedIndex, flatItems, activeConversationId]);

  // Keyboard (Tab / Shift+Tab) stays reachable: when focus lands on a
  // row near a window edge, grow the window ahead/behind it so the next
  // row is in the DOM before the browser moves focus to it. The focused
  // row keeps its key, so focus itself is never lost or moved.
  const handleListFocusCapture = (e: React.FocusEvent<HTMLDivElement>) => {
    if (!isLarge || flatItems.length === 0) return;
    const target = e.target as HTMLElement | null;
    const wrap = target?.closest?.("[data-flat-index]");
    if (!wrap) return;
    const idx = Number(wrap.getAttribute("data-flat-index"));
    if (!Number.isFinite(idx)) return;
    setFocusedIndex((prev) => (prev === idx ? prev : idx));
    setRange((prev) => {
      let { start, end } = prev;
      let changed = false;
      if (idx < start) { start = Math.max(0, idx - WINDOW_OVERSCAN); changed = true; }
      if (idx >= end) { end = Math.min(flatItems.length, idx + 31); changed = true; }
      if (idx >= end - WINDOW_OVERSCAN && end < flatItems.length) {
        end = Math.min(flatItems.length, Math.max(end, idx + 31)); changed = true;
      }
      if (idx < start + WINDOW_OVERSCAN && start > 0) {
        start = Math.max(0, Math.min(start, idx - 30)); changed = true;
      }
      return changed ? { start, end } : prev;
    });
  };

  // Clear the preserved focused row only once focus leaves the list
  // entirely, so the extra row does not linger after the user moves on.
  const handleListBlurCapture = (e: React.FocusEvent<HTMLDivElement>) => {
    if (!isLarge) return;
    const next = e.relatedTarget as Node | null;
    if (next && scrollRef.current?.contains(next)) return;
    setFocusedIndex((prev) => (prev === null ? prev : null));
  };

  return (
    <>
    <aside
      aria-label="Sidebar navigation"
      data-testid="kotoba-sidebar"
      className="flex h-full w-[236px] shrink-0 flex-col select-none"
      style={{
        backgroundColor: "var(--rail-bg)",
        color: "var(--rail-ink)",
        borderRight: "1px solid var(--rail-border)",
        animation: "kt-sidebar-in 180ms ease-out",
      }}
    >
      <style>{`@keyframes kt-sidebar-in{from{opacity:0;transform:translateX(-14px)}to{opacity:1;transform:none}}`}</style>

      {/* Top Header Rail (38px matching titlebar) */}
      <div
        data-tauri-drag-region
        className="flex h-[38px] shrink-0 items-center justify-between px-[14px]"
        style={{ borderBottom: "1px solid var(--rail-border)" }}
      >
        <div className="flex items-center gap-[9px]" data-tauri-drag-region>
          <KotobaLogo size={20} onRail />
          {/* Wren wordmark: Literata 15px ink, no mono tracking, no dot. */}
          <span
            className="font-editorial inline-flex items-center text-[15px] leading-[20px] font-medium tracking-[0.01em]"
            style={{ color: "var(--rail-ink)" }}
            data-tauri-drag-region
          >
            <span>{activeTheme.identity?.wordmark ?? "Kotoba"}</span>
          </span>
        </div>

        <div className="flex items-center gap-[2px]">
          <button
            type="button"
            onClick={() => setLocalSearchOpen(true)}
            aria-label="Search local workspace"
            title="Search local workspace — passages, chats, and files on this device"
            data-testid="sidebar-local-search-btn"
            className="kt-rail-btn flex h-[28px] w-[28px] items-center justify-center"
          >
            <Search className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={toggleSidebar}
            aria-label="Collapse sidebar"
            title="Collapse sidebar"
            className="kt-rail-btn flex h-[28px] w-[28px] items-center justify-center"
          >
            <PanelLeft className="h-[15px] w-[15px]" strokeWidth={1.75} />
          </button>
        </div>
      </div>

      {/* Primary Action + Navigation */}
      <nav aria-label="Workspace sections" className="mt-[10px] flex flex-col gap-[4px] px-[8px]">
        {/* New chat: outlined action button (distinct from active location tabs) */}
        <button
          type="button"
          onClick={onNewChat}
          data-testid="new-chat-btn"
          className="kt-transition group mb-[4px] flex h-[34px] w-full items-center justify-between rounded-[7px] px-[10px] text-[13px] leading-[18px] font-medium hover:bg-[var(--rail-hover)] active:bg-[var(--rail-active)]"
          style={{
            color: "var(--rail-ink)",
            border: isHomeNewChat
              ? "1px solid var(--border-strong)"
              : "1px solid var(--rail-border)",
            backgroundColor: isHomeNewChat ? "var(--accent-soft)" : "transparent",
          }}
        >
          <span className="flex items-center gap-[8px]">
            <SquarePen
              className="h-[15px] w-[15px] shrink-0"
              strokeWidth={1.65}
              style={{ color: "var(--rail-accent)" }}
              aria-hidden="true"
            />
            <span>New chat</span>
          </span>
          <kbd
            className="font-mono-code rounded-[4px] px-[5px] py-[1px] text-[10px] leading-[14px]"
            style={{
              backgroundColor: "var(--rail-surface)",
              border: "1px solid var(--rail-border)",
              color: "var(--rail-muted)",
            }}
          >
            Ctrl N
          </kbd>        </button>

        <button
          type="button"
          onClick={() => {
            setActiveConversation(null);
            onSelectSection("projects");
          }}
          aria-current={isProjectsActive ? "page" : undefined}
          data-active={isProjectsActive ? "true" : undefined}
          className="kt-rail-btn flex h-[32px] w-full items-center gap-[8px] px-[10px] text-[13px] leading-[18px] font-medium"
          style={
            isProjectsActive
              ? {
                  backgroundColor: "var(--rail-active)",
                  color: "var(--rail-ink)",
                }
              : undefined
          }
        >
          <Folder
            className="h-[15px] w-[15px] shrink-0"
            strokeWidth={1.65}
            style={{ color: isProjectsActive ? "var(--rail-accent)" : "var(--rail-muted)" }}
            aria-hidden="true"
          />
          <span>Projects</span>
        </button>

        <button
          type="button"
          onClick={() => {
            setActiveConversation(null);
            onSelectSection("artifacts");
          }}
          aria-current={isArtifactsActive ? "page" : undefined}
          data-active={isArtifactsActive ? "true" : undefined}
          className="kt-rail-btn flex h-[32px] w-full items-center gap-[8px] px-[10px] text-[13px] leading-[18px] font-medium"
          style={
            isArtifactsActive
              ? {
                  backgroundColor: "var(--rail-active)",
                  color: "var(--rail-ink)",
                }
              : undefined
          }
        >
          <Layers
            className="h-[15px] w-[15px] shrink-0"
            strokeWidth={1.65}
            style={{ color: isArtifactsActive ? "var(--rail-accent)" : "var(--rail-muted)" }}
            aria-hidden="true"
          />
          <span>Files</span>
        </button>
      </nav>

      {/* C01 Continue: validated resume point, saved drafts, pins/recent,
          then projects. Sits above the scroll list so list windowing
          offsets are untouched; New chat above stays always reachable. */}
      {continueItems.length > 0 && (
        <section aria-label="Continue" data-testid="sidebar-continue" className="mt-[14px] shrink-0 px-[8px]">
          <div className="mb-[5px] flex items-center gap-[8px] px-[10px]">
            <h2 className={SECTION_LABEL_CLASS} style={{ color: "var(--rail-muted)" }}>Continue</h2>
            <span className="h-px flex-1" style={{ backgroundColor: "var(--rail-border)" }} aria-hidden="true" />
            <button
              type="button"
              onClick={onOpenCommandPalette}
              aria-label="Open command palette (Ctrl+K)"
              title="Command palette (Ctrl+K)"
              data-testid="sidebar-continue-palette-btn"
              className="shrink-0 text-[11px] leading-[16px] font-semibold hover:text-[var(--rail-ink)]"
              style={{ color: "var(--rail-muted)" }}
            >
              Ctrl+K
            </button>
          </div>
          <ul className="flex flex-col gap-[2px]">
            {continueItems.map((item) => (
              <li key={item.id}>
                <button
                  type="button"
                  data-testid="sidebar-continue-item"
                  data-kind={item.kind}
                  aria-label={`${item.detail}: ${item.label}`}
                  title={item.label}
                  onClick={() => {
                    if (item.kind === "project" && item.projectId) {
                      setActiveConversation(null);
                      onSelectSection("projects");
                      return;
                    }
                    if (!item.conversationId) return;
                    handleSelectConversation(item.conversationId);
                    if (item.kind === "resume") {
                      restoreChatScroll(resumeSnapshot?.scrollOffset ?? 0);
                      if (item.artifactId) openArtifact(item.artifactId);
                    }
                  }}
                  className="flex h-[31px] w-full items-center gap-[7px] rounded-[5px] px-[10px] text-left text-[13px] leading-[18px] transition-colors duration-100 hover:bg-[var(--rail-hover)]"
                  style={{ color: "var(--rail-ink-secondary)" }}
                >
                  {item.pinned && (
                    <Pin className="h-[12px] w-[12px] shrink-0" strokeWidth={1.75} style={{ color: "var(--rail-muted)" }} aria-hidden="true" />
                  )}
                  <span className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-nowrap">{item.label}</span>
                  <span className="shrink-0 text-[10.5px] leading-[14px]" style={{ color: "var(--rail-muted)" }}>
                    {item.kind === "resume" ? "Resume" : item.detail}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {/* Scrollable Pinned & Recents */}
      <div ref={scrollRef} onScroll={handleListScroll} onFocusCapture={handleListFocusCapture} onBlurCapture={handleListBlurCapture} className="mt-[20px] flex min-h-0 flex-1 flex-col gap-[18px] overflow-y-auto px-[8px] pb-[12px]">
        {isLarge ? (
          <div className="flex w-full shrink-0 flex-col gap-[18px]">
            {pinned.length > 0 && (
              <section aria-label="Pinned conversations" className="shrink-0">
                <div className="mb-[5px] flex items-center gap-[8px] px-[10px]">
                  <h2 className={SECTION_LABEL_CLASS} style={{ color: "var(--rail-muted)" }}>Pinned</h2>
                  <span className="h-px flex-1" style={{ backgroundColor: "var(--rail-border)" }} aria-hidden="true" />
                </div>
                <ul aria-label="Pinned conversations" className="relative flex shrink-0 flex-col" style={{ height: sectionData.pinnedHeight }}>
                  {renderedPinned.map((item) => item.conversation ? (
                    <ConversationRow key={item.conversation.id} conversation={item.conversation} isSelected={item.conversation.id === activeConversationId} showPinIndicator={item.showPinIndicator} onSelect={handleSelectConversation} patchConversation={patchConversation} removeConversation={removeConversation} flatIndex={item.index} windowOffset={item.offset - sectionData.pinnedOffset} ariaPosInSet={item.posInSet} ariaSetSize={item.setSize} />
                  ) : null)}
                </ul>
              </section>
            )}
            <section aria-label="Recent conversations" className="shrink-0">
              <div className="mb-[5px] flex items-center gap-[8px] px-[10px]">
                <h2 className={SECTION_LABEL_CLASS} style={{ color: "var(--rail-muted)" }}>Recent</h2>
                <span className="h-px flex-1" style={{ backgroundColor: "var(--rail-border)" }} aria-hidden="true" />
              </div>
              <ul aria-label="Recent conversations" className="relative flex shrink-0 flex-col" style={{ height: sectionData.recentHeight }}>
                {renderedRecents.map((item) => item.conversation ? (
                  <ConversationRow key={item.conversation.id} conversation={item.conversation} isSelected={item.conversation.id === activeConversationId} showPinIndicator={item.showPinIndicator} onSelect={handleSelectConversation} patchConversation={patchConversation} removeConversation={removeConversation} flatIndex={item.index} windowOffset={item.offset - sectionData.recentOffset} ariaPosInSet={item.posInSet} ariaSetSize={item.setSize} />
                ) : null)}
              </ul>
            </section>
          </div>
        ) : (
        <>
        {pinned.length > 0 && (
          <section aria-label="Pinned conversations">
            <div className="mb-[5px] flex items-center gap-[8px] px-[10px]">
              <h2
                className={SECTION_LABEL_CLASS}
                style={{ color: "var(--rail-muted)" }}
              >
                Pinned
              </h2>
              <span className="h-px flex-1" style={{ backgroundColor: "var(--rail-border)" }} aria-hidden="true" />
            </div>
            <ul className="flex flex-col gap-[2px]">
              {pinned.map((c) => (
                <ConversationRow
                  key={c.id}
                  conversation={c}
                  isSelected={c.id === activeConversationId}
                  showPinIndicator
                  onSelect={handleSelectConversation}
                  patchConversation={patchConversation}
                  removeConversation={removeConversation}
                />
              ))}
            </ul>
          </section>
        )}

        <section aria-label="Recent conversations">
          <div className="mb-[5px] flex items-center gap-[8px] px-[10px]">
            <h2
              className={SECTION_LABEL_CLASS}
              style={{ color: "var(--rail-muted)" }}
            >
              Recent
            </h2>
            <span className="h-px flex-1" style={{ backgroundColor: "var(--rail-border)" }} aria-hidden="true" />
          </div>
          {loading && visibleConversations.length === 0 ? (
            <p className="px-[10px] py-[4px] text-[12px] leading-[16px]" style={{ color: "var(--rail-muted)" }}>
              Loading…
            </p>
          ) : recents.length === 0 && pinned.length === 0 ? (
            <p className="font-editorial px-[10px] py-[4px] text-[12.5px] leading-[18px] italic" style={{ color: "var(--rail-muted)" }}>
              No chats yet
            </p>
          ) : (
            <ul className="flex flex-col gap-[2px]">
              {recents.map((c) => (
                <ConversationRow
                  key={c.id}
                  conversation={c}
                  isSelected={c.id === activeConversationId}
                  showPinIndicator={false}
                  onSelect={handleSelectConversation}
                  patchConversation={patchConversation}
                  removeConversation={removeConversation}
                />
              ))}
            </ul>
          )}
        </section>
        </>
        )}
      </div>

      <footer
        className="flex shrink-0 flex-col gap-[2px] px-[8px] py-[8px]"
        style={{ borderTop: "1px solid var(--rail-border)" }}
      >
        <button
          type="button"
          onClick={onOpenProviders}
          aria-label="Open settings"
          title={settingsTitle}
          data-testid="sidebar-settings-btn"
          className="kt-rail-btn flex h-[42px] w-full min-w-0 items-center gap-[8px] px-[8px] text-left"
        >
          <span
            data-testid="sidebar-ai-status-dot"
            data-connected={isAiConnected ? "true" : "false"}
            className="h-[7px] w-[7px] shrink-0 rounded-full"
            style={
              isAiConnected
                ? { backgroundColor: "var(--presence-mint)" }
                : { border: "1px solid var(--rail-muted)", backgroundColor: "transparent" }
            }
            aria-hidden="true"
          />
          <span
            className="shrink-0 text-[12.5px] leading-[16px] font-medium"
            style={{ color: "var(--rail-ink)" }}
          >
            Settings
          </span>
          <span
            className="min-w-0 flex-1 truncate text-[11.5px] leading-[16px]"
            style={{ color: "var(--rail-muted)" }}
          >
            {primaryProviderLabel}
          </span>
          <span className="relative flex h-[30px] w-[30px] shrink-0 items-center justify-center">
            <Settings className="h-[15px] w-[15px]" strokeWidth={1.65} aria-hidden="true" />
            {showSettingsActivity && (
              <span
                data-testid="settings-activity-badge"
                aria-hidden="true"
                className="absolute top-[5px] right-[5px] h-[7px] w-[7px] rounded-full"
                style={{
                  backgroundColor: "var(--presence-mint)",
                  border: "1px solid var(--rail-bg)",
                }}
              />
            )}
          </span>
        </button>
      </footer>
    </aside>
    <LocalSearchPanel
      open={localSearchOpen}
      onClose={() => setLocalSearchOpen(false)}
      onJumpToHit={handleJumpToHit}
    />
    </>
  );
};
