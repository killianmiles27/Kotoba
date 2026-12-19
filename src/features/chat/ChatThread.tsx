import React, { useState, useEffect, useRef, memo, useCallback, useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
// KaTeX styles ship with the chat chunk only, so Home cold start never pays for them.
import "katex/dist/katex.min.css";
import { motion, AnimatePresence, MotionConfig, type TargetAndTransition, type Transition } from "framer-motion";
import {
  ChevronDown,
  ChevronLeft,
  ChevronUp,
  ChevronRight,
  Undo2,
  Copy,
  Check,
  ArrowDown,
  RotateCcw,
  WrapText,
  Download,
  GitFork,
  Pencil,
  Search,
  X,
  FileText,
  Presentation,
  Table2,
  Palette,
  PenTool,
} from "lucide-react";
import type { Artifact, Message } from "../../lib/types";
import {
  messageTailKey,
  parseSnapshotPayload,
  useConversationStreamError,
  useConversationStreaming,
  useIsConversationStreaming,
  useKotobaStore,
  type MessageSnapshot,
  type StreamingState,
  type ToolCallRecord,
} from "../../lib/store";
import { openExternalUrl, openPathInDefaultApp } from "../../lib/ipc";
import { KotobaLogo } from "../../theme/KotobaLogo";
import { WidgetRenderer, MermaidBlock } from "../openui/WidgetRenderer";
import {
  analyzeAssistantContent,
  buildCleanCopy,
  buildStudioHandoff,
  type StudioHandoff,
  type StudioHandoffTarget,
} from "../../lib/studioHandoff";

interface ChatThreadProps {
  messages: Message[];
  compact?: boolean;
  /** Opens provider setup from the inline error action. */
  onConnectProvider?: () => void;
}

const ORBIT_EASE: [number, number, number, number] = [0.22, 1, 0.36, 1];

/**
 * Hoisted Framer Motion values. Inline `{ opacity: 1, y: 0 }` literals made
 * every streaming re-render hand Motion a brand-new target object, which it
 * re-diffed (and re-allocated) per commit. These identities are shared by
 * every row and never change.
 */
const FADE_IN_FROM: TargetAndTransition = { opacity: 0, y: 8 };
const FADE_IN_TO: TargetAndTransition = { opacity: 1, y: 0 };
const ROW_TRANSITION: Transition = { duration: 0.22, ease: ORBIT_EASE };
const USER_FADE_IN_FROM: TargetAndTransition = { opacity: 0, y: 6 };
const USER_ROW_TRANSITION: Transition = { duration: 0.2, ease: ORBIT_EASE };

/** Stable empty-artifacts identity so memoized rows never break on render. */
const EMPTY_ARTIFACTS: Artifact[] = [];

/** Minimal attachment shape a user row renders (id + filename). */
interface RowAttachment {
  id: string;
  filename: string;
}

/**
 * Stable empty-attachments identity: user rows with no attachments all share
 * this one array, so memo() is not invalidated by a fresh `[]` (or a fresh
 * `.filter(...)` result) on every streaming render.
 */
const EMPTY_ATTACHMENTS: RowAttachment[] = [];

/** Stable empty-snapshots identity (see EMPTY_ATTACHMENTS). */
const EMPTY_SNAPSHOTS: MessageSnapshot[] = [];

function parseToolCalls(json: string | null): ToolCallRecord[] {
  if (!json) return [];
  try {
    const parsed = JSON.parse(json);
    return Array.isArray(parsed) ? (parsed as ToolCallRecord[]) : [];
  } catch {
    return [];
  }
}

/**
 * Turn a raw provider / stream error into a calm, human-readable line.
 * Providers often embed JSON inside the error string, e.g.
 * `http 403: {"error":{"code":"...","message":"..."}}`. Dumping those
 * braces and quotes to a normal user helps nobody, so extract the clean
 * `message` and add a calm status prefix instead. Errors without embedded
 * JSON are returned unchanged (trimmed).
 */
export function formatFriendlyError(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return raw;
  const start = trimmed.indexOf("{");
  const end = trimmed.lastIndexOf("}");
  if (start === -1 || end <= start) return trimmed;
  const jsonText = trimmed.slice(start, end + 1);
  let message: string | null = null;
  let status: number | null = null;
  let code: string | null = null;
  const pickString = (...values: unknown[]): string | null => {
    for (const value of values) {
      if (typeof value === "string" && value.trim()) return value.trim();
    }
    return null;
  };
  const pickNumber = (...values: unknown[]): number | null => {
    for (const value of values) {
      if (typeof value === "number" && Number.isFinite(value)) return value;
      if (typeof value === "string" && /^\d+$/.test(value.trim())) return Number(value.trim());
    }
    return null;
  };
  try {
    const parsed: unknown = JSON.parse(jsonText);
    if (parsed && typeof parsed === "object") {
      const root = parsed as Record<string, unknown>;
      const errObj =
        root.error && typeof root.error === "object"
          ? (root.error as Record<string, unknown>)
          : null;
      message = pickString(
        errObj?.message,
        root.message,
        typeof root.error === "string" ? root.error : null,
        root.msg,
        root.detail,
        errObj?.msg,
      );
      status = pickNumber(
        errObj?.status,
        errObj?.status_code,
        errObj?.statusCode,
        root.status,
        root.status_code,
        root.statusCode,
        errObj?.code,
        root.code,
      );
      code = pickString(errObj?.code, root.code);
      if (status === null && code && /^\d{3}$/.test(code)) status = Number(code);
    }
  } catch {
    // Unparsable JSON: fall through to the regex extraction below.
  }
  if (!message) {
    const match = jsonText.match(/"message"\s*:\s*"((?:\\.|[^"\\])*)"/);
    if (match) {
      try {
        message = JSON.parse(`"${match[1]}"`) as string;
      } catch {
        message = match[1];
      }
    }
  }
  if (!message) {
    // Tolerate unquoted keys/values, e.g. {error:{code:403,message:Denied}}
    const loose = jsonText.match(/message\s*:\s*"?([^"},]+)/);
    if (loose) message = loose[1].trim().replace(/^"|"$/g, "");
  }
  if (!message) return trimmed;
  if (status === null) {
    const prefixMatch = trimmed.slice(0, start).match(/\b(\d{3})\b/);
    if (prefixMatch) status = Number(prefixMatch[1]);
  }
  if (status !== null && (status < 100 || status > 599)) status = null;
  let prefix = "";
  if (status === 429) prefix = "Rate limited (429): ";
  else if (status !== null && status >= 400 && status < 500) prefix = `Request declined (${status}): `;
  else if (status !== null && status >= 500) prefix = `The provider had a problem (${status}): `;
  const clean = message.trim();
  return prefix ? `${prefix}${clean}` : clean;
}

/** Provider/model failures are the ones an inline "Connect an AI" fixes. */
function needsProviderSetup(raw: string): boolean {
  const text = raw.toLowerCase();
  return text.includes("provider") || text.includes("model");
}

/**
 * Calm Wren "ink pulse": a 2px hairline rule with one slow cobalt sweep.
 * Replaces the ASCII strata wave — no glyph flicker, no neon, no per-frame
 * React state (the animation is pure CSS, so streaming costs zero renders
 * here).
 */
const StreamPulse: React.FC<{ width?: number; label?: string }> = ({
  width = 34,
  label = "Generating",
}) => (
  <span
    className="kt-stream-rule inline-block shrink-0 rounded-full align-middle"
    style={{ width }}
    role="separator"
    aria-label={label}
  />
);

/**
 * Internal prompt tags that Kotoba prepends to a user turn. They are transport
 * detail, never something a person typed, so the bubble renders them as clean
 * chips instead of raw `[PLAN_MODE]` text.
 */
const MODE_TAG_PATTERNS: { pattern: RegExp; label: string }[] = [
  { pattern: /^\[PLAN_MODE\]\s*\n?/, label: "Plan" },
  {
    pattern: /^\[Deep Research Mode:[^\]]*\]\s*/,
    label: "Deep research",
  },
];

export function splitModeTags(content: string): { tags: string[]; body: string } {
  let body = content ?? "";
  const tags: string[] = [];
  let changed = true;
  while (changed) {
    changed = false;
    for (const { pattern, label } of MODE_TAG_PATTERNS) {
      if (pattern.test(body)) {
        body = body.replace(pattern, "");
        if (!tags.includes(label)) tags.push(label);
        changed = true;
      }
    }
  }
  return { tags, body: body.trim() };
}

function friendlyToolActivity(name: string): string {
  const n = name.toLowerCase();
  if (n === "web_search") return "Searching the web…";
  if (n === "deep_research") return "Researching across multiple sources…";
  if (n === "read_urls_batch" || n === "fetch_page_markdown") return "Reading web pages…";
  if (n.startsWith("browser_")) return "Browsing a webpage…";
  if (n === "create_doc" || n === "update_doc") return "Writing your document…";
  if (n === "create_slides" || n === "update_slides") return "Building your presentation…";
  if (n === "create_sheet" || n === "update_sheet") return "Building your spreadsheet…";
  if (n === "create_design" || n === "update_design") return "Designing your layout…";
  if (n === "execute_code") return "Running calculations…";
  if (n === "export_artifact") return "Exporting your file…";
  if (n === "search_knowledge" || n.startsWith("fs_")) return "Reading project files…";
  if (n.startsWith("mcp__")) return "Using connected tool…";
  return `Running ${name.replace(/_/g, " ")}…`;
}

/**
 * Count whitespace-separated words without allocating.
 *
 * The live thinking drawer renders ~30x/second while a model reasons, and
 * `text.trim().split(/\s+/).length` allocated one string per word of a
 * growing buffer on every one of those renders. This single pass over the
 * already-live string is allocation-free.
 */
function countWords(text: string): number {
  let words = 0;
  let inWord = false;
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    const space =
      code === 32 || code === 10 || code === 9 || code === 13 || code === 12;
    if (space) {
      inWord = false;
    } else if (!inWord) {
      inWord = true;
      words += 1;
    }
  }
  return words;
}

