import React, { useEffect, useRef, useState } from "react";
import { useEditor, EditorContent } from "@tiptap/react";
import { Node as TiptapNode, getHTMLFromFragment, mergeAttributes } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import Placeholder from "@tiptap/extension-placeholder";
import Highlight from "@tiptap/extension-highlight";
import Underline from "@tiptap/extension-underline";
import {
  FileText,
  ChevronDown,
  MessageSquarePlus,
  History,
  Download,
  ExternalLink,
  Copy,
  Trash2,
  Maximize2,
  Minimize2,
  X,
  Bold,
  Italic,
  Heading1,
  Heading2,
  List,
  Quote,
  PenLine,
  Check,
  RotateCcw,
  Send,
  MoreHorizontal,
} from "lucide-react";
import type { Node as ProseMirrorNode, Schema } from "@tiptap/pm/model";
import { useKotobaStore } from "../../../lib/store";
import type { Artifact, ExportResult } from "../../../lib/types";
import { openPathInDefaultApp } from "../../../lib/ipc";
import { AgentCursorOverlay } from "../../../components/AgentCursorOverlay";
import { ConfirmDeleteButton } from "../../../components/ConfirmDeleteButton";
import { useMenuKeyboard } from "../../../app/useMenuKeyboard";

type EditorMode = "editing" | "suggesting" | "viewing";

interface ExportToast {
  message: string;
  path?: string;
}

/** Last path segment of an exported file, for the toast label. */
function exportFileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

/**
 * Lightweight image node so agent-created documents keep their figures.
 * `@tiptap/extension-image` is not installed, so this declares just the
 * `src`/`alt` attributes we accept and renders them inline.
 */
const ImageNode = TiptapNode.create({
  name: "image",
  group: "block",
  inline: false,
  draggable: true,
  atom: true,
  addAttributes() {
    return {
      src: { default: null },
      alt: { default: null },
    };
  },
  parseHTML() {
    return [{ tag: "img[src]" }];
  },
  renderHTML({ HTMLAttributes }) {
    // Never let a null attribute reach the DOM as `alt="null"`, which screen
    // readers would announce verbatim.
    const attributes = Object.fromEntries(
      Object.entries(HTMLAttributes).filter(([, value]) => value !== null && value !== undefined),
    );
    return [
      "img",
      mergeAttributes(attributes, {
        style:
          "display:block;max-width:100%;height:auto;border-radius:8px;margin:12px 0;",
        loading: "lazy",
      }),
    ];
  },
});

function extractHtmlFromContentJson(contentJson: string): string {
  if (!contentJson) return "";
  try {
    const parsed = JSON.parse(contentJson) as { html?: string; content?: string };
    if (typeof parsed.html === "string") return parsed.html;
    if (typeof parsed.content === "string") return parsed.content;
    return "";
  } catch {
    return contentJson;
  }
}

interface DocsStudioProps {
  artifact: Artifact;
  fullscreen: boolean;
  onToggleFullscreen: () => void;
  onClose: () => void;
}

