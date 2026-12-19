import React, { useEffect, useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, FileText, MessageSquare, Search, X } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { searchWorkspace } from "../../lib/ipc";
import { useKotobaStore } from "../../lib/store";
import type { SearchHit } from "../../lib/types";
import { useDialogFocus } from "../../lib/useDialogFocus";
import {
  buildSearchJumpTarget,
  dedupeSearchHits,
  filterSearchHitsByProject,
  formatSearchHitDate,
  paginateSearchHits,
  saveSearchJumpTarget,
  splitSearchSnippet,
  SEARCH_HIT_PAGE_SIZE,
  NO_PROJECT_FILTER,
  type SearchJumpTarget,
} from "../../lib/continueResume";

/**
 * C02: full local search panel. Every result comes from the on-device
 * workspace only — message passages via the local `search_workspace`
 * command (SQLite FTS in the app database), chat/artifact titles from
 * the already-loaded local store. Nothing here touches the network.
 *
 * Passage rows paginate over ALL de-duplicated hits (the command palette
 * shows only a first window plus "show more"); repeated passages inside
 * one thread stay visible, and jumping targets the exact message.
 */

export type LocalSearchTypeFilter = "all" | "messages" | "chats" | "files";

export interface LocalSearchPanelProps {
  open: boolean;
  onClose: () => void;
  /**
   * Exact jump callback: conversation_id + message_id from the hit.
   * When omitted, the panel selects the conversation itself and still
   * performs the highlighted DOM jump.
   */
  onJumpToHit?: (target: SearchJumpTarget, hit: SearchHit) => void;
  initialQuery?: string;
}

const HIGHLIGHT_MS = 3000;
const JUMP_RETRY_MS = 150;
const JUMP_MAX_ATTEMPTS = 24;

/**
 * Best-effort highlighted jump to an exact message in the rendered
 * transcript. The target conversation may still be loading its messages
 * when this runs, so poll briefly for `[data-message-id="<id>"]`, scroll
 * it to center, and paint a temporary outline that cleans itself up.
 */
export function jumpToSearchHit(target: SearchJumpTarget): void {
  if (typeof document === "undefined") return;
  const selector = `[data-message-id="${target.message_id.replace(/"/g, "")}"]`;
  let attempts = 0;
  const tryJump = () => {
    attempts += 1;
    const el = document.querySelector<HTMLElement>(selector);
    if (!el) {
      if (attempts < JUMP_MAX_ATTEMPTS) window.setTimeout(tryJump, JUMP_RETRY_MS);
      return;
    }
    el.scrollIntoView({ behavior: "smooth", block: "center" });
    const previousOutline = el.style.outline;
    const previousOutlineOffset = el.style.outlineOffset;
    const previousBackground = el.style.backgroundColor;
    el.setAttribute("data-search-highlight", "true");
    el.style.outline = "2px solid var(--accent)";
    el.style.outlineOffset = "2px";
    window.setTimeout(() => {
      el.style.outline = previousOutline;
      el.style.outlineOffset = previousOutlineOffset;
      el.style.backgroundColor = previousBackground;
      el.removeAttribute("data-search-highlight");
    }, HIGHLIGHT_MS);
  };
  tryJump();
}

function defaultJumpStorage(): Storage | null {
  try {
    return typeof sessionStorage !== "undefined" ? sessionStorage : null;
  } catch {
    return null;
  }
}

