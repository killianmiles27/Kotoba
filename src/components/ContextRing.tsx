import React, { useCallback, useEffect, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { useKotobaStore } from "../lib/store";

/**
 * Claude-Code-style circular context ring for the composer.
 *
 * One small 18px SVG ring answers "how full is this conversation?" at a
 * glance, and clicking it asks the backend to compact the chat. It is
 * deliberately quiet: the numbers live in a hover/focus popover, never in the
 * tool lane.
 *
 * Colour is the only thing that escalates with pressure:
 *   < 65%   muted accent (nothing to do)
 *   65–85%  warm amber      (getting long)
 *   > 85%   danger / coral  (compact before the provider truncates for you)
 */

/** Ring geometry — 18px outer box, crisp 2.2px stroke. */
const SIZE = 18;
const STROKE = 2.2;
const RADIUS = (SIZE - STROKE) / 2;
const CIRCUMFERENCE = 2 * Math.PI * RADIUS;

const POPOVER_ID = "context-ring-popover";

/** Context window assumed when a model does not declare one. */
const DEFAULT_LOCAL_CONTEXT_WINDOW = 65_536;
const DEFAULT_CLOUD_CONTEXT_WINDOW = 128_000;

/** How long the `Compacted` / failure confirmation stays up. */
const FLASH_MS = 2400;

type Flash = { kind: "compacted" | "noop" | "error"; at: number };

function isLocalProviderKind(kind: string | null | undefined): boolean {
  const k = (kind ?? "").trim().toLowerCase();
  return k === "local_ai" || k === "local" || k === "strata";
}

/** `27000 → "27k"`, `65536 → "64k"`, `980 → "980"`. */
export function formatTokenCount(tokens: number): string {
  const n = Math.max(0, Math.round(tokens));
  if (n < 1000) return String(n);
  const k = n / 1000;
  // One decimal below 10k keeps 6.4k readable; whole thousands above it.
  return `${k >= 10 ? Math.round(k) : Math.round(k * 10) / 10}k`;
}

/**
 * Pressure tone for a used fraction (0–1). Kept as a pure helper so the
 * thresholds stay identical everywhere the ring is reasoned about.
 */
export function contextTone(ratio: number): "muted" | "warn" | "danger" {
  const pct = Math.round(ratio * 100);
  if (pct > 85) return "danger";
  if (pct >= 65) return "warn";
  return "muted";
}

function toneColor(tone: "muted" | "warn" | "danger"): string {
  if (tone === "danger") return "var(--danger)";
  if (tone === "warn") return "var(--warning)";
  // Muted accent: present, but never louder than the model picker beside it.
  return "color-mix(in srgb, var(--accent) 55%, var(--muted))";
}

export const ContextRing: React.FC = () => {
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  const usage = useKotobaStore((s) =>
    s.activeConversationId ? s.contextUsageByConv[s.activeConversationId] : undefined,
  );
  // Primitive-only selector: streaming text churn lives in
  // `streamingByConversation`, so the ring re-renders at most once per
  // persisted message rather than once per token.
  const messageStats = useKotobaStore(
    useShallow((s) => {
      const rows = s.activeConversationId
        ? s.messagesByConversation[s.activeConversationId]
        : undefined;
      if (!rows || rows.length === 0) return { count: 0, chars: 0 };
      let chars = 0;
      for (const m of rows) {
        chars += (m.content?.length ?? 0) + (m.thinking?.length ?? 0);
      }
      return { count: rows.length, chars };
    }),
  );
  const modelInfo = useKotobaStore(
    useShallow((s) => {
      const enabled = s.models.filter((m) => m.enabled);
      const model = enabled.find((m) => m.id === s.selectedModelId) ?? enabled[0] ?? null;
      const provider = model ? s.providers.find((p) => p.id === model.provider_id) : undefined;
      const declared = model?.context_window ?? 0;
      return {
        declaredWindow: declared > 0 ? declared : 0,
        isLocal: isLocalProviderKind(provider?.kind),
      };
    }),
  );
  const compactConversation = useKotobaStore((s) => s.compactConversation);

  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [compacting, setCompacting] = useState(false);
  const [flash, setFlash] = useState<Flash | null>(null);

  useEffect(() => {
    if (!flash) return;
    const timer = window.setTimeout(() => setFlash(null), FLASH_MS);
    return () => window.clearTimeout(timer);
  }, [flash]);

  const defaultWindow = modelInfo.isLocal
    ? DEFAULT_LOCAL_CONTEXT_WINDOW
    : DEFAULT_CLOUD_CONTEXT_WINDOW;
  const contextWindow =
    usage && usage.contextWindow > 0
      ? usage.contextWindow
      : modelInfo.declaredWindow > 0
        ? modelInfo.declaredWindow
        : defaultWindow;
  // Live telemetry wins; without it (a chat loaded from disk, or a provider
  // that reports nothing) estimate from the transcript at ~4 chars per token.
  const estimatedTokens = Math.ceil(messageStats.chars / 4);
  const tokensUsed = usage && usage.tokensUsed > 0 ? usage.tokensUsed : estimatedTokens;
  const ratio = contextWindow > 0 ? Math.min(1, tokensUsed / contextWindow) : 0;
  const tone = contextTone(ratio);
  const percent = Math.round(ratio * 100);
  const dashOffset = CIRCUMFERENCE * (1 - ratio);

  const handleCompact = useCallback(async () => {
    if (!activeConversationId || compacting) return;
    setCompacting(true);
    try {
      const next = await compactConversation(activeConversationId);
      // `compacted: false` is a success with nothing to trim, not a failure.
      setFlash({ kind: next.compacted ? "compacted" : "noop", at: Date.now() });
    } catch {
      setFlash({ kind: "error", at: Date.now() });
    } finally {
      setCompacting(false);
    }
  }, [activeConversationId, compactConversation, compacting]);

  // Empty new chats have nothing to measure: no ring, no layout shift later
  // because the lane reserves the same gap for the model picker.
  if (!activeConversationId) return null;
  if (tokensUsed <= 0 && messageStats.count === 0) return null;

  const open = hovered || focused;
  const counts = `${formatTokenCount(tokensUsed)} / ${formatTokenCount(contextWindow)}`;
  const hint = compacting
    ? "Compacting…"
    : flash?.kind === "compacted"
      ? "Compacted"
      : flash?.kind === "noop"
        ? "Nothing to compact"
        : flash?.kind === "error"
          ? "Could not compact — try again"
          : "Click to compact";
  const hintColor =
    flash?.kind === "error"
      ? "var(--danger)"
      : flash?.kind === "compacted"
        ? "var(--success)"
        : "var(--muted)";

  return (
    <div
      className="relative flex shrink-0 items-center"
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
    >
      <button
        type="button"
        onClick={() => void handleCompact()}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        aria-label={`Context used: ${percent} percent of the ${formatTokenCount(
          contextWindow,
        )} token window. Activate to compact this conversation.`}
        aria-describedby={open ? POPOVER_ID : undefined}
        aria-busy={compacting}
        data-testid="context-ring"
        data-percent={percent}
        data-tone={tone}
        className="kt-transition flex h-[32px] w-[24px] items-center justify-center rounded-[6px] hover:bg-[var(--surface-hover)]"
      >
        <svg
          width={SIZE}
          height={SIZE}
          viewBox={`0 0 ${SIZE} ${SIZE}`}
          aria-hidden="true"
          focusable="false"
          style={{ display: "block", transform: "rotate(-90deg)" }}
        >
          <circle
            cx={SIZE / 2}
            cy={SIZE / 2}
            r={RADIUS}
            fill="none"
            stroke="color-mix(in srgb, var(--muted) 20%, transparent)"
            strokeWidth={STROKE}
          />
          <circle
            data-testid="context-ring-progress"
            cx={SIZE / 2}
            cy={SIZE / 2}
            r={RADIUS}
            fill="none"
            stroke={toneColor(tone)}
            strokeWidth={STROKE}
            strokeLinecap="round"
            strokeDasharray={CIRCUMFERENCE}
            strokeDashoffset={dashOffset}
            opacity={compacting ? 0.45 : 1}
            style={{
              transition:
                "stroke-dashoffset 420ms cubic-bezier(0.22, 0.61, 0.36, 1), stroke 220ms ease-out, opacity 160ms ease-out",
            }}
          />
        </svg>
      </button>

      {open && (
        <div
          id={POPOVER_ID}
          role="tooltip"
          data-testid="context-ring-popover"
          data-tone={tone}
          className="pointer-events-none absolute bottom-[calc(100%+8px)] right-[-8px] z-50 w-[228px] rounded-[8px] px-[10px] py-[8px] text-[11.5px] leading-[16px]"
          style={{
            backgroundColor: "var(--surface-solid)",
            border: "1px solid var(--border-strong)",
            boxShadow: "var(--shadow-floating)",
            color: "var(--ink)",
          }}
        >
          <div data-testid="context-ring-hint" className="flex items-start gap-[6px]">
            <span
              className="mt-[6px] h-[6px] w-[6px] shrink-0 rounded-full"
              style={{ backgroundColor: toneColor(tone) }}
              aria-hidden="true"
            />
            <span className="min-w-0">
              <span className="font-semibold tabular-nums">
                {percent}% context used
              </span>{" "}
              <span className="tabular-nums">({counts})</span>{" "}
              <span className="font-medium" style={{ color: hintColor }}>
                · {hint}
              </span>
            </span>
          </div>
        </div>
      )}
    </div>
  );
};
