import React, { useCallback, useEffect, useRef, useState } from "react";
import { ArrowUp, Check, Copy, Mic, Paperclip, Square, Trash2, X } from "lucide-react";
import { startDictation, type DictationHandle } from "../../lib/voice";
import {
  QUICK_HANDOFF_EVENT,
  QUICK_HANDOFF_STORAGE_KEY,
  addCapturedFiles,
  addCapturedText,
  applyCapturedTextToDraft,
  buildQuickHandoff,
  combineCapturedText,
  getCapturedPreview,
  removeCapturedItem,
  type CapturedItem,
  type QuickHandoffPayload,
} from "../../lib/homeIntent";

export type {
  CapturedFileLike,
  CapturedItem,
  QuickHandoffInput,
  QuickHandoffPayload,
} from "../../lib/homeIntent";
export {
  addCapturedFiles,
  addCapturedText,
  buildQuickHandoff,
  normalizeQuickHandoff,
  removeCapturedItem,
} from "../../lib/homeIntent";

export interface QuickAssistantPanelProps {
  /** When false the panel renders nothing (Escape/focus rules disarm). */
  open?: boolean;
  onClose?: () => void;
  /**
   * Continue in the full workspace with the exact handoff payload. When
   * omitted, the panel dispatches QUICK_HANDOFF_EVENT and stores the
   * payload in sessionStorage for the shell to pick up.
   */
  onContinueInFullWorkspace?: (handoff: QuickHandoffPayload) => void;
  /** Send the quick draft (captured text appended) through the full app. */
  onSend?: (text: string, captured: CapturedItem[]) => void | Promise<void>;
  conversationId?: string | null;
  activeThreadId?: string | null;
  projectId?: string | null;
  modelId?: string | null;
  isStreaming?: boolean;
  deepResearch?: boolean;
  planMode?: boolean;
  /** Latest response shown by the full app, for the explicit Copy button. */
  responseText?: string | null;
  /** Short context line (project · model) rendered without forcing setup. */
  contextLabel?: string | null;
  initialDraft?: string;
  initialSelectionStart?: number | null;
  initialSelectionEnd?: number | null;
  /** Injectable for tests; defaults to the app dictation engine. */
  startDictationImpl?: typeof startDictation;
}

/**
 * Lightweight quick-assistant companion (B01/B02/B03 frontend).
 *
 * Capture rules are strict: the clipboard is read only inside the
 * explicit Paste button handler — there is no background monitoring of
 * the clipboard or screen. Captured text/files stay as previewable,
 * removable items until the user inserts or sends them. Escape dismisses
 * the panel and restores the element that had focus before it opened.
 * "Continue in full workspace" carries the exact conversation, draft,
 * selection, project, model, and streaming state back — it never sends
 * a turn, so nothing is duplicated and no stream is interrupted.
 */
