import React, { useCallback, useEffect, useState } from "react";
import { useKotobaStore } from "../lib/store";
import { getUsageSummary } from "../lib/ipc";
import { computeStarCount, strataWave } from "../theme/strata";
import type { UsageSummary } from "../lib/types";

/** Compact token count: 3200 -> "3.2k", 272000 -> "272k", 850 -> "850". */
function formatTokenCount(value: number): string {
  if (value >= 10000) return `${Math.round(value / 1000)}k`;
  if (value >= 1000) return `${(value / 1000).toFixed(1).replace(/\.0$/, "")}k`;
  return String(value);
}

function formatCost(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "$0.00";
  if (value < 0.01) return "<$0.01";
  return `$${value.toFixed(2)}`;
}

interface TelemetryBarProps {
  onOpenCommandPalette: () => void;
  onOpenProviders: () => void;
}

/**
 * 24px bottom instrument telemetry strip.
 * Surfaces live provider link, active model/effort, streaming strata wave,
 * conversation turn depth, and progressive starfield count without cluttering the canvas.
 * Token usage is fetched via `getUsageSummary(activeConversationId)` and
 * falls back gracefully when usage is zero (estimated chars/4 context).
 */
export const TelemetryBar: React.FC<TelemetryBarProps> = ({
  onOpenCommandPalette,
  onOpenProviders,
}) => {
  // Granular derived selectors: streaming text deltas only mutate
  // streamingByConversation[...].text/thinking, so selecting the isStreaming
  // boolean (not the whole map) keeps this bar from re-rendering per token.
  const linked = useKotobaStore((s) => s.providers.some((p) => p.enabled));
  const activeModel = useKotobaStore((s) => {
    const enabledModels = s.models.filter((m) => m.enabled);
    return enabledModels.find((m) => m.id === s.selectedModelId) ?? enabledModels[0] ?? null;
  });
  const selectedEffort = useKotobaStore((s) => s.selectedEffort);
  const asciiMode = useKotobaStore((s) => s.asciiMode);
  const isStreaming = useKotobaStore((s) =>
    s.activeConversationId ? Boolean(s.streamingByConversation[s.activeConversationId]?.isStreaming) : false,
  );
  const turnCount = useKotobaStore((s) =>
    s.activeConversationId ? (s.messagesByConversation[s.activeConversationId]?.length ?? 0) : 0,
  );
  const activeConversationId = useKotobaStore((s) => s.activeConversationId);
  // Approximate context usage from committed messages only (chars / 4).
  // Streaming deltas live in streamingByConversation (not selected here),
  // so per-token updates never re-render this bar; this value only moves
  // when a message is committed to messagesByConversation.
  const contextTokens = useKotobaStore((s) => {
    const id = s.activeConversationId;
    if (!id) return 0;
    const msgs = s.messagesByConversation[id];
    if (!msgs || msgs.length === 0) return 0;
    let chars = 0;
    for (const m of msgs) chars += (m.content?.length ?? 0) + (m.thinking?.length ?? 0);
    return Math.round(chars / 4);
  });
  const contextWindow = activeModel?.context_window ?? null;
  const convArtifacts = useKotobaStore((s) => {
    if (!s.activeConversationId) return s.artifacts.length;
    let count = 0;
    for (const a of s.artifacts) if (a.conversation_id === s.activeConversationId) count++;
    return count;
  });
  const openArtifact = useKotobaStore((s) =>
    s.openArtifactId ? (s.artifacts.find((a) => a.id === s.openArtifactId) ?? null) : null,
  );
  const storeUsage = useKotobaStore((s) => s.usageSummary);
  const showTps = useKotobaStore((s) => s.showTps);
  const liveTps = useKotobaStore((s) => s.liveTps);
  const lastTps = useKotobaStore((s) => s.lastTps);
  const setShowTps = useKotobaStore((s) => s.setShowTps);

  const [waveStep, setWaveStep] = useState(0);
  const [usage, setUsage] = useState<UsageSummary | null>(storeUsage ?? null);

  const starCount = asciiMode === "off" ? 0 : computeStarCount(turnCount, convArtifacts);

  const refreshUsage = useCallback(async () => {
    try {
      const summary = await getUsageSummary(activeConversationId ?? undefined);
      setUsage(summary);
      // Keep the store in sync for any other consumer without loops.
      useKotobaStore.setState({ usageSummary: summary });
    } catch {
      // Graceful fallback: keep previous/estimated values.
    }
  }, [activeConversationId]);

  // Fetch real usage on conversation change and after streaming completes.
  useEffect(() => {
    void refreshUsage();
  }, [refreshUsage, activeConversationId]);

  useEffect(() => {
    if (isStreaming) return;
    if (turnCount === 0) return;
    void refreshUsage();
    // Re-run when a new message commits.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isStreaming, turnCount]);

  useEffect(() => {
    if (!isStreaming) return;
    const id = window.setInterval(() => {
      setWaveStep((s) => (s + 1) % 9);
    }, 110);
    return () => window.clearInterval(id);
  }, [isStreaming]);

  const inputTokens = usage?.total_input_tokens ?? 0;
  const outputTokens = usage?.total_output_tokens ?? 0;
  const totalCalls = usage?.total_calls ?? 0;
  const totalTokens = inputTokens + outputTokens;
  const hasRealUsage = totalTokens > 0 || totalCalls > 0;
  // Context % : prefer real total tokens, fall back to chars/4 estimate.
  const contextUsed = hasRealUsage ? totalTokens : contextTokens;
  const contextPct = contextWindow && contextWindow > 0 ? Math.min(100, (contextUsed / contextWindow) * 100) : 0;
  const showContext = hasRealUsage || contextTokens > 0;

  return (
    <footer
      aria-label="Workspace telemetry"
      data-testid="apsis-telemetry-bar"
      className="font-mono-code tabular-nums flex h-[24px] shrink-0 items-center justify-between gap-[12px] px-[12px] text-[11px] leading-[16px] select-none"
      style={{
        backgroundColor: "var(--rail-bg)",
        borderTop: "1px solid var(--rail-border)",
        color: "var(--rail-muted)",
      }}
    >
      {/* Left cluster: provider link + model + effort */}
      <div className="flex min-w-0 items-center gap-[10px]">
        <button
          type="button"
          onClick={onOpenProviders}
          className="kt-transition inline-flex items-center gap-[5px] hover:text-[var(--rail-ink)]"
          title="Configure model providers"
        >
          <span
            className="h-[6px] w-[6px] shrink-0 rounded-full"
            style={{
              backgroundColor: linked ? "var(--presence-mint)" : "var(--presence)",
            }}
            aria-hidden="true"
          />
          <span style={{ color: linked ? "var(--rail-ink-secondary)" : "var(--rail-muted)" }}>
            {linked ? "linked" : "offline"}
          </span>
        </button>

        {activeModel && (
          <>
            <span aria-hidden="true" style={{ opacity: 0.45 }}>
              ·
            </span>
            <span
              className="max-w-[180px] truncate"
              style={{ color: "var(--rail-ink-secondary)" }}
              title={activeModel.display_name}
            >
              {activeModel.display_name}
            </span>
          </>
        )}

        <span className="hidden sm:inline" aria-hidden="true" style={{ opacity: 0.45 }}>
          ·
        </span>
        <span className="hidden sm:inline">effort {selectedEffort}</span>
      </div>

      {/* Center cluster: live streaming strata wave or active studio */}
      <div className="hidden items-center gap-[8px] md:flex">
        {isStreaming ? (
          <span
            className="tracking-[0.08em]"
            style={{ color: "var(--presence)" }}
            role="status"
          >
            {strataWave(waveStep)} streaming
          </span>
        ) : openArtifact ? (
          <span className="truncate max-w-[240px]">
            {openArtifact.kind} · {openArtifact.title}
          </span>
        ) : hasRealUsage ? (
          <span data-testid="apsis-usage-meter" title={`Input ${inputTokens.toLocaleString()} · Output ${outputTokens.toLocaleString()}`}>
            ↑{formatTokenCount(inputTokens)} ↓{formatTokenCount(outputTokens)} · {totalCalls} {totalCalls === 1 ? "call" : "calls"}
            {usage && usage.estimated_cost_usd > 0 ? ` · ${formatCost(usage.estimated_cost_usd)}` : ""}
          </span>
        ) : null}
      </div>

      {/* Right cluster: depth + usage + context bar + star + palette */}
      <div className="flex min-w-0 shrink-0 items-center gap-[10px]">
        {turnCount > 0 && (
          <>
            <span title="Conversation turn depth">depth {turnCount}</span>
            <span aria-hidden="true" style={{ opacity: 0.45 }}>
              ·
            </span>
          </>
        )}
        {showContext && (
          <>
            <span
              data-testid="apsis-context-meter"
              className="hidden items-center gap-[6px] lg:inline-flex"
              title={
                contextWindow
                  ? `Estimated context usage · ~${contextUsed.toLocaleString()} tokens of ${contextWindow.toLocaleString()} window (${turnCount} turns, ${hasRealUsage ? "backend usage" : "chars / 4"})`
                  : `Estimated context usage · ~${contextUsed.toLocaleString()} tokens (${hasRealUsage ? "backend usage" : "chars / 4"})`
              }
            >
              <span>
                ~{formatTokenCount(contextUsed)}
                {contextWindow ? ` / ${formatTokenCount(contextWindow)}` : " tokens"}
                {contextWindow ? ` · ${contextPct.toFixed(0)}%` : ""}
              </span>
              {contextWindow ? (
                <span
                  data-testid="apsis-context-bar"
                  role="progressbar"
                  aria-valuenow={Math.round(contextPct)}
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-label="Context window usage"
                  className="inline-block h-[4px] w-[48px] overflow-hidden rounded-full"
                  style={{ backgroundColor: "var(--rail-border)" }}
                >
                  <span
                    className="block h-full rounded-full"
                    style={{
                      width: `${contextPct}%`,
                      backgroundColor: contextPct > 85 ? "var(--danger)" : "var(--presence)",
                    }}
                  />
                </span>
              ) : null}
            </span>
            <span aria-hidden="true" style={{ opacity: 0.45 }}>
              ·
            </span>
          </>
        )}
        <span
          title="Active sky stars (grows as conversations deepen)"
          style={{ color: "var(--rail-muted)" }}
        >
          ✦ {starCount}
        </span>
        <span aria-hidden="true" style={{ opacity: 0.45 }}>
          ·
        </span>
        {/* Optional tokens-per-second readout + 1-click TPS toggle chip */}
        <button
          type="button"
          onClick={() => void setShowTps(!showTps)}
          data-testid="tps-toggle"
          aria-pressed={showTps}
          title={showTps ? "Hide tokens per second" : "Show tokens per second"}
          className="kt-transition inline-flex items-center gap-[4px] rounded-[4px] px-[5px] py-[1px] hover:text-[var(--rail-ink)]"
          style={{
            backgroundColor: showTps ? "var(--accent-soft)" : undefined,
            border: showTps ? "1px solid var(--border-strong)" : undefined,
            color: showTps ? "var(--accent)" : "var(--rail-muted)",
            fontWeight: showTps ? 600 : 500,
          }}
        >
          {showTps ? (
            <span data-testid="tps-badge" title="Tokens per second">
              {(() => {
                const tps = liveTps ?? lastTps;
                return tps !== null && Number.isFinite(tps) ? `${tps.toFixed(1)} tok/s` : "— tok/s";
              })()}
            </span>
          ) : (
            <span>TPS</span>
          )}
        </button>
        <span aria-hidden="true" style={{ opacity: 0.45 }}>
          ·
        </span>
        <button
          type="button"
          onClick={onOpenCommandPalette}
          className="kt-transition hover:text-[var(--rail-ink)]"
          title="Open command palette (Ctrl+K)"
        >
          Ctrl+K
        </button>
      </div>
    </footer>
  );
};