function formatElapsedSeconds(secs: number): string {
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}m ${s.toString().padStart(2, "0")}s`;
}

/**
 * Live activity pill shown while Kotoba is working (waking Local AI, thinking,
 * searching, running tools, or drafting a document) with a ticking clock so
 * slower local models never feel stalled.
 */
const LiveActivityPill: React.FC<{
  thinking: string;
  toolCalls: ToolCallRecord[];
  hasText: boolean;
}> = ({ thinking, toolCalls, hasText }) => {
  const agentStatus = useKotobaStore((s) => s.agentStatus);
  const [elapsed, setElapsed] = useState(0);

  useEffect(() => {
    const started = Date.now();
    const id = window.setInterval(() => {
      setElapsed(Math.max(0, Math.floor((Date.now() - started) / 1000)));
    }, 1000);
    return () => window.clearInterval(id);
  }, []);

  const runningToolIdx = (() => {
    for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
      if (toolCalls[i].result_summary === null) return i;
    }
    return -1;
  })();
  const runningTool = runningToolIdx >= 0 ? toolCalls[runningToolIdx] : undefined;
  const thinkingWords = countWords(thinking);

  let label = "Working on your response…";
  if (agentStatus) {
    label = agentStatus;
  } else if (runningTool) {
    label = friendlyToolActivity(runningTool.name);
  } else if (thinkingWords > 0 && !hasText) {
    label = `Thinking… (${thinkingWords} words)`;
  } else if (toolCalls.length > 0 && !hasText) {
    label = "Synthesizing findings & writing…";
  } else if (!hasText && elapsed >= 5) {
    label = "Still working — preparing your response…";
  }

  return (
    <div
      data-testid="live-activity-pill"
      role="status"
      aria-live="polite"
      className="mt-[6px] inline-flex items-center gap-[8px] rounded-[8px] px-[10px] py-[6px] text-[12px] leading-[16px]"
      style={{
        backgroundColor: "var(--bg-elevated)",
        border: "1px solid var(--border)",
        color: "var(--ink-secondary)",
      }}
    >
      <span
        className="h-[7px] w-[7px] shrink-0 animate-pulse rounded-full"
        style={{ backgroundColor: "var(--accent)" }}
        aria-hidden="true"
      />
      <span className="font-medium">{label}</span>
      {elapsed >= 1 && (
        <span
          className="font-mono-code tabular-nums text-[11px]"
          style={{ color: "var(--muted)" }}
        >
          {formatElapsedSeconds(elapsed)}
        </span>
      )}
    </div>
  );
};

const ThinkingDisclosure: React.FC<{ thinking: string; live?: boolean }> = ({
  thinking,
  live,
}) => {
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (!live) {
      setOpen(false);
    }
  }, [live]);

  const wordCount = countWords(thinking);

  return (
    <div className="mb-[10px]">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
        className="kt-transition inline-flex h-[26px] items-center gap-[6px] rounded-[6px] px-[8px] text-left text-[12px] leading-[16px] font-medium hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]"
        style={{ color: "var(--muted)" }}
      >
        {open ? (
          <ChevronDown className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} aria-hidden="true" />
        ) : (
          <ChevronRight className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} aria-hidden="true" />
        )}
        <span className="font-mono-code text-[11.5px]">
          {live ? "reasoning" : "thought process"}
        </span>
        {live ? (
          <StreamPulse width={26} />
        ) : wordCount > 0 ? (
          <span className="font-mono-code tabular-nums text-[11px]" style={{ color: "var(--muted)" }}>
            · {wordCount}w
          </span>
        ) : null}
      </button>
      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: "auto", opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.2, ease: ORBIT_EASE }}
            className="overflow-hidden"
          >
            <div
              data-selectable="true"
              className="ml-[12px] mt-[6px] max-h-[220px] overflow-y-auto border-l pl-[12px] text-[12.5px] leading-[19px] whitespace-pre-wrap"
              style={{
                borderColor: "var(--border-strong)",
                color: "var(--muted)",
              }}
            >
              {thinking}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
};

const ToolCallsDisclosure: React.FC<{ toolCalls: ToolCallRecord[]; live?: boolean }> = ({
  toolCalls,
  live,
}) => {
  const [open, setOpen] = useState(false);
  const [expandedToolId, setExpandedToolId] = useState<string | null>(null);

  if (toolCalls.length === 0) return null;
  const activeTool = live ? toolCalls[toolCalls.length - 1] : null;

  return (
    <div className="mb-[10px]">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
        className="kt-transition inline-flex h-[26px] items-center gap-[6px] rounded-[6px] px-[8px] text-left text-[12px] leading-[16px] font-medium hover:bg-[var(--surface-hover)] hover:text-[var(--ink)]"
        style={{ color: "var(--ink-secondary)" }}
      >
        {open ? (
          <ChevronDown className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} aria-hidden="true" />
        ) : (
          <ChevronRight className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} aria-hidden="true" />
        )}
        <span className="font-mono-code text-[11.5px]">
          {live && activeTool
            ? `running ${activeTool.name}`
            : `used ${toolCalls.length} tool${toolCalls.length === 1 ? "" : "s"}`}
        </span>
        {live && <StreamPulse />}
      </button>
      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: "auto", opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: 0.2, ease: ORBIT_EASE }}
            className="overflow-hidden"
          >
            <div
              className="ml-[12px] mt-[6px] flex flex-col gap-[4px] border-l pl-[12px]"
              style={{ borderColor: "var(--border-strong)" }}
            >
              {toolCalls.map((tc) => {
                const isExpanded = expandedToolId === tc.tool_call_id;
                return (
                  <div key={tc.tool_call_id} className="flex flex-col">
                    <button
                      type="button"
                      onClick={() => setExpandedToolId(isExpanded ? null : tc.tool_call_id)}
                      aria-expanded={isExpanded}
                      className="kt-transition flex min-h-[26px] w-full items-center gap-[6px] rounded-[6px] px-[6px] text-left text-[12px] leading-[16px] hover:bg-[var(--surface-hover)]"
                    >
                      {isExpanded ? (
                        <ChevronDown className="h-[12px] w-[12px] shrink-0" style={{ color: "var(--muted)" }} />
                      ) : (
                        <ChevronRight className="h-[12px] w-[12px] shrink-0" style={{ color: "var(--muted)" }} />
                      )}
                      <span className="font-mono-code shrink-0 font-medium" style={{ color: "var(--ink)" }}>
                        {tc.name}
                      </span>
                      {tc.result_summary && (
                        <span className="min-w-0 flex-1 truncate" style={{ color: "var(--muted)" }}>
                          — {tc.result_summary}
                        </span>
                      )}
                    </button>
                    {isExpanded && (tc.args_json || tc.result_summary) && (
                      <pre
                        data-selectable="true"
                        className="font-mono-code mb-[4px] ml-[18px] mt-[2px] max-h-[180px] overflow-auto rounded-[6px] p-[8px] text-[11px] leading-[16px] whitespace-pre-wrap break-words"
                        style={{
                          backgroundColor: "var(--code-bg)",
                          border: "1px solid var(--border)",
                          color: "var(--ink-secondary)",
                        }}
                      >
                        {tc.result_summary || tc.args_json}
                      </pre>
                    )}
                  </div>
                );
              })}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
};

const CodeBlock: React.FC<{ language: string; code: string; children: React.ReactNode }> = ({
  language,
  code,
  children,
}) => {
  const [copied, setCopied] = useState(false);
  const [wrapped, setWrapped] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // ignore clipboard errors
    }
  };

  return (
    <div
      className="my-[16px] overflow-hidden rounded-[10px]"
      style={{
        backgroundColor: "var(--code-bg)",
        border: "1px solid var(--border)",
        boxShadow: "var(--shadow-sheet)",
      }}
    >
      <div
        className="flex h-[32px] items-center justify-between gap-[8px] pl-[12px] pr-[6px]"
        style={{
          backgroundColor: "var(--surface-solid)",
          borderBottom: "1px solid var(--border)",
        }}
      >
        <span className="flex min-w-0 items-center gap-[7px]">
          <span
            className="h-[2px] w-[12px] shrink-0 rounded-full"
            style={{ backgroundColor: "var(--accent)" }}
            aria-hidden="true"
          />
          <span
            className="font-mono-code truncate text-[11px] leading-[16px] tracking-[0.02em]"
            style={{ color: "var(--muted)" }}
          >
            {language || "text"}
          </span>
        </span>
        <span className="flex shrink-0 items-center gap-[2px]">
          <button
            type="button"
            onClick={() => setWrapped((w) => !w)}
            aria-label={wrapped ? "Disable code line wrap" : "Enable code line wrap"}
            aria-pressed={wrapped}
            title={wrapped ? "Disable line wrap" : "Wrap long lines"}
            data-testid="code-wrap-toggle"
            className="kt-btn-secondary flex h-[24px] items-center gap-[4px] px-[6px] text-[11px] leading-[16px] font-medium"
            style={{ color: wrapped ? "var(--accent)" : undefined }}
          >
            <WrapText className="h-[12px] w-[12px]" strokeWidth={1.8} />
            <span>Wrap</span>
          </button>
          <button
            type="button"
            onClick={() => void handleCopy()}
            aria-label={copied ? "Code copied" : "Copy code"}
            className="kt-btn-secondary flex h-[24px] items-center gap-[4px] px-[6px] text-[11px] leading-[16px] font-medium"
          >
            {copied ? (
              <>
                <Check className="h-[12px] w-[12px]" style={{ color: "var(--presence-mint)" }} />
                <span style={{ color: "var(--presence-mint)" }}>Copied</span>
              </>
            ) : (
              <>
                <Copy className="h-[12px] w-[12px]" strokeWidth={1.8} />
                <span>Copy</span>
              </>
            )}
          </button>
        </span>
      </div>
      <pre
        className={`font-mono-code p-[14px] text-[13px] leading-[20.5px] ${
          wrapped ? "whitespace-pre-wrap break-words" : "overflow-x-auto"
        }`}
      >
        {children}
      </pre>
    </div>
  );
};

function isNumericCell(children: React.ReactNode): boolean {
  if (typeof children === "number") return true;
  if (Array.isArray(children)) {
    const parts = children.filter((c) => c !== null && c !== undefined);
    return parts.length === 1 && isNumericCell(parts[0] as React.ReactNode);
  }
  if (typeof children !== "string") return false;
  const text = children.trim();
  return text !== "" && /^[-+]?[$€£¥]?[\d,]+(\.\d+)?%?$/.test(text);
}

/**
 * Markdown (remark-gfm + remark-math + rehype-katex) cost is super-linear in
 * response length, so re-parsing the whole growing response on every rAF
 * store flush dominates live-stream frame time. While streaming we flip the
 * rendered snapshot at most every 120ms (~8fps — still continuously readable)
 * instead of ~60fps, and flush the exact final text synchronously when the
 * stream ends. Committed renders are never throttled, so the final markdown
 * and widget output is byte-for-byte the full response. Selection, find, and
 * offscreen scroll anchoring are untouched: the thread still receives every
 * raw delta for scroll decisions, only the parse is throttled.
 */
const STREAMING_MARKDOWN_INTERVAL_MS = 120;

function useThrottledStreamingContent(content: string, streaming: boolean): string {
  const [rendered, setRendered] = useState(content);
  const latestRef = useRef(content);
  const renderedRef = useRef(content);
  latestRef.current = content;

  const apply = useCallback((value: string) => {
    if (renderedRef.current === value) return;
    renderedRef.current = value;
    setRendered(value);
  }, []);

  useEffect(() => {
    if (!streaming) return;
    // First chunk paints immediately; later snapshots follow the interval.
    apply(latestRef.current);
    const id = window.setInterval(() => {
      apply(latestRef.current);
    }, STREAMING_MARKDOWN_INTERVAL_MS);
    return () => window.clearInterval(id);
  }, [streaming, apply]);

  // Committed path returns the raw final text synchronously (no state tick),
  // so completion/cancellation never renders a stale throttled snapshot.
  if (!streaming) {
    renderedRef.current = content;
    return content;
  }
  return rendered;
}

/**
 * Return the canonical http(s) URL for a rendered answer link, or null when
 * the href is relative, non-http, or not safe to hand to the OS. Tauri denies
 * `target="_blank"` window requests by default, so http(s) links must be
 * routed through the native opener on click instead of left to the webview.
 */
function sanitizeExternalHttpUrl(raw: string | undefined): string | null {
  const trimmed = raw?.trim();
  if (!trimmed || !/^https?:\/\//i.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    if (!parsed.hostname) return null;
    if (parsed.username || parsed.password) return null;
    return parsed.href;
  } catch {
    return null;
  }
}

const REMARK_PLUGINS = [remarkGfm, remarkMath];
const REHYPE_PLUGINS = [rehypeKatex];

/**
 * True while the markdown being rendered below is still growing.
 *
 * Two block types are expensive enough that a half-written source must not
 * reach them: Mermaid re-runs graph layout + SVG serialisation on every code
 * change (≈100ms+ per pass), and a chart/widget re-validates and re-mounts its
 * whole tree. While a turn streams, both render as ordinary code blocks; the
 * moment the turn completes, the final source renders once as a real diagram
 * or widget. The user still sees the source live, so nothing disappears.
 */
const MarkdownStreamingContext = React.createContext(false);

/**
 * react-markdown component map, hoisted to module scope. Every renderer
 * closes over only module-level helpers/components (never RichMarkdown
 * props), so one stable identity serves every render: react-markdown no
 * longer rebuilds its remark/rehype pipeline and component map on every
 * streaming flush.
 */
const MARKDOWN_COMPONENTS: Components = {
  h1: ({ children }) => (
    <h1 className="mb-[10px] mt-[26px] text-[22px] leading-[29px] font-semibold tracking-[-0.02em] first:mt-0">
      {children}
    </h1>
  ),
  h2: ({ children }) => (
    <h2 className="mb-[8px] mt-[24px] text-[18px] leading-[25px] font-semibold tracking-[-0.012em] first:mt-0">
      {children}
    </h2>
  ),
  h3: ({ children }) => (
    <h3 className="mb-[6px] mt-[20px] text-[15.5px] leading-[22px] font-semibold tracking-[-0.005em] first:mt-0">
      {children}
    </h3>
  ),
  h4: ({ children }) => (
    <h4
      className="font-mono-code mb-[6px] mt-[18px] text-[11.5px] leading-[16px] font-semibold uppercase tracking-[0.08em] first:mt-0"
      style={{ color: "var(--ink-secondary)" }}
    >
      {children}
    </h4>
  ),
  p: ({ children }) => <p className="mb-[14px] last:mb-0">{children}</p>,
  strong: ({ children }) => <strong className="font-semibold">{children}</strong>,
  a: ({ href, children }) => {
    const isLocalFile = Boolean(
      href && (/^[a-zA-Z]:[\\/]/.test(href) || href.startsWith("file://") || href.startsWith("/Users/")),
    );
    const externalUrl = isLocalFile ? null : sanitizeExternalHttpUrl(href);
    // Malformed http(s) hrefs (embedded credentials, control chars)
    // are still intercepted so they can never reach a webview window.
    const looksExternal = Boolean(href && /^https?:\/\//i.test(href.trim()));
    const interceptClick = Boolean(isLocalFile || externalUrl || looksExternal);
    return (
      <a
        href={href}
        target={interceptClick ? undefined : "_blank"}
        rel={interceptClick ? undefined : "noreferrer"}
        onClick={
          interceptClick
            ? (e) => {
                e.preventDefault();
                if (isLocalFile && href) {
                  const cleanPath = href.replace(/^file:\/\/\/?/i, "");
                  void openPathInDefaultApp(decodeURIComponent(cleanPath));
                } else if (externalUrl) {
                  void openExternalUrl(externalUrl).catch(() => undefined);
                }
              }
            : undefined
        }
        className="underline decoration-[1px] underline-offset-[3px] transition-colors hover:decoration-2"
        style={{ color: "var(--accent)" }}
      >
        {children}
      </a>
    );
  },
  hr: () => (
    <hr
      className="my-[22px] h-px w-full border-0"
      style={{
        background:
          "linear-gradient(to right, transparent, var(--border-strong) 18%, var(--border-strong) 82%, transparent)",
      }}
    />
  ),
  ul: ({ children }) => (
    <ul className="mb-[14px] list-disc space-y-[6px] pl-[21px] last:mb-0">{children}</ul>
  ),
  ol: ({ children }) => (
    <ol className="mb-[14px] list-decimal space-y-[6px] pl-[21px] last:mb-0">{children}</ol>
  ),
  li: ({ children }) => (
    <li className="pl-[2px] [&>p:last-child]:mb-0">{children}</li>
  ),
  blockquote: ({ children }) => (
    <blockquote
      className="my-[16px] border-l-2 py-[1px] pl-[15px] italic"
      style={{
        borderColor: "var(--accent)",
        color: "var(--ink-secondary)",
      }}
    >
      {children}
    </blockquote>
  ),
  pre: ({ children }) => {
    const streamingMarkdown = React.useContext(MarkdownStreamingContext);
    // Safe guard: the only-child helper throws unless there is exactly
    // one child; take the first child (if any) instead.
    const childArray = React.Children.toArray(children);
    const child = childArray[0];
    const childProps = React.isValidElement(child)
      ? (child.props as {
          className?: string;
          children?: React.ReactNode;
        })
      : null;
    const cls = childProps?.className ?? "";
    const rawText = String(
      childProps?.children ?? (typeof child === "string" ? child : ""),
    ).replace(/\n$/, "");
    // Heavy embeds wait for the final source (see MarkdownStreamingContext).
    const deferred = streamingMarkdown;
    if (!deferred && cls.includes("language-kotoba-widget")) {
      return <WidgetRenderer raw={rawText.trim()} />;
    }
    if (!deferred && cls.includes("language-mermaid")) {
      return <MermaidBlock code={rawText.trim()} />;
    }
    const langMatch = cls.match(/language-([a-zA-Z0-9_-]+)/);
    // Bare fenced block (\`\`\` with no language): the code renderer
    // below already styled this child as inline code (border,
    // padding, background) because it saw no language- class.
    // Re-render its contents as a plain <code> inside CodeBlock's
    // <pre> so it does not get double-boxed inline treatment.
    const body =
      !langMatch && childProps && childArray.length === 1 ? (
        <code>{childProps.children}</code>
      ) : (
        children
      );
    return (
      <CodeBlock language={langMatch?.[1] ?? "text"} code={rawText}>
        {body}
      </CodeBlock>
    );
  },
  code: ({ className, children, ...props }) => {
    const isBlock = Boolean(className?.includes("language-"));
    if (isBlock) {
      return (
        <code className={className} {...props}>
          {children}
        </code>
      );
    }
    return (
      <code
        className="font-mono-code rounded-[4px] px-[5px] py-[1.5px] text-[13px] leading-[20px]"
        style={{
          backgroundColor: "var(--code-bg)",
          border: "1px solid var(--border)",
          color: "var(--ink)",
        }}
        {...props}
      >
        {children}
      </code>
    );
  },
  table: ({ children }) => (
    <div
      className="my-[16px] overflow-x-auto rounded-[9px]"
      style={{
        border: "1px solid var(--border)",
        backgroundColor: "var(--surface-solid)",
      }}
    >
      <table className="w-full border-collapse text-[13px] leading-[20px]">
        {children}
      </table>
    </div>
  ),
  thead: ({ children }) => (
    <thead style={{ backgroundColor: "var(--surface-2)" }}>{children}</thead>
  ),
  th: ({ children }) => (
    <th
      className="font-mono-code h-[34px] px-[11px] py-[6px] text-left text-[11px] leading-[16px] font-semibold uppercase tracking-[0.05em] last:border-r-0"
      style={{
        backgroundColor: "var(--surface-2)",
        borderBottom: "1px solid var(--border-strong)",
        borderRight: "1px solid var(--border)",
        color: "var(--ink-secondary)",
      }}
    >
      {children}
    </th>
  ),
  td: ({ children }) => {
    const numeric = isNumericCell(children);
    return (
      <td
        className={`px-[11px] py-[7px] align-top last:border-r-0 ${
          numeric ? "font-mono-code tabular-nums text-right" : "text-left"
        }`}
        style={{
          borderBottom: "1px solid var(--border)",
          borderRight: "1px solid var(--border)",
          color: numeric ? "var(--ink)" : "var(--ink-secondary)",
        }}
      >
        {children}
      </td>
    );
  },
};

/**
 * Rich markdown, isolated behind memo() so it re-parses only when the
 * *displayed* text (or streaming flag) actually changes. The wrapper
 * (MarkdownBody) still receives every raw delta — so without this child,
 * ReactMarkdown would re-run and rebuild its plugin/component props on
 * every delta even when the throttled snapshot is unchanged.
 */
const RichMarkdown: React.FC<{ text: string; streaming: boolean }> = memo(({
  text,
  streaming,
}) => {
  return (
    <>
      <ReactMarkdown
        remarkPlugins={REMARK_PLUGINS}
        rehypePlugins={REHYPE_PLUGINS}
        components={MARKDOWN_COMPONENTS}
      >
        {text}
      </ReactMarkdown>
      {streaming && (
        // Calm Wren ink rule instead of a neon pulsing caret.
        <span className="ml-[6px] inline-block align-middle">
          <StreamPulse width={22} label="Writing" />
        </span>
      )}
    </>
  );
});
RichMarkdown.displayName = "RichMarkdown";

const MarkdownBody: React.FC<{ content: string; streaming?: boolean }> = memo(({
  content,
  streaming = false,
}) => {
  const throttledContent = useThrottledStreamingContent(content, streaming);
  return (
    <div
      data-selectable="true"
      className="kotoba-prose min-w-0 break-words text-[15px] leading-[1.7]"
      style={{ color: "var(--ink)" }}
    >
      <MarkdownStreamingContext.Provider value={streaming}>
        <RichMarkdown text={throttledContent} streaming={streaming} />
      </MarkdownStreamingContext.Provider>
    </div>
  );
});
MarkdownBody.displayName = "MarkdownBody";

const InlineArtifactCard: React.FC<{ artifact: Artifact; onOpen: (id: string) => void }> = ({
  artifact,
  onOpen,
}) => {
  const meta =
    artifact.kind === "slides"
      ? { label: "Slides Studio", color: "var(--studio-slides)", icon: <Presentation className="h-4 w-4 shrink-0" strokeWidth={1.75} /> }
      : artifact.kind === "sheet"
        ? { label: "Sheets Studio", color: "var(--studio-sheet)", icon: <Table2 className="h-4 w-4 shrink-0" strokeWidth={1.75} /> }
        : artifact.kind === "design"
          ? { label: "Design Studio", color: "var(--studio-design)", icon: <Palette className="h-4 w-4 shrink-0" strokeWidth={1.75} /> }
          : artifact.kind === "whiteboard"
            ? { label: "Whiteboard", color: "var(--studio-whiteboard)", icon: <PenTool className="h-4 w-4 shrink-0" strokeWidth={1.75} /> }
            : { label: "Docs Studio", color: "var(--studio-doc)", icon: <FileText className="h-4 w-4 shrink-0" strokeWidth={1.75} /> };

  return (
    <button
      type="button"
      onClick={() => onOpen(artifact.id)}
      data-testid={`inline-artifact-card-${artifact.kind}`}
      className="ap-bubble kt-transition flex w-full items-center justify-between gap-[10px] rounded-[10px] px-[14px] py-[11px] text-left hover:border-[var(--border-strong)] hover:bg-[var(--surface-hover)]"
      style={{
        border: "1px solid var(--border)",
      }}
    >
      <div className="flex min-w-0 items-center gap-[10px]">
        <span style={{ color: meta.color }} aria-hidden="true">
          {meta.icon}
        </span>
        <div className="min-w-0">
          <div
            className="truncate text-[13.5px] leading-[18px] font-medium"
            style={{ color: "var(--ink)" }}
          >
            {artifact.title}
          </div>
          <div
            className="font-mono-code text-[11px] leading-[16px]"
            style={{ color: "var(--muted)" }}
          >
            {meta.label}
          </div>
        </div>
      </div>
      <span
        className="shrink-0 text-[12px] leading-[16px] font-medium"
        style={{ color: "var(--accent)" }}
      >
        Open
      </span>
    </button>
  );
};

/**
 * A05 version state for one turn: the distinct snapshot versions plus the
 * live tail (which may not be snapshotted yet, represented by `null`).
 */
interface TurnVersionInfo {
  snapshotIds: (string | null)[];
  currentIndex: number;
  total: number;
}

/**
 * Previous/next version switching plus Undo for a regenerated or edited
 * turn. Restoring a version snapshots the outgoing tail first, so every
 * step here is reversible. Rendered only when a turn actually has more
 * than one version.
 */
const VersionSwitcher: React.FC<{
  info: TurnVersionInfo;
  restoring: boolean;
  onRestoreVersion: (snapshotId: string) => void;
  testIdPrefix: string;
}> = ({ info, restoring, onRestoreVersion, testIdPrefix }) => {
  const prevId = info.currentIndex > 0 ? info.snapshotIds[info.currentIndex - 1] : null;
  const nextId =
    info.currentIndex < info.total - 1 ? info.snapshotIds[info.currentIndex + 1] : null;
  return (
    <div
      className="mt-[6px] flex items-center gap-[2px]"
      aria-label="Response versions"
      data-testid={`${testIdPrefix}-versions`}
    >
      <button
        type="button"
        disabled={!prevId || restoring}
        onClick={() => prevId && onRestoreVersion(prevId)}
        aria-label="Previous version"
        title="Previous version"
        data-testid={`${testIdPrefix}-version-prev`}
        className="kt-btn-secondary flex h-[24px] w-[24px] items-center justify-center disabled:opacity-40"
      >
        <ChevronLeft className="h-[13px] w-[13px]" strokeWidth={1.75} />
      </button>
      <span
        className="font-mono-code min-w-[34px] text-center text-[11px] leading-[16px] tabular-nums"
        style={{ color: "var(--muted)" }}
        aria-live="polite"
      >
        {info.currentIndex + 1} / {info.total}
      </span>
      <button
        type="button"
        disabled={!nextId || restoring}
        onClick={() => nextId && onRestoreVersion(nextId)}
        aria-label="Next version"
        title="Next version"
        data-testid={`${testIdPrefix}-version-next`}
        className="kt-btn-secondary flex h-[24px] w-[24px] items-center justify-center disabled:opacity-40"
      >
        <ChevronRight className="h-[13px] w-[13px]" strokeWidth={1.75} />
      </button>
      {prevId ? (
        <button
          type="button"
          disabled={restoring}
          onClick={() => onRestoreVersion(prevId)}
          aria-label="Undo — restore previous version"
          title="Undo — restore the previous version and its later turns"
          data-testid={`${testIdPrefix}-version-undo`}
          className="kt-btn-secondary ml-[4px] flex h-[24px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
        >
          <Undo2 className="h-[12px] w-[12px]" strokeWidth={1.8} />
          <span>{restoring ? "Restoring…" : "Undo"}</span>
        </button>
      ) : null}
    </div>
  );
};

interface UserMessageRowProps {
  msg: Message;
  attachments: RowAttachment[];
  topGap: string;
  isRecent: boolean;
  compact: boolean;
  isEditing: boolean;
  editTextValue: string;
  isHighlighted: boolean;
  isStreaming: boolean;
  isForking: boolean;
  isForked: boolean;
  onStartEdit: (msg: Message) => void;
  onCancelEdit: () => void;
  onEditTextChange: React.Dispatch<React.SetStateAction<string>>;
  onEditSave: (messageId: string, rawText: string) => void;
  onFork: (msg: Message) => void;
  versionInfo: TurnVersionInfo | null;
  restoringVersion: boolean;
  onRestoreVersion: (snapshotId: string) => void;
}

const UserMessageRow: React.FC<UserMessageRowProps> = memo(({
  msg,
  attachments,
  topGap,
  isRecent,
  compact,
  isEditing,
  editTextValue,
  isHighlighted,
  isStreaming,
  isForking,
  isForked,
  onStartEdit,
  onCancelEdit,
  onEditTextChange,
  onEditSave,
  onFork,
  versionInfo,
  restoringVersion,
  onRestoreVersion,
}) => {
  // Internal tags ([PLAN_MODE], [Deep Research Mode: …]) are transport detail:
  // render them as small Wren chips above the bubble, never as raw prompt text.
  const { tags, body } = useMemo(() => splitModeTags(msg.content), [msg.content]);
  return (
    <motion.div
      data-message-id={msg.id}
      initial={isRecent ? USER_FADE_IN_FROM : false}
      animate={FADE_IN_TO}
      transition={USER_ROW_TRANSITION}
      className={`group flex flex-col items-end ${topGap}`}
      style={
        isHighlighted
          ? { boxShadow: "0 0 0 2px var(--accent)", borderRadius: "18px" }
          : undefined
      }
    >
      {isEditing ? (
        <div
          className={`flex w-full flex-col gap-[6px] ${
            compact ? "max-w-[92%]" : "max-w-[min(78%,520px)]"
          }`}
        >
          <textarea
            data-testid={`edit-input-${msg.id}`}
            value={editTextValue}
            onChange={(e) => onEditTextChange(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                void onEditSave(msg.id, editTextValue);
              } else if (e.key === "Escape") {
                e.preventDefault();
                onCancelEdit();
              }
            }}
            aria-label="Edit message"
            autoFocus
            rows={3}
            className="ap-bubble w-full resize-y rounded-[6px] px-[12px] py-[10px] text-[14px] leading-[21px] focus:outline-none"
            style={{
              backgroundColor: "var(--surface)",
              border: "1px solid var(--border-strong)",
              color: "var(--ink)",
            }}
          />
          <div className="flex justify-end gap-[4px]">
            <button
              type="button"
              onClick={() => onCancelEdit()}
              data-testid={`edit-cancel-${msg.id}`}
              className="kt-btn-secondary flex h-[28px] items-center px-[10px] text-[12px] leading-[16px] font-medium"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={() => void onEditSave(msg.id, editTextValue)}
              disabled={!editTextValue.trim() || isStreaming}
              data-testid={`edit-save-${msg.id}`}
              className="kt-btn-primary kt-press flex h-[28px] items-center px-[10px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
            >
              Save & Send
            </button>
          </div>
        </div>
      ) : (
        <>
          {tags.length > 0 && (
            <div className="mb-[4px] flex flex-wrap items-center justify-end gap-[4px]">
              {tags.map((tag) => (
                <span
                  key={tag}
                  data-testid={`user-mode-chip-${tag.toLowerCase().replace(/\s+/g, "-")}`}
                  className="inline-flex items-center gap-[4px] rounded-[4px] px-[6px] py-[1px] text-[10.5px] leading-[16px] font-medium"
                  style={{
                    backgroundColor: "var(--accent-soft)",
                    color: "var(--ink)",
                    border: "1px solid var(--border)",
                  }}
                >
                  {tag}
                </span>
              ))}
            </div>
          )}
          {attachments.length > 0 && (
            <div className="mb-[4px] flex max-w-full flex-wrap justify-end gap-[4px]" aria-label="Sent attachments">
              {attachments.map((attachment) => (
                <span key={attachment.id} className="max-w-[240px] truncate rounded-[6px] px-[8px] py-[3px] text-[12px]" style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)", color: "var(--ink)" }} title={attachment.filename}>
                  {attachment.filename}
                </span>
              ))}
            </div>
          )}
          <div
            data-selectable="true"
            className={`ap-bubble rounded-[6px] px-[14px] py-[9px] text-[14px] leading-[1.55] whitespace-pre-wrap break-words ${
              compact ? "max-w-[92%]" : "max-w-[min(78%,560px)]"
            }`}
            style={{
              backgroundColor: "var(--surface-2)",
              border: "1px solid var(--border)",
              color: "var(--ink)",
            }}
          >
            {body}
          </div>
          {/* Quiet hover action row: Edit & Resend + Start new chat from here */}
          <div className="mt-[4px] flex h-[24px] items-center gap-[2px] opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100">
            <button
              type="button"
              onClick={() => onStartEdit(msg)}
              aria-label="Edit and resend message"
              title="Edit and resend"
              data-testid={`edit-${msg.id}`}
              className="kt-btn-secondary kt-press flex h-[24px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium"
            >
              <Pencil className="h-[12px] w-[12px]" strokeWidth={1.8} />
              <span>Edit</span>
            </button>
            <span
              aria-hidden="true"
              className="mx-[2px] h-[12px] w-px"
              style={{ backgroundColor: "var(--border)" }}
            />
            <button
              type="button"
              onClick={() => void onFork(msg)}
              disabled={isStreaming || isForking}
              aria-label="Start new chat from here"
              title="Start new chat from here"
              data-testid={`fork-${msg.id}`}
              className="kt-btn-secondary flex h-[24px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
            >
              <GitFork
                className={`h-[12px] w-[12px] ${isForking ? "animate-spin" : ""}`}
                strokeWidth={1.8}
              />
              <span>{isForked ? "New chat started" : "Start new chat from here"}</span>
            </button>
          </div>
          {versionInfo && versionInfo.total > 1 && (
            <VersionSwitcher
              info={versionInfo}
              restoring={restoringVersion}
              onRestoreVersion={onRestoreVersion}
              testIdPrefix={`user-${msg.id}`}
            />
          )}
        </>
      )}
    </motion.div>
  );
});
UserMessageRow.displayName = "UserMessageRow";

interface AssistantMessageRowProps {
  msg: Message;
  topGap: string;
  isRecent: boolean;
  isLast: boolean;
  isHighlighted: boolean;
  isStreaming: boolean;
  canRegenerate: boolean;
  copiedKind: "formatted" | "plain" | "raw" | null;
  isRegenerating: boolean;
  isForking: boolean;
  isForked: boolean;
  activeModelName: string;
  artifactsForRow: Artifact[] | undefined;
  live: StreamingState | undefined;
  onFormattedCopy: (id: string, text: string) => void;
  onPlainCopy: (id: string, text: string) => void;
  onHandoff: (target: StudioHandoffTarget, messageId: string, content: string) => void;
  onRegenerate: (id: string) => void;
  onFork: (msg: Message) => void;
  onOpenArtifact: (id: string) => void;
  versionInfo: TurnVersionInfo | null;
  restoringVersion: boolean;
  onRestoreVersion: (snapshotId: string) => void;
}

const AssistantMessageRow: React.FC<AssistantMessageRowProps> = memo(({
  msg,
  topGap,
  isRecent,
  isLast,
  isHighlighted,
  isStreaming,
  canRegenerate,
  copiedKind,
  isRegenerating,
  isForking,
  isForked,
  activeModelName,
  artifactsForRow,
  live,
  onFormattedCopy,
  onPlainCopy,
  onHandoff,
  onRegenerate,
  onFork,
  onOpenArtifact,
  versionInfo,
  restoringVersion,
  onRestoreVersion,
}) => {
  const isLastAssistant = live !== undefined;
  const displayContent = live ? live.text : msg.content;
  const displayThinking = live ? live.thinking : msg.thinking ?? "";
  const displayTools = live ? live.toolCalls : parseToolCalls(msg.tool_calls_json);
  const rowArtifacts = artifactsForRow ?? [];
  // D01: classify the finished answer once (table / outline / prose) so the
  // row can offer Open in Sheets / Send to Slides only when they apply.
  // Pure string work — no model call, no re-parse of the rendered Markdown.
  const contentAnalysis = useMemo(() => analyzeAssistantContent(displayContent), [displayContent]);
  const hasRenderableBody = Boolean(
    displayContent ||
      displayThinking ||
      displayTools.length > 0 ||
      isLastAssistant ||
      (isLast && rowArtifacts.length > 0),
  );
  if (!hasRenderableBody) return null;

  return (
    <motion.article
      data-message-id={msg.id}
      initial={isRecent ? FADE_IN_FROM : false}
      animate={FADE_IN_TO}
      transition={ROW_TRANSITION}
      className={`group flex flex-col ${topGap}`}
      style={
        isHighlighted
          ? { boxShadow: "0 0 0 2px var(--accent)", borderRadius: "12px" }
          : undefined
      }
    >
      {/* Clean editorial assistant byline */}
      <div className="mb-[10px] flex items-center gap-[8px]">
        <KotobaLogo size={16} thinking={isLastAssistant} />
        <span
          className="text-[12px] leading-[16px] font-medium tracking-[-0.005em]"
          style={{ color: "var(--ink-secondary)" }}
        >
          {activeModelName}
        </span>
        {isLastAssistant && <StreamPulse width={28} />}
      </div>

      {/* Full-width breathable prose column (no left vertical line) */}
      <div className="min-w-0">
        {displayThinking && (
          <ThinkingDisclosure
            thinking={displayThinking}
            live={isLastAssistant && !displayContent}
          />
        )}
        {displayTools.length > 0 && (
          <ToolCallsDisclosure
            toolCalls={displayTools}
            live={isLastAssistant && !displayContent}
          />
        )}
        {displayContent ? (
          <>
            <MarkdownBody content={displayContent} streaming={isLastAssistant} />
            {isLastAssistant &&
              displayTools.some((t) => t.result_summary === null) && (
                <LiveActivityPill
                  thinking={displayThinking}
                  toolCalls={displayTools}
                  hasText
                />
              )}
          </>
        ) : isLastAssistant ? (
          <LiveActivityPill
            thinking={displayThinking}
            toolCalls={displayTools}
            hasText={false}
          />
        ) : null}

        {isLast && rowArtifacts.length > 0 && (
          <div className="mt-[16px] flex flex-col gap-[8px]">
            {rowArtifacts.map((art) => (
              <InlineArtifactCard
                key={art.id}
                artifact={art}
                onOpen={onOpenArtifact}
              />
            ))}
          </div>
        )}

        {/* Quiet hover/focus action row (zero clutter at rest) */}
        {!isLastAssistant && displayContent && (
          <div className="mt-[8px] flex min-h-[28px] flex-wrap items-center gap-[2px] opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-within:opacity-100">
            <button
              type="button"
              onClick={() => void onFormattedCopy(msg.id, displayContent)}
              aria-label={copiedKind === "formatted" ? "Formatted answer copied" : "Copy with formatting"}
              title="Copy with formatting (clean HTML + plain text, no Markdown fences)"
              data-testid={`formatted-copy-${msg.id}`}
              className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium"
            >
              {copiedKind === "formatted" ? (
                <>
                  <Check className="h-[13px] w-[13px]" strokeWidth={2} style={{ color: "var(--presence-mint)" }} />
                  <span style={{ color: "var(--presence-mint)" }}>Copied</span>
                </>
              ) : (
                <>
                  <Copy className="h-[13px] w-[13px]" strokeWidth={1.7} />
                  <span>Formatted copy</span>
                </>
              )}
            </button>
            <button
              type="button"
              onClick={() => void onPlainCopy(msg.id, displayContent)}
              aria-label={copiedKind === "plain" ? "Plain text copied" : "Copy as plain text"}
              title="Copy as clean plain text"
              data-testid={`plain-copy-${msg.id}`}
              className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium"
            >
              {copiedKind === "plain" ? (
                <>
                  <Check className="h-[13px] w-[13px]" strokeWidth={2} style={{ color: "var(--presence-mint)" }} />
                  <span style={{ color: "var(--presence-mint)" }}>Copied</span>
                </>
              ) : (
                <>
                  <Copy className="h-[13px] w-[13px]" strokeWidth={1.7} />
                  <span>Plain text copy</span>
                </>
              )}
            </button>
            <span
              aria-hidden="true"
              className="mx-[2px] h-[12px] w-px"
              style={{ backgroundColor: "var(--border)" }}
            />
            <button
              type="button"
              onClick={() => onHandoff("doc", msg.id, displayContent)}
              aria-label="Edit this answer in Docs"
              title="Edit in Docs — opens a new document from this answer, keeping a link back to this chat turn"
              data-testid={`studio-handoff-doc-${msg.id}`}
              className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium"
            >
              <FileText className="h-[13px] w-[13px]" strokeWidth={1.7} />
              <span>Edit in Docs</span>
            </button>
            {contentAnalysis.hasTable && (
              <button
                type="button"
                onClick={() => onHandoff("sheet", msg.id, displayContent)}
                aria-label="Open this table in Sheets"
                title="Open in Sheets — extracts the table rows and columns from this answer"
                data-testid={`studio-handoff-sheet-${msg.id}`}
                className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium"
              >
                <Table2 className="h-[13px] w-[13px]" strokeWidth={1.7} />
                <span>Open in Sheets</span>
              </button>
            )}
            {contentAnalysis.hasOutline && (
              <button
                type="button"
                onClick={() => onHandoff("slides", msg.id, displayContent)}
                aria-label="Send this outline to Slides"
                title="Send to Slides — one slide per outline section"
                data-testid={`studio-handoff-slides-${msg.id}`}
                className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium"
              >
                <Presentation className="h-[13px] w-[13px]" strokeWidth={1.7} />
                <span>Send to Slides</span>
              </button>
            )}
            <span
              aria-hidden="true"
              className="mx-[2px] h-[12px] w-px"
              style={{ backgroundColor: "var(--border)" }}
            />
            <button
              type="button"
              onClick={() => void onRegenerate(msg.id)}
              disabled={!canRegenerate || isRegenerating}
              aria-label="Regenerate response"
              title={
                canRegenerate
                  ? "Re-send the prompt and generate a fresh response"
                  : "Regenerate is available once this response finishes"
              }
              data-testid={`regenerate-${msg.id}`}
              className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
            >
              <RotateCcw
                className={`h-[13px] w-[13px] ${isRegenerating ? "animate-spin" : ""}`}
                strokeWidth={1.7}
              />
              <span>{isRegenerating ? "Sending" : "Regenerate"}</span>
            </button>
            <span
              aria-hidden="true"
              className="mx-[2px] h-[12px] w-px"
              style={{ backgroundColor: "var(--border)" }}
            />
            <button
              type="button"
              onClick={() => void onFork(msg)}
              disabled={isStreaming || isForking}
              aria-label="Start new chat from here"
              title="Start new chat from here"
              data-testid={`fork-${msg.id}`}
              className="kt-btn-secondary flex h-[26px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
            >
              <GitFork
                className={`h-[13px] w-[13px] ${isForking ? "animate-spin" : ""}`}
                strokeWidth={1.7}
              />
              <span>{isForked ? "New chat started" : "Start new chat from here"}</span>
            </button>
          </div>
        )}
        {!isLastAssistant && versionInfo && versionInfo.total > 1 && (
          <VersionSwitcher
            info={versionInfo}
            restoring={restoringVersion}
            onRestoreVersion={onRestoreVersion}
            testIdPrefix={`assistant-${msg.id}`}
          />
        )}
      </div>
    </motion.article>
  );
});
AssistantMessageRow.displayName = "AssistantMessageRow";

/**
 * The live tail of the transcript.
 *
 * Only the *last* assistant row can change while a model writes, so that row
 * owns the per-commit subscription (`useConversationStreaming`) itself. Every
 * completed row above it is rendered by `TranscriptRows`, which no longer
 * receives streaming state and therefore does not re-render (let alone
 * re-parse Markdown / KaTeX / Mermaid) 30 times a second for a turn it has
 * nothing to do with.
 */
interface LiveAssistantRowProps extends Omit<AssistantMessageRowProps, "live"> {
  conversationId: string | null;
  isLiveTail: boolean;
}

const LiveAssistantRow = memo(function LiveAssistantRow({
  conversationId,
  isLiveTail,
  ...row
}: LiveAssistantRowProps) {
  const turn = useConversationStreaming(conversationId);
  return <AssistantMessageRow {...row} live={isLiveTail ? turn : undefined} />;
});
LiveAssistantRow.displayName = "LiveAssistantRow";

/**
 * How much of a long transcript is parsed on first paint, and how much history
 * is filled in per idle slot afterwards.
 *
 * Markdown + KaTeX + Mermaid cost is super-linear in transcript size: opening
 * a 500-message chat used to synchronously parse every single row before the
 * first frame. Only the tail is visible on open (the thread is pinned to the
 * bottom), so mounting that tail first keeps a large conversation feeling
 * instant; the rest fills in while the main thread is idle.
 */
const FIRST_PAINT_MESSAGES = 24;
const HISTORY_FILL_CHUNK = 16;

interface TranscriptRowsProps {
  conversationId: string | null;
  messages: Message[];
  hasPrecedingUser: boolean[];
  attachmentsByMessageId: Map<string, RowAttachment[]>;
  convArtifacts: Artifact[];
  compact: boolean;
  isStreaming: boolean;
  editingId: string | null;
  editText: string;
  highlightId: string | null;
  copiedId: string | null;
  copiedKind: "formatted" | "plain" | "raw" | null;
  regeneratingId: string | null;
  forkingId: string | null;
  forkedId: string | null;
  activeModelName: string;
  onStartEdit: (msg: Message) => void;
  onCancelEdit: () => void;
  onEditTextChange: React.Dispatch<React.SetStateAction<string>>;
  onEditSave: (messageId: string, rawText: string) => void;
  onFormattedCopy: (id: string, text: string) => void;
  onPlainCopy: (id: string, text: string) => void;
  onHandoff: (target: StudioHandoffTarget, messageId: string, content: string) => void;
  onRegenerate: (id: string) => void;
  onFork: (msg: Message) => void;
  onOpenArtifact: (id: string) => void;
  messageSnapshots: MessageSnapshot[];
  restoringSnapshotId: string | null;
  onRestoreVersion: (snapshotId: string) => void;
}

const TranscriptRows = memo(function TranscriptRows({
  conversationId,
  messages,
  hasPrecedingUser,
  attachmentsByMessageId,
  convArtifacts,
  compact,
  isStreaming,
  editingId,
  editText,
  highlightId,
  copiedId,
  copiedKind,
  regeneratingId,
  forkingId,
  forkedId,
  activeModelName,
  onStartEdit,
  onCancelEdit,
  onEditTextChange,
  onEditSave,
  onFormattedCopy,
  onPlainCopy,
  onHandoff,
  onRegenerate,
  onFork,
  onOpenArtifact,
  messageSnapshots,
  restoringSnapshotId,
  onRestoreVersion,
}: TranscriptRowsProps) {
  const total = messages.length;
  const [win, setWin] = useState<{ key: string | null; count: number }>(() => ({
    key: conversationId,
    count: Math.min(total, FIRST_PAINT_MESSAGES),
  }));
  // Conversation switch: reset the window *during render* (React's documented
  // "adjust state when props change" pattern) so a long transcript never
  // mounts in full for one frame before an effect could shrink it again.
  if (win.key !== conversationId) {
    setWin({ key: conversationId, count: Math.min(total, FIRST_PAINT_MESSAGES) });
  }
  const rendered = Math.min(Math.max(win.count, 0), total);
  const start = Math.max(0, total - rendered);

  // A05: per-turn version state. A turn is anchored at its user message;
  // snapshots at that offset (with an assistant reply) plus the live tail
  // form the version list. The live tail is matched by content key, not
  // row id, because a re-send mints fresh ids at the same offset.
  const { userIndexBefore, versionsByOffset } = useMemo(() => {
    const before: number[] = new Array(messages.length).fill(-1);
    let lastUser = -1;
    for (let i = 0; i < messages.length; i += 1) {
      before[i] = lastUser;
      if (messages[i].role === "user") lastUser = i;
    }
    const snapshotsByOffset = new Map<number, { id: string; key: string }[]>();
    for (const snapshot of messageSnapshots) {
      const payload = parseSnapshotPayload(snapshot);
      if (!payload.some((m) => m.role === "assistant")) continue;
      const entry = { id: snapshot.id, key: messageTailKey(payload) };
      const list = snapshotsByOffset.get(snapshot.anchor_offset);
      if (list) list.push(entry);
      else snapshotsByOffset.set(snapshot.anchor_offset, [entry]);
    }
    const byOffset = new Map<number, TurnVersionInfo>();
    for (const [offset, entries] of snapshotsByOffset) {
      const distinct: { id: string; key: string }[] = [];
      for (const entry of entries) {
        if (!distinct.some((d) => d.key === entry.key)) distinct.push(entry);
      }
      const snapshotIds: (string | null)[] = distinct.map((d) => d.id);
      const liveKey = messageTailKey(messages.slice(offset));
      let currentIndex = distinct.findIndex((d) => d.key === liveKey);
      if (currentIndex === -1) {
        snapshotIds.push(null);
        currentIndex = snapshotIds.length - 1;
      }
      if (snapshotIds.length > 1) {
        byOffset.set(offset, { snapshotIds, currentIndex, total: snapshotIds.length });
      }
    }
    return { userIndexBefore: before, versionsByOffset: byOffset };
  }, [messages, messageSnapshots]);

  useEffect(() => {
    if (rendered >= total) return;
    let cancelled = false;
    let timer: number | null = null;
    let idleHandle: number | null = null;
    const fill = () => {
      if (cancelled) return;
      setWin((prev) => ({
        key: prev.key,
        count: Math.min(total, prev.count + HISTORY_FILL_CHUNK),
      }));
    };
    const idleHost = window as Window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
      cancelIdleCallback?: (handle: number) => void;
    };
    if (typeof idleHost.requestIdleCallback === "function") {
      idleHandle = idleHost.requestIdleCallback(fill, { timeout: 400 });
    } else {
      timer = window.setTimeout(fill, 48);
    }
    return () => {
      cancelled = true;
      if (idleHandle !== null) idleHost.cancelIdleCallback?.(idleHandle);
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [rendered, total]);

  return (
    <>
      {messages.slice(start).map((msg, offset) => {
        const idx = start + offset;
        const prevRole = idx > 0 ? messages[idx - 1].role : null;
        const isNewTurn = prevRole === "assistant" && msg.role === "user";
        const topGap = idx === 0 ? "" : isNewTurn ? "mt-[28px]" : "mt-[18px]";
        const isLastMsg = idx === total - 1;
        // Only the last 2 messages animate in: opening a long thread must not
        // launch dozens of simultaneous Framer Motion animations.
        const isRecent = idx >= total - 2;

        if (msg.role === "user") {
          const isEditing = editingId === msg.id;
          return (
            <UserMessageRow
              key={msg.id}
              msg={msg}
              attachments={attachmentsByMessageId.get(msg.id) ?? EMPTY_ATTACHMENTS}
              topGap={topGap}
              isRecent={isRecent}
              compact={compact}
              isEditing={isEditing}
              editTextValue={isEditing ? editText : ""}
              isHighlighted={highlightId === msg.id}
              isStreaming={isStreaming}
              isForking={forkingId === msg.id}
              isForked={forkedId === msg.id}
              onStartEdit={onStartEdit}
              onCancelEdit={onCancelEdit}
              onEditTextChange={onEditTextChange}
              onEditSave={onEditSave}
              onFork={onFork}
              versionInfo={versionsByOffset.get(idx) ?? null}
              restoringVersion={restoringSnapshotId !== null}
              onRestoreVersion={onRestoreVersion}
            />
          );
        }

        const rowProps: Omit<AssistantMessageRowProps, "live"> = {
          msg,
          topGap,
          isRecent,
          isLast: isLastMsg,
          isHighlighted: highlightId === msg.id,
          isStreaming,
          canRegenerate: Boolean(hasPrecedingUser[idx] && !isStreaming),
          copiedKind: copiedId === msg.id ? copiedKind : null,
          isRegenerating: regeneratingId === msg.id,
          isForking: forkingId === msg.id,
          isForked: forkedId === msg.id,
          activeModelName,
          artifactsForRow: isLastMsg ? convArtifacts : undefined,
          onFormattedCopy,
          onPlainCopy,
          onHandoff,
          onRegenerate,
          onFork,
          onOpenArtifact,
          versionInfo:
            userIndexBefore[idx] >= 0 ? (versionsByOffset.get(userIndexBefore[idx]) ?? null) : null,
          restoringVersion: restoringSnapshotId !== null,
          onRestoreVersion,
        };
        return isLastMsg ? (
          <LiveAssistantRow
            key={msg.id}
            conversationId={conversationId}
            isLiveTail={isStreaming}
            {...rowProps}
          />
        ) : (
          <AssistantMessageRow key={msg.id} {...rowProps} live={undefined} />
        );
      })}
    </>
  );
});
TranscriptRows.displayName = "TranscriptRows";

const ChatThreadComponent: React.FC<ChatThreadProps> = ({
  messages,
  compact = false,
  onConnectProvider,
}) => {
  const {
    artifacts,
    attachmentsByConversation,
    conversations,
    activeConversationId,
    openArtifactId,
    openArtifact,
    createNewArtifact,
    models,
    selectedModelId,
    sendMessage,
    editAndResendMessage,
    regenerateFromMessage,
    forkAtMessage,
    restoreMessageSnapshot,
  } = useKotobaStore(
    useShallow((s) => ({
      artifacts: s.artifacts,
      attachmentsByConversation: s.attachmentsByConversation,
      conversations: s.conversations,
      activeConversationId: s.activeConversationId,
      openArtifactId: s.openArtifactId,
      openArtifact: s.openArtifact,
      createNewArtifact: s.createNewArtifact,
      models: s.models,
      selectedModelId: s.selectedModelId,
      sendMessage: s.sendMessage,
      editAndResendMessage: s.editAndResendMessage,
      regenerateFromMessage: s.regenerateFromMessage,
      forkAtMessage: s.forkAtMessage,
      restoreMessageSnapshot: s.restoreMessageSnapshot,
    })),
  );
  const messageSnapshots =
    useKotobaStore((s) =>
      activeConversationId
        ? s.messageSnapshotsByConversation[activeConversationId]
        : undefined,
    ) ?? EMPTY_SNAPSHOTS;
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [copiedKind, setCopiedKind] = useState<"formatted" | "plain" | "raw" | null>(null);
  // D01: a prepared handoff waiting on the "replace open studio?" warning.
  const [pendingHandoff, setPendingHandoff] = useState<StudioHandoff | null>(null);
  // Two cheap, primitive subscriptions instead of the whole turn object: the
  // thread shell (action bar, find pill, error banner, scroll bookkeeping)
  // must not re-render on every stream commit. The live text is rendered by
  // `LiveAssistantRow` below, which is the only per-commit subscriber.
  const isStreaming = useIsConversationStreaming(activeConversationId);
  const streamError = useConversationStreamError(activeConversationId);
  const [regeneratingId, setRegeneratingId] = useState<string | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editText, setEditText] = useState("");
  const [forkingId, setForkingId] = useState<string | null>(null);
  const [forkedId, setForkedId] = useState<string | null>(null);
  const [restoringSnapshotId, setRestoringSnapshotId] = useState<string | null>(null);
  const [exported, setExported] = useState(false);
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findCurrent, setFindCurrent] = useState(0);
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const [isAtBottom, setIsAtBottom] = useState(true);
  const [hasOffscreenUpdate, setHasOffscreenUpdate] = useState(false);
  // Edit/Fork failures stay inline and keep the user's text; a silent no-op
  // used to leave them staring at an unchanged thread.
  const [actionError, setActionError] = useState<string | null>(null);

  const convArtifacts = useMemo(() => {
    if (!activeConversationId) return EMPTY_ARTIFACTS;
    const filtered = artifacts.filter(
      (a) => a.conversation_id === activeConversationId,
    );
    return filtered.length > 0 ? filtered : EMPTY_ARTIFACTS;
  }, [artifacts, activeConversationId]);
  // Pre-group this conversation's attachments by owning message once per
  // attachments change, instead of allocating a `.filter(...)` array inline
  // for every user row on every render (which defeated UserMessageRow's
  // memo() on every ~60fps streaming flush). Rows without attachments fall
  // back to the module-stable EMPTY_ATTACHMENTS.
  const attachmentsByMessageId = useMemo(() => {
    const byMessageId = new Map<string, RowAttachment[]>();
    const convAttachments = activeConversationId
      ? attachmentsByConversation[activeConversationId]
      : undefined;
    if (convAttachments) {
      for (const attachment of convAttachments) {
        const messageId = (
          attachment as typeof attachment & { message_id?: string | null }
        ).message_id;
        if (!messageId) continue;
        const existing = byMessageId.get(messageId);
        if (existing) existing.push(attachment);
        else byMessageId.set(messageId, [attachment]);
      }
    }
    return byMessageId;
  }, [attachmentsByConversation, activeConversationId]);
  const activeModelName =
    models.find((m) => m.id === selectedModelId)?.display_name ?? "Kotoba";
  const conversationTitle =
    conversations.find((c) => c.id === activeConversationId)?.title?.trim() ||
    messages.find((m) => m.role === "user")?.content.trim().slice(0, 60) ||
    "Chat";

  // --- Find-in-Chat: case-insensitive matches over content + thinking ---
  const findMatches = useMemo(() => {
    const q = findQuery.trim().toLowerCase();
    if (!q) return [] as string[];
    return messages
      .filter(
        (m) =>
          (m.content ?? "").toLowerCase().includes(q) ||
          (m.thinking ?? "").toLowerCase().includes(q),
      )
      .map((m) => m.id);
  }, [messages, findQuery]);

  // Indexed by message position: whether a preceding user message exists
  // (i.e. the assistant turn has a prompt to regenerate from). Memoized on
  // messages only so streaming frames never rescan the transcript.
  const hasPrecedingUser = useMemo(() => {
    const flags: boolean[] = new Array(messages.length);
    let seenUser = false;
    for (let i = 0; i < messages.length; i += 1) {
      flags[i] = seenUser;
      if (messages[i].role === "user") seenUser = true;
    }
    return flags;
  }, [messages]);

  useEffect(() => {
    setFindCurrent(0);
  }, [findQuery]);

  useEffect(() => {
    if (!highlightId) return;
    const t = window.setTimeout(() => setHighlightId(null), 1400);
    return () => window.clearTimeout(t);
  }, [highlightId]);

  useEffect(() => {
    if (findOpen) {
      findInputRef.current?.focus();
      findInputRef.current?.select();
    }
  }, [findOpen]);

  // Ctrl/Cmd+F opens Find-in-Chat only when the thread owns the keystroke:
  // never over an open dialog, and never while the caret is in a studio /
  // editor surface (TipTap doc, sheet cell, whiteboard, Excalidraw). Those
  // surfaces have their own find behaviour and stealing the key here made them
  // silently unusable.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.key.toLowerCase() !== "f") return;
      if (e.altKey) return;
      if (typeof document === "undefined") return;
      const dialog = document.querySelector(
        '[role="dialog"][aria-modal="true"], [data-modal-open="true"], [aria-modal="true"]',
      );
      if (dialog) return;
      const active = document.activeElement as HTMLElement | null;
      const editable = active?.closest(
        'input, textarea, select, [contenteditable="true"], [role="textbox"], .ProseMirror, .excalidraw',
      ) as HTMLElement | null;
      // The chat's own find field is the one editable that keeps the shortcut.
      if (editable && editable.getAttribute("data-chat-find-input") !== "true") return;
      e.preventDefault();
      setFindOpen(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const bottomRef = useRef<HTMLDivElement | null>(null);
  const pinnedRef = useRef(true);
  const lastScrollTopRef = useRef(0);
  const programmaticScrollRef = useRef(false);
  const scrollRafRef = useRef<number | null>(null);
  const prevMsgCountRef = useRef(messages.length);

  const scrollToBottomInstant = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    if (scrollRafRef.current !== null) return;
    scrollRafRef.current = window.requestAnimationFrame(() => {
      scrollRafRef.current = null;
      const target = scrollRef.current;
      if (!target || !pinnedRef.current) return;
      programmaticScrollRef.current = true;
      target.scrollTop = target.scrollHeight;
      lastScrollTopRef.current = target.scrollTop;
      window.requestAnimationFrame(() => {
        programmaticScrollRef.current = false;
      });
    });
  }, []);

  useEffect(() => {
    return () => {
      if (scrollRafRef.current !== null) {
        window.cancelAnimationFrame(scrollRafRef.current);
      }
    };
  }, []);

  // Content growth follows *paints*, not raw deltas: the throttled markdown
  // snapshot is what actually changes the thread height. The ResizeObserver
  // is therefore the single scroll driver while a turn streams — the shell no
  // longer subscribes to streaming text at all, so it stays render-free for
  // the whole turn. When the reader has scrolled away, growth raises the
  // offscreen-update dot instead of yanking them to the bottom.
  useEffect(() => {
    const el = contentRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let lastHeight = el.offsetHeight;
    const ro = new ResizeObserver(() => {
      const height = el.offsetHeight;
      const grew = height > lastHeight;
      lastHeight = height;
      if (pinnedRef.current) {
        scrollToBottomInstant();
      } else if (grew) {
        setHasOffscreenUpdate(true);
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [scrollToBottomInstant]);

  const handleScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el || programmaticScrollRef.current) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const scrolledUp = el.scrollTop < lastScrollTopRef.current - 4;
    lastScrollTopRef.current = el.scrollTop;

    if (scrolledUp && distance > 44) {
      pinnedRef.current = false;
      setIsAtBottom(false);
    } else if (distance <= 36) {
      pinnedRef.current = true;
      setIsAtBottom(true);
      setHasOffscreenUpdate(false);
    }
  }, []);

  // Re-pin when user sends a new message or switches conversation
  useEffect(() => {
    pinnedRef.current = true;
    setIsAtBottom(true);
    setHasOffscreenUpdate(false);
    scrollToBottomInstant();
  }, [activeConversationId, scrollToBottomInstant]);

  // Pin on a new transcript row (a send). Streaming growth is handled by the
  // content ResizeObserver above, so this effect does not run per commit.
  useEffect(() => {
    const countIncreased = messages.length > prevMsgCountRef.current;
    prevMsgCountRef.current = messages.length;
    if (!countIncreased) return;
    const last = messages[messages.length - 1];
    if (last?.role === "user") {
      pinnedRef.current = true;
      setIsAtBottom(true);
      setHasOffscreenUpdate(false);
    }
    if (pinnedRef.current) scrollToBottomInstant();
    else setHasOffscreenUpdate(true);
  }, [messages, messages.length, scrollToBottomInstant]);

  const jumpToLatest = () => {
    pinnedRef.current = true;
    setHasOffscreenUpdate(false);
    setIsAtBottom(true);
    const el = scrollRef.current;
    if (el) {
      programmaticScrollRef.current = true;
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
      window.setTimeout(() => {
        programmaticScrollRef.current = false;
        if (scrollRef.current) lastScrollTopRef.current = scrollRef.current.scrollTop;
      }, 320);
    } else {
      bottomRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
    }
  };

  const markCopied = useCallback((id: string, kind: "formatted" | "plain" | "raw") => {
    setCopiedId(id);
    setCopiedKind(kind);
    setTimeout(() => {
      setCopiedId(null);
      setCopiedKind(null);
    }, 1500);
  }, []);

  // D03: Formatted copy writes sanitized HTML + clean plain text together
  // (paste targets pick what they understand); plain copy is fences-free
  // text with links/lists preserved. Both fall back to plain text.
  const handleFormattedCopy = useCallback(async (id: string, text: string) => {
    const { plainText, html } = buildCleanCopy(text);
    try {
      if (typeof ClipboardItem !== "undefined" && navigator.clipboard?.write) {
        await navigator.clipboard.write([
          new ClipboardItem({
            "text/html": new Blob([html], { type: "text/html" }),
            "text/plain": new Blob([plainText], { type: "text/plain" }),
          }),
        ]);
      } else {
        await navigator.clipboard.writeText(plainText);
      }
      markCopied(id, "formatted");
    } catch {
      try {
        await navigator.clipboard.writeText(plainText);
        markCopied(id, "formatted");
      } catch {
        // ignore clipboard errors
      }
    }
  }, [markCopied]);

  const handlePlainCopy = useCallback(async (id: string, text: string) => {
    try {
      await navigator.clipboard.writeText(buildCleanCopy(text).plainText);
      markCopied(id, "plain");
    } catch {
      // ignore clipboard errors
    }
  }, [markCopied]);

  // D01: one-click handoff. Pure conversion of the finished answer (no
  // model call); creates + opens the Studio artifact. When another studio
  // is already open, ask first so the open work is never silently replaced.
  const executeHandoff = useCallback(async (handoff: StudioHandoff) => {
    setActionError(null);
    setPendingHandoff(null);
    try {
      await createNewArtifact({
        conversation_id: activeConversationId,
        kind: handoff.kind,
        title: handoff.title,
        content_json: handoff.contentJson,
      });
    } catch (err) {
      setActionError(
        err instanceof Error && err.message.trim()
          ? `Could not open this answer in the studio: ${err.message}`
          : "Could not open this answer in the studio. Your chat is unchanged.",
      );
    }
  }, [activeConversationId, createNewArtifact]);

  const handleHandoffRequest = useCallback(
    (target: StudioHandoffTarget, messageId: string, content: string) => {
      const handoff = buildStudioHandoff(content, target, {
        messageId,
        conversationId: activeConversationId,
      });
      if (openArtifactId) {
        setPendingHandoff(handoff);
      } else {
        void executeHandoff(handoff);
      }
    },
    [activeConversationId, openArtifactId, executeHandoff],
  );

  /* Regeneration is reversible (A05): the store snapshots the prompt turn
     and every later turn BEFORE truncating, then re-sends the prompt. A
     provider failure or stop restores the snapshot; afterwards the
     version switcher/Undo can still go back. */
  const handleRegenerate = useCallback(async (assistantId: string) => {
    if (!activeConversationId || isStreaming) return;
    setActionError(null);
    setRegeneratingId(assistantId);
    setIsAtBottom(true);
    try {
      await regenerateFromMessage(activeConversationId, assistantId);
    } catch (err) {
      // The store truncates, reloads and re-sends; any of those can fail, and
      // `regenerateFromMessage` now propagates a real send failure instead of
      // swallowing it. Say it inline, never as an unhandled rejection.
      setActionError(
        err instanceof Error && err.message.trim()
          ? `Could not regenerate this answer: ${err.message}`
          : "Could not regenerate this answer. Please try again.",
      );
    } finally {
      setRegeneratingId(null);
    }
  }, [activeConversationId, isStreaming, regenerateFromMessage]);

  // --- Find-in-Chat navigation ---
  const goToMatch = useCallback(
    (idx: number) => {
      if (findMatches.length === 0) return;
      const wrapped =
        ((idx % findMatches.length) + findMatches.length) % findMatches.length;
      setFindCurrent(wrapped);
      const id = findMatches[wrapped];
      setHighlightId(id);
      scrollRef.current
        ?.querySelector(`[data-message-id="${id}"]`)
        ?.scrollIntoView({ behavior: "smooth", block: "center" });
    },
    [findMatches],
  );

  const closeFind = useCallback(() => {
    setFindOpen(false);
    setFindQuery("");
    setHighlightId(null);
  }, []);

  // --- Edit & Resend (user messages): snapshots from the edited message
  // first (reversible, A05), then truncates and re-sends the new content.
  // Takes explicit (id, text) so the callback stays referentially stable
  // across keystrokes/streaming frames and memoized rows can bail out. ---
  const handleEditSave = useCallback(async (messageId: string, rawText: string) => {
    const text = rawText.trim();
    if (!text || !activeConversationId || isStreaming) return;
    setActionError(null);
    pinnedRef.current = true;
    setIsAtBottom(true);
    try {
      await editAndResendMessage(activeConversationId, messageId, text);
      // Only collapse the editor once the edit actually landed; on failure the
      // user keeps their text and an inline error explains what happened.
      setEditingId(null);
      setEditText("");
    } catch (err) {
      setActionError(
        err instanceof Error && err.message.trim()
          ? `Could not send your edit: ${err.message}`
          : "Could not send your edit. Your text is still here — try again.",
      );
    }
  }, [activeConversationId, isStreaming, editAndResendMessage]);

  const handleStartEdit = useCallback((msg: Message) => {
    setActionError(null);
    setEditingId(msg.id);
    // Edit the prose the person wrote, not the internal [PLAN_MODE] tag we
    // prepended to it.
    setEditText(splitModeTags(msg.content).body || msg.content);
  }, []);

  const handleCancelEdit = useCallback(() => {
    setEditingId(null);
  }, []);

  // --- Version switching (A05): restore a snapshotted turn tail in place.
  // The outgoing tail is snapshotted by the restore itself, so go/undo are
  // symmetric. Failures stay inline. ---
  const handleRestoreVersion = useCallback(async (snapshotId: string) => {
    if (!activeConversationId || isStreaming || restoringSnapshotId) return;
    setActionError(null);
    setRestoringSnapshotId(snapshotId);
    try {
      await restoreMessageSnapshot(activeConversationId, snapshotId);
    } catch (err) {
      setActionError(
        err instanceof Error && err.message.trim()
          ? `Could not restore this version: ${err.message}`
          : "Could not restore this version. Your current chat is unchanged.",
      );
    } finally {
      setRestoringSnapshotId(null);
    }
  }, [activeConversationId, isStreaming, restoringSnapshotId, restoreMessageSnapshot]);

  // --- Start new chat from here: copies real message rows up to this
  // message into a new conversation (store.forkAtMessage) and switches. ---
  const handleFork = useCallback(async (msg: Message) => {
    if (!activeConversationId || isStreaming || forkingId) return;
    setActionError(null);
    setForkingId(msg.id);
    try {
      await forkAtMessage(activeConversationId, msg.id);
      setForkedId(msg.id);
      setTimeout(() => setForkedId(null), 2000);
    } catch (err) {
      // Say it inline instead of pretending the fork happened.
      setActionError(
        err instanceof Error && err.message.trim()
          ? `Could not start a new chat from here: ${err.message}`
          : "Could not start a new chat from here. You are still in the original chat.",
      );
    } finally {
      setForkingId(null);
    }
  }, [activeConversationId, isStreaming, forkingId, forkAtMessage]);

  // --- Export Chat: full conversation as a clean Markdown download ---
  const handleExport = () => {
    const lines: string[] = [`# ${conversationTitle}`, "", "_Exported from Kotoba_", ""];
    messages.forEach((m) => {
      // Strip raw internal transport tags ([PLAN_MODE] / [Deep Research Mode])
      // so the exported Markdown reads like the clean chips shown in the UI.
      lines.push(
        m.role === "user" ? "## User" : "## Kotoba",
        "",
        splitModeTags(m.content).body,
        "",
      );
      if (m.thinking) {
        lines.push("<details><summary>Thinking</summary>", "", m.thinking, "", "</details>", "");
      }
    });
    const md = lines.join("\n");
    const blob = new Blob([md], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download =
      `${conversationTitle.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "chat"}.md`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    setExported(true);
    setTimeout(() => setExported(false), 2000);
  };

  // --- Plan Mode approval: the reply to a [PLAN_MODE] prompt is the plan.
  // Once it lands, offer one clean approval action instead of making the
  // user retype a follow-up (and the composer already reset Plan Mode). ---
  const planAwaitingApproval = useMemo(() => {
    if (isStreaming) return false;
    const last = messages[messages.length - 1];
    if (!last || last.role !== "assistant") return false;
    const prompt = messages[messages.length - 2];
    if (!prompt || prompt.role !== "user") return false;
    return splitModeTags(prompt.content).tags.includes("Plan");
  }, [messages, isStreaming]);

  const handleApprovePlan = useCallback(() => {
    if (!activeConversationId || isStreaming) return;
    pinnedRef.current = true;
    setIsAtBottom(true);
    setActionError(null);
    // sendMessage rethrows a real IPC failure (so the composer can restore a
    // draft); this path has no draft to restore, so surface it inline instead
    // of letting the rejection escape the click handler.
    void sendMessage(activeConversationId, "Approved — please proceed with the plan.").catch(
      (err: unknown) => {
        setActionError(
          err instanceof Error && err.message.trim()
            ? `Could not send your approval: ${err.message}`
            : "Could not send your approval. Please try again.",
        );
      },
    );
  }, [activeConversationId, isStreaming, sendMessage]);

  return (
    <MotionConfig reducedMotion="user">
      <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
        {/* Slim thread action bar (Find-in-Chat + Export Chat) */}
        <div
          aria-label="Chat actions"
          className="flex h-[40px] shrink-0 items-center justify-end gap-[8px] px-[16px]"
          style={{ borderBottom: "1px solid var(--border)" }}
        >
          <div className="flex shrink-0 items-center gap-[4px]">
            <button
              type="button"
              onClick={() => setFindOpen((o) => !o)}
              aria-label="Find in chat"
              title="Find in chat (Ctrl+F)"
              aria-pressed={findOpen}
              data-testid="chat-find-toggle"
              className="kt-btn-secondary flex h-[28px] w-[28px] items-center justify-center"
              style={findOpen ? { color: "var(--accent)" } : undefined}
            >
              <Search className="h-[14px] w-[14px]" strokeWidth={1.8} aria-hidden="true" />
            </button>
            <button
              type="button"
              onClick={handleExport}
              disabled={messages.length === 0}
              aria-label="Export chat as Markdown"
              title="Export chat as Markdown"
              data-testid="export-chat-btn"
              className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[8px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
            >
              {exported ? (
                <Check className="h-[13px] w-[13px]" strokeWidth={2} style={{ color: "var(--presence-mint)" }} />
              ) : (
                <Download className="h-[13px] w-[13px]" strokeWidth={1.8} />
              )}
              <span>{exported ? "Exported" : "Export"}</span>
            </button>
          </div>
        </div>

        {/* Find-in-Chat floating search pill (top-right) */}
        {findOpen && (
          <div
            data-testid="chat-find-pill"
            className="ap-glass absolute right-[12px] top-[48px] z-30 flex h-[36px] items-center gap-[2px] rounded-full py-[4px] pl-[10px] pr-[4px]"
            style={{
              border: "1px solid var(--border-strong)",
              boxShadow: "var(--shadow-floating)",
              backgroundColor: "var(--surface-solid)",
            }}
          >
            <Search className="h-[14px] w-[14px] shrink-0" strokeWidth={1.8} style={{ color: "var(--muted)" }} aria-hidden="true" />
            <input
              ref={findInputRef}
              data-testid="chat-find-input"
              data-chat-find-input="true"
              type="text"
              value={findQuery}
              onChange={(e) => setFindQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  goToMatch(e.shiftKey ? findCurrent - 1 : findCurrent + 1);
                } else if (e.key === "Escape") {
                  e.preventDefault();
                  closeFind();
                }
              }}
              placeholder="Find in chat"
              aria-label="Find in chat"
              className="w-[150px] bg-transparent text-[13px] leading-[18px] focus:outline-none"
              style={{ color: "var(--ink)" }}
            />
            <span
              data-testid="chat-find-count"
              className="font-mono-code min-w-[38px] text-center text-[11px] leading-[16px] tabular-nums"
              style={{ color: "var(--muted)" }}
              aria-live="polite"
            >
              {findQuery.trim()
                ? findMatches.length > 0
                  ? `${findCurrent + 1}/${findMatches.length}`
                  : "0/0"
                : "—"}
            </span>
            <button
              type="button"
              onClick={() => goToMatch(findCurrent - 1)}
              disabled={findMatches.length === 0}
              aria-label="Previous match"
              title="Previous match"
              data-testid="chat-find-prev"
              className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center disabled:opacity-40"
            >
              <ChevronUp className="h-[14px] w-[14px]" strokeWidth={1.8} />
            </button>
            <button
              type="button"
              onClick={() => goToMatch(findCurrent + 1)}
              disabled={findMatches.length === 0}
              aria-label="Next match"
              title="Next match"
              data-testid="chat-find-next"
              className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center disabled:opacity-40"
            >
              <ChevronDown className="h-[14px] w-[14px]" strokeWidth={1.8} />
            </button>
            <button
              type="button"
              onClick={closeFind}
              aria-label="Close find"
              title="Close (Esc)"
              data-testid="chat-find-close"
              className="kt-btn-icon flex h-[28px] w-[28px] items-center justify-center"
            >
              <X className="h-[14px] w-[14px]" strokeWidth={1.8} />
            </button>
          </div>
        )}

        <div
          ref={scrollRef}
          onScroll={handleScroll}
          className="min-h-0 flex-1 overflow-y-auto"
        >
          <div
            ref={contentRef}
            data-testid="chat-thread"
            className={`mx-auto flex w-full max-w-[740px] flex-col pb-[32px] pt-[28px] ${
              compact ? "px-[16px]" : "px-[28px]"
            }`}
          >
            <TranscriptRows
              conversationId={activeConversationId}
              messages={messages}
              hasPrecedingUser={hasPrecedingUser}
              attachmentsByMessageId={attachmentsByMessageId}
              convArtifacts={convArtifacts}
              compact={compact}
              isStreaming={isStreaming}
              editingId={editingId}
              editText={editText}
              highlightId={highlightId}
              copiedId={copiedId}
              copiedKind={copiedKind}
              regeneratingId={regeneratingId}
              forkingId={forkingId}
              forkedId={forkedId}
              activeModelName={activeModelName}
              onStartEdit={handleStartEdit}
              onCancelEdit={handleCancelEdit}
              onEditTextChange={setEditText}
              onEditSave={handleEditSave}
              onFormattedCopy={handleFormattedCopy}
              onPlainCopy={handlePlainCopy}
              onHandoff={handleHandoffRequest}
              onRegenerate={handleRegenerate}
              onFork={handleFork}
              onOpenArtifact={openArtifact}
              messageSnapshots={messageSnapshots}
              restoringSnapshotId={restoringSnapshotId}
              onRestoreVersion={handleRestoreVersion}
            />

            {planAwaitingApproval && (
              <motion.div
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ duration: 0.2, ease: ORBIT_EASE }}
                className="mt-[14px] flex flex-wrap items-center gap-[10px]"
              >
                <button
                  type="button"
                  onClick={handleApprovePlan}
                  data-testid="plan-approve-run"
                  className="kt-btn-primary kt-press flex h-[32px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[18px] font-semibold"
                >
                  <Check className="h-[14px] w-[14px]" strokeWidth={2.2} aria-hidden="true" />
                  <span>Approve &amp; run</span>
                </button>
                <span className="text-[12px] leading-[16px]" style={{ color: "var(--muted)" }}>
                  Sends your approval and runs the plan.
                </span>
              </motion.div>
            )}

            {pendingHandoff && (
              <div
                role="alertdialog"
                aria-label="Replace the open studio?"
                data-testid="studio-handoff-confirm"
                className="mt-[14px] flex flex-wrap items-center justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
                style={{
                  backgroundColor: "var(--surface-2)",
                  color: "var(--ink)",
                  border: "1px solid var(--border-strong)",
                }}
              >
                <span className="min-w-0">
                  Open this answer in{" "}
                  {pendingHandoff.target === "doc" ? "Docs" : pendingHandoff.target === "sheet" ? "Sheets" : "Slides"}?
                  {openArtifactId
                    ? ` This will replace "${artifacts.find((a) => a.id === openArtifactId)?.title ?? "the studio"}" currently open in the studio pane.`
                    : ""}
                </span>
                <span className="flex shrink-0 items-center gap-[4px]">
                  <button
                    type="button"
                    onClick={() => setPendingHandoff(null)}
                    data-testid="studio-handoff-cancel"
                    className="kt-btn-secondary flex h-[24px] shrink-0 items-center px-[8px] text-[11px] leading-[16px] font-medium"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    onClick={() => void executeHandoff(pendingHandoff)}
                    data-testid="studio-handoff-replace"
                    className="kt-btn-primary kt-press flex h-[24px] shrink-0 items-center px-[8px] text-[11px] leading-[16px] font-medium"
                  >
                    Replace open studio
                  </button>
                </span>
              </div>
            )}

            {actionError && (
              <div
                role="alert"
                data-testid="chat-action-error"
                className="mt-[14px] flex items-center justify-between gap-[8px] rounded-[6px] px-[10px] py-[6px] text-[12px] leading-[17px]"
                style={{
                  backgroundColor: "var(--danger-bg)",
                  color: "var(--danger)",
                  border: "1px solid var(--danger)",
                }}
              >
                <span className="min-w-0">{actionError}</span>
                <button
                  type="button"
                  onClick={() => setActionError(null)}
                  aria-label="Dismiss action error"
                  className="kt-btn-secondary flex h-[22px] shrink-0 items-center px-[6px] text-[11px] leading-[16px] font-medium"
                >
                  Dismiss
                </button>
              </div>
            )}

            {streamError && (
              <motion.div
                role="alert"
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ duration: 0.2, ease: ORBIT_EASE }}
                className="ap-glass mt-[20px] rounded-[10px] p-[14px] text-[13px] leading-[20px]"
                style={{
                  backgroundColor: "var(--danger-bg)",
                  color: "var(--danger)",
                  border: "1px solid var(--danger)",
                }}
              >
                <div className="flex flex-wrap items-center justify-between gap-[10px]">
                  <span className="min-w-0 flex-1">
                    {formatFriendlyError(streamError)}
                  </span>
                  {onConnectProvider && needsProviderSetup(streamError) && (
                    <button
                      type="button"
                      onClick={onConnectProvider}
                      data-testid="error-connect-ai"
                      className="kt-btn-primary flex h-[26px] shrink-0 items-center px-[10px] text-[12px] leading-[16px] font-semibold"
                    >
                      Connect an AI
                    </button>
                  )}
                </div>
              </motion.div>
            )}

            <div ref={bottomRef} />
          </div>
        </div>

        <AnimatePresence>
          {!isAtBottom && (
            <motion.div
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: 8 }}
              transition={{ duration: 0.18, ease: ORBIT_EASE }}
              className="pointer-events-none absolute inset-x-0 bottom-[14px] flex justify-center"
            >
              <button
                type="button"
                onClick={jumpToLatest}
                data-testid="jump-to-bottom"
                className="ap-glass kt-transition kt-press pointer-events-auto flex h-[32px] items-center gap-[6px] rounded-full px-[14px] text-[12px] leading-[16px] font-medium hover:bg-[var(--surface-hover)]"
                style={{
                  border: "1px solid var(--border-strong)",
                  color: "var(--ink)",
                  boxShadow: "var(--shadow-floating)",
                  backgroundColor: "var(--surface-solid)",
                }}
              >
                {hasOffscreenUpdate && (
                  <span
                    aria-hidden="true"
                    className="inline-block h-[5px] w-[5px] shrink-0 rounded-full"
                    style={{ backgroundColor: "var(--accent)" }}
                  />
                )}
                <ArrowDown className="h-[13px] w-[13px]" strokeWidth={1.8} aria-hidden="true" />
                <span>{hasOffscreenUpdate ? "New message below" : "Jump to bottom"}</span>
              </button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </MotionConfig>
  );
};

ChatThreadComponent.displayName = "ChatThread";
export const ChatThread = memo(ChatThreadComponent);