export const QuickAssistantPanel: React.FC<QuickAssistantPanelProps> = ({
  open = true,
  onClose,
  onContinueInFullWorkspace,
  onSend,
  conversationId = null,
  activeThreadId = null,
  projectId = null,
  modelId = null,
  isStreaming = false,
  deepResearch = false,
  planMode = false,
  responseText = null,
  contextLabel = null,
  initialDraft = "",
  initialSelectionStart = null,
  initialSelectionEnd = null,
  startDictationImpl,
}) => {
  const [draft, setDraft] = useState(initialDraft);
  const [captured, setCaptured] = useState<CapturedItem[]>([]);
  const [previewId, setPreviewId] = useState<string | null>(null);
  const [pasteError, setPasteError] = useState<string | null>(null);
  const [sendError, setSendError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [dictating, setDictating] = useState(false);
  const [sending, setSending] = useState(false);

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const priorFocusRef = useRef<Element | null>(null);
  const dictationRef = useRef<DictationHandle | null>(null);
  const dictationBaseRef = useRef("");
  const dictationStartingRef = useRef(false);

  const restorePriorFocus = useCallback(() => {
    const el = priorFocusRef.current;
    if (el instanceof HTMLElement) {
      try {
        el.focus();
      } catch {
        // Element is gone or not focusable — nothing to restore.
      }
    }
  }, []);

  const stopDictation = useCallback(async () => {
    const handle = dictationRef.current;
    dictationRef.current = null;
    setDictating(false);
    if (!handle) return;
    try {
      const result = await handle.stop();
      if (result.mode === "speech-recognition" && result.transcript) {
        const base = dictationBaseRef.current;
        setDraft(base ? `${base} ${result.transcript}` : result.transcript);
      }
    } catch {
      // Stopping dictation is best-effort; the mic tracks die with stop().
    }
  }, []);

  const handleDismiss = useCallback(() => {
    void stopDictation();
    restorePriorFocus();
    onClose?.();
  }, [onClose, restorePriorFocus, stopDictation]);

  // Immediate focus + remember where focus came from (for Escape restore).
  useEffect(() => {
    if (!open) return;
    priorFocusRef.current = document.activeElement;
    const el = textareaRef.current;
    if (!el) return;
    el.focus();
    try {
      const start = initialSelectionStart ?? el.value.length;
      const end = initialSelectionEnd ?? start;
      el.setSelectionRange(start, end);
    } catch {
      // Non-selectable state — caret placement is best-effort.
    }
    // Focus once on open; initial* props are mount-time values by design.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  // Escape dismisses and restores prior focus.
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        handleDismiss();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, handleDismiss]);

  // Release the microphone on unmount.
  useEffect(
    () => () => {
      const handle = dictationRef.current;
      dictationRef.current = null;
      if (handle) void handle.stop().catch(() => {});
    },
    [],
  );

  useEffect(() => {
    setCopied(false);
  }, [responseText]);

  if (!open) return null;

  const handleExplicitPaste = async () => {
    setPasteError(null);
    const clipboard = navigator.clipboard;
    if (!clipboard || typeof clipboard.readText !== "function") {
      setPasteError("Clipboard reading is not available here. Use Ctrl+V in the box instead.");
      return;
    }
    try {
      // The one and only clipboard read: directly inside this click handler.
      const text = await clipboard.readText();
      if (!text.trim()) {
        setPasteError("The clipboard is empty. Copy something first, then press Paste again.");
        return;
      }
      setCaptured((prev) => addCapturedText(prev, text));
    } catch {
      setPasteError("Could not read the clipboard. Check the permission prompt and try again.");
    }
  };

  const handleFiles = (files: FileList | File[] | null) => {
    const list = files ? Array.from(files) : [];
    if (list.length === 0) return;
    setCaptured((prev) => addCapturedFiles(prev, list));
  };

  const handleDrop = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    handleFiles(e.dataTransfer?.files ?? null);
  };

  const handleTextareaPasteFiles = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const pasted: File[] = [];
    for (const item of Array.from(e.clipboardData?.items ?? [])) {
      if (item.kind !== "file") continue;
      const file = item.getAsFile();
      if (file) pasted.push(file);
    }
    if (pasted.length === 0) return;
    e.preventDefault();
    handleFiles(pasted);
  };

  const handleToggleDictation = async () => {
    if (dictationStartingRef.current) return;
    if (dictating) {
      await stopDictation();
      textareaRef.current?.focus();
      return;
    }
    dictationBaseRef.current = draft;
    dictationStartingRef.current = true;
    setSendError(null);
    try {
      const start = startDictationImpl ?? startDictation;
      const handle = await start({
        onTranscript: (finalText, interimText) => {
          const spoken = [finalText, interimText].filter(Boolean).join(" ").trim();
          const base = dictationBaseRef.current;
          setDraft(spoken ? (base ? `${base} ${spoken}` : spoken) : base);
        },
        onError: (message) => {
          dictationRef.current = null;
          setDictating(false);
          setSendError(message);
        },
      });
      dictationRef.current = handle;
      setDictating(true);
      textareaRef.current?.focus();
    } catch (err) {
      setDictating(false);
      setSendError(err instanceof Error ? err.message : "Could not start voice dictation.");
    } finally {
      dictationStartingRef.current = false;
    }
  };

  const buildCurrentHandoff = (): QuickHandoffPayload => {
    const el = textareaRef.current;
    return buildQuickHandoff({
      conversationId,
      draft,
      selectionStart: el ? el.selectionStart : initialSelectionStart,
      selectionEnd: el ? el.selectionEnd : initialSelectionEnd,
      projectId,
      modelId,
      activeThreadId: activeThreadId ?? conversationId,
      isStreaming,
      deepResearch,
      planMode,
      capturedItems: captured,
    });
  };

  const handleContinue = () => {
    const handoff = buildCurrentHandoff();
    void stopDictation();
    if (onContinueInFullWorkspace) {
      onContinueInFullWorkspace(handoff);
      onClose?.();
      return;
    }
    try {
      window.dispatchEvent(new CustomEvent(QUICK_HANDOFF_EVENT, { detail: handoff }));
      window.sessionStorage.setItem(QUICK_HANDOFF_STORAGE_KEY, JSON.stringify(handoff));
    } catch {
      // Event/storage are best-effort fallbacks when no shell handler exists.
    }
    onClose?.();
  };

  const handleSend = async () => {
    if (!onSend || sending) return;
    const combined = applyCapturedTextToDraft(draft, combineCapturedText(captured));
    if (!combined.trim()) return;
    setSending(true);
    setSendError(null);
    try {
      await onSend(combined, captured);
      setDraft("");
      setCaptured([]);
      setPreviewId(null);
      textareaRef.current?.focus();
    } catch (err) {
      setSendError(err instanceof Error ? err.message : "Could not send that yet. Your text is kept.");
    } finally {
      setSending(false);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !(e.nativeEvent as KeyboardEvent).isComposing) {
      e.preventDefault();
      void handleSend();
    }
  };

  const handleCopyResponse = async () => {
    if (!responseText) return;
    try {
      await navigator.clipboard.writeText(responseText);
      setCopied(true);
    } catch {
      setSendError("Could not copy the response. Select the text in the full workspace instead.");
    }
  };

  const combinedPreview = combineCapturedText(captured);

  return (
    <section
      role="dialog"
      aria-label="Quick assistant"
      data-testid="quick-assistant-panel"
      className="ap-glass w-full rounded-[var(--radius-card,11px)] p-[12px]"
      style={{
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-floating)",
        backgroundColor: "var(--surface-solid)",
      }}
      onDragOver={(e) => e.preventDefault()}
      onDrop={handleDrop}
    >
      <div className="flex items-center justify-between gap-[8px]">
        <h2
          className="text-[13px] leading-[18px] font-semibold"
          style={{ color: "var(--ink)" }}
        >
          Quick assistant
        </h2>
        <span className="flex items-center gap-[6px]">
          {contextLabel && (
            <span
              data-testid="quick-context"
              className="max-w-[220px] truncate text-[11.5px] leading-[16px]"
              style={{ color: "var(--muted)" }}
            >
              {contextLabel}
            </span>
          )}
          <button
            type="button"
            onClick={handleDismiss}
            aria-label="Close quick assistant"
            data-testid="quick-close"
            className="kt-btn-secondary flex h-[26px] w-[26px] items-center justify-center rounded-[6px]"
          >
            <X className="h-[14px] w-[14px]" strokeWidth={1.8} aria-hidden="true" />
          </button>
        </span>
      </div>

      <textarea
        ref={textareaRef}
        data-testid="quick-input"
        aria-label="Quick assistant message"
        rows={3}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={handleKeyDown}
        onPaste={handleTextareaPasteFiles}
        placeholder="Ask something quickly…"
        className="mt-[8px] w-full resize-y rounded-[8px] px-[10px] py-[8px] text-[14px] leading-[20px] focus:outline-none"
        style={{
          color: "var(--ink)",
          backgroundColor: "var(--bg)",
          border: "1px solid var(--border)",
        }}
      />

      {captured.length > 0 && (
        <ul data-testid="quick-captured-list" className="mt-[8px] flex flex-col gap-[6px]">
          {captured.map((item) => {
            const preview = getCapturedPreview(item);
            const isPreviewing = previewId === item.id;
            return (
              <li
                key={item.id}
                data-testid="quick-captured-item"
                className="rounded-[8px] px-[10px] py-[6px]"
                style={{
                  border: "1px solid var(--border)",
                  backgroundColor: "var(--surface-2)",
                }}
              >
                <div className="flex items-center justify-between gap-[8px]">
                  <span
                    className="min-w-0 truncate text-[12.5px] leading-[17px] font-medium"
                    style={{ color: "var(--ink)" }}
                  >
                    {preview.label}
                    {item.kind === "text" && preview.charCount > 0
                      ? ` · ${preview.charCount} chars`
                      : ""}
                  </span>
                  <span className="flex shrink-0 items-center gap-[4px]">
                    <button
                      type="button"
                      data-testid="quick-captured-preview-toggle"
                      aria-expanded={isPreviewing}
                      onClick={() => setPreviewId(isPreviewing ? null : item.id)}
                      className="kt-btn-secondary flex h-[24px] items-center rounded-[6px] px-[8px] text-[11.5px] leading-[16px] font-medium"
                    >
                      {isPreviewing ? "Hide" : "Preview"}
                    </button>
                    {item.kind === "text" && (
                      <button
                        type="button"
                        data-testid="quick-captured-insert"
                        onClick={() =>
                          setDraft((prev) =>
                            applyCapturedTextToDraft(prev, item.text ?? ""),
                          )
                        }
                        className="kt-btn-secondary flex h-[24px] items-center rounded-[6px] px-[8px] text-[11.5px] leading-[16px] font-medium"
                      >
                        Insert
                      </button>
                    )}
                    <button
                      type="button"
                      data-testid="quick-captured-remove"
                      aria-label={`Remove ${preview.label}`}
                      onClick={() => {
                        setCaptured((prev) => removeCapturedItem(prev, item.id));
                        setPreviewId((prev) => (prev === item.id ? null : prev));
                      }}
                      className="kt-btn-secondary flex h-[24px] w-[24px] items-center justify-center rounded-[6px]"
                    >
                      <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
                    </button>
                  </span>
                </div>
                {isPreviewing && (
                  <p
                    data-testid="quick-captured-preview"
                    className="mt-[6px] whitespace-pre-wrap break-words text-[12.5px] leading-[18px]"
                    style={{ color: "var(--ink-secondary)" }}
                  >
                    {preview.preview}
                  </p>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {pasteError && (
        <p role="alert" className="mt-[8px] text-[12px] leading-[17px]" style={{ color: "var(--danger)" }}>
          {pasteError}
        </p>
      )}
      {sendError && (
        <p role="alert" className="mt-[8px] text-[12px] leading-[17px]" style={{ color: "var(--danger)" }}>
          {sendError}
        </p>
      )}

      <input
        ref={fileInputRef}
        type="file"
        multiple
        className="hidden"
        aria-hidden="true"
        onChange={(e) => {
          handleFiles(e.target.files);
          e.target.value = "";
        }}
      />

      <div className="mt-[10px] flex flex-wrap items-center gap-[6px]">
        <button
          type="button"
          data-testid="quick-paste"
          onClick={() => void handleExplicitPaste()}
          className="kt-btn-secondary flex h-[30px] items-center gap-[6px] rounded-[7px] px-[10px] text-[12.5px] leading-[16px] font-medium"
        >
          Paste
        </button>
        <button
          type="button"
          data-testid="quick-attach"
          onClick={() => fileInputRef.current?.click()}
          className="kt-btn-secondary flex h-[30px] items-center gap-[6px] rounded-[7px] px-[10px] text-[12.5px] leading-[16px] font-medium"
        >
          <Paperclip className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
          Attach file
        </button>
        <button
          type="button"
          data-testid="quick-dictation"
          aria-pressed={dictating}
          onClick={() => void handleToggleDictation()}
          className="kt-btn-secondary flex h-[30px] items-center gap-[6px] rounded-[7px] px-[10px] text-[12.5px] leading-[16px] font-medium"
        >
          {dictating ? (
            <Square className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
          ) : (
            <Mic className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
          )}
          {dictating ? "Stop" : "Dictate"}
        </button>
        <button
          type="button"
          data-testid="quick-copy-response"
          disabled={!responseText}
          onClick={() => void handleCopyResponse()}
          className="kt-btn-secondary flex h-[30px] items-center gap-[6px] rounded-[7px] px-[10px] text-[12.5px] leading-[16px] font-medium disabled:opacity-50"
          title={responseText ? "Copy the latest response" : "No response to copy yet"}
        >
          {copied ? (
            <Check className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
          ) : (
            <Copy className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
          )}
          {copied ? "Copied" : "Copy response"}
        </button>
        <span className="flex-1" />
        <button
          type="button"
          data-testid="quick-continue-full"
          onClick={handleContinue}
          className="kt-btn-secondary flex h-[30px] items-center rounded-[7px] px-[10px] text-[12.5px] leading-[16px] font-semibold"
        >
          Continue in full workspace
        </button>
        {onSend && (
          <button
            type="button"
            data-testid="quick-send"
            disabled={sending || (!draft.trim() && !combinedPreview)}
            onClick={() => void handleSend()}
            aria-label="Send quick message"
            className="kt-btn-primary flex h-[30px] w-[30px] items-center justify-center rounded-[7px] disabled:opacity-50"
          >
            <ArrowUp className="h-[15px] w-[15px]" strokeWidth={2} aria-hidden="true" />
          </button>
        )}
      </div>
    </section>
  );
};