export const DocsStudio: React.FC<DocsStudioProps> = ({
  artifact,
  fullscreen,
  onToggleFullscreen,
  onClose,
}) => {
  const artifactComments = useKotobaStore((s) => s.artifactComments);
  const artifactVersions = useKotobaStore((s) => s.artifactVersions);
  const docStream = useKotobaStore((s) => s.docStream);
  const agentActivity = useKotobaStore((s) => s.agentActivity);
  const saveArtifact = useKotobaStore((s) => s.saveArtifact);
  const cloneArtifact = useKotobaStore((s) => s.cloneArtifact);
  const removeArtifact = useKotobaStore((s) => s.removeArtifact);
  const loadArtifactComments = useKotobaStore((s) => s.loadArtifactComments);
  const loadArtifactVersions = useKotobaStore((s) => s.loadArtifactVersions);
  const restoreVersion = useKotobaStore((s) => s.restoreVersion);
  const createComment = useKotobaStore((s) => s.createComment);
  const toggleCommentResolved = useKotobaStore((s) => s.toggleCommentResolved);
  const removeComment = useKotobaStore((s) => s.removeComment);
  const exportCurrentArtifact = useKotobaStore((s) => s.exportCurrentArtifact);
  const exportAndOpenCurrentArtifact = useKotobaStore((s) => s.exportAndOpenCurrentArtifact);
  const previewMode = useKotobaStore((s) => s.previewMode);
  const startDocDraftStream = useKotobaStore((s) => s.startDocDraftStream);

  const [mode, setMode] = useState<EditorMode>("editing");
  const [titleMenuOpen, setTitleMenuOpen] = useState(false);
  const [exportMenuOpen, setExportMenuOpen] = useState(false);
  const [overflowMenuOpen, setOverflowMenuOpen] = useState(false);
  // Title-menu Delete is two-step: first activation arms the item (menu
  // stays open), second deletes. Reset whenever the menu closes.
  const [confirmingTitleDelete, setConfirmingTitleDelete] = useState(false);
  // True while the header itself is narrower than 560px (e.g. an 800×700
  // split view): secondary actions collapse into the overflow menu so the
  // document title always keeps at least 120px of visible width.
  const [isNarrowHeader, setIsNarrowHeader] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [titleDraft, setTitleDraft] = useState(artifact.title);
  const [rightDrawer, setRightDrawer] = useState<"none" | "comments" | "versions">("none");
  const [askOpen, setAskOpen] = useState(false);
  const [askPrompt, setAskPrompt] = useState("");
  // Selection-scoped Ask (#4): the live TipTap selection snapshot.
  const [selText, setSelText] = useState("");
  const [selFrom, setSelFrom] = useState(0);
  const [selTo, setSelTo] = useState(0);
  const [pendingDiff, setPendingDiff] = useState<{
    original: string;
    proposed: string;
    from: number;
    to: number;
  } | null>(null);
  const [commentBody, setCommentBody] = useState("");
  const [commentAnchor, setCommentAnchor] = useState("");
  const [toast, setToast] = useState<ExportToast | null>(null);
  const [paperMode, setPaperMode] = useState(previewMode === "true_paper");
  // A short visual handshake when the agent has just created this document,
  // so a freshly opened artifact still shows live presence.
  const [presencePulse, setPresencePulse] = useState(false);

  const menuRef = useRef<HTMLDivElement | null>(null);
  const titleTriggerRef = useRef<HTMLButtonElement | null>(null);
  const exportMenuRef = useRef<HTMLDivElement | null>(null);
  const exportTriggerRef = useRef<HTMLButtonElement | null>(null);
  const overflowMenuRef = useRef<HTMLDivElement | null>(null);
  const overflowTriggerRef = useRef<HTMLButtonElement | null>(null);
  // APG menu-button behaviour (roving tabindex, arrows/typeahead, focus
  // return) shared with the composer menus. Menus are mutually exclusive.
  const titleMenu = useMenuKeyboard({
    open: titleMenuOpen,
    containerRef: menuRef,
    triggerRef: titleTriggerRef,
    onRequestOpen: () => {
      setTitleMenuOpen(true);
      setExportMenuOpen(false);
      setOverflowMenuOpen(false);
    },
    onRequestClose: () => {
      setTitleMenuOpen(false);
      setConfirmingTitleDelete(false);
    },
  });
  const exportMenu = useMenuKeyboard({
    open: exportMenuOpen,
    containerRef: exportMenuRef,
    triggerRef: exportTriggerRef,
    onRequestOpen: () => {
      setExportMenuOpen(true);
      setTitleMenuOpen(false);
      setOverflowMenuOpen(false);
    },
    onRequestClose: () => setExportMenuOpen(false),
  });
  const overflowMenu = useMenuKeyboard({
    open: overflowMenuOpen,
    containerRef: overflowMenuRef,
    triggerRef: overflowTriggerRef,
    onRequestOpen: () => {
      setOverflowMenuOpen(true);
      setTitleMenuOpen(false);
      setExportMenuOpen(false);
    },
    onRequestClose: () => setOverflowMenuOpen(false),
  });
  const headerRef = useRef<HTMLElement | null>(null);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Newest edit per artifact, waiting out the debounce window. Keyed by id so
  // a timer that fires after the user switched documents still writes the
  // snapshot it captured to the document it belongs to.
  const pendingSnapshotsRef = useRef(new Map<string, { doc: ProseMirrorNode; schema: Schema }>());
  // Last snapshot that failed to write, kept so a retry (next flush) can land it.
  const failedSnapshotsRef = useRef(new Map<string, { doc: ProseMirrorNode; schema: Schema }>());
  const saveErrorsRef = useRef(new Map<string, string>());
  // Serializes writes so "flush then export" can never race a timer-launched save.
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());

  const persistSnapshot = (
    artifactId: string,
    snap: { doc: ProseMirrorNode; schema: Schema },
  ): Promise<void> => {
    const html = getHTMLFromFragment(snap.doc.content, snap.schema);
    const payload = JSON.stringify({ html });
    const next = saveChainRef.current.then(async () => {
      try {
        await saveArtifact(artifactId, { content_json: payload, save_version: false });
        saveErrorsRef.current.delete(artifactId);
        failedSnapshotsRef.current.delete(artifactId);
      } catch (e) {
        // Record instead of rethrowing: the chain must keep accepting writes,
        // and callers decide what to do with a failed flush.
        saveErrorsRef.current.set(artifactId, e instanceof Error ? e.message : String(e));
        failedSnapshotsRef.current.set(artifactId, snap);
      }
    });
    saveChainRef.current = next;
    return next;
  };

  /**
   * Persist every pending edit right now and wait for all queued writes.
   * Exports read the row back from SQLite on the Rust side, so a debounced
   * keystroke that has not landed yet would be exported as stale content.
   */
  const flushPendingSave = async (
    artifactId: string,
  ): Promise<{ ok: boolean; error: string | null }> => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const snap =
      pendingSnapshotsRef.current.get(artifactId) ?? failedSnapshotsRef.current.get(artifactId);
    pendingSnapshotsRef.current.delete(artifactId);
    failedSnapshotsRef.current.delete(artifactId);
    if (snap) await persistSnapshot(artifactId, snap);
    await saveChainRef.current;
    const error = saveErrorsRef.current.get(artifactId) ?? null;
    return { ok: error === null, error };
  };

  // Switching documents with an edit still in the debounce window must not
  // strand it: flush the outgoing document's snapshot immediately.
  const lastArtifactIdRef = useRef(artifact.id);
  useEffect(() => {
    const previousId = lastArtifactIdRef.current;
    if (previousId === artifact.id) return;
    lastArtifactIdRef.current = artifact.id;
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const snap = pendingSnapshotsRef.current.get(previousId);
    pendingSnapshotsRef.current.delete(previousId);
    if (snap) void persistSnapshot(previousId, snap);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [artifact.id]);

  useEffect(() => {
    setPaperMode(previewMode === "true_paper");
  }, [previewMode]);

  // Narrow-pane detection measures the header itself, not the viewport, so
  // an 800×700 split view collapses secondary actions even in a wide window.
  useEffect(() => {
    const el = headerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const measure = () => setIsNarrowHeader(el.getBoundingClientRect().width < 560);
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Widening back past 560px (or switching documents) dismisses the overflow menu.
  useEffect(() => {
    if (!isNarrowHeader) setOverflowMenuOpen(false);
    else setExportMenuOpen(false);
  }, [isNarrowHeader]);

  useEffect(() => {
    setOverflowMenuOpen(false);
  }, [artifact.id]);

  // An armed Delete never survives the menu closing by any route (outside
  // click, Escape, another item, doc switch), so a later re-open cannot
  // delete on the first click.
  useEffect(() => {
    if (!titleMenuOpen) setConfirmingTitleDelete(false);
  }, [titleMenuOpen]);


  const comments = artifactComments[artifact.id] ?? [];
  const versions = artifactVersions[artifact.id] ?? [];
  const isThisDocStreaming = Boolean(
    docStream?.isStreaming && docStream.artifactId === artifact.id,
  );

  const initialHtml = extractHtmlFromContentJson(artifact.content_json);

  const editor = useEditor(
    {
      extensions: [
        StarterKit,
        Underline,
        Highlight.configure({ multicolor: false }),
        Placeholder.configure({
          placeholder: "Start writing, or click Ask Kotoba to draft live…",
        }),
        ImageNode,
      ],
      content: initialHtml,
      editable: mode !== "viewing",
      onUpdate: ({ editor: ed }) => {
        if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
        // Capture the immutable ProseMirror snapshot now, not the HTML:
        // serializing on every transaction is O(doc) per keystroke and all
        // but the last result in a debounce window are discarded. The
        // captured doc/schema stay valid even if hydration (setContent)
        // or unmount/destroy runs before the timer fires, so the timer
        // persists exactly this edit. getHTMLFromFragment is the same
        // serializer TipTap's Editor.getHTML() uses
        // (getHTMLFromFragment(state.doc.content, schema)).
        const snapshotDoc = ed.state.doc;
        const snapshotSchema = ed.schema;
        pendingSnapshotsRef.current.set(artifact.id, {
          doc: snapshotDoc,
          schema: snapshotSchema,
        });
        saveTimerRef.current = setTimeout(() => {
          saveTimerRef.current = null;
          const pending = pendingSnapshotsRef.current.get(artifact.id);
          pendingSnapshotsRef.current.delete(artifact.id);
          if (pending) void persistSnapshot(artifact.id, pending);
        }, 700);
      },
    },
    [artifact.id],
  );

  const hydratedRef = useRef<string | null>(null);
  useEffect(() => {
    if (!editor || editor.isDestroyed || !editor.schema) return;
    const key = `${artifact.id}:${artifact.updated_at}:${artifact.content_json.length}`;
    if (hydratedRef.current === key) return;
    const html = extractHtmlFromContentJson(artifact.content_json);
    try {
      if (html && editor.getHTML() !== html) {
        editor.commands.setContent(html, { emitUpdate: false });
      }
      hydratedRef.current = key;
    } catch {
      // Editor schema/view may still be settling during StrictMode double-mount.
    }
  }, [editor, artifact.id, artifact.content_json, artifact.updated_at]);

  useEffect(() => {
    if (editor && !editor.isDestroyed) {
      editor.setEditable(mode !== "viewing");
    }
  }, [editor, mode]);

  // Track the live TipTap selection (`editor.state.selection`) so the
  // Ask bar can scope itself to the highlighted passage.
  useEffect(() => {
    if (!editor || editor.isDestroyed || !editor.schema) return;
    const syncSelection = () => {
      const sel = editor.state.selection;
      setSelFrom(sel.from);
      setSelTo(sel.to);
      setSelText(sel.empty ? "" : editor.state.doc.textBetween(sel.from, sel.to, " "));
    };
    syncSelection();
    editor.on("selectionUpdate", syncSelection);
    editor.on("update", syncSelection);
    return () => {
      editor.off("selectionUpdate", syncSelection);
      editor.off("update", syncSelection);
    };
  }, [editor]);

  // While a selection-scoped revision is under review, the streamed draft
  // text (when the backend streams one) becomes the proposed revision.
  useEffect(() => {
    if (!pendingDiff || !docStream || docStream.artifactId !== artifact.id) return;
    const streamed = Object.values(docStream.streamedTextBySection).join("\n\n").trim();
    if (streamed && streamed !== pendingDiff.proposed) {
      setPendingDiff((cur) => (cur ? { ...cur, proposed: streamed } : cur));
    }
  }, [docStream, artifact.id, pendingDiff]);

  // A newly agent-created document opens while `agentActivity` is already
  // active, so the overlay is visible from the first frame. Hold a short pulse
  // whenever this artifact newly enters the document lane so the presence mark
  // stays legible even if activity clears immediately afterwards.
  const agentOnThisDoc = agentActivity.active && agentActivity.targetKind === "doc";
  const docVisibleKey = agentOnThisDoc ? artifact.id : null;
  const wasOnDocRef = useRef(false);
  useEffect(() => {
    // Pulse on each fresh entry into this document's agent lane, not on every
    // render while it stays active. The lane leaving the doc re-arms it.
    if (docVisibleKey === null) {
      wasOnDocRef.current = false;
      return;
    }
    if (wasOnDocRef.current) return;
    wasOnDocRef.current = true;
    setPresencePulse(true);
  }, [docVisibleKey]);
  // The pulse owns its own timer so it always expires, even if the agent lane
  // changes again (or clears) before the 2.5s presence window ends.
  useEffect(() => {
    if (!presencePulse) return;
    const timer = setTimeout(() => setPresencePulse(false), 2500);
    return () => clearTimeout(timer);
  }, [presencePulse]);

  useEffect(() => {
    setTitleDraft(artifact.title);
    void loadArtifactComments(artifact.id);
    void loadArtifactVersions(artifact.id);
  }, [artifact.id, artifact.title, loadArtifactComments, loadArtifactVersions]);

  const showToast = (msg: string, path?: string) => {
    setToast({ message: msg, path });
    // Export toasts carry an action, so they stay long enough to be clicked.
    const ttl = path ? 9000 : 3200;
    setTimeout(() => setToast((curr) => (curr?.message === msg ? null : curr)), ttl);
  };

  /** Success toast naming the exported file plus a "Show in folder" action. */
  const showExportToast = (res: ExportResult, message?: string) => {
    showToast(message ?? `Exported ${exportFileName(res.path)}`, res.path);
  };

  const revealInFolder = async (path: string) => {
    const sep = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
    const folder = sep > 0 ? path.slice(0, sep) : path;
    try {
      await openPathInDefaultApp(folder);
    } catch (e) {
      showToast(`Could not open folder: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handleRenameSubmit = async () => {
    const trimmed = titleDraft.trim();
    setRenaming(false);
    if (trimmed && trimmed !== artifact.title) {
      await saveArtifact(artifact.id, { title: trimmed });
      showToast("Document renamed");
    }
  };

  const handleExport = async (format: "docx" | "md" | "pdf" | "html") => {
    setTitleMenuOpen(false);
    setExportMenuOpen(false);
    setOverflowMenuOpen(false);
    // Flush the live editor first: the backend exports the saved row, so an
    // un-flushed keystroke would be silently missing from the file.
    const flush = await flushPendingSave(artifact.id);
    if (!flush.ok) {
      showToast(
        `Export cancelled — saving your latest edits failed${flush.error ? `: ${flush.error}` : "."}`,
      );
      return;
    }
    try {
      const res = await exportCurrentArtifact(format);
      if (res) showExportToast(res);
    } catch (e) {
      showToast(`Export failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handleOpenInWord = async () => {
    setOverflowMenuOpen(false);
    const flush = await flushPendingSave(artifact.id);
    if (!flush.ok) {
      showToast(
        `Open in Word cancelled — saving your latest edits failed${flush.error ? `: ${flush.error}` : "."}`,
      );
      return;
    }
    try {
      const res = await exportAndOpenCurrentArtifact("docx");
      if (res) showExportToast(res, `Opened ${exportFileName(res.path)} in Word`);
    } catch (err) {
      showToast(`Open failed: ${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const handleAddComment = async () => {
    const body = commentBody.trim();
    if (!body) return;
    const anchor =
      commentAnchor.trim() ||
      (editor && !editor.state.selection.empty
        ? editor.state.doc.textBetween(
            editor.state.selection.from,
            editor.state.selection.to,
            " ",
          )
        : "Document note");
    await createComment(artifact.id, anchor, body, "You");
    setCommentBody("");
    setCommentAnchor("");
    showToast("Comment added");
  };

  const handleAskSubmit = async () => {
    const prompt = askPrompt.trim();
    if (!prompt) return;
    // Capture the current TipTap selection at submit time: a non-empty
    // selection scopes this Ask to a diff review instead of a full draft.
    const sel = editor?.state.selection ?? null;
    const liveSelection = Boolean(sel && !sel.empty);
    // Fall back to the tracked snapshot if the live selection collapsed
    // (e.g. focus moved to the Ask input) after the user highlighted text.
    const hasSelection = Boolean(editor && (liveSelection || selText.trim()));
    const from = liveSelection && sel ? sel.from : selFrom;
    const to = liveSelection && sel ? sel.to : selTo;
    const original =
      hasSelection && editor ? editor.state.doc.textBetween(from, to, " ") : "";
    setAskPrompt("");
    setAskOpen(false);
    if (hasSelection) {
      setPendingDiff({ original, proposed: original, from, to });
      await startDocDraftStream(
        artifact.id,
        `Revise the following selected text according to this instruction: ${prompt}\n\n"${original}"`,
      );
    } else {
      await startDocDraftStream(artifact.id, prompt);
    }
  };

  const handleAcceptDiff = () => {
    if (!editor || !pendingDiff) return;
    const docSize = editor.state.doc.content.size;
    const from = Math.min(pendingDiff.from, docSize);
    const to = Math.min(pendingDiff.to, docSize);
    // Only now — after review — replace the selection in TipTap.
    editor
      .chain()
      .focus()
      .setTextSelection({ from, to })
      .insertContent(pendingDiff.proposed)
      .run();
    setPendingDiff(null);
    showToast("Suggestion accepted");
  };

  const handleRejectDiff = () => {
    setPendingDiff(null);
    showToast("Suggestion dismissed");
  };

  const openCommentWithSelection = () => {
    if (editor && !editor.state.selection.empty) {
      const sel = editor.state.doc.textBetween(
        editor.state.selection.from,
        editor.state.selection.to,
        " ",
      );
      setCommentAnchor(sel.slice(0, 140));
    }
    setRightDrawer("comments");
  };

  const unresolvedCount = comments.filter((c) => !c.resolved).length;
  const presenceVisible = isThisDocStreaming || agentOnThisDoc || presencePulse;

  return (
    <section
      aria-label={`Docs Studio — ${artifact.title}`}
      data-testid="docs-studio"
      className="relative flex h-full min-w-0 flex-1 flex-col overflow-hidden"
      style={{ backgroundColor: "var(--bg-elevated)" }}
    >
      {/* Shared 44px Studio Header */}
      <header
        ref={headerRef}
        className="flex h-[44px] shrink-0 items-center justify-between gap-[8px] px-[12px]"
        style={{
          backgroundColor: "var(--surface)",
          borderBottom: "1px solid var(--border)",
        }}
      >
        <div className="relative flex min-w-0 items-center gap-[8px]" ref={menuRef} onBlur={titleMenu.onWrapperBlur}>
          <FileText
            className="h-[18px] w-[18px] shrink-0"
            strokeWidth={1.75}
            style={{ color: "var(--studio-doc)" }}
            aria-hidden="true"
          />

          {renaming ? (
            <input
              type="text"
              value={titleDraft}
              onChange={(e) => setTitleDraft(e.target.value)}
              onBlur={() => void handleRenameSubmit()}
              onKeyDown={(e) => {
                if (e.key === "Enter") void handleRenameSubmit();
                if (e.key === "Escape") {
                  setTitleDraft(artifact.title);
                  setRenaming(false);
                }
              }}
              aria-label="Document title"
              autoFocus
              className="h-[28px] min-w-[120px] rounded-[4px] px-[8px] text-[14px] leading-[20px] font-semibold"
              style={{
                backgroundColor: "var(--bg-elevated)",
                border: "1px solid var(--border-strong)",
                color: "var(--ink)",
              }}
            />
          ) : (
            <button
              type="button"
              ref={titleTriggerRef}
              onClick={titleMenu.onTriggerClick}
              onKeyDown={titleMenu.onTriggerKeyDown}
              aria-label="Document options"
              aria-haspopup="menu"
              aria-expanded={titleMenuOpen}
              aria-controls="docs-title-menu"
              data-testid="doc-title-menu-trigger"
              className="kt-btn-secondary flex h-[28px] min-w-[120px] shrink-0 items-center gap-[4px] px-[6px] text-[14px] leading-[20px] font-semibold"
              style={{ color: "var(--ink)" }}
            >
              <span className="min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">
                {artifact.title}
              </span>
              <ChevronDown
                className="h-[14px] w-[14px] shrink-0"
                strokeWidth={1.75}
                style={{ color: "var(--muted)" }}
                aria-hidden="true"
              />
            </button>
          )}

          {titleMenuOpen && (
            <div
              id="docs-title-menu"
              role="menu"
              aria-label="Document menu"
              onKeyDown={titleMenu.onMenuKeyDown}
              className="absolute left-0 top-[34px] z-40 w-[224px] rounded-[6px] p-[4px]"
              style={{
                backgroundColor: "var(--surface)",
                border: "1px solid var(--border)",
                boxShadow: "var(--shadow-floating)",
              }}
            >
              <div
                className="px-[8px] py-[4px] text-[11px] leading-[16px]"
                style={{ color: "var(--muted)" }}
              >
                Docs · {versions.length || 1} version{versions.length === 1 ? "" : "s"}
              </div>
              <button
                {...titleMenu.getItemProps(0)}
                type="button"
                role="menuitem"
                onClick={() => {
                  setTitleMenuOpen(false);
                  setRenaming(true);
                }}
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                style={{ color: "var(--ink)" }}
              >
                <span>Rename</span>
              </button>
              <button
                {...titleMenu.getItemProps(1)}
                type="button"
                role="menuitem"
                onClick={() => {
                  setTitleMenuOpen(false);
                  setRightDrawer((d) => (d === "comments" ? "none" : "comments"));
                }}
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                style={{ color: "var(--ink)" }}
              >
                <MessageSquarePlus className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--muted)" }} />
                <span>Show all comments</span>
              </button>
              <button
                {...titleMenu.getItemProps(2)}
                type="button"
                role="menuitem"
                onClick={() => {
                  setTitleMenuOpen(false);
                  setRightDrawer((d) => (d === "versions" ? "none" : "versions"));
                }}
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                style={{ color: "var(--ink)" }}
              >
                <History className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--muted)" }} />
                <span>Version history</span>
              </button>

              <div className="my-[4px] h-px" style={{ backgroundColor: "var(--border)" }} />

              <button
                {...titleMenu.getItemProps(3)}
                type="button"
                role="menuitem"
                onClick={() => void handleExport("docx")}
                data-testid="export-docx-btn"
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                style={{ color: "var(--ink)" }}
              >
                <Download className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--studio-doc)" }} />
                <span>Export Word (.docx)</span>
              </button>
              <button
                {...titleMenu.getItemProps(4)}
                type="button"
                role="menuitem"
                onClick={() => void handleExport("md")}
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                style={{ color: "var(--ink)" }}
              >
                <Download className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--muted)" }} />
                <span>Export Markdown (.md)</span>
              </button>
              <button
                {...titleMenu.getItemProps(5)}
                type="button"
                role="menuitem"
                onClick={() => void handleExport("pdf")}
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                style={{ color: "var(--ink)" }}
              >
                <Download className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--muted)" }} />
                <span>Export PDF (.pdf)</span>
              </button>

              <div className="my-[4px] h-px" style={{ backgroundColor: "var(--border)" }} />

              <button
                {...titleMenu.getItemProps(6)}
                type="button"
                role="menuitem"
                onClick={() => {
                  setTitleMenuOpen(false);
                  void cloneArtifact(artifact.id).then(() => showToast("Document duplicated"));
                }}
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--surface-hover)]"
                style={{ color: "var(--ink)" }}
              >
                <Copy className="h-[14px] w-[14px]" strokeWidth={1.75} style={{ color: "var(--muted)" }} />
                <span>Duplicate</span>
              </button>
              <button
                {...titleMenu.getItemProps(7)}
                type="button"
                role="menuitem"
                aria-label={confirmingTitleDelete ? `Confirm delete ${artifact.title}` : "Delete document"}
                onClick={() => {
                  if (!confirmingTitleDelete) {
                    setConfirmingTitleDelete(true);
                    return;
                  }
                  setTitleMenuOpen(false);
                  setConfirmingTitleDelete(false);
                  void removeArtifact(artifact.id);
                }}
                className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[4px] px-[8px] text-left text-[13px] leading-[18px] hover:bg-[var(--danger-bg)]"
                style={{
                  color: "var(--danger)",
                  backgroundColor: confirmingTitleDelete ? "var(--danger-bg)" : undefined,
                  fontWeight: confirmingTitleDelete ? 600 : undefined,
                }}
              >
                <Trash2 className="h-[14px] w-[14px]" strokeWidth={1.75} />
                <span>{confirmingTitleDelete ? "Confirm delete?" : "Delete"}</span>
              </button>
            </div>
          )}
        </div>

        {/* Right Controls */}
        <div className="flex shrink-0 items-center gap-[5px]">
          {/* Narrow pane (<560px): secondary actions collapse into this
              overflow menu so the title keeps ≥120px in split view. */}
          {isNarrowHeader && (
            <div className="relative" ref={overflowMenuRef} onBlur={overflowMenu.onWrapperBlur}>
              <button
                type="button"
                ref={overflowTriggerRef}
                onClick={overflowMenu.onTriggerClick}
                onKeyDown={overflowMenu.onTriggerKeyDown}
                aria-expanded={overflowMenuOpen}
                aria-haspopup="menu"
                aria-controls="docs-overflow-menu"
                aria-label="More document actions"
                data-testid="docs-overflow-menu-btn"
                title="More actions"
                className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
              >
                <MoreHorizontal className="h-4 w-4" strokeWidth={1.75} />
              </button>
              {overflowMenuOpen && (
                <div
                  id="docs-overflow-menu"
                  role="menu"
                  aria-label="More document actions"
                  onKeyDown={overflowMenu.onMenuKeyDown}
                  className="absolute right-0 top-[34px] z-40 w-[224px] rounded-[8px] p-[4px]"
                  style={{
                    backgroundColor: "var(--surface-solid)",
                    border: "1px solid var(--border-strong)",
                    boxShadow: "var(--shadow-floating)",
                  }}
                >
                  <button
                    {...overflowMenu.getItemProps(0)}
                    type="button"
                    role="menuitem"
                    onClick={() => void handleOpenInWord()}
                    data-testid="open-in-word-btn"
                    className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <ExternalLink className="h-[13px] w-[13px]" strokeWidth={1.8} style={{ color: "var(--studio-doc)" }} />
                    <span>Open in Word</span>
                  </button>

                  <div className="my-[4px] h-px" style={{ backgroundColor: "var(--border)" }} />
                  <div
                    className="px-[8px] py-[4px] text-[11px] leading-[16px]"
                    style={{ color: "var(--muted)" }}
                  >
                    Export
                  </div>
                  <button
                    {...overflowMenu.getItemProps(1)}
                    type="button"
                    role="menuitem"
                    onClick={() => void handleExport("docx")}
                    className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <Download className="h-[13px] w-[13px]" style={{ color: "var(--studio-doc)" }} />
                    <span>Word (.docx)</span>
                  </button>
                  <button
                    {...overflowMenu.getItemProps(2)}
                    type="button"
                    role="menuitem"
                    onClick={() => void handleExport("md")}
                    className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <Download className="h-[13px] w-[13px]" style={{ color: "var(--muted)" }} />
                    <span>Markdown (.md)</span>
                  </button>
                  <button
                    {...overflowMenu.getItemProps(3)}
                    type="button"
                    role="menuitem"
                    onClick={() => void handleExport("pdf")}
                    data-testid="export-pdf-btn"
                    className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <Download className="h-[13px] w-[13px]" style={{ color: "var(--muted)" }} />
                    <span>PDF (.pdf)</span>
                  </button>
                  <button
                    {...overflowMenu.getItemProps(4)}
                    type="button"
                    role="menuitem"
                    onClick={() => void handleExport("html")}
                    className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <Download className="h-[13px] w-[13px]" style={{ color: "var(--muted)" }} />
                    <span>Web page (.html)</span>
                  </button>

                  <div className="my-[4px] h-px" style={{ backgroundColor: "var(--border)" }} />
                  <button
                    {...overflowMenu.getItemProps(5)}
                    type="button"
                    role="menuitem"
                    aria-pressed={rightDrawer === "versions"}
                    onClick={() => {
                      setOverflowMenuOpen(false);
                      setRightDrawer((d) => (d === "versions" ? "none" : "versions"));
                    }}
                    className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink)" }}
                  >
                    <History className="h-[13px] w-[13px]" strokeWidth={1.75} style={{ color: "var(--muted)" }} />
                    <span>Version history</span>
                    {rightDrawer === "versions" && (
                      <Check className="ml-auto h-[13px] w-[13px]" strokeWidth={2} style={{ color: "var(--accent)" }} />
                    )}
                  </button>
                </div>
              )}
            </div>
          )}

          {!isNarrowHeader && (
          <button
            type="button"
            onClick={() => void handleOpenInWord()}
            data-testid="open-in-word-btn"
            title="Export as .docx and open directly in Microsoft Word / default app"
            className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[9px] text-[12px] leading-[16px] font-medium"
            style={{
              border: "1px solid var(--border-strong)",
              color: "var(--ink)",
            }}
          >
            <ExternalLink className="h-[13px] w-[13px]" strokeWidth={1.8} style={{ color: "var(--studio-doc)" }} />
            <span className="hidden sm:inline">Open in Word</span>
          </button>
          )}

          {!isNarrowHeader && (
          <div className="relative" ref={exportMenuRef} onBlur={exportMenu.onWrapperBlur}>
            <button
              type="button"
              ref={exportTriggerRef}
              onClick={exportMenu.onTriggerClick}
              onKeyDown={exportMenu.onTriggerKeyDown}
              aria-expanded={exportMenuOpen}
              aria-haspopup="menu"
              aria-controls="docs-export-menu"
              data-testid="docs-export-menu-btn"
              title="Export document"
              className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[9px] text-[12px] leading-[16px] font-medium"
              style={{ border: "1px solid var(--border-strong)" }}
            >
              <Download className="h-[13px] w-[13px]" strokeWidth={1.8} style={{ color: "var(--accent)" }} />
              <span>Export</span>
              <ChevronDown className="h-[12px] w-[12px]" strokeWidth={1.75} style={{ color: "var(--muted)" }} />
            </button>
            {exportMenuOpen && (
              <div
                id="docs-export-menu"
                role="menu"
                aria-label="Export document formats"
                onKeyDown={exportMenu.onMenuKeyDown}
                className="absolute right-0 top-[34px] z-40 w-[200px] rounded-[8px] p-[4px]"
                style={{
                  backgroundColor: "var(--surface-solid)",
                  border: "1px solid var(--border-strong)",
                  boxShadow: "var(--shadow-floating)",
                }}
              >
                <button
                  {...exportMenu.getItemProps(0)}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setExportMenuOpen(false);
                    void handleExport("docx");
                  }}
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <Download className="h-[13px] w-[13px]" style={{ color: "var(--studio-doc)" }} />
                  <span>Word (.docx)</span>
                </button>
                <button
                  {...exportMenu.getItemProps(1)}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setExportMenuOpen(false);
                    void handleExport("md");
                  }}
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <Download className="h-[13px] w-[13px]" style={{ color: "var(--muted)" }} />
                  <span>Markdown (.md)</span>
                </button>
                <button
                  {...exportMenu.getItemProps(2)}
                  type="button"
                  role="menuitem"
                  onClick={() => { setExportMenuOpen(false); void handleExport("pdf"); }}
                  data-testid="export-pdf-btn"
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <Download className="h-[13px] w-[13px]" style={{ color: "var(--muted)" }} />
                  <span>PDF (.pdf)</span>
                </button>
                <button
                  {...exportMenu.getItemProps(3)}
                  type="button"
                  role="menuitem"
                  onClick={() => void handleExport("html")}
                  className="kt-transition flex h-[32px] w-full items-center gap-[8px] rounded-[5px] px-[8px] text-left text-[12.5px] font-medium hover:bg-[var(--surface-hover)]"
                  style={{ color: "var(--ink)" }}
                >
                  <Download className="h-[13px] w-[13px]" style={{ color: "var(--muted)" }} />
                  <span>Web page (.html)</span>
                </button>
              </div>
            )}
          </div>
          )}

          <button
            type="button"
            onClick={() =>
              setMode((m) =>
                m === "editing" ? "suggesting" : m === "suggesting" ? "viewing" : "editing",
              )
            }
            aria-label="Switch editor mode"
            className="kt-btn-secondary flex h-[28px] items-center px-[8px] text-[12px] leading-[16px] font-medium"
            style={{ border: "1px solid var(--border)" }}
          >
            <span>{mode.charAt(0).toUpperCase() + mode.slice(1)}</span>
          </button>

          <button
            type="button"
            onClick={() => setRightDrawer((d) => (d === "comments" ? "none" : "comments"))}
            aria-label="Toggle comments panel"
            aria-pressed={rightDrawer === "comments"}
            title="Comments"
            className="kt-btn-icon flex h-[28px] min-w-[28px] items-center justify-center gap-[4px] px-[6px]"
          >
            <MessageSquarePlus className="h-4 w-4" strokeWidth={1.75} />
            {unresolvedCount > 0 && (
              <span
                className="font-mono-code tabular-nums text-[11px] leading-[16px]"
                style={{ color: "var(--accent)" }}
              >
                {unresolvedCount}
              </span>
            )}
          </button>

          {!isNarrowHeader && (
          <button
            type="button"
            onClick={() => setRightDrawer((d) => (d === "versions" ? "none" : "versions"))}
            aria-label="Toggle version history"
            aria-pressed={rightDrawer === "versions"}
            title="Version history"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <History className="h-4 w-4" strokeWidth={1.75} />
          </button>
          )}

          <span
            className="mx-[4px] h-[16px] w-px"
            style={{ backgroundColor: "var(--border)" }}
            aria-hidden="true"
          />

          <button
            type="button"
            onClick={onToggleFullscreen}
            aria-label={fullscreen ? "Exit fullscreen" : "Expand fullscreen"}
            title={fullscreen ? "Exit fullscreen" : "Fullscreen"}
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            {fullscreen ? (
              <Minimize2 className="h-4 w-4" strokeWidth={1.75} />
            ) : (
              <Maximize2 className="h-4 w-4" strokeWidth={1.75} />
            )}
          </button>

          <button
            type="button"
            onClick={onClose}
            aria-label="Close studio pane"
            title="Close"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>
      </header>

      {/* Docked Formatting Ribbon (never overlaps document prose) */}
      <div
        role="toolbar"
        aria-label="Document formatting toolbar"
        data-testid="docs-floating-toolbar"
        className="flex h-[40px] shrink-0 items-center justify-between gap-[8px] px-[12px]"
        style={{
          backgroundColor: "var(--surface)",
          borderBottom: "1px solid var(--border)",
        }}
      >
        <div className="flex items-center gap-[2px] overflow-x-auto">
          <button
            type="button"
            onClick={() => editor?.chain().focus().toggleHeading({ level: 1 }).run()}
            aria-label="Heading 1"
            aria-pressed={Boolean(editor?.isActive("heading", { level: 1 }))}
            title="Heading 1"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <Heading1 className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => editor?.chain().focus().toggleHeading({ level: 2 }).run()}
            aria-label="Heading 2"
            aria-pressed={Boolean(editor?.isActive("heading", { level: 2 }))}
            title="Heading 2"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <Heading2 className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => editor?.chain().focus().toggleBold().run()}
            aria-label="Bold"
            aria-pressed={Boolean(editor?.isActive("bold"))}
            title="Bold"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <Bold className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => editor?.chain().focus().toggleItalic().run()}
            aria-label="Italic"
            aria-pressed={Boolean(editor?.isActive("italic"))}
            title="Italic"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <Italic className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => editor?.chain().focus().toggleBulletList().run()}
            aria-label="Bullet list"
            aria-pressed={Boolean(editor?.isActive("bulletList"))}
            title="Bullet list"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <List className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <button
            type="button"
            onClick={() => editor?.chain().focus().toggleBlockquote().run()}
            aria-label="Blockquote"
            aria-pressed={Boolean(editor?.isActive("blockquote"))}
            title="Blockquote"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <Quote className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <span
            className="mx-[4px] h-[16px] w-px"
            style={{ backgroundColor: "var(--border)" }}
            aria-hidden="true"
          />
          <button
            type="button"
            onClick={openCommentWithSelection}
            aria-label="Add inline comment"
            title="Add comment"
            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
          >
            <MessageSquarePlus className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>

        <div className="flex shrink-0 items-center gap-[6px]">
          {/* Selection badge (ribbon copy, shown while the Ask bar is closed) */}
          {!askOpen && selText.trim() && (
            <span
              data-testid="docs-selection-badge"
              className="flex h-[24px] items-center rounded-[999px] px-[8px] text-[11px] leading-[16px] font-medium"
              style={{
                backgroundColor: "var(--accent-soft)",
                color: "var(--ink)",
                border: "1px solid var(--accent)",
              }}
            >
              Editing selection ({selText.length} chars)
            </span>
          )}
          <button
            type="button"
            onClick={() => setPaperMode((p) => !p)}
            aria-pressed={paperMode}
            data-testid="docs-paper-toggle"
            title={paperMode ? "Switch to the dark sheet matched to your app theme" : "Switch to light print paper"}
            aria-label={paperMode ? "Preview: Paper. Switch to dark sheet" : "Preview: Dark sheet. Switch to paper"}
            className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium"
            style={{ border: "1px solid var(--border)" }}
          >
            <span>{paperMode ? "Paper" : "Dark sheet"}</span>
          </button>

          <button
            type="button"
            onClick={() => setAskOpen((o) => !o)}
            data-testid="docs-ask-assistant"
            className="kt-btn-primary flex h-[28px] shrink-0 items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium"
          >
            <PenLine className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
            <span>Ask Kotoba</span>
          </button>
        </div>
      </div>

      {askOpen && (
        <div
          className="flex shrink-0 items-center gap-[8px] px-[12px] py-[8px]"
          style={{
            backgroundColor: "var(--composer-tools)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          {selText.trim() && (
            <span
              data-testid="docs-selection-badge"
              className="flex h-[24px] shrink-0 items-center rounded-[999px] px-[8px] text-[11px] leading-[16px] font-medium"
              style={{
                backgroundColor: "var(--accent-soft)",
                color: "var(--ink)",
                border: "1px solid var(--accent)",
              }}
            >
              Editing selection ({selText.length} chars)
            </span>
          )}
          <input
            type="text"
            value={askPrompt}
            onChange={(e) => setAskPrompt(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void handleAskSubmit();
              if (e.key === "Escape") setAskOpen(false);
            }}
            placeholder="Ask Assistant to draft or revise this document…"
            aria-label="Ask Assistant instruction"
            data-testid="docs-ask-input"
            autoFocus
            className="kt-field min-w-0 flex-1 text-[13px] leading-[18px]"
          />
          <button
            type="button"
            disabled={!askPrompt.trim()}
            onClick={() => void handleAskSubmit()}
            aria-label="Run assistant draft"
            data-testid="docs-ask-submit"
            className="kt-btn-primary flex h-[34px] w-[34px] shrink-0 items-center justify-center"
          >
            <Send className="h-[14px] w-[14px]" strokeWidth={1.75} />
          </button>
        </div>
      )}

      {/* Selection-scoped Diff / Suggestion bar (#4): review before replacing */}
      {pendingDiff && (
        <div
          data-testid="docs-diff-bar"
          role="region"
          aria-label="Suggested revision"
          className="shrink-0 px-[12px] py-[10px]"
          style={{
            backgroundColor: "var(--surface)",
            borderBottom: "1px solid var(--border)",
          }}
        >
          <div className="flex items-center justify-between gap-[8px]">
            <span className="text-[12px] leading-[16px] font-semibold" style={{ color: "var(--ink)" }}>
              Suggested revision
            </span>
            <div className="flex shrink-0 items-center gap-[6px]">
              <button
                type="button"
                onClick={handleAcceptDiff}
                data-testid="docs-diff-accept"
                className="kt-btn-primary flex h-[28px] items-center gap-[4px] px-[10px] text-[12px] leading-[16px] font-medium"
              >
                <Check className="h-[13px] w-[13px]" strokeWidth={2} />
                Accept
              </button>
              <button
                type="button"
                onClick={handleRejectDiff}
                data-testid="docs-diff-reject"
                className="kt-btn-secondary flex h-[28px] items-center gap-[4px] px-[10px] text-[12px] leading-[16px] font-medium"
                style={{ border: "1px solid var(--border-strong)" }}
              >
                <X className="h-[13px] w-[13px]" strokeWidth={1.75} />
                Reject
              </button>
            </div>
          </div>
          <div className="mt-[8px] grid grid-cols-1 gap-[8px] sm:grid-cols-2">
            <div
              className="rounded-[6px] p-[10px]"
              style={{
                backgroundColor: "var(--bg-elevated)",
                border: "1px solid var(--border)",
              }}
            >
              <div className="mb-[4px] text-[11px] leading-[16px] font-semibold" style={{ color: "var(--muted)" }}>
                Original
              </div>
              <p data-testid="docs-diff-original" className="text-[12.5px] leading-[19px]" style={{ color: "var(--ink-secondary)" }}>
                {pendingDiff.original}
              </p>
            </div>
            <div
              className="rounded-[6px] p-[10px]"
              style={{
                backgroundColor: "var(--presence-soft)",
                border: "1px solid var(--presence)",
              }}
            >
              <div className="mb-[4px] text-[11px] leading-[16px] font-semibold" style={{ color: "var(--presence)" }}>
                Proposed revision
              </div>
              <p data-testid="docs-diff-proposed" className="text-[12.5px] leading-[19px]" style={{ color: "var(--ink)" }}>
                {pendingDiff.proposed || "Drafting revision…"}
              </p>
            </div>
          </div>
        </div>
      )}

      {/* Main Content Area + Optional 272px Drawer */}
      <div className="relative flex min-h-0 flex-1 overflow-hidden">
        <div
          className="min-h-0 flex-1 overflow-y-auto px-[16px] pb-[48px] pt-[20px] sm:px-[32px] sm:pt-[28px]"
          style={{ backgroundColor: "var(--doc-stage)" }}
        >
          {/* Document sheet resting on the dark void stage (or Light Paper when toggled) */}
          <div
            data-testid="docs-sheet"
            data-mode={mode}
            className={`relative mx-auto min-h-[680px] max-w-[740px] rounded-[10px] px-[24px] py-[28px] sm:px-[52px] sm:py-[44px] ${
              paperMode ? "ap-doc-paper" : ""
            }`}
            style={{
              backgroundColor: "var(--surface-solid)",
              // Suggesting mode: crisp 1px dashed cobalt border so suggested
              // edits read as provisional, not committed. No glow, no blur.
              border: mode === "suggesting" ? "1px dashed #1B3B82" : "1px solid var(--border)",
            }}
          >
            {mode === "suggesting" && (
              <div
                data-testid="docs-suggesting-badge"
                role="status"
                className="mb-[14px] inline-flex h-[24px] items-center rounded-[999px] px-[10px] text-[11px] leading-[16px] font-medium"
                style={{
                  backgroundColor: "var(--accent-soft)",
                  color: "var(--ink)",
                  border: "1px solid var(--accent)",
                }}
              >
                Suggesting mode — edits are shown as suggestions
              </div>
            )}
            <AgentCursorOverlay
              active={presenceVisible}
              label={
                isThisDocStreaming && docStream?.activeHeading
                  ? `Drafting ${docStream.activeHeading}…`
                  : agentActivity.label || "Drafting document…"
              }
            />
            {isThisDocStreaming && docStream && (
              <div
                data-testid="ai-doc-streaming"
                className="mb-[20px] rounded-[8px] p-[14px]"
                style={{
                  backgroundColor: "var(--presence-soft)",
                  border: "1px solid var(--presence)",
                }}
              >
                <div
                  className="mb-[8px] text-[12px] leading-[16px] font-semibold"
                  style={{ color: "var(--presence)" }}
                  role="status"
                >
                  Kotoba · Drafting {docStream.activeHeading || "outline"}…
                </div>

                <div className="space-y-[10px]">
                  {docStream.sections.map((sec) => {
                    const streamed = docStream.streamedTextBySection[sec.id];
                    return (
                      <div key={sec.id}>
                        <h3
                          className="font-editorial text-[18px] leading-[24px] font-medium"
                          style={{ color: "var(--ink)" }}
                        >
                          {sec.heading}
                        </h3>
                        {streamed ? (
                          <p
                            className="mt-[4px] text-[13px] leading-[20px]"
                            style={{ color: "var(--ink-secondary)" }}
                          >
                            {streamed}
                          </p>
                        ) : (
                          <p
                            className="mt-[4px] text-[12px] leading-[18px]"
                            style={{ color: "var(--muted)" }}
                          >
                            {sec.placeholder}
                          </p>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            <EditorContent
              editor={editor}
              data-selectable="true"
              className="kotoba-doc-editor"
            />
          </div>
        </div>

        {/* Comments Drawer (272px) */}
        {rightDrawer === "comments" && (
          <aside
            aria-label="Inline comments"
            className="flex w-[272px] shrink-0 flex-col overflow-hidden"
            style={{
              backgroundColor: "var(--surface)",
              borderLeft: "1px solid var(--border)",
            }}
          >
            <div
              className="flex h-[40px] shrink-0 items-center justify-between px-[12px]"
              style={{ borderBottom: "1px solid var(--border)" }}
            >
              <span
                className="text-[12px] leading-[16px] font-semibold"
                style={{ color: "var(--ink)" }}
              >
                Comments ({comments.length})
              </span>
              <button
                type="button"
                onClick={() => setRightDrawer("none")}
                aria-label="Close comments"
                className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
              >
                <X className="h-4 w-4" strokeWidth={1.75} />
              </button>
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto p-[12px]">
              {comments.length === 0 ? (
                <p
                  className="py-[12px] text-[12px] leading-[18px]"
                  style={{ color: "var(--muted)" }}
                >
                  Highlight any passage and leave a note or ask Kotoba to revise it.
                </p>
              ) : (
                <div className="flex flex-col gap-[8px]">
                  {comments.map((c) => (
                    <div
                      key={c.id}
                      className="rounded-[4px] p-[10px]"
                      style={{
                        backgroundColor: "var(--bg-elevated)",
                        border: "1px solid var(--border)",
                      }}
                    >
                      <div
                        className="mb-[6px] border-l-2 pl-[8px] text-[11px] leading-[16px]"
                        style={{ borderColor: "var(--accent)", color: "var(--muted)" }}
                      >
                        “{c.anchor_text}”
                      </div>
                      <p
                        className="text-[12px] leading-[18px]"
                        style={{ color: c.resolved ? "var(--muted)" : "var(--ink)" }}
                      >
                        {c.body}
                      </p>
                      <div className="mt-[8px] flex items-center justify-between gap-[4px]">
                        <button
                          type="button"
                          onClick={() =>
                            void startDocDraftStream(
                              artifact.id,
                              `Revise based on comment on "${c.anchor_text}": ${c.body}`,
                            )
                          }
                          className="kt-btn-secondary flex h-[28px] items-center gap-[4px] px-[8px] text-[11px] leading-[16px] font-medium"
                          style={{ color: "var(--accent)" }}
                        >
                          <PenLine className="h-[12px] w-[12px]" strokeWidth={1.75} />
                          <span>Ask Assistant</span>
                        </button>
                        <div className="flex items-center gap-[2px]">
                          <button
                            type="button"
                            onClick={() => void toggleCommentResolved(c.id, !c.resolved)}
                            aria-label={c.resolved ? "Reopen comment" : "Resolve comment"}
                            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
                            style={{ color: c.resolved ? "var(--success)" : "var(--muted)" }}
                          >
                            <Check className="h-[14px] w-[14px]" strokeWidth={1.75} />
                          </button>
                          <ConfirmDeleteButton
                            ariaLabel="Delete comment"
                            confirmAriaLabel="Confirm delete comment"
                            onConfirm={() => void removeComment(c.id)}
                            iconClassName="h-[14px] w-[14px]"
                            className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
                          />
                        </div>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <div
              className="flex flex-col gap-[8px] p-[12px]"
              style={{ borderTop: "1px solid var(--border)" }}
            >
              {commentAnchor && (
                <div className="truncate text-[11px] leading-[16px]" style={{ color: "var(--muted)" }}>
                  Anchor: “{commentAnchor}”
                </div>
              )}
              <textarea
                rows={2}
                value={commentBody}
                onChange={(e) => setCommentBody(e.target.value)}
                placeholder="Add a comment or revision note…"
                aria-label="New comment"
                className="w-full resize-none rounded-[4px] p-[8px] text-[12px] leading-[18px]"
                style={{
                  backgroundColor: "var(--surface)",
                  border: "1px solid var(--border-strong)",
                  color: "var(--ink)",
                }}
              />
              <button
                type="button"
                disabled={!commentBody.trim()}
                onClick={() => void handleAddComment()}
                className="kt-btn-primary h-[34px] text-[13px] leading-[18px] font-medium"
              >
                Add comment
              </button>
            </div>
          </aside>
        )}

        {/* Version History Drawer (272px) */}
        {rightDrawer === "versions" && (
          <aside
            aria-label="Version history"
            className="flex w-[272px] shrink-0 flex-col overflow-hidden"
            style={{
              backgroundColor: "var(--surface)",
              borderLeft: "1px solid var(--border)",
            }}
          >
            <div
              className="flex h-[40px] shrink-0 items-center justify-between px-[12px]"
              style={{ borderBottom: "1px solid var(--border)" }}
            >
              <span
                className="text-[12px] leading-[16px] font-semibold"
                style={{ color: "var(--ink)" }}
              >
                Version history
              </span>
              <button
                type="button"
                onClick={() => setRightDrawer("none")}
                aria-label="Close version history"
                className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
              >
                <X className="h-4 w-4" strokeWidth={1.75} />
              </button>
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto p-[12px]">
              {versions.length === 0 ? (
                <p
                  className="py-[12px] text-[12px] leading-[18px]"
                  style={{ color: "var(--muted)" }}
                >
                  Snapshots are saved automatically when AI drafts or you save a checkpoint.
                </p>
              ) : (
                <div style={{ borderTop: "1px solid var(--border)" }}>
                  {versions.map((v) => (
                    <div
                      key={v.id}
                      className="flex min-h-[44px] items-center justify-between gap-[8px] py-[6px]"
                      style={{ borderBottom: "1px solid var(--border)" }}
                    >
                      <div>
                        <div
                          className="text-[13px] leading-[18px] font-medium"
                          style={{ color: "var(--ink)" }}
                        >
                          Version {v.version}
                        </div>
                        <div
                          className="font-mono-code tabular-nums text-[11px] leading-[16px]"
                          style={{ color: "var(--muted)" }}
                        >
                          {new Date(v.created_at).toLocaleTimeString([], {
                            hour: "2-digit",
                            minute: "2-digit",
                          })}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() =>
                          void restoreVersion(artifact.id, v.id).then(() =>
                            showToast(`Restored version ${v.version}`),
                          )
                        }
                        aria-label={`Restore version ${v.version}`}
                        className="kt-btn-secondary flex h-[28px] items-center gap-[4px] px-[8px] text-[12px] leading-[16px] font-medium"
                        style={{ border: "1px solid var(--border-strong)" }}
                      >
                        <RotateCcw className="h-[12px] w-[12px]" strokeWidth={1.75} />
                        <span>Restore</span>
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </aside>
        )}

        {/* Toast Notification: 6px radius, 1px rule, 8x12 pad */}
        {toast && (
          <div
            role="status"
            className="pointer-events-none absolute right-[16px] top-[16px] z-40 flex max-w-[420px] items-center gap-[10px] rounded-[6px] px-[12px] py-[8px] text-[12px] leading-[18px] font-medium"
            style={{
              backgroundColor: "var(--surface)",
              border: "1px solid var(--border-strong)",
              color: "var(--ink)",
              boxShadow: "var(--shadow-floating)",
            }}
          >
            <span className="min-w-0 break-all">{toast.message}</span>
            {toast.path && (
              <button
                type="button"
                onClick={() => {
                  if (toast.path) void revealInFolder(toast.path);
                }}
                data-testid="docs-toast-show-in-folder"
                className="kt-btn-secondary pointer-events-auto h-[24px] shrink-0 px-[8px] text-[11px] leading-[16px] font-medium"
                style={{ border: "1px solid var(--border-strong)", color: "var(--ink)" }}
              >
                Show in folder
              </button>
            )}
          </div>
        )}
      </div>
    </section>
  );
};
