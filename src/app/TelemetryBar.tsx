import React, { useEffect, useState } from "react";
import { useKotobaStore } from "../lib/store";
import { computeStarCount, strataWave } from "../theme/strata";

/** Compact token count: 3200 -> "3.2k", 272000 -> "272k", 850 -> "850". */
function formatTokenCount(value: number): string {
  if (value >= 10000) return `${Math.round(value / 1000)}k`;
  if (value >= 1000) return `${(value / 1000).toFixed(1).replace(/\.0$/, "")}k`;
  return String(value);
}

interface TelemetryBarProps {
  onOpenCommandPalette: () => void;
  onOpenProviders: () => void;
}

/**
 * 24px bottom instrument telemetry strip.
 * Surfaces live provider link, active model/effort, streaming strata wave,
 * conversation turn depth, and progressive starfield count without cluttering the canvas.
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

  const [waveStep, setWaveStep] = useState(0);

  const starCount = asciiMode === "off" ? 0 : computeStarCount(turnCount, convArtifacts);

  useEffect(() => {
    if (!isStreaming) return;
    const id = window.setInterval(() => {
      setWaveStep((s) => (s + 1) % 9);
    }, 110);
    return () => window.clearInterval(id);
  }, [isStreaming]);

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
        ) : null}
      </div>

      {/* Right cluster: depth + starfield count + command palette hint */}
      <div className="flex shrink-0 items-center gap-[10px]">
        {turnCount > 0 && (
          <>
            <span title="Conversation turn depth">depth {turnCount}</span>
            <span aria-hidden="true" style={{ opacity: 0.45 }}>
              ·
            </span>
          </>
        )}
        {(turnCount > 0 || contextTokens > 0) && (
          <>
            <span
              data-testid="apsis-context-meter"
              title={
                contextWindow
                  ? `Estimated context usage · ~${contextTokens.toLocaleString()} tokens of ${contextWindow.toLocaleString()} window (${turnCount} turns, chars / 4)`
                  : `Estimated context usage · ~${contextTokens.toLocaleString()} tokens (chars / 4)`
              }
            >
              ~{formatTokenCount(contextTokens)}
              {contextWindow ? ` / ${formatTokenCount(contextWindow)}` : " tokens"}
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