export const LocalSearchPanel: React.FC<LocalSearchPanelProps> = ({
  open,
  onClose,
  onJumpToHit,
  initialQuery = "",
}) => {
  const { conversations, artifacts, projects, setActiveConversation, openArtifact } =
    useKotobaStore(
      useShallow((s) => ({
        conversations: s.conversations,
        artifacts: s.artifacts,
        projects: s.projects,
        setActiveConversation: s.setActiveConversation,
        openArtifact: s.openArtifact,
      })),
    );

  const [query, setQuery] = useState(initialQuery);
  const [debouncedQuery, setDebouncedQuery] = useState(initialQuery.trim());
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [loading, setLoading] = useState(false);
  const [page, setPage] = useState(0);
  const [projectFilter, setProjectFilter] = useState<string>("all");
  const [typeFilter, setTypeFilter] = useState<LocalSearchTypeFilter>("all");
  const panelRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  // Topmost-only Escape + Tab trap + focus restore (shared dialog stack).
  useDialogFocus("local-search", panelRef, { open, onEscape: onClose });

  useEffect(() => {
    if (!open) return;
    setQuery(initialQuery);
    setDebouncedQuery(initialQuery.trim());
    setPage(0);
    setProjectFilter("all");
    setTypeFilter("all");
    inputRef.current?.focus();
    inputRef.current?.select();
  }, [open, initialQuery]);

  useEffect(() => {
    if (!open) return;
    const timer = window.setTimeout(() => setDebouncedQuery(query.trim()), 150);
    return () => window.clearTimeout(timer);
  }, [open, query]);

  useEffect(() => {
    setPage(0);
  }, [debouncedQuery, projectFilter, typeFilter]);

  useEffect(() => {
    if (!open || debouncedQuery.length < 2) {
      setHits([]);
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    void searchWorkspace(debouncedQuery).then(
      (result) => {
        if (!cancelled) {
          setHits(dedupeSearchHits(result));
          setLoading(false);
        }
      },
      () => {
        if (!cancelled) {
          setHits([]);
          setLoading(false);
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, [open, debouncedQuery]);

  const conversationProjectById = useMemo(() => {
    const map = new Map<string, string | null>();
    for (const c of conversations) map.set(c.id, c.project_id ?? null);
    return map;
  }, [conversations]);

  const projectNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const p of projects) map.set(p.id, p.name);
    return map;
  }, [projects]);

  const filteredHits = useMemo(
    () => filterSearchHitsByProject(hits, projectFilter, conversationProjectById),
    [hits, projectFilter, conversationProjectById],
  );
  const hitPage = useMemo(
    () => paginateSearchHits(filteredHits, page, SEARCH_HIT_PAGE_SIZE),
    [filteredHits, page],
  );

  const lowerQuery = debouncedQuery.toLowerCase();
  const chatMatches = useMemo(() => {
    if (debouncedQuery.length < 2 || typeFilter === "files" || typeFilter === "messages") return [];
    return conversations.filter((c) => {
      if (projectFilter === NO_PROJECT_FILTER && c.project_id) return false;
      if (projectFilter !== "all" && projectFilter !== NO_PROJECT_FILTER && c.project_id !== projectFilter) {
        return false;
      }
      return c.title.toLowerCase().includes(lowerQuery);
    });
  }, [conversations, debouncedQuery, lowerQuery, projectFilter, typeFilter]);

  const artifactMatches = useMemo(() => {
    if (debouncedQuery.length < 2 || typeFilter === "chats" || typeFilter === "messages") return [];
    return artifacts.filter((a) => {
      if (projectFilter === NO_PROJECT_FILTER && a.project_id) return false;
      if (projectFilter !== "all" && projectFilter !== NO_PROJECT_FILTER && a.project_id !== projectFilter) {
        return false;
      }
      return a.title.toLowerCase().includes(lowerQuery);
    });
  }, [artifacts, debouncedQuery, lowerQuery, projectFilter, typeFilter]);

  const showPassages = typeFilter === "all" || typeFilter === "messages";
  const totalCount =
    (showPassages ? filteredHits.length : 0) + chatMatches.length + artifactMatches.length;

  const jumpToHit = (hit: SearchHit) => {
    const target = buildSearchJumpTarget(hit);
    saveSearchJumpTarget(defaultJumpStorage(), target);
    if (onJumpToHit) {
      onJumpToHit(target, hit);
    } else {
      setActiveConversation(target.conversation_id);
      jumpToSearchHit(target);
    }
    onClose();
  };

  if (!open) return null;

  const hasQuery = debouncedQuery.length >= 2;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Local workspace search"
      data-testid="local-search-panel"
      className="fixed inset-0 z-[70] flex items-start justify-center px-[24px] pb-[24px] pt-[min(64px,10vh)]"
      style={{ backgroundColor: "var(--modal-scrim)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={panelRef}
        className="relative z-[71] flex w-full max-w-[680px] flex-col overflow-hidden rounded-[var(--radius-modal)] border border-[var(--border-strong)] focus-within:border-[var(--accent)]"
        style={{
          backgroundColor: "var(--surface-solid)",
          boxShadow: "var(--shadow-floating)",
          fontSize: "13px",
          maxHeight: "min(720px, calc(100vh - 120px))",
        }}
      >
        {/* Prompt row */}
        <div
          className="flex h-[52px] shrink-0 items-center gap-[10px] px-[14px]"
          style={{ borderBottom: "1px solid var(--border)" }}
        >
          <Search
            className="h-[15px] w-[15px] shrink-0"
            strokeWidth={1.75}
            style={{ color: "var(--accent)" }}
            aria-hidden="true"
          />
          <input
            ref={inputRef}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search passages, chats, and files on this device…"
            aria-label="Search local workspace"
            data-testid="local-search-input"
            autoComplete="off"
            spellCheck={false}
            className="h-full min-w-0 flex-1 bg-transparent focus:outline-none"
            style={{ color: "var(--ink)", fontSize: "14px", lineHeight: "20px" }}
          />
          <button
            type="button"
            onClick={onClose}
            aria-label="Close local search"
            title="Close (Esc)"
            data-testid="local-search-close"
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

        {/* Filters: project + type — all applied to local data only */}
        <div
          className="flex shrink-0 flex-wrap items-center gap-[8px] px-[14px] py-[8px]"
          style={{ borderBottom: "1px solid var(--border)", backgroundColor: "var(--bg-elevated)" }}
        >
          <label className="flex items-center gap-[6px] text-[12px]" style={{ color: "var(--ink-secondary)" }}>
            Project
            <select
              value={projectFilter}
              onChange={(e) => setProjectFilter(e.target.value)}
              aria-label="Filter results by project"
              data-testid="local-search-project-filter"
              className="rounded-[var(--radius-control)] px-[6px] py-[3px] text-[12px]"
              style={{
                backgroundColor: "var(--surface-2)",
                border: "1px solid var(--border)",
                color: "var(--ink)",
              }}
            >
              <option value="all">All projects</option>
              <option value={NO_PROJECT_FILTER}>No project</option>
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
          </label>
          <label className="flex items-center gap-[6px] text-[12px]" style={{ color: "var(--ink-secondary)" }}>
            Type
            <select
              value={typeFilter}
              onChange={(e) => setTypeFilter(e.target.value as LocalSearchTypeFilter)}
              aria-label="Filter results by type"
              data-testid="local-search-type-filter"
              className="rounded-[var(--radius-control)] px-[6px] py-[3px] text-[12px]"
              style={{
                backgroundColor: "var(--surface-2)",
                border: "1px solid var(--border)",
                color: "var(--ink)",
              }}
            >
              <option value="all">All types</option>
              <option value="messages">Passages</option>
              <option value="chats">Chats</option>
              <option value="files">Files</option>
            </select>
          </label>
          <span className="ml-auto text-[11px]" style={{ color: "var(--muted)" }}>
            Local search — results stay on this device
          </span>
        </div>

        {/* Results */}
        <div className="min-h-0 overflow-y-auto px-[10px] py-[10px]" aria-busy={loading}>
          <p aria-live="polite" className="sr-only" data-testid="local-search-live-count">
            {hasQuery
              ? loading
                ? "Searching local workspace"
                : `${totalCount} local result${totalCount === 1 ? "" : "s"}`
              : "Type at least two characters to search the local workspace"}
          </p>

          {!hasQuery ? (
            <p className="px-[8px] py-[20px] text-center text-[12.5px]" style={{ color: "var(--ink-secondary)" }}>
              Type at least two characters to search passages, chats, and files stored on this device.
            </p>
          ) : loading ? (
            <p className="px-[8px] py-[20px] text-center text-[12.5px]" style={{ color: "var(--ink-secondary)" }}>
              Searching local workspace…
            </p>
          ) : totalCount === 0 ? (
            <p className="px-[8px] py-[20px] text-center text-[12.5px]" style={{ color: "var(--ink-secondary)" }}>
              Nothing local matches “{debouncedQuery}”. Try a different phrase or clear the project filter.
            </p>
          ) : (
            <>
              {showPassages && hitPage.items.length > 0 && (
                <section aria-label="Passages" className="mb-[12px]">
                  <h3
                    className="font-mono-code mb-[6px] px-[4px] text-[10px] leading-[16px] tracking-[0.16em] uppercase"
                    style={{ color: "var(--muted)" }}
                  >
                    Passages · {filteredHits.length}
                  </h3>
                  <ul className="flex flex-col gap-[4px]" data-testid="local-search-passages">
                    {hitPage.items.map((hit) => {
                      const hitProjectId = conversationProjectById.get(hit.conversation_id) ?? null;
                      const hitProjectName = hitProjectId ? projectNameById.get(hitProjectId) : undefined;
                      const hitDate = formatSearchHitDate(hit.created_at);
                      return (
                        <li key={hit.message_id}>
                          <button
                            type="button"
                            onClick={() => jumpToHit(hit)}
                            data-testid="local-search-hit"
                            data-message-id={hit.message_id}
                            data-conversation-id={hit.conversation_id}
                            className="w-full rounded-[var(--radius-control)] px-[10px] py-[8px] text-left hover:bg-[var(--surface-hover)] focus-visible:bg-[var(--surface-hover)] focus-visible:outline-none"
                            aria-label={`Jump to passage in ${hit.conversation_title}${hitDate ? ` ${hitDate}` : ""}`}
                          >
                            <span className="flex items-baseline gap-[8px]">
                              <MessageSquare
                                className="h-[13px] w-[13px] shrink-0 translate-y-[1px]"
                                strokeWidth={1.75}
                                style={{ color: "var(--presence-cyan)" }}
                                aria-hidden="true"
                              />
                              <span className="min-w-0 flex-1 truncate text-[13px] font-medium" style={{ color: "var(--ink)" }}>
                                {hit.conversation_title}
                              </span>
                              {hitDate && (
                                <span className="font-mono-code shrink-0 text-[10.5px]" style={{ color: "var(--muted)" }}>
                                  {hitDate}
                                </span>
                              )}
                            </span>
                            <span className="mt-[3px] block pl-[21px] text-[12.5px] leading-[17px]" style={{ color: "var(--ink-secondary)" }}>
                              {splitSearchSnippet(hit.snippet, debouncedQuery).map((segment, i) =>
                                segment.highlighted ? (
                                  <mark
                                    key={i}
                                    style={{ backgroundColor: "var(--accent-soft)", color: "var(--ink)" }}
                                  >
                                    {segment.text}
                                  </mark>
                                ) : (
                                  <span key={i}>{segment.text}</span>
                                ),
                              )}
                            </span>
                            {(hitProjectName || hit.role) && (
                              <span className="mt-[2px] block pl-[21px] text-[11px]" style={{ color: "var(--muted)" }}>
                                {[hitProjectName, hit.role === "user" ? "You" : hit.role === "assistant" ? "Assistant" : hit.role]
                                  .filter(Boolean)
                                  .join(" · ")}
                              </span>
                            )}
                          </button>
                        </li>
                      );
                    })}
                  </ul>

                  {hitPage.pageCount > 1 && (
                    <nav
                      aria-label="Passage pages"
                      data-testid="local-search-pagination"
                      className="mt-[8px] flex items-center justify-between px-[4px]"
                    >
                      <button
                        type="button"
                        disabled={!hitPage.hasPreviousPage}
                        onClick={() => setPage(hitPage.page - 1)}
                        aria-label="Previous page of passages"
                        data-testid="local-search-prev-page"
                        className="kt-btn-icon flex h-[26px] items-center gap-[2px] px-[8px] text-[12px] disabled:opacity-40"
                      >
                        <ChevronLeft className="h-[13px] w-[13px]" aria-hidden="true" /> Prev
                      </button>
                      <span aria-live="polite" className="font-mono-code text-[11px]" style={{ color: "var(--muted)" }}>
                        Page {hitPage.page + 1} of {hitPage.pageCount}
                      </span>
                      <button
                        type="button"
                        disabled={!hitPage.hasNextPage}
                        onClick={() => setPage(hitPage.page + 1)}
                        aria-label="Next page of passages"
                        data-testid="local-search-next-page"
                        className="kt-btn-icon flex h-[26px] items-center gap-[2px] px-[8px] text-[12px] disabled:opacity-40"
                      >
                        Next <ChevronRight className="h-[13px] w-[13px]" aria-hidden="true" />
                      </button>
                    </nav>
                  )}
                </section>
              )}

              {chatMatches.length > 0 && (
                <section aria-label="Chats" className="mb-[12px]">
                  <h3
                    className="font-mono-code mb-[6px] px-[4px] text-[10px] leading-[16px] tracking-[0.16em] uppercase"
                    style={{ color: "var(--muted)" }}
                  >
                    Chats · {chatMatches.length}
                  </h3>
                  <ul className="flex flex-col gap-[4px]">
                    {chatMatches.map((c) => (
                      <li key={c.id}>
                        <button
                          type="button"
                          onClick={() => {
                            setActiveConversation(c.id);
                            onClose();
                          }}
                          data-testid="local-search-chat"
                          className="flex w-full items-center gap-[8px] rounded-[var(--radius-control)] px-[10px] py-[7px] text-left hover:bg-[var(--surface-hover)] focus-visible:bg-[var(--surface-hover)] focus-visible:outline-none"
                        >
                          <MessageSquare className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} style={{ color: "var(--ink-secondary)" }} aria-hidden="true" />
                          <span className="min-w-0 flex-1 truncate text-[13px]" style={{ color: "var(--ink)" }}>{c.title}</span>
                          <span className="font-mono-code shrink-0 text-[10.5px]" style={{ color: "var(--muted)" }}>
                            {formatSearchHitDate(c.updated_at)}
                          </span>
                        </button>
                      </li>
                    ))}
                  </ul>
                </section>
              )}

              {artifactMatches.length > 0 && (
                <section aria-label="Files">
                  <h3
                    className="font-mono-code mb-[6px] px-[4px] text-[10px] leading-[16px] tracking-[0.16em] uppercase"
                    style={{ color: "var(--muted)" }}
                  >
                    Files · {artifactMatches.length}
                  </h3>
                  <ul className="flex flex-col gap-[4px]">
                    {artifactMatches.map((a) => (
                      <li key={a.id}>
                        <button
                          type="button"
                          onClick={() => {
                            openArtifact(a.id);
                            onClose();
                          }}
                          data-testid="local-search-file"
                          className="flex w-full items-center gap-[8px] rounded-[var(--radius-control)] px-[10px] py-[7px] text-left hover:bg-[var(--surface-hover)] focus-visible:bg-[var(--surface-hover)] focus-visible:outline-none"
                        >
                          <FileText className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} style={{ color: "var(--ink-secondary)" }} aria-hidden="true" />
                          <span className="min-w-0 flex-1 truncate text-[13px]" style={{ color: "var(--ink)" }}>{a.title}</span>
                          <span className="font-mono-code shrink-0 text-[10.5px]" style={{ color: "var(--muted)" }}>
                            {a.kind} · {formatSearchHitDate(a.updated_at)}
                          </span>
                        </button>
                      </li>
                    ))}
                  </ul>
                </section>
              )}
            </>
          )}
        </div>

        <div
          className="flex h-[30px] shrink-0 items-center gap-[8px] px-[12px] text-[11px]"
          style={{ borderTop: "1px solid var(--border)", backgroundColor: "var(--bg-elevated)", color: "var(--muted)" }}
        >
          <X className="h-[11px] w-[11px]" aria-hidden="true" />
          <span>Enter a passage to jump straight to the exact message. Ctrl+K opens the command palette.</span>
        </div>
      </div>
    </div>
  );
};
