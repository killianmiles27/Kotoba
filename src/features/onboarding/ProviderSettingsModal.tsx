import React, { useMemo, useState, useEffect, useRef } from "react";
import { X, Plus, RefreshCw, Check, Search, Brain, Plug, CalendarClock, Sparkles, Trash2, Pencil, Play, Activity, Star, Lock, Download, Moon } from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import {
  getSettings,
  setSetting,
  getLocalAiStatus,
  setupLocalAi,
  rollbackLocalAi,
  cancelLocalAiSetup,
  startLocalAi,
  stopLocalAi,
  uninstallLocalAi,
  onLocalAiProgress,
  onLocalAiStatus,
} from "../../lib/ipc";
import type { LocalAiProgressEvent, LocalAiStatus } from "../../lib/types";
import { KotobaLogo } from "../../theme/KotobaLogo";
import { ThemesPanel } from "./ThemesPanel";
import { WebSearchPanel } from "./WebSearchPanel";
import { useDialogFocus } from "../../lib/useDialogFocus";
import { formatLocalAiGb, localAiSetupMessage, localAiTransferText } from "./localAiSetup";


interface ProviderSettingsModalProps {
  open: boolean;
  onClose: () => void;
  onAddProvider: () => void;
  /** Optional starting tab. Defaults to `providers` (AI Models) so existing
   *  callers that open Settings for providers keep landing there. */
  initialTab?: SettingsTab;
}

/** Crisp CSS-only sync indicator used while provider models sync. */
const SyncWave: React.FC = () => (
  <span
    aria-hidden="true"
    className="font-mono-code flex items-center gap-[5px] text-[10.5px] leading-[14px] tracking-[0.1em] uppercase"
  >
    <span
      className="h-[5px] w-[5px] shrink-0 animate-pulse rounded-full"
      style={{ backgroundColor: "var(--presence)" }}
    />
    syncing
  </span>
);

interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  title?: string;
}

interface SegmentedProps<T extends string> {
  label: string;
  /** Visible micro-caption when the row title already says it. Defaults to `label`. */
  caption?: string;
  layoutId: string;
  value: T;
  options: SegmentedOption<T>[];
  onChange: (value: T) => void;
  testId?: string;
}

function Segmented<T extends string>({
  label,
  caption,
  layoutId: _layoutId,
  value,
  options,
  onChange,
  testId,
}: SegmentedProps<T>) {
  void _layoutId; // legacy prop, kept for call-site compatibility; render is instant CSS only
  return (
    <div className="flex items-center gap-[8px]" data-testid={testId}>
      <span
        className="font-mono-code shrink-0 text-[10px] leading-[14px] tracking-[0.12em] uppercase"
        style={{ color: "var(--muted)" }}
      >
        {caption ?? label}
      </span>
      <div
        role="group"
        aria-label={label}
        className="relative flex items-center gap-[1px] rounded-[var(--radius-control)] p-[2px]"
        style={{
          backgroundColor: "var(--surface-2)",
          border: "1px solid var(--border)",
        }}
      >
        {options.map((option) => {
          const active = option.value === value;
          return (
            <button
              key={option.value}
              type="button"
              onClick={() => onChange(option.value)}
              aria-pressed={active}
              title={option.title}
              className="kt-transition relative flex h-[22px] items-center rounded-[3px] px-[8px] hover:bg-[var(--surface-hover)]"
              style={{
                fontSize: "11px",
                lineHeight: "14px",
                fontWeight: 500,
                transition: "background-color 120ms ease, border-color 120ms ease, color 120ms ease",
              }}
            >
              {active && (
                <span
                  className="kt-transition absolute inset-0 rounded-[3px]"
                  style={{
                    backgroundColor: "var(--bg-elevated)",
                    border: "1px solid var(--border-strong)",
                    transition: "background-color 120ms ease, border-color 120ms ease",
                  }}
                  aria-hidden="true"
                />
              )}
              <span
                className="kt-transition relative"
                style={{
                  color: active ? "var(--ink)" : "var(--muted)",
                  fontSize: "11px",
                  lineHeight: "14px",
                  fontWeight: 500,
                  transition: "color 120ms ease",
                }}
              >
                {option.label}
              </span>
              {active && (
                <span
                  className="relative ml-[5px] h-[4px] w-[4px] rounded-full"
                  style={{ backgroundColor: "var(--accent)" }}
                  aria-hidden="true"
                />
              )}
            </button>
          );
        })}
      </div>
    </div>
  );
}

type SettingsTab = "general" | "providers" | "themes" | "memory" | "search" | "scheduled" | "autonomy" | "mcp";

interface SwitchProps {
  id?: string;
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  describedBy?: string;
  testId?: string;
}

/**
 * Tactile switch: a real SR-only checkbox drives the painted track, so the
 * whole label toggles, keyboard focus lands on the input, and assistive tech
 * still gets a checkbox instead of a decoration.
 */
const Switch: React.FC<SwitchProps> = ({ id, checked, onChange, label, describedBy, testId }) => (
  <label data-testid={testId} className="flex shrink-0 cursor-pointer items-center gap-[8px]" title={label}>
    <input
      id={id}
      type="checkbox"
      className="peer sr-only"
      checked={checked}
      onChange={(e) => onChange(e.target.checked)}
      aria-label={label}
      aria-describedby={describedBy}
    />
    <span
      aria-hidden="true"
      className="relative flex h-[20px] w-[34px] items-center rounded-full px-[3px] transition-colors peer-focus-visible:outline peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-[var(--focus-ring)]"
      style={{
        backgroundColor: checked ? "var(--accent-btn)" : "var(--surface-2)",
        border: checked ? "1px solid var(--accent-btn)" : "1px solid var(--border-strong)",
        justifyContent: checked ? "flex-end" : "flex-start",
      }}
    >
      <span
        className="h-[14px] w-[14px] rounded-full"
        style={{ backgroundColor: checked ? "var(--accent-btn-ink)" : "var(--muted)" }}
      />
    </span>
    <span
      className="shrink-0 text-[11.5px] leading-[15px] font-medium"
      style={{ color: "var(--ink-secondary)" }}
    >
      {checked ? "On" : "Off"}
    </span>
  </label>
);

/** Quiet, centered empty state shared by the settings panels. */
const EmptyPanel: React.FC<{ icon: React.ReactNode; title: string; hint: string }> = ({ icon, title, hint }) => (
  <div
    className="flex flex-1 flex-col items-center justify-center gap-[8px] px-[12px] py-[24px] text-center"
    style={{ borderTop: "1px solid var(--border)" }}
  >
    <span
      aria-hidden="true"
      className="flex h-[30px] w-[30px] items-center justify-center rounded-full"
      style={{ backgroundColor: "var(--surface-2)", border: "1px solid var(--border)", color: "var(--muted)" }}
    >
      {icon}
    </span>
    <div className="min-w-0">
      <p className="text-[12.5px] leading-[18px] font-medium" style={{ color: "var(--ink-secondary)" }}>{title}</p>
      <p className="mt-[2px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>{hint}</p>
    </div>
  </div>
);

/** Constant-layout tab ids: plain strings, no motion-library layout projection. */
const SETTINGS_TABS: { id: SettingsTab; label: string; testId: string }[] = [
  { id: "general", label: "General", testId: "settings-tab-general" },
  { id: "providers", label: "AI Models", testId: "settings-tab-providers" },
  { id: "themes", label: "Themes", testId: "settings-tab-themes" },
  { id: "memory", label: "Memory", testId: "settings-tab-memory" },
  { id: "search", label: "Web Search", testId: "settings-tab-search" },
  { id: "scheduled", label: "Schedules", testId: "settings-tab-scheduled" },
  { id: "autonomy", label: "Permissions", testId: "settings-tab-autonomy" },
  { id: "mcp", label: "Connected Tools", testId: "settings-tab-mcp" },
];

/** Tabs shown under the ADVANCED divider in the settings sidebar. */
const ADVANCED_TAB_IDS: ReadonlySet<SettingsTab> = new Set<SettingsTab>(["autonomy", "mcp"]);

/** Human-friendly provider type labels (replaces raw technical slugs). */
const PROVIDER_KIND_LABELS: Record<string, string> = {
  chatgpt_oauth: "ChatGPT Account",
  anthropic: "Anthropic",
  openrouter: "OpenRouter",
  ollama: "Ollama on this PC",
  local_ai: "Built-in · runs on this PC",
  mistral: "Mistral",
  mistral_vibe: "Mistral Vibe",
  opencode_go: "OpenCode Go",
  command_code: "Command Code",
  muse_code: "Muse API",
  custom_openai: "Custom API",
  mock_studio: "Demo Mode",
};

function providerKindLabel(kind: string): string {
  return PROVIDER_KIND_LABELS[kind] ?? kind;
}

function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/* ------------------------------------------------------------------ */
/* Built-in Local AI card (AI Models tab)                              */
/* ------------------------------------------------------------------ */

/** `LocalAiStatus` plus the additive backend `upgrade_plan` (not yet in the shared wire type). */
type LocalAiStatusWithUpgradePlan = LocalAiStatus & {
  upgrade_plan?: { download_bytes?: number } | null;
};

/**
 * One quiet card in the AI Models tab: download the built-in model, see its
 * live state, put it to sleep, or make it the default. No URLs, no keys.
 */
const LocalAiCard: React.FC = () => {
  const refreshProviders = useKotobaStore((s) => s.refreshProviders);
  const syncProviderModels = useKotobaStore((s) => s.syncProviderModels);
  const bulkToggleModels = useKotobaStore((s) => s.bulkToggleModels);
  const setSelectedModel = useKotobaStore((s) => s.setSelectedModel);
  const setDefaultModel = useKotobaStore((s) => s.setDefaultModel);

  const [status, setStatus] = useState<LocalAiStatus | null>(null);
  const [progress, setProgress] = useState<LocalAiProgressEvent | null>(null);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Set when the user taps Cancel so the stopped setup stays calm, not an error.
  const cancelledRef = useRef(false);

  useEffect(() => {
    let disposed = false;
    const offs: Array<() => void> = [];
    const keep = (off: () => void) => {
      if (disposed) off();
      else offs.push(off);
    };
    void onLocalAiProgress((ev) => {
      if (disposed) return;
      setProgress(ev);
      if (!cancelledRef.current && ev.error) setError(localAiSetupMessage(ev.error));
      if (ev.stage === "ready") setError(null);
    }).then(keep);
    void onLocalAiStatus((next) => {
      if (!disposed) setStatus(next);
    }).then(keep);
    void getLocalAiStatus()
      .then((next) => {
        if (!disposed) setStatus(next);
      })
      .catch(() => {});
    return () => {
      disposed = true;
      for (const off of offs) off();
    };
  }, []);

  /** Enable the installed model and (optionally) make it Kotoba's default. */
  const adoptModel = async (next: LocalAiStatus) => {
    const providerId = next.provider_id;
    if (providerId) {
      try {
        await refreshProviders();
      } catch {
        // Ignore — the list refreshes on the next bootstrap.
      }
      try {
        await syncProviderModels(providerId);
      } catch {
        // The install already created the model row; keep going.
      }
      try {
        await bulkToggleModels(providerId, "all");
      } catch {
        // Best effort only.
      }
    }
    const rows = () =>
      providerId
        ? useKotobaStore.getState().models.filter((m) => m.provider_id === providerId)
        : useKotobaStore.getState().models.filter((m) => /local ai/i.test(m.display_name));
    const picked =
      (next.model_id
        ? rows().find((m) => m.id === next.model_id || m.model_id === next.model_id)
        : undefined) ??
      rows().find((m) => m.enabled) ??
      rows()[0];
    if (picked) {
      try {
        await setDefaultModel(picked.id);
      } catch {
        setSelectedModel(picked.id);
      }
    }
  };

  const handleSetup = async () => {
    if (working) return;
    cancelledRef.current = false;
    setWorking(true);
    setError(null);
    setProgress(null);
    try {
      const next = await setupLocalAi();
      setStatus(next);
      if (next.installed && !status?.provider_id) {
        await adoptModel(next);
      } else if (!next.installed && !cancelledRef.current) {
        setError("Setup stopped before it finished. You can try again whenever you're ready.");
      }
    } catch (e) {
      if (!cancelledRef.current) setError(localAiSetupMessage(e));
      const latest = await getLocalAiStatus().catch(() => null);
      if (latest) setStatus(latest);
    } finally {
      setWorking(false);
    }
  };

  const handleCancel = async () => {
    cancelledRef.current = true;
    try {
      await cancelLocalAiSetup();
    } catch (e) {
      console.warn("[local-ai] cancel failed", e);
    }
    setProgress(null);
    setWorking(false);
    const latest = await getLocalAiStatus().catch(() => null);
    if (latest) setStatus(latest);
  };

  const handleRollback = async () => {
    if (working) return;
    setWorking(true);
    setError(null);
    try {
      setStatus(await rollbackLocalAi());
    } catch (e) {
      setError(localAiSetupMessage(e));
    } finally {
      setWorking(false);
    }
  };

  const handleSleep = async () => {
    setWorking(true);
    setError(null);
    try {
      setStatus(await stopLocalAi());
    } catch (e) {
      console.warn("[local-ai] stop failed", e);
      setError("Couldn't put Local AI to sleep. Try again in a moment.");
    } finally {
      setWorking(false);
    }
  };

  const handleWake = async () => {
    setWorking(true);
    setError(null);
    try {
      setStatus(await startLocalAi());
    } catch (e) {
      console.warn("[local-ai] start failed", e);
      setError("Couldn't wake Local AI. Try again in a moment.");
    } finally {
      setWorking(false);
    }
  };

  const [confirmUninstall, setConfirmUninstall] = useState(false);

  const handleUseAsDefault = async () => {
    if (!status) return;
    setWorking(true);
    setError(null);
    try {
      await adoptModel(status);
    } catch (e) {
      console.warn("[local-ai] default model failed", e);
      setError("Couldn't switch to Local AI. Try again in a moment.");
    } finally {
      setWorking(false);
    }
  };

  const handleUninstall = async () => {
    setWorking(true);
    setError(null);
    // Capture the Local AI provider/model before uninstalling so we can tell
    // whether the persisted default pointed at a model that is going away.
    const removedPid = status?.provider_id;
    const removedModelId = status?.model_id;
    const stateBefore = useKotobaStore.getState();
    const removedModelRowIds = new Set(
      stateBefore.models
        .filter(
          (m) =>
            (removedPid ? m.provider_id === removedPid : false) ||
            (removedModelId ? m.id === removedModelId || m.model_id === removedModelId : false),
        )
        .map((m) => m.id),
    );
    const wasDefaultModelRemoved = Boolean(
      stateBefore.defaultModelId &&
        (removedModelRowIds.has(stateBefore.defaultModelId) ||
          stateBefore.defaultModelId === removedModelId),
    );
    try {
      const next = await uninstallLocalAi();
      setStatus(next);
      setConfirmUninstall(false);
      await refreshProviders().catch(() => {});
      if (removedPid) {
        useKotobaStore.setState((st) => {
          const models = st.models.filter((m) => m.provider_id !== removedPid);
          const selectedModelId =
            st.selectedModelId && models.some((m) => m.id === st.selectedModelId)
              ? st.selectedModelId
              : (models.find((m) => m.enabled)?.id ?? null);
          return { models, selectedModelId };
        });
      }
      // Never leave `defaultModelId` pointing at the uninstalled model:
      // reassign it to the first remaining enabled model, or clear it.
      if (wasDefaultModelRemoved) {
        const remaining = useKotobaStore.getState().models;
        const replacement = remaining.find((m) => m.enabled) ?? remaining[0] ?? null;
        await setDefaultModel(replacement?.id ?? null).catch(() => undefined);
      }
    } catch (e) {
      console.warn("[local-ai] uninstall failed", e);
      setError(errMsg(e));
    } finally {
      setWorking(false);
    }
  };

  const upgradeDownloadBytes =
    (status as LocalAiStatusWithUpgradePlan | null)?.upgrade_plan?.download_bytes ?? 0;
  const installed = Boolean(status?.installed);
  const downloading =
    Boolean(progress && !progress.done) ||
    Boolean(status?.downloading) ||
    (working && !installed);
  const percent = Math.max(0, Math.min(100, Math.round(progress?.percent ?? 0)));
  const transfer = localAiTransferText(progress);
  const stageLabel = progress?.label ?? (status?.update_available ? "Updating Local AI…" : "Preparing Local AI…");
  const pill = downloading
    ? { label: status?.update_available ? "Updating" : "Setting up", color: "var(--accent)" }
    : status?.starting
    ? { label: "Waking up…", color: "var(--accent)" }
    : status?.running
      ? { label: "Active", color: "var(--presence-mint)" }
      : { label: "Ready · Sleeps when idle", color: "var(--muted)" };

  // Quiet one-liner when the PC cannot run the built-in model.
  if (status && !status.hardware.eligible) {
    return (
      <div
        data-testid="local-ai-card-unavailable"
        className="mb-[14px] flex shrink-0 items-start gap-[8px] rounded-[var(--radius-card)] px-[12px] py-[10px]"
        style={{ backgroundColor: "var(--surface-2)", border: "1px solid var(--border)" }}
      >
        <Lock
          className="mt-[2px] h-[13px] w-[13px] shrink-0"
          strokeWidth={1.75}
          style={{ color: "var(--muted)" }}
          aria-hidden="true"
        />
        <div className="min-w-0">
          <div className="text-[12px] leading-[17px] font-medium" style={{ color: "var(--ink-secondary)" }}>
            Built-in Local AI
          </div>
          <div className="mt-[2px] text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
            {status.hardware.reason ?? "Local AI needs a compatible NVIDIA graphics card with 8+ GB of memory."}
          </div>
        </div>
      </div>
    );
  }

  if (!status) {
    return (
      <div
        data-testid="local-ai-card-loading"
        className="mb-[14px] flex shrink-0 items-center gap-[7px] px-[2px] text-[11.5px] leading-[16px]"
        style={{ color: "var(--muted)" }}
      >
        <span
          aria-hidden="true"
          className="h-[10px] w-[10px] animate-spin rounded-full"
          style={{ border: "1.5px solid var(--border-strong)", borderTopColor: "var(--accent)" }}
        />
        Built-in Local AI · checking this PC…
      </div>
    );
  }

  return (
    <div
      data-testid="local-ai-card"
      className="mb-[14px] shrink-0 rounded-[var(--radius-card)] px-[12px] py-[11px]"
      style={{ backgroundColor: "var(--surface-2)", border: "1px solid var(--border)" }}
    >
      <div className="flex items-start gap-[8px]">
        <span
          className="mt-[1px] flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[var(--radius-control)]"
          style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
          aria-hidden="true"
        >
          <Lock className="h-[12px] w-[12px]" strokeWidth={1.85} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-[6px]">
            <span className="text-[12.5px] leading-[17px] font-semibold" style={{ color: "var(--ink)" }}>
              Built-in Local AI
            </span>
            {installed && (
              <span
                data-testid="local-ai-status-pill"
                className="font-mono-code inline-flex items-center gap-[4px] rounded-[3px] px-[5px] py-[1px] text-[9px] leading-[13px] tracking-[0.08em] uppercase"
                style={{ backgroundColor: "var(--bg-elevated)", color: pill.color }}
              >
                <span
                  className="h-[4px] w-[4px] rounded-full"
                  style={{ backgroundColor: pill.color }}
                  aria-hidden="true"
                />
                {pill.label}
              </span>
            )}
          </div>
          <div className="mt-[3px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            {status.legacy_inkling
              ? "Your existing Inkling model is on this PC. Switch to Qwen 4 when you’re ready to download it."
              : installed
              ? "Qwen 4 starts automatically when you chat and turns off after 5 minutes idle to save memory."
              : `Run Qwen 4 offline after a download of about ${formatLocalAiGb(status.total_size_gb)} GB.`}
          </div>

          <div className="mt-[9px] flex flex-wrap items-center gap-[6px]">
            {installed && !downloading ? (
              <>
                {(status.update_available || status.legacy_inkling) && (
                  <button
                    type="button"
                    onClick={() => void handleSetup()}
                    disabled={working}
                    data-testid="local-ai-upgrade-btn"
                    className="kt-btn-primary flex h-[28px] items-center gap-[5px] px-[10px] text-[11.5px] leading-[15px] font-semibold disabled:opacity-50"
                  >
                    <RefreshCw className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
                    <span>{status.legacy_inkling ? `Switch to Qwen 4 (~${formatLocalAiGb(status.total_size_gb)} GB)` : upgradeDownloadBytes > 0 ? `Update Local AI (~${formatLocalAiGb(upgradeDownloadBytes / 1_000_000_000)} GB)` : "Update Local AI"}</span>
                  </button>
                )}
                {status.rollback_available && (
                  <button
                    type="button"
                    onClick={() => void handleRollback()}
                    disabled={working}
                    data-testid="local-ai-rollback-btn"
                    className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[15px] font-medium disabled:opacity-50"
                  >
                    Use previous runtime
                  </button>
                )}
                {status.running ? (
                  <button
                    type="button"
                    onClick={() => void handleSleep()}
                    disabled={working}
                    data-testid="local-ai-sleep-btn"
                    className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[10px] text-[11.5px] leading-[15px] font-medium disabled:opacity-50"
                  >
                    <Moon className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
                    <span>Sleep now</span>
                  </button>
                ) : (
                  <>
                    <button
                      type="button"
                      onClick={() => void handleWake()}
                      disabled={working || status.starting}
                      data-testid="local-ai-test-btn"
                      className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[10px] text-[11.5px] leading-[15px] font-medium disabled:opacity-50"
                    >
                      <Play className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
                      <span>{status.starting ? "Waking…" : "Test"}</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleUseAsDefault()}
                      disabled={working}
                      data-testid="local-ai-default-btn"
                      className="kt-btn-primary flex h-[28px] items-center gap-[5px] px-[10px] text-[11.5px] leading-[15px] font-semibold disabled:opacity-50"
                    >
                      <Star className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
                      <span>Use as default</span>
                    </button>
                  </>
                )}
                {confirmUninstall ? (
                  <>
                    <button
                      type="button"
                      onClick={() => void handleUninstall()}
                      disabled={working}
                      data-testid="local-ai-confirm-remove-btn"
                      className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[10px] text-[11.5px] leading-[15px] font-semibold disabled:opacity-50"
                      style={{ color: "var(--danger)", borderColor: "var(--danger)" }}
                    >
                      <Trash2 className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
                      <span>{working ? "Removing…" : "Confirm removal"}</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => setConfirmUninstall(false)}
                      disabled={working}
                      data-testid="local-ai-cancel-remove-btn"
                      className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[15px] font-medium disabled:opacity-50"
                    >
                      Cancel
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    onClick={() => setConfirmUninstall(true)}
                    disabled={working}
                    data-testid="local-ai-remove-btn"
                    title="Delete downloaded Local AI model & runtime to free disk space"
                    className="kt-btn-secondary flex h-[28px] items-center gap-[5px] px-[9px] text-[11.5px] leading-[15px] font-medium hover:text-[var(--danger)] disabled:opacity-50"
                  >
                    <Trash2 className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
                    <span>Remove</span>
                  </button>
                )}
              </>
            ) : !downloading ? (
              <button
                type="button"
                onClick={() => void handleSetup()}
                disabled={working}
                data-testid="local-ai-setup-btn"
                className="kt-btn-primary flex h-[28px] items-center gap-[5px] px-[10px] text-[11.5px] leading-[15px] font-semibold disabled:opacity-50"
              >
                <Download className="h-[12px] w-[12px]" strokeWidth={1.85} aria-hidden="true" />
                <span>Download &amp; Set Up</span>
              </button>
            ) : null}
          </div>

          {downloading && (
            <div className="mt-[10px] flex flex-col gap-[7px]" data-testid="local-ai-progress">
              <div className="flex items-baseline justify-between gap-[10px]">
                <span className="text-[11.5px] leading-[16px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                  {stageLabel}
                </span>
                <span className="font-mono-code tabular-nums text-[10.5px] leading-[15px]" style={{ color: "var(--ink-secondary)" }}>
                  {percent}%
                </span>
              </div>
              <div
                role="progressbar"
                aria-label="Local AI setup progress"
                aria-valuenow={percent}
                aria-valuemin={0}
                aria-valuemax={100}
                className="h-[5px] w-full overflow-hidden rounded-full"
                style={{ backgroundColor: "var(--rail-border)" }}
              >
                <div
                  className="h-full rounded-full"
                  style={{
                    width: `${percent}%`,
                    backgroundColor: "var(--accent)",
                    transition: "width 180ms ease",
                  }}
                />
              </div>
              <div className="flex items-center justify-between gap-[10px]">
                <span className="font-mono-code tabular-nums text-[10px] leading-[14px]" style={{ color: "var(--muted)" }}>
                  {transfer}
                </span>
                <button
                  type="button"
                  onClick={() => void handleCancel()}
                  data-testid="local-ai-cancel"
                  className="kt-btn-secondary h-[24px] px-[8px] text-[10.5px] leading-[14px] font-medium"
                >
                  Cancel
                </button>
              </div>
            </div>
          )}

          {(error || (status.last_error && !downloading)) && (
            <p
              role="alert"
              data-testid="local-ai-error"
              className="mt-[8px] overflow-hidden rounded-[var(--radius-control)] px-[9px] py-[7px] text-[11px] leading-[16px]"
              style={{
                backgroundColor: "var(--danger-bg)",
                color: "var(--danger)",
                border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)",
              }}
            >
              {error ?? localAiSetupMessage(status.last_error)}
            </p>
          )}
        </div>
      </div>
    </div>
  );
};

/** Version shipped in package.json — shown when the backend has no real build info. */
const APP_VERSION_FALLBACK = "0.1.0";

/** Strip a leading "v" and treat empty / all-zero placeholder builds as unknown. */
function normalizeAppVersion(raw: string | null | undefined): string | null {
  const trimmed = (raw ?? "").trim().replace(/^v/i, "");
  if (!trimmed || /^0+(\.0+)*$/.test(trimmed)) return null;
  return trimmed;
}

/** `v0.1.0` on its own until a real, newer release is actually known. */
function appVersionCaption(
  info: { current_version?: string | null; latest_version?: string | null } | null,
): string {
  const current = normalizeAppVersion(info?.current_version) ?? APP_VERSION_FALLBACK;
  const latest = normalizeAppVersion(info?.latest_version);
  return latest && latest !== current ? `v${current} · latest v${latest}` : `v${current}`;
}

/** Parse a free-form args field (space-separated or JSON array) to args_json. */
function parseArgsInput(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "[]";
  if (trimmed.startsWith("[")) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (Array.isArray(parsed)) return JSON.stringify(parsed.map(String));
    } catch {
      // fall through to whitespace split
    }
  }
  return JSON.stringify(trimmed.split(/\s+/).filter(Boolean));
}

function formatArgs(argsJson: string): string {
  try {
    const parsed = JSON.parse(argsJson) as unknown;
    if (Array.isArray(parsed)) return parsed.map(String).join(" ");
  } catch {
    // show raw
  }
  return argsJson;
}

/* ------------------------------------------------------------------ */
/* Memory tab                                                          */
/* ------------------------------------------------------------------ */
const MemoryPanel: React.FC = () => {
  const memories = useKotobaStore((s) => s.memories);
  const loadMemories = useKotobaStore((s) => s.loadMemories);
  const addMemory = useKotobaStore((s) => s.addMemory);
  const updateMemory = useKotobaStore((s) => s.updateMemory);
  const deleteMemory = useKotobaStore((s) => s.deleteMemory);
  const [content, setContent] = useState("");
  const [category, setCategory] = useState("general");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editContent, setEditContent] = useState("");
  const [editCategory, setEditCategory] = useState("general");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    // Bootstrap already loaded memories into the store; only fetch when empty.
    if (useKotobaStore.getState().memories.length > 0) return;
    void loadMemories().catch((e: unknown) => setError(errMsg(e)));
  }, [loadMemories]);

  const handleAdd = async () => {
    const trimmed = content.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setError(null);
    try {
      await addMemory(trimmed, category.trim() || "general");
      setContent("");
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  const handleSave = async (id: string) => {
    const trimmed = editContent.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setError(null);
    try {
      await updateMemory(id, trimmed, editCategory.trim() || "general");
      setEditingId(null);
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div data-testid="settings-panel-memory" className="flex min-h-0 flex-1 flex-col p-[18px]">
      <div className="mb-[12px] flex flex-wrap items-start justify-between gap-[8px]">
        <div className="min-w-0">
          <div className="flex items-center gap-[7px]">
            <Brain className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>Memory</div>
            <span className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {String(memories.length).padStart(2, "0")} NOTES
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Durable notes Kotoba recalls across sessions.
          </div>
        </div>
      </div>

      <div className="mb-[10px] flex flex-wrap items-end gap-[8px]">
        <div className="min-w-[200px] flex-1">
          <label htmlFor="memory-content" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>New memory</label>
          <input id="memory-content" type="text" value={content} onChange={(e) => setContent(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") void handleAdd(); }} placeholder="e.g. Prefers concise summaries" aria-label="New memory content" data-testid="memory-content" className="kt-field w-full" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <div>
          <label htmlFor="memory-category" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Category</label>
          <input id="memory-category" type="text" value={category} onChange={(e) => setCategory(e.target.value)} placeholder="general" aria-label="Memory category" data-testid="memory-category" className="kt-field w-[130px]" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <button type="button" onClick={() => void handleAdd()} disabled={!content.trim() || busy} aria-label="Add memory" data-testid="memory-add-btn" className="kt-btn-primary flex h-[36px] shrink-0 items-center gap-[6px] px-[12px] text-[12px] leading-[16px] font-semibold">
          <Plus className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
          <span>Add</span>
        </button>
      </div>

      {error && (
        <div role="alert" className="mb-[10px] rounded-[var(--radius-control)] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)" }}>
          {error}
        </div>
      )}

      {memories.length === 0 ? (
        <EmptyPanel
          icon={<Brain className="h-[14px] w-[14px]" strokeWidth={1.75} />}
          title="No memories yet"
          hint="Add one above and Kotoba will carry it across sessions."
        />
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto" style={{ borderTop: "1px solid var(--border)" }}>
          {memories.map((m) => (
            <div key={m.id} data-testid="memory-item" className="flex min-h-[48px] w-full items-start justify-between gap-[10px] px-[8px] py-[7px]" style={{ borderBottom: "1px solid var(--border)" }}>
              {editingId === m.id ? (
                <div className="min-w-0 flex-1">
                  <textarea value={editContent} onChange={(e) => setEditContent(e.target.value)} rows={2} aria-label="Edit memory content" data-testid="memory-edit-content" className="kt-field w-full" style={{ height: "auto", paddingTop: "7px", paddingBottom: "7px", fontSize: "12.5px", lineHeight: "18px" }} />
                  <div className="mt-[6px] flex items-center gap-[6px]">
                    <input type="text" value={editCategory} onChange={(e) => setEditCategory(e.target.value)} aria-label="Edit memory category" data-testid="memory-edit-category" className="kt-field w-[130px]" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
                    <button type="button" onClick={() => void handleSave(m.id)} disabled={!editContent.trim() || busy} aria-label="Save memory" data-testid="memory-save-btn" className="kt-btn-primary flex h-[30px] items-center gap-[5px] px-[10px] text-[12px] leading-[16px] font-semibold">
                      <Check className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
                      <span>Save</span>
                    </button>
                    <button type="button" onClick={() => setEditingId(null)} disabled={busy} aria-label="Cancel edit" className="kt-btn-secondary h-[30px] px-[10px] text-[12px] leading-[16px] font-medium">
                      <span>Cancel</span>
                    </button>
                  </div>
                </div>
              ) : (
                <>
                  <div className="min-w-0 flex-1">
                    <div className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink)" }}>{m.content}</div>
                    <span className="font-mono-code mt-[3px] inline-block rounded-[3px] px-[5px] py-[1px] text-[9.5px] leading-[13px] tracking-[0.08em] uppercase" style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}>{m.category}</span>
                  </div>
                  <div className="flex shrink-0 items-center gap-[2px]">
                    <button type="button" onClick={() => { setEditingId(m.id); setEditContent(m.content); setEditCategory(m.category); setError(null); }} aria-label={`Edit memory ${m.content.slice(0, 24)}`} title="Edit" data-testid="memory-edit-btn" className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center">
                      <Pencil className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                    </button>
                    <button type="button" onClick={() => { void deleteMemory(m.id).catch((e: unknown) => setError(errMsg(e))); }} aria-label={`Delete memory ${m.content.slice(0, 24)}`} title="Delete" data-testid="memory-delete-btn" className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center hover:text-[var(--danger)]">
                      <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                    </button>
                  </div>
                </>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
};

/* ------------------------------------------------------------------ */
/* MCP tab                                                             */
/* ------------------------------------------------------------------ */
const McpPanel: React.FC = () => {
  const mcpServers = useKotobaStore((s) => s.mcpServers);
  const mcpHealthById = useKotobaStore((s) => s.mcpHealthById);
  const loadMcpServers = useKotobaStore((s) => s.loadMcpServers);
  const upsertMcpServer = useKotobaStore((s) => s.upsertMcpServer);
  const setMcpServerEnabled = useKotobaStore((s) => s.setMcpServerEnabled);
  const probeMcpServerById = useKotobaStore((s) => s.probeMcpServerById);
  const removeMcpServer = useKotobaStore((s) => s.removeMcpServer);
  const [name, setName] = useState("");
  const [command, setCommand] = useState("");
  const [args, setArgs] = useState("");
  const [busy, setBusy] = useState(false);
  const [probingId, setProbingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    // Bootstrap already loaded MCP servers into the store; only fetch when empty.
    if (useKotobaStore.getState().mcpServers.length > 0) return;
    void loadMcpServers().catch((e: unknown) => setError(errMsg(e)));
  }, [loadMcpServers]);

  const handleAdd = async () => {
    if (!name.trim() || !command.trim() || busy) return;
    setBusy(true);
    setError(null);
    try {
      await upsertMcpServer({ name: name.trim(), command: command.trim(), args_json: parseArgsInput(args), enabled: true });
      setName("");
      setCommand("");
      setArgs("");
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  const handleProbe = async (id: string) => {
    if (probingId) return;
    setProbingId(id);
    setError(null);
    try {
      await probeMcpServerById(id);
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setProbingId(null);
    }
  };

  return (
    <div data-testid="settings-panel-mcp" className="flex min-h-0 flex-1 flex-col p-[18px]">
      <div className="mb-[12px] flex flex-wrap items-start justify-between gap-[8px]">
        <div className="min-w-0">
          <div className="flex items-center gap-[7px]">
            <Plug className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>MCP servers</div>
            <span className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {mcpServers.filter((s) => s.enabled).length} active
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Model Context Protocol tools Kotoba can call.
          </div>
        </div>
      </div>

      <div className="mb-[10px] flex flex-wrap items-end gap-[8px]">
        <div>
          <label htmlFor="mcp-name" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Name</label>
          <input id="mcp-name" type="text" value={name} onChange={(e) => setName(e.target.value)} placeholder="Filesystem" aria-label="MCP server name" data-testid="mcp-name" className="kt-field w-[150px]" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <div>
          <label htmlFor="mcp-command" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Command</label>
          <input id="mcp-command" type="text" value={command} onChange={(e) => setCommand(e.target.value)} placeholder="npx" aria-label="MCP server command" data-testid="mcp-command" className="kt-field w-[120px]" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <div className="min-w-[160px] flex-1">
          <label htmlFor="mcp-args" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Args</label>
          <input id="mcp-args" type="text" value={args} onChange={(e) => setArgs(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") void handleAdd(); }} placeholder="-y @modelcontextprotocol/server-filesystem" aria-label="MCP server args" data-testid="mcp-args" className="kt-field w-full" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <button type="button" onClick={() => void handleAdd()} disabled={!name.trim() || !command.trim() || busy} aria-label="Add MCP server" data-testid="mcp-add-btn" className="kt-btn-primary flex h-[36px] shrink-0 items-center gap-[6px] px-[12px] text-[12px] leading-[16px] font-semibold">
          <Plus className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
          <span>Add</span>
        </button>
      </div>

      {error && (
        <div role="alert" className="mb-[10px] rounded-[var(--radius-control)] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)" }}>
          {error}
        </div>
      )}

      {mcpServers.length === 0 ? (
        <EmptyPanel
          icon={<Plug className="h-[14px] w-[14px]" strokeWidth={1.75} />}
          title="No MCP servers connected"
          hint="Add a server above, then Probe Health to verify it."
        />
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto" style={{ borderTop: "1px solid var(--border)" }}>
          {mcpServers.map((server) => {
            const health = mcpHealthById[server.id];
            const probing = probingId === server.id;
            return (
              <div key={server.id} data-testid="mcp-item" className="flex min-h-[56px] w-full items-start justify-between gap-[10px] px-[8px] py-[7px]" style={{ borderBottom: "1px solid var(--border)" }}>
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-[7px]">
                    <span className="h-[6px] w-[6px] shrink-0 rounded-full" style={{ backgroundColor: server.enabled ? "var(--presence-mint)" : "var(--presence)" }} aria-hidden="true" />
                    <span className="truncate text-[12.5px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>{server.name}</span>
                    {health && (
                      <span data-testid="mcp-health-status" className="font-mono-code flex items-center gap-[5px] text-[10px] leading-[14px] uppercase" style={{ color: health.available ? "var(--presence-mint)" : "var(--presence)" }} title={health.message}>
                        {health.available ? "healthy" : "unavailable"}
                      </span>
                    )}
                  </div>
                  <div className="font-mono-code truncate pl-[13px] text-[10.5px] leading-[15px]" style={{ color: "var(--muted)" }} title={health?.message ?? `${server.command} ${formatArgs(server.args_json)}`}>
                    {server.command}
                    {formatArgs(server.args_json) ? ` ${formatArgs(server.args_json)}` : ""}
                  </div>
                  {health && (
                    <div className="truncate pl-[13px] text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>{health.message}</div>
                  )}
                </div>
                <div className="flex shrink-0 items-center gap-[4px]">
                  <button type="button" onClick={() => { void setMcpServerEnabled(server.id, !server.enabled).catch((e: unknown) => setError(errMsg(e))); }} role="switch" aria-checked={server.enabled} aria-label={`${server.enabled ? "Disable" : "Enable"} ${server.name}`} title={server.enabled ? "Disable server" : "Enable server"} data-testid="mcp-toggle-btn" className="kt-transition flex h-[24px] w-[36px] shrink-0 items-center rounded-full px-[3px]" style={{ backgroundColor: server.enabled ? "var(--accent-btn)" : "var(--surface-2)", justifyContent: server.enabled ? "flex-end" : "flex-start" }}>
                    <span className="h-[16px] w-[16px] shrink-0 rounded-full" style={{ backgroundColor: server.enabled ? "var(--accent-btn-ink)" : "var(--muted)" }} aria-hidden="true" />
                  </button>
                  <button type="button" onClick={() => void handleProbe(server.id)} disabled={probing} aria-label={`Probe health of ${server.name}`} title="Probe health" data-testid="mcp-probe-btn" className="kt-btn-secondary h-[28px] px-[8px] text-[11.5px] leading-[16px] font-medium">
                    <span className="flex items-center gap-[5px]">
                      <Activity className={probing ? "h-[12px] w-[12px] animate-pulse" : "h-[12px] w-[12px]"} strokeWidth={1.75} aria-hidden="true" />
                      <span>{probing ? "Probing…" : "Probe Health"}</span>
                    </span>
                  </button>
                  <button type="button" onClick={() => { void removeMcpServer(server.id).catch((e: unknown) => setError(errMsg(e))); }} aria-label={`Delete MCP server ${server.name}`} title="Delete" data-testid="mcp-delete-btn" className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center hover:text-[var(--danger)]">
                    <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
};

/* ------------------------------------------------------------------ */
/* Scheduled tab                                                       */
/* ------------------------------------------------------------------ */
const SCHEDULE_PRESETS = [
  { label: "Daily 9am", cron: "0 9 * * *", scheduleLabel: "Daily at 9:00 AM" },
  { label: "Weekly Monday", cron: "0 9 * * 1", scheduleLabel: "Every Monday at 9:00 AM" },
  { label: "Hourly", cron: "0 * * * *", scheduleLabel: "Every hour" },
];

const ScheduledPanel: React.FC = () => {
  const scheduledTasks = useKotobaStore((s) => s.scheduledTasks);
  const loadScheduledTasks = useKotobaStore((s) => s.loadScheduledTasks);
  const createScheduledTask = useKotobaStore((s) => s.createScheduledTask);
  const setScheduledTaskEnabled = useKotobaStore((s) => s.setScheduledTaskEnabled);
  const runScheduledTaskNow = useKotobaStore((s) => s.runScheduledTaskNow);
  const removeScheduledTask = useKotobaStore((s) => s.removeScheduledTask);
  const [name, setName] = useState("");
  const [prompt, setPrompt] = useState("");
  const [cron, setCron] = useState("");
  const [scheduleLabel, setScheduleLabel] = useState("");
  const [busy, setBusy] = useState(false);
  const [runningId, setRunningId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    // Bootstrap already loaded scheduled tasks into the store; only fetch when empty.
    if (useKotobaStore.getState().scheduledTasks.length > 0) return;
    void loadScheduledTasks().catch((e: unknown) => setError(errMsg(e)));
  }, [loadScheduledTasks]);

  const applyPreset = (preset: (typeof SCHEDULE_PRESETS)[number]) => {
    setCron(preset.cron);
    setScheduleLabel(preset.scheduleLabel);
    setError(null);
  };

  const handleCreate = async () => {
    if (!name.trim() || !prompt.trim() || !cron.trim() || busy) return;
    setBusy(true);
    setError(null);
    try {
      await createScheduledTask({ name: name.trim(), prompt: prompt.trim(), cron_expr: cron.trim(), schedule_label: scheduleLabel.trim() || cron.trim() });
      setName("");
      setPrompt("");
      setCron("");
      setScheduleLabel("");
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  const handleRun = async (id: string) => {
    if (runningId) return;
    setRunningId(id);
    setError(null);
    try {
      await runScheduledTaskNow(id);
      await loadScheduledTasks().catch(() => {});
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setRunningId(null);
    }
  };

  return (
    <div data-testid="settings-panel-scheduled" className="flex min-h-0 flex-1 flex-col p-[18px]">
      <div className="mb-[12px] flex flex-wrap items-start justify-between gap-[8px]">
        <div className="min-w-0">
          <div className="flex items-center gap-[7px]">
            <CalendarClock className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>Scheduled tasks</div>
            <span className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {scheduledTasks.filter((t) => t.enabled).length} active
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Recurring prompts Kotoba runs on a cron schedule.
          </div>
        </div>
      </div>

      <div className="mb-[8px] flex flex-wrap items-center gap-[6px]">
        <span className="font-mono-code text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>Quick presets</span>
        {SCHEDULE_PRESETS.map((preset) => (
          <button key={preset.label} type="button" onClick={() => applyPreset(preset)} aria-label={`Use preset ${preset.label}`} data-testid={`schedule-preset-${preset.label.toLowerCase().replace(/\s+/g, "-")}`} className="kt-btn-secondary h-[26px] px-[9px] text-[11.5px] leading-[16px] font-medium" style={{ border: "1px solid var(--border)" }}>
            <span>{preset.label}</span>
          </button>
        ))}
      </div>

      <div className="mb-[10px] flex flex-wrap items-end gap-[8px]">
        <div>
          <label htmlFor="task-name" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Name</label>
          <input id="task-name" type="text" value={name} onChange={(e) => setName(e.target.value)} placeholder="Morning briefing" aria-label="Task name" data-testid="task-name" className="kt-field w-[170px]" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <div>
          <label htmlFor="task-cron" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Cron</label>
          <input id="task-cron" type="text" value={cron} onChange={(e) => setCron(e.target.value)} placeholder="0 9 * * *" aria-label="Task cron expression" data-testid="task-cron" className="kt-field w-[140px] font-mono-code" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <div className="min-w-[160px] flex-1">
          <label htmlFor="task-label" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Schedule label</label>
          <input id="task-label" type="text" value={scheduleLabel} onChange={(e) => setScheduleLabel(e.target.value)} placeholder="Daily at 9:00 AM" aria-label="Task schedule label" data-testid="task-label" className="kt-field w-full" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
        </div>
        <button type="button" onClick={() => void handleCreate()} disabled={!name.trim() || !prompt.trim() || !cron.trim() || busy} aria-label="Create scheduled task" data-testid="task-create-btn" className="kt-btn-primary flex h-[36px] shrink-0 items-center gap-[6px] px-[12px] text-[12px] leading-[16px] font-semibold">
          <Plus className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
          <span>Create</span>
        </button>
      </div>
      <div className="mb-[10px]">
        <label htmlFor="task-prompt" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Prompt</label>
        <textarea id="task-prompt" value={prompt} onChange={(e) => setPrompt(e.target.value)} rows={2} placeholder="Prompt Kotoba runs each time…" aria-label="Task prompt" data-testid="task-prompt" className="kt-field w-full" style={{ height: "auto", paddingTop: "7px", paddingBottom: "7px", fontSize: "12.5px", lineHeight: "18px" }} />
      </div>

      {error && (
        <div role="alert" className="mb-[10px] rounded-[var(--radius-control)] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)" }}>
          {error}
        </div>
      )}

      {scheduledTasks.length === 0 ? (
        <EmptyPanel
          icon={<CalendarClock className="h-[14px] w-[14px]" strokeWidth={1.75} />}
          title="No scheduled tasks yet"
          hint="Pick a preset or write a cron expression above."
        />
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto" style={{ borderTop: "1px solid var(--border)" }}>
          {scheduledTasks.map((task) => (
            <div key={task.id} data-testid="scheduled-task-item" className="flex min-h-[56px] w-full items-start justify-between gap-[10px] px-[8px] py-[7px]" style={{ borderBottom: "1px solid var(--border)" }}>
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-[7px]">
                  <span className="h-[6px] w-[6px] shrink-0 rounded-full" style={{ backgroundColor: task.enabled ? "var(--presence-mint)" : "var(--presence)" }} aria-hidden="true" />
                  <span className="truncate text-[12.5px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>{task.name}</span>
                </div>
                <div className="truncate pl-[13px] text-[11.5px] leading-[16px]" style={{ color: "var(--ink-secondary)" }} title={task.prompt}>{task.prompt}</div>
                <div className="font-mono-code truncate pl-[13px] text-[10.5px] leading-[15px]" style={{ color: "var(--muted)" }}>
                  {task.schedule_label} · {task.cron_expr}
                  {task.last_run_at ? ` · last run ${task.last_run_at}` : " · never run"}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-[4px]">
                <button type="button" onClick={() => { void setScheduledTaskEnabled(task.id, !task.enabled).catch((e: unknown) => setError(errMsg(e))); }} role="switch" aria-checked={task.enabled} aria-label={`${task.enabled ? "Disable" : "Enable"} ${task.name}`} title={task.enabled ? "Disable task" : "Enable task"} data-testid="scheduled-task-toggle-btn" className="kt-transition flex h-[24px] w-[36px] shrink-0 items-center rounded-full px-[3px]" style={{ backgroundColor: task.enabled ? "var(--accent-btn)" : "var(--surface-2)", justifyContent: task.enabled ? "flex-end" : "flex-start" }}>
                  <span className="h-[16px] w-[16px] shrink-0 rounded-full" style={{ backgroundColor: task.enabled ? "var(--accent-btn-ink)" : "var(--muted)" }} aria-hidden="true" />
                </button>
                <button type="button" onClick={() => void handleRun(task.id)} disabled={runningId === task.id} aria-label={`Run ${task.name} now`} title="Run now" data-testid="scheduled-task-run-btn" className="kt-btn-secondary h-[28px] px-[8px] text-[11.5px] leading-[16px] font-medium">
                  <span className="flex items-center gap-[5px]">
                    <Play className="h-[12px] w-[12px]" strokeWidth={1.75} aria-hidden="true" />
                    <span>{runningId === task.id ? "Running…" : "Run Now"}</span>
                  </span>
                </button>
                <button type="button" onClick={() => { void removeScheduledTask(task.id).catch((e: unknown) => setError(errMsg(e))); }} aria-label={`Delete scheduled task ${task.name}`} title="Delete" data-testid="scheduled-task-delete-btn" className="kt-btn-icon flex h-[26px] w-[26px] items-center justify-center hover:text-[var(--danger)]">
                  <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
};

/* ------------------------------------------------------------------ */
/* Autonomy tab (#6)                                                    */
/* ------------------------------------------------------------------ */
type AutonomyMode = "autonomous" | "confirm_destructive" | "confirm_all";

const AUTONOMY_OPTIONS: { value: AutonomyMode; title: string; badge: string; description: string }[] = [
  {
    value: "autonomous",
    title: "Autonomous",
    badge: "Advanced",
    description: "Browse, edit, and create freely. Kotoba only pauses if you click Pause AI.",
  },
  {
    value: "confirm_destructive",
    title: "Confirm risky actions",
    badge: "Default · Recommended",
    description: "Ask before submitting external web forms, deleting files, or sending external messages.",
  },
  {
    value: "confirm_all",
    title: "Strict",
    badge: "Most cautious",
    description: "Confirm every browser click/type and file write.",
  },
];

function isAutonomyMode(value: string | undefined): value is AutonomyMode {
  return value === "autonomous" || value === "confirm_destructive" || value === "confirm_all";
}

const AutonomyPanel: React.FC = () => {
  const bootstrapSettings = useKotobaStore((s) => s.bootstrap?.settings);
  const [mode, setMode] = useState<AutonomyMode>(() => {
    const stored = bootstrapSettings?.["autonomyMode"];
    return isAutonomyMode(stored) ? stored : "confirm_destructive";
  });
  const [loading, setLoading] = useState(() => !bootstrapSettings);
  const [saving, setSaving] = useState(false);
  const [savedNote, setSavedNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    // Bootstrap settings are already loaded in the store — no IPC needed.
    const settings = useKotobaStore.getState().bootstrap?.settings;
    if (settings) {
      const stored = settings["autonomyMode"];
      if (isAutonomyMode(stored)) setMode(stored);
      setLoading(false);
      return;
    }
    void getSettings()
      .then((settings) => {
        const stored = settings["autonomyMode"];
        if (isAutonomyMode(stored)) setMode(stored);
      })
      .catch((e: unknown) => setError(errMsg(e)))
      .finally(() => setLoading(false));
  }, []);

  const handleSelect = async (value: AutonomyMode) => {
    if (saving || value === mode) return;
    setMode(value);
    setSaving(true);
    setError(null);
    setSavedNote(null);
    try {
      await setSetting("autonomyMode", value);
      setSavedNote("Saved");
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div data-testid="settings-panel-autonomy" className="flex min-h-0 flex-1 flex-col p-[18px]">
      <div className="mb-[12px] flex flex-wrap items-start justify-between gap-[8px]">
        <div className="min-w-0">
          <div className="flex items-center gap-[7px]">
            <Sparkles className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>Permissions</div>
            <span className="font-mono-code text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {loading ? "loading…" : saving ? "saving…" : savedNote ? savedNote : "changes save immediately"}
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            How freely Kotoba acts before asking you.
          </div>
        </div>
      </div>

      {error && (
        <div role="alert" className="mb-[10px] rounded-[var(--radius-control)] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)" }}>
          {error}
        </div>
      )}

      <div role="radiogroup" aria-label="Autonomy mode" data-testid="autonomy-options" className="flex flex-col gap-[8px]">
        {AUTONOMY_OPTIONS.map((option) => {
          const active = option.value === mode;
          return (
            <button
              key={option.value}
              type="button"
              role="radio"
              aria-checked={active}
              data-testid={`autonomy-option-${option.value}`}
              onClick={() => void handleSelect(option.value)}
              disabled={loading || saving}
              className="kt-transition flex w-full items-start gap-[10px] rounded-[var(--radius-card)] px-[12px] py-[10px] text-left"
              style={{
                backgroundColor: active ? "var(--surface-hover)" : "var(--bg-elevated)",
                border: active ? "1px solid var(--border-strong)" : "1px solid var(--border)",
              }}
            >
              <span className="mt-[2px] flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-full" style={{ border: active ? "2px solid var(--presence-cyan)" : "2px solid var(--border-strong)" }} aria-hidden="true">
                {active && <span className="h-[7px] w-[7px] rounded-full" style={{ backgroundColor: "var(--accent)" }} />}
              </span>
              <span className="min-w-0 flex-1">
                <span className="flex flex-wrap items-center gap-[7px]">
                  <span className="text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>{option.title}</span>
                  <span className="font-mono-code rounded-[3px] px-[5px] py-[1px] text-[9.5px] leading-[13px] tracking-[0.08em] uppercase" style={{ backgroundColor: active ? "var(--accent-soft)" : "var(--surface-2)", color: active ? "var(--accent)" : "var(--muted)" }}>
                    {option.badge}
                  </span>
                </span>
                <span className="mt-[2px] block text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>{option.description}</span>
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
};

/**
 * General tab — appearance, preview, speed and updates in calm,
 * well-spaced rows with plain-English subtitles. All controls keep
 * their original store round-trips and data-testid hooks.
 */
const GeneralPanel: React.FC = () => {
  const previewMode = useKotobaStore((s) => s.previewMode);
  const setPreviewMode = useKotobaStore((s) => s.setPreviewMode);
  const colorMode = useKotobaStore((s) => s.colorMode);
  const setColorMode = useKotobaStore((s) => s.setColorMode);
  const showTps = useKotobaStore((s) => s.showTps);
  const setShowTps = useKotobaStore((s) => s.setShowTps);
  const showComposerWren = useKotobaStore((s) => s.showComposerWren);
  const setShowComposerWren = useKotobaStore((s) => s.setShowComposerWren);
  const updateInfo = useKotobaStore((s) => s.updateInfo);
  const checkingUpdate = useKotobaStore((s) => s.checkingUpdate);
  const installingUpdate = useKotobaStore((s) => s.installingUpdate);
  const updateStatus = useKotobaStore((s) => s.updateStatus);
  const checkForUpdates = useKotobaStore((s) => s.checkForUpdates);
  const installAvailableUpdate = useKotobaStore((s) => s.installAvailableUpdate);
  const [customInstructions, setCustomInstructions] = useState("");
  const [instructionsLoading, setInstructionsLoading] = useState(true);
  const [instructionsError, setInstructionsError] = useState<string | null>(null);

  useEffect(() => {
    let mounted = true;
    void getSettings().then((settings) => {
      if (mounted) setCustomInstructions(settings["custom_instructions"] ?? "");
    }).catch((error: unknown) => {
      if (mounted) setInstructionsError(errMsg(error));
    }).finally(() => {
      if (mounted) setInstructionsLoading(false);
    });
    return () => { mounted = false; };
  }, []);

  const rowTitle: React.CSSProperties = { fontSize: "13px", lineHeight: "18px", fontWeight: 600, color: "var(--ink)" };
  const rowSub: React.CSSProperties = { fontSize: "12px", lineHeight: "17px", color: "var(--muted)" };

  return (
    <div data-testid="settings-panel-general" className="min-h-0 flex-1 overflow-y-auto p-[24px]">
      <div className="mx-auto w-full max-w-[560px]">
        <div className="pb-[16px]">
          <h3 className="text-[15px] leading-[21px] font-semibold" style={{ color: "var(--ink)" }}>General</h3>
          <p className="mt-[3px] text-[12.5px] leading-[18px]" style={{ color: "var(--muted)" }}>
            Appearance, app updates, and workspace preferences.
          </p>
        </div>

        <div className="py-[18px]" style={{ borderTop: "1px solid var(--border)" }}>
          <label htmlFor="settings-custom-instructions" style={rowTitle}>Custom instructions</label>
          <p className="mt-[2px]" style={rowSub}>Optional preferences Kotoba remembers across every chat (tone, role, or formatting).</p>
          <textarea
            id="settings-custom-instructions"
            data-testid="settings-custom-instructions"
            value={customInstructions}
            disabled={instructionsLoading}
            onChange={(event) => setCustomInstructions(event.target.value)}
            onBlur={() => {
              setInstructionsError(null);
              void setSetting("custom_instructions", customInstructions).catch((error: unknown) => setInstructionsError(errMsg(error)));
            }}
            rows={3}
            className="mt-[8px] w-full resize-y rounded-[var(--radius-control)] p-[10px] text-[13px]"
            style={{ backgroundColor: "var(--surface-solid)", border: "1px solid var(--border-strong)", color: "var(--ink)" }}
          />
          {instructionsError && <p role="alert" className="mt-[4px] flex items-start gap-[6px] text-[12px]" style={{ color: "var(--danger)" }}>{instructionsError}</p>}
        </div>

        <div data-testid="update-check-card" className="mb-[18px] rounded-[var(--radius-card)] p-[16px]" style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}>
          <div className="flex flex-wrap items-start justify-between gap-x-[12px] gap-y-[8px]">
            <div className="min-w-[220px] flex-1">
              <div style={rowTitle}>App Updates (Stable)</div>
              <div className="mt-[2px]" style={rowSub}>Your chats, logins, and settings stay put when you update.</div>
              <div role="status" className="font-mono-code tabular-nums mt-[6px] text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
                {appVersionCaption(updateInfo)}
                {updateStatus ? ` · ${updateStatus}` : ""}
              </div>
            </div>
            <div className="flex shrink-0 items-center gap-[8px]">
              <button
                type="button"
                data-testid="update-check-btn"
                onClick={() => void checkForUpdates()}
                disabled={checkingUpdate || installingUpdate}
                className="kt-btn-secondary flex h-[30px] shrink-0 items-center px-[11px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
                style={{ border: "1px solid var(--border-strong)" }}
              >
                {checkingUpdate ? "Checking…" : "Check for updates"}
              </button>
              {updateInfo?.update_available && (
                <button
                  type="button"
                  data-testid="update-install-btn"
                  onClick={() => void installAvailableUpdate()}
                  disabled={checkingUpdate || installingUpdate}
                  className="kt-btn-primary flex h-[30px] shrink-0 items-center px-[11px] text-[12px] leading-[16px] font-semibold disabled:opacity-60"
                >
                  {installingUpdate ? "Updating…" : "Install update"}
                </button>
              )}
            </div>
          </div>
        </div>

        <div className="flex flex-wrap items-start justify-between gap-x-[16px] gap-y-[10px] py-[18px]" style={{ borderTop: "1px solid var(--border)" }}>
          <div className="min-w-[220px] flex-1">
            <div style={rowTitle}>Appearance mode</div>
            <div className="mt-[2px]" style={rowSub}>Dark is easier at night. Light is easier in a bright room.</div>
          </div>
          <Segmented
            label="Mode"
            layoutId="kotoba-appearance-mode"
            value={colorMode}
            testId="appearance-mode-toggle"
            options={[
              { value: "dark", label: "Dark" },
              { value: "light", label: "Light" },
            ]}
            onChange={(mode) => void setColorMode(mode)}
          />
        </div>

        <div className="flex flex-wrap items-start justify-between gap-x-[16px] gap-y-[10px] py-[18px]" style={{ borderTop: "1px solid var(--border)" }}>
          <div className="min-w-[220px] flex-1">
            <div style={rowTitle}>Studio preview</div>
            <div className="mt-[2px]" style={rowSub}>Choose how Office files look: clean exports, or matched to your theme.</div>
          </div>
          <Segmented
            label="Preview"
            layoutId="kotoba-appearance-preview"
            value={previewMode}
            testId="preview-mode-toggle"
            options={[
              {
                value: "true_paper",
                label: "True export",
                title: "Show Docs, Sheets, and Slides as clean unthemed paper/export previews",
              },
              {
                value: "themed",
                label: "Kotoba themed",
                title: "Theme studio canvases in Kotoba dark mode",
              },
            ]}
            onChange={(mode) => void setPreviewMode(mode)}
          />
        </div>

        <div className="flex flex-wrap items-center justify-between gap-x-[16px] gap-y-[8px] py-[18px]" style={{ borderTop: "1px solid var(--border)" }}>
          <div className="min-w-[220px] flex-1">
            <label htmlFor="composer-companion-toggle" style={rowTitle}>Composer companion</label>
            <div id="composer-companion-description" className="mt-[2px]" style={rowSub}>Show the little bird above the message box that reacts as you work.</div>
          </div>
          <Switch
            id="composer-companion-toggle"
            checked={showComposerWren}
            onChange={setShowComposerWren}
            label="Show the composer companion bird"
            describedBy="composer-companion-description"
          />
        </div>

        <div className="flex flex-wrap items-center justify-between gap-x-[16px] gap-y-[8px] py-[18px]" style={{ borderTop: "1px solid var(--border)" }}>
          <div className="min-w-[220px] flex-1">
            <div style={rowTitle}>Show speed pill</div>
            <div className="mt-[2px]" style={rowSub}>Show how fast replies are writing beside the model picker.</div>
          </div>
          <Switch
            testId="show-tps-toggle"
            checked={showTps}
            onChange={(next) => void setShowTps(next)}
            label="Show live generation speed (tokens per second)"
          />
        </div>
      </div>
    </div>
  );
};

/**
 * Provider & model instrument — crisp opaque Settings shell (no glass blur,
 * no motion-library overhead), trimmed in the active binder accent so Settings
 * reads as one more tab in the binder rather than a separate app.
 */
const ProviderSettingsModalInner: React.FC<ProviderSettingsModalProps> = ({
  open,
  onClose,
  onAddProvider,
  initialTab,
}) => {
  const initialTabValue: SettingsTab = initialTab ?? "providers";
  const providers = useKotobaStore((s) => s.providers);
  const models = useKotobaStore((s) => s.models);
  const memories = useKotobaStore((s) => s.memories);
  const mcpServers = useKotobaStore((s) => s.mcpServers);
  const scheduledTasks = useKotobaStore((s) => s.scheduledTasks);
  const removeProvider = useKotobaStore((s) => s.removeProvider);
  const editProvider = useKotobaStore((s) => s.editProvider);
  const addCustomModel = useKotobaStore((s) => s.addCustomModel);
  const syncProviderModels = useKotobaStore((s) => s.syncProviderModels);
  const toggleModel = useKotobaStore((s) => s.toggleModel);
  const bulkToggleModels = useKotobaStore((s) => s.bulkToggleModels);
  const defaultModelId = useKotobaStore((s) => s.defaultModelId);
  const setDefaultModel = useKotobaStore((s) => s.setDefaultModel);

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<SettingsTab>(initialTabValue);
  const [filter, setFilter] = useState("");
  const [syncing, setSyncing] = useState(false);
  const [syncedAt, setSyncedAt] = useState<number | null>(null);
  const [syncError, setSyncError] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [editingProvider, setEditingProvider] = useState(false);
  const [editName, setEditName] = useState("");
  const [editBaseUrl, setEditBaseUrl] = useState("");
  const [editApiKey, setEditApiKey] = useState("");
  const [savingEdit, setSavingEdit] = useState(false);
  const [newModelId, setNewModelId] = useState("");
  const [addingModel, setAddingModel] = useState(false);
  const [modelError, setModelError] = useState<string | null>(null);
  const [showAddModel, setShowAddModel] = useState(false);
  const syncedTimer = useRef<number | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  // Where the last press started. A scrim click only dismisses when the press
  // AND the click both land on the scrim itself.
  const scrimMouseDownTargetRef = useRef<EventTarget | null>(null);

  // APG tabs keyboard grammar: arrows move focus + activate (automatic
  // activation), Home/End jump to the ends. Tabs use roving tabindex
  // (active tab 0, others -1), so without this the inactive tabs are
  // unreachable by keyboard. Left/Right serve horizontal pills;
  // Up/Down serve the vertical sidebar.
  const handleTabListKeyDown = (e: React.KeyboardEvent) => {
    const currentIndex = SETTINGS_TABS.findIndex((t) => t.id === activeTab);
    let nextIndex: number | null = null;
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      nextIndex = (currentIndex + 1) % SETTINGS_TABS.length;
    } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      nextIndex = (currentIndex - 1 + SETTINGS_TABS.length) % SETTINGS_TABS.length;
    } else if (e.key === "Home") {
      nextIndex = 0;
    } else if (e.key === "End") {
      nextIndex = SETTINGS_TABS.length - 1;
    } else {
      return;
    }
    e.preventDefault();
    const nextTab = SETTINGS_TABS[nextIndex];
    setActiveTab(nextTab.id);
    tabRefs.current[nextIndex]?.focus();
  };

  useEffect(() => {
    if (!open) return;
    setActiveTab(initialTabValue);
  }, [open, initialTabValue]);

  useEffect(() => {
    if (!open) return;
    setSelectedId((prev) =>
      prev && providers.some((p) => p.id === prev) ? prev : providers[0]?.id ?? null,
    );
    setSyncError(null);
    setFilter("");
    setConfirmRemove(false);
    setEditingProvider(false);
    setEditApiKey("");
    setNewModelId("");
    setModelError(null);
    setShowAddModel(false);
  }, [open, providers]);

  // Topmost-only Escape + Tab trap + focus restore (shared dialog stack).
  // Must run before the panel-focus effect below so the invoker is saved first.
  useDialogFocus("provider-settings", panelRef, { open, onEscape: onClose });

  useEffect(() => {
    if (!open) return;
    panelRef.current?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) {
      setSyncedAt(null);
      if (syncedTimer.current !== null) {
        window.clearTimeout(syncedTimer.current);
        syncedTimer.current = null;
      }
    }
  }, [open]);

  useEffect(
    () => () => {
      if (syncedTimer.current !== null) window.clearTimeout(syncedTimer.current);
    },
    [],
  );

  const activeProvider = useMemo(
    () => providers.find((p) => p.id === selectedId) ?? null,
    [providers, selectedId],
  );
  const providerModels = useMemo(() => {
    if (!activeProvider) return [] as typeof models;
    return models.filter((m) => m.provider_id === activeProvider.id);
  }, [activeProvider, models]);
  const filteredModels = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return providerModels;
    return providerModels.filter(
      (m) =>
        m.display_name.toLowerCase().includes(q) ||
        m.model_id.toLowerCase().includes(q),
    );
  }, [providerModels, filter]);
  const enabledTotal = useMemo(() => models.filter((m) => m.enabled).length, [models]);

  const handleSync = async () => {
    if (!activeProvider) return;
    setSyncing(true);
    setSyncError(null);
    setSyncedAt(null);
    try {
      await syncProviderModels(activeProvider.id);
      setSyncedAt(Date.now());
      if (syncedTimer.current !== null) window.clearTimeout(syncedTimer.current);
      syncedTimer.current = window.setTimeout(() => setSyncedAt(null), 2600);
    } catch (e) {
      setSyncError(e instanceof Error ? e.message : String(e));
    } finally {
      setSyncing(false);
    }
  };

  const handleOpenEdit = () => {
    if (!activeProvider) return;
    setEditingProvider(true);
    setEditName(activeProvider.name);
    setEditBaseUrl(activeProvider.base_url ?? "");
    setEditApiKey("");
    setSyncError(null);
    setConfirmRemove(false);
  };

  const handleCancelEdit = () => {
    setEditingProvider(false);
    setEditApiKey("");
    setSyncError(null);
  };

  const handleSaveEdit = async () => {
    if (!activeProvider) return;
    const name = editName.trim();
    if (!name || savingEdit) return;
    setSavingEdit(true);
    setSyncError(null);
    try {
      await editProvider({
        id: activeProvider.id,
        name,
        base_url: editBaseUrl.trim() ? editBaseUrl.trim() : null,
        api_key: editApiKey.trim() ? editApiKey.trim() : null,
      });
      setEditingProvider(false);
      setEditApiKey("");
    } catch (e) {
      setSyncError(e instanceof Error ? e.message : String(e));
    } finally {
      setSavingEdit(false);
    }
  };

  const handleRemoveProvider = async () => {
    if (!activeProvider) return;
    setSyncError(null);
    try {
      await removeProvider(activeProvider.id);
      setConfirmRemove(false);
      setEditingProvider(false);
    } catch (e) {
      setSyncError(e instanceof Error ? e.message : String(e));
    }
  };

  const handleAddModel = async () => {
    if (!activeProvider) return;
    const modelId = newModelId.trim();
    if (!modelId || addingModel) return;
    setAddingModel(true);
    setModelError(null);
    try {
      await addCustomModel(activeProvider.id, modelId, modelId);
      setNewModelId("");
    } catch (e) {
      setModelError(e instanceof Error ? e.message : String(e));
    } finally {
      setAddingModel(false);
    }
  };

  return (
          <div
            key="provider-settings-modal"
            role="dialog"
            aria-modal="true"
            aria-label="Settings"
            data-testid="provider-settings-modal"
            className="fixed inset-0 z-[60] flex items-center justify-center p-[24px]"
            style={{ backgroundColor: "var(--modal-scrim)" }}
            onMouseDown={(e) => {
              // Record where the press started; dismissing on mousedown would
              // kill an unsaved form when a drag starts in an input and ends
              // on the scrim (or a text selection runs out of the panel).
              scrimMouseDownTargetRef.current = e.target;
            }}
            onClick={(e) => {
              const startedOnScrim = scrimMouseDownTargetRef.current === e.currentTarget;
              scrimMouseDownTargetRef.current = null;
              if (startedOnScrim && e.target === e.currentTarget) onClose();
            }}
          >
            <div
              ref={panelRef}
              tabIndex={-1}
              className="relative z-[61] flex h-[min(640px,calc(100vh-48px))] w-full max-w-[900px] flex-col overflow-hidden rounded-[var(--radius-modal)]"
              style={{
                backgroundColor: "var(--surface-solid)",
                border: "1px solid var(--border-strong)",
                boxShadow: "var(--shadow-floating)",
                fontSize: "13px",
              }}
            >
              {/* Binder rim tick — the same 2px accent used by every shell dialog */}
              <span
                aria-hidden="true"
                className="pointer-events-none absolute top-0 left-[20px] h-[2px] w-[30px]"
                style={{ backgroundColor: "var(--accent)" }}
              />

              {/* Single 50px modal header */}
              <div
                className="flex h-[50px] shrink-0 items-center justify-between gap-[12px] px-[20px]"
                style={{ borderBottom: "1px solid var(--border)" }}
              >
                <div className="flex min-w-0 items-center gap-[10px]">
                  <KotobaLogo size={20} />
                  <h2
                    className="truncate text-[15px] leading-[21px] font-semibold tracking-[-0.01em]"
                    style={{ color: "var(--ink)" }}
                  >
                    Settings
                  </h2>
                  {providers.length > 0 ? (
                    <span
                      className="hidden shrink-0 text-[11px] leading-[15px] md:inline"
                      style={{ color: "var(--muted)" }}
                    >
                      {providers.length} connected · {enabledTotal} model{enabledTotal === 1 ? "" : "s"}
                    </span>
                  ) : activeTab === "providers" ? (
                    <span
                      className="hidden shrink-0 text-[11px] leading-[15px] md:inline"
                      style={{ color: "var(--muted)" }}
                    >
                      No AI connected
                    </span>
                  ) : null}
                </div>

                <button
                  type="button"
                  onClick={onClose}
                  aria-label="Close provider settings"
                  title="Close (Esc)"
                  className="kt-btn-icon flex h-[30px] w-[30px] shrink-0 items-center justify-center"
                >
                  <X className="h-[15px] w-[15px]" strokeWidth={1.75} />
                </button>
              </div>

              {/* Settings body: left sidebar on sm+, horizontal pills on narrow */}
              <div className="flex min-h-0 flex-1 flex-col sm:flex-row">
                {/* Narrow (<sm): wrap every tab onto visible rows instead of a
                    clipped horizontal scroll — at the 600px window minimum the
                    nowrap strip hid Permissions and Connected Tools with no
                    scroll affordance. sm+ keeps the unchanged vertical rail. */}
                <nav
                  role="tablist"
                  aria-label="Settings sections"
                  data-testid="settings-tabs"
                  onKeyDown={handleTabListKeyDown}
                  className="flex shrink-0 flex-row flex-wrap items-center gap-[4px] border-b px-[12px] py-[8px] sm:w-[184px] sm:flex-col sm:flex-nowrap sm:items-stretch sm:overflow-x-hidden sm:overflow-y-auto sm:border-r sm:border-b-0 sm:px-[10px] sm:py-[14px]"
                  style={{
                    backgroundColor: "var(--bg-elevated)",
                    borderColor: "var(--border)",
                  }}
                >
                  {SETTINGS_TABS.filter((t) => !ADVANCED_TAB_IDS.has(t.id)).map((tab) => {
                    const index = SETTINGS_TABS.indexOf(tab);
                    const active = tab.id === activeTab;
                    const count =
                      tab.id === "memory" ? memories.length :
                      tab.id === "mcp" ? mcpServers.length :
                      tab.id === "scheduled" ? scheduledTasks.length :
                      null;
                    return (
                      <button
                        key={tab.id}
                        ref={(el) => { tabRefs.current[index] = el; }}
                        id={`settings-tab-${tab.id}`}
                        type="button"
                        role="tab"
                        aria-selected={active}
                        aria-controls={`settings-panel-${tab.id}`}
                        tabIndex={active ? 0 : -1}
                        data-testid={tab.testId}
                        onClick={() => setActiveTab(tab.id)}
                        className="relative flex h-[32px] w-auto shrink-0 items-center gap-[6px] rounded-[var(--radius-control)] px-[10px] text-left whitespace-nowrap hover:bg-[var(--surface-hover)] sm:w-full"
                        style={{
                          backgroundColor: active ? "var(--surface-hover)" : "transparent",
                          color: active ? "var(--ink)" : "var(--muted)",
                          fontSize: "12.5px",
                          lineHeight: "18px",
                          fontWeight: active ? 600 : 500,
                        }}
                      >
                        {active && (
                          <span
                            aria-hidden="true"
                            className="absolute top-[7px] bottom-[7px] left-0 hidden w-[2px] rounded-[1px] sm:block"
                            style={{ backgroundColor: "var(--accent)" }}
                          />
                        )}
                        <span className="min-w-0 flex-1 truncate">{tab.label}</span>
                        {count !== null && count > 0 && (
                          <span className="font-mono-code tabular-nums shrink-0 rounded-[3px] px-[4px] py-[1px] text-[9.5px] leading-[12px]" style={{ backgroundColor: active ? "var(--accent-soft)" : "var(--surface-2)", color: active ? "var(--accent)" : "var(--muted)" }}>
                            {count}
                          </span>
                        )}
                      </button>
                    );
                  })}
                  <div aria-hidden="true" className="hidden items-center gap-[8px] px-[6px] pt-[14px] pb-[6px] sm:flex">
                    <span className="font-mono-code shrink-0 text-[9.5px] leading-[13px] tracking-[0.16em] uppercase" style={{ color: "var(--muted)" }}>Advanced</span>
                    <span className="h-px flex-1" style={{ backgroundColor: "var(--border)" }} />
                  </div>
                  {SETTINGS_TABS.filter((t) => ADVANCED_TAB_IDS.has(t.id)).map((tab) => {
                    const index = SETTINGS_TABS.indexOf(tab);
                    const active = tab.id === activeTab;
                    const count =
                      tab.id === "memory" ? memories.length :
                      tab.id === "mcp" ? mcpServers.length :
                      tab.id === "scheduled" ? scheduledTasks.length :
                      null;
                    return (
                      <button
                        key={tab.id}
                        ref={(el) => { tabRefs.current[index] = el; }}
                        id={`settings-tab-${tab.id}`}
                        type="button"
                        role="tab"
                        aria-selected={active}
                        aria-controls={`settings-panel-${tab.id}`}
                        tabIndex={active ? 0 : -1}
                        data-testid={tab.testId}
                        onClick={() => setActiveTab(tab.id)}
                        className="relative flex h-[32px] w-auto shrink-0 items-center gap-[6px] rounded-[var(--radius-control)] px-[10px] text-left whitespace-nowrap hover:bg-[var(--surface-hover)] sm:w-full"
                        style={{
                          backgroundColor: active ? "var(--surface-hover)" : "transparent",
                          color: active ? "var(--ink)" : "var(--muted)",
                          fontSize: "12.5px",
                          lineHeight: "18px",
                          fontWeight: active ? 600 : 500,
                        }}
                      >
                        {active && (
                          <span
                            aria-hidden="true"
                            className="absolute top-[7px] bottom-[7px] left-0 hidden w-[2px] rounded-[1px] sm:block"
                            style={{ backgroundColor: "var(--accent)" }}
                          />
                        )}
                        <span className="min-w-0 flex-1 truncate">{tab.label}</span>
                        {count !== null && count > 0 && (
                          <span className="font-mono-code tabular-nums shrink-0 rounded-[3px] px-[4px] py-[1px] text-[9.5px] leading-[12px]" style={{ backgroundColor: active ? "var(--accent-soft)" : "var(--surface-2)", color: active ? "var(--accent)" : "var(--muted)" }}>
                            {count}
                          </span>
                        )}
                      </button>
                    );
                  })}
                </nav>
                <div className="flex min-h-0 min-w-0 flex-1 flex-col">

              {activeTab === "general" && (
                <div
                  id="settings-panel-general"
                  role="tabpanel"
                  aria-labelledby="settings-tab-general"
                  data-testid="settings-panel-general"
                  className="flex min-h-0 flex-1 flex-col"
                >
                  <GeneralPanel />
                </div>
              )}

              {/* Narrow (<640px) provider selector bar */}
              {activeTab === "providers" && <div
                className="flex items-center gap-[8px] px-[20px] py-[10px] sm:hidden"
                style={{
                  backgroundColor: "var(--bg-elevated)",
                  borderBottom: "1px solid var(--border)",
                }}
              >
                <select
                  aria-label="Select provider"
                  value={selectedId ?? ""}
                  onChange={(e) => {
                    setSelectedId(e.target.value || null);
                    setSyncError(null);
                    setConfirmRemove(false);
                    setEditingProvider(false);
                    setNewModelId("");
                    setModelError(null);
                    setShowAddModel(false);
                  }}
                  className="kt-field min-w-0 flex-1"
                  style={{ fontSize: "13px", lineHeight: "18px" }}
                >
                  {providers.length === 0 ? (
                    <option value="">No providers</option>
                  ) : (
                    providers.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name}
                      </option>
                    ))
                  )}
                </select>
                <button
                  type="button"
                  onClick={() => {
                    onClose();
                    onAddProvider();
                  }}
                  aria-label="Add provider"
                  className="kt-btn-primary flex h-[34px] shrink-0 items-center gap-[6px] px-[12px] text-[13px] leading-[18px] font-medium"
                >
                  <Plus className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
                  <span>Add</span>
                </button>
              </div>}

              {activeTab === "providers" && (
              <div
                id="settings-panel-providers"
                role="tabpanel"
                aria-labelledby="settings-tab-providers"
                data-testid="settings-panel-providers"
                className="flex min-h-0 flex-1"
              >
                {/* Provider rail */}
                <div
                  className="hidden w-[228px] shrink-0 flex-col gap-[10px] overflow-y-auto p-[12px] sm:flex"
                  style={{
                    backgroundColor: "var(--bg-elevated)",
                    borderRight: "1px solid var(--border)",
                  }}
                >
                  <button
                    type="button"
                    onClick={() => {
                      onClose();
                      onAddProvider();
                    }}
                    className="kt-btn-primary flex h-[32px] w-full shrink-0 items-center justify-center gap-[6px] px-[12px] text-[12px] leading-[16px] font-semibold"
                  >
                    <Plus className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
                    <span>Add provider</span>
                  </button>

                  <div className="flex items-center gap-[8px] px-[2px]">
                    <span
                      className="font-mono-code shrink-0 text-[10px] leading-[14px] tracking-[0.16em] uppercase"
                      style={{ color: "var(--muted)" }}
                    >
                      Linked
                    </span>
                    <span
                      className="h-px flex-1"
                      style={{ backgroundColor: "var(--border)" }}
                      aria-hidden="true"
                    />
                  </div>

                  <div className="flex flex-col gap-[2px]" role="listbox" aria-label="Providers">
                    {providers.length === 0 ? (
                      <div className="flex flex-col items-start gap-[2px] px-[6px] py-[10px]">
                        <p className="text-[12px] leading-[17px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                          No AI connected yet
                        </p>
                        <p className="text-[11px] leading-[16px]" style={{ color: "var(--muted)" }}>
                          Use Add provider above to connect one.
                        </p>
                      </div>
                    ) : (
                      providers.map((p) => {
                        const active = p.id === activeProvider?.id;
                        const count = models.filter(
                          (m) => m.provider_id === p.id && m.enabled,
                        ).length;
                        return (
                          <button
                            key={p.id}
                            type="button"
                            role="option"
                            aria-selected={active}
                            onClick={() => {
                              setSelectedId(p.id);
                              setSyncError(null);
                              setFilter("");
                              setConfirmRemove(false);
                              setEditingProvider(false);
                              setNewModelId("");
                              setModelError(null);
                              setShowAddModel(false);
                            }}
                            aria-current={active ? "true" : undefined}
                            className="relative flex min-h-[42px] w-full flex-col items-start justify-center rounded-[var(--radius-control)] px-[9px] py-[5px] text-left hover:bg-[var(--surface-hover)]"
                            style={{
                              backgroundColor: active ? "var(--surface-hover)" : "transparent",
                            }}
                          >
                            {active && (
                              <span
                                className="absolute top-[7px] bottom-[7px] left-0 w-[2px] rounded-[1px]"
                                style={{ backgroundColor: "var(--accent)" }}
                                aria-hidden="true"
                              />
                            )}
                            <span className="flex w-full items-center gap-[6px]">
                              <span
                                className="h-[5px] w-[5px] shrink-0 rounded-full"
                                style={{
                                  backgroundColor: p.enabled
                                    ? "var(--presence-mint)"
                                    : "var(--presence)",
                                }}
                                aria-hidden="true"
                              />
                              <span
                                className="min-w-0 flex-1 truncate text-[12.5px] leading-[17px] font-medium"
                                style={{ color: active ? "var(--ink)" : "var(--ink-secondary)" }}
                              >
                                {p.name}
                              </span>
                            </span>
                            <span className="flex w-full items-center gap-[5px] pl-[11px]">
                              <span
                                className="font-mono-code truncate text-[10.5px] leading-[15px]"
                                style={{ color: "var(--muted)" }}
                              >
                                {providerKindLabel(p.kind)}
                              </span>
                              <span aria-hidden="true" style={{ color: "var(--border-strong)" }}>
                                ·
                              </span>
                              <span
                                className="font-mono-code tabular-nums text-[10.5px] leading-[15px]"
                                style={{ color: count > 0 ? "var(--ink-secondary)" : "var(--muted)" }}
                              >
                                {count} on
                              </span>
                            </span>
                          </button>
                        );
                      })
                    )}
                  </div>
                </div>

                {/* Model matrix */}
                <div className="flex min-w-0 flex-1 flex-col p-[18px]">
                  <LocalAiCard />
                  {!activeProvider ? (
                    <div className="flex flex-1 flex-col items-center justify-center gap-[8px] px-[12px] text-center">
                      <KotobaLogo size={26} />
                      <p className="text-[13px] leading-[18px] font-medium" style={{ color: "var(--ink-secondary)" }}>
                        Select or add a provider to manage its models
                      </p>
                      <p className="max-w-[42ch] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                        Kotoba talks to OpenRouter, Anthropic, ChatGPT, Ollama, and any custom AI server.
                      </p>
                    </div>
                  ) : (
                    <>
                      <div className="mb-[12px] flex flex-wrap items-start justify-between gap-[10px]">
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-[7px]">
                            <span
                              className="h-[6px] w-[6px] shrink-0 rounded-full"
                              style={{
                                backgroundColor: activeProvider.enabled
                                  ? "var(--presence-mint)"
                                  : "var(--presence)",
                              }}
                              aria-hidden="true"
                            />
                            <div
                              className="truncate text-[14px] leading-[20px] font-semibold"
                              style={{ color: "var(--ink)" }}
                            >
                              {activeProvider.name}
                            </div>
                          </div>
                          <div
                            className="font-mono-code truncate pl-[13px] text-[10.5px] leading-[15px]"
                            style={{ color: "var(--muted)" }}
                            title={activeProvider.base_url ?? providerKindLabel(activeProvider.kind)}
                          >
                            {providerKindLabel(activeProvider.kind)}
                            {activeProvider.base_url ? ` · ${activeProvider.base_url}` : ""}
                          </div>
                        </div>

                        <div className="flex shrink-0 items-center gap-[6px]">
                          {syncedAt ? (
                            <span
                              key="synced"
                              role="status"
                              className="kt-transition font-mono-code flex h-[30px] items-center gap-[5px] px-[4px] text-[10.5px] leading-[14px] tracking-[0.1em] uppercase"
                              style={{ color: "var(--presence-mint)", transition: "opacity 120ms ease" }}
                            >
                              <Check className="h-[13px] w-[13px]" strokeWidth={2.4} aria-hidden="true" />
                              synced
                            </span>
                          ) : syncing ? (
                            <span
                              key="syncing"
                              role="status"
                              className="kt-transition flex h-[30px] items-center px-[4px]"
                              style={{ color: "var(--presence)", transition: "opacity 120ms ease" }}
                            >
                              <SyncWave />
                            </span>
                          ) : null}
                          <button
                            type="button"
                            onClick={() => void handleSync()}
                            disabled={syncing}
                            aria-busy={syncing}
                            aria-label="Sync models"
                            className="kt-btn-secondary flex h-[30px] items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium"
                            style={{ border: "1px solid var(--border-strong)" }}
                          >
                            <RefreshCw
                              className={`h-[13px] w-[13px] ${syncing ? "animate-spin" : ""}`}
                              strokeWidth={1.75}
                              aria-hidden="true"
                            />
                            <span>{syncing ? "Syncing…" : "Sync"}</span>
                          </button>
                          <button
                            type="button"
                            onClick={handleOpenEdit}
                            disabled={editingProvider}
                            aria-label={`Edit provider ${activeProvider.name}`}
                            data-testid="provider-edit-btn"
                            className="kt-btn-secondary flex h-[30px] items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
                            style={{ border: "1px solid var(--border-strong)" }}
                          >
                            <Pencil className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                            <span>Edit</span>
                          </button>
                          {confirmRemove ? (
                            <>
                              <button
                                type="button"
                                onClick={() => void handleRemoveProvider()}
                                aria-label={`Confirm remove provider ${activeProvider.name}`}
                                data-testid="provider-remove-confirm"
                                className="kt-transition flex h-[30px] items-center rounded-[var(--radius-control)] px-[9px] text-[12px] leading-[16px] font-semibold hover:bg-[var(--danger-bg)]"
                                style={{
                                  color: "var(--danger)",
                                  border: "1px solid color-mix(in srgb, var(--danger) 45%, transparent)",
                                  fontSize: "12px",
                                }}
                              >
                                <span>Confirm remove</span>
                              </button>
                              <button
                                type="button"
                                onClick={() => setConfirmRemove(false)}
                                aria-label="Cancel remove provider"
                                data-testid="provider-remove-cancel"
                                className="kt-btn-secondary flex h-[30px] items-center px-[9px] text-[12px] leading-[16px] font-medium"
                              >
                                <span>Cancel</span>
                              </button>
                            </>
                          ) : (
                            <button
                              type="button"
                              onClick={() => setConfirmRemove(true)}
                              aria-label={`Remove provider ${activeProvider.name}`}
                              data-testid="provider-remove-btn"
                              className="kt-transition flex h-[30px] items-center rounded-[var(--radius-control)] px-[9px] text-[12px] leading-[16px] font-medium hover:bg-[var(--danger-bg)]"
                              style={{ color: "var(--danger)", fontSize: "12px" }}
                            >
                              <span>Remove</span>
                            </button>
                          )}
                        </div>
                      </div>

                      {syncError && (
                        <div
                          key="sync-error"
                          role="alert"
                          className="kt-transition overflow-hidden"
                          style={{ transition: "opacity 120ms ease" }}
                        >
                          <div
                            className="mb-[10px] rounded-[var(--radius-control)] px-[10px] py-[8px] text-[12px] leading-[17px]"
                            style={{
                              backgroundColor: "var(--danger-bg)",
                              color: "var(--danger)",
                              border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)",
                            }}
                          >
                            {syncError}
                          </div>
                        </div>
                      )}

                      {editingProvider && (
                        <div
                          data-testid="provider-edit-panel"
                          className="mb-[10px] rounded-[var(--radius-card)] p-[12px]"
                          style={{
                            backgroundColor: "var(--bg-elevated)",
                            border: "1px solid var(--border-strong)",
                          }}
                        >
                          <div className="mb-[8px] text-[12px] leading-[16px] font-semibold" style={{ color: "var(--ink)" }}>
                            Edit provider
                          </div>
                          <div className="flex flex-col gap-[8px]">
                            <div>
                              <label htmlFor="provider-edit-name" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Display Name</label>
                              <input id="provider-edit-name" type="text" value={editName} onChange={(e) => setEditName(e.target.value)} placeholder="Provider name" aria-label="Provider display name" data-testid="provider-edit-name" className="kt-field w-full" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
                            </div>
                            <div>
                              <label htmlFor="provider-edit-base-url" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>Base URL</label>
                              <input id="provider-edit-base-url" type="text" value={editBaseUrl} onChange={(e) => setEditBaseUrl(e.target.value)} placeholder="https://…/v1" aria-label="Provider base URL" data-testid="provider-edit-base-url" className="kt-field w-full" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
                            </div>
                            <div>
                              <label htmlFor="provider-edit-api-key" className="mb-[4px] block text-[11px] leading-[15px] font-medium" style={{ color: "var(--ink-secondary)" }}>New API Key <span className="font-normal" style={{ color: "var(--muted)" }}>(optional — rotates the key in Credential Manager)</span></label>
                              <input id="provider-edit-api-key" type="password" value={editApiKey} onChange={(e) => setEditApiKey(e.target.value)} placeholder="Leave blank to keep the current key" aria-label="Provider new API key" data-testid="provider-edit-api-key" className="kt-field w-full" style={{ fontSize: "12.5px", lineHeight: "17px" }} />
                            </div>
                            <div className="flex items-center justify-end gap-[6px]">
                              <button type="button" onClick={handleCancelEdit} disabled={savingEdit} aria-label="Cancel edit provider" data-testid="provider-edit-cancel" className="kt-btn-secondary h-[32px] px-[12px] text-[12px] leading-[16px] font-medium disabled:opacity-50">
                                <span>Cancel</span>
                              </button>
                              <button type="button" onClick={() => void handleSaveEdit()} disabled={!editName.trim() || savingEdit} aria-label="Save provider changes" data-testid="provider-edit-save" className="kt-btn-primary flex h-[32px] items-center gap-[6px] px-[12px] text-[12px] leading-[16px] font-semibold disabled:opacity-50">
                                <span>{savingEdit ? "Saving…" : "Save"}</span>
                              </button>
                            </div>
                          </div>
                        </div>
                      )}

                      {/* Filter + bulk lane */}
                      <div className="mb-[10px] flex flex-wrap items-center justify-between gap-[8px]">
                        <div
                          className="flex h-[32px] min-w-[160px] flex-1 items-center gap-[7px] rounded-[var(--radius-control)] px-[9px] focus-within:outline focus-within:outline-2 focus-within:outline-[var(--focus-ring)] focus-within:outline-offset-2"
                          style={{
                            backgroundColor: "var(--bg-elevated)",
                            border: "1px solid var(--border)",
                          }}
                        >
                          <Search
                            className="h-[13px] w-[13px] shrink-0"
                            strokeWidth={1.75}
                            style={{ color: "var(--muted)" }}
                            aria-hidden="true"
                          />
                          <input
                            type="text"
                            value={filter}
                            onChange={(e) => setFilter(e.target.value)}
                            placeholder="Filter models…"
                            aria-label="Filter models"
                            className="h-full min-w-0 flex-1 bg-transparent focus:outline-none"
                            style={{ color: "var(--ink)", fontSize: "12.5px", lineHeight: "17px" }}
                          />
                          <span
                            className="font-mono-code tabular-nums shrink-0 text-[10px] leading-[14px]"
                            style={{ color: "var(--muted)" }}
                          >
                            {filteredModels.length}/{providerModels.length}
                          </span>
                        </div>

                        <div className="flex items-center gap-[3px]">
                          <button
                            type="button"
                            onClick={() => void bulkToggleModels(activeProvider.id, "recommended")}
                            className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[16px] font-medium"
                          >
                            <span>Recommended</span>
                          </button>
                          <button
                            type="button"
                            onClick={() => void bulkToggleModels(activeProvider.id, "all")}
                            className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[16px] font-medium"
                          >
                            <span>All</span>
                          </button>
                          <button
                            type="button"
                            onClick={() => void bulkToggleModels(activeProvider.id, "none")}
                            className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[16px] font-medium"
                          >
                            <span>None</span>
                          </button>
                          <button
                            type="button"
                            onClick={() => setShowAddModel((v) => !v)}
                            aria-expanded={showAddModel}
                            aria-label="Add custom model"
                            data-testid="add-custom-model-toggle"
                            className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[16px] font-medium"
                          >
                            <span>Add custom model</span>
                          </button>
                        </div>
                      </div>

                      {/* Inline manual model add (tucked behind toggle) */}
                      {showAddModel && (
                      <div className="mb-[10px] flex flex-wrap items-center gap-[6px]">
                        <input
                          type="text"
                          value={newModelId}
                          onChange={(e) => { setNewModelId(e.target.value); setModelError(null); }}
                          onKeyDown={(e) => { if (e.key === "Enter") void handleAddModel(); }}
                          placeholder="+ Add model ID (e.g. gpt-4o)"
                          aria-label="Add model ID"
                          data-testid="add-model-id-input"
                          className="kt-field font-mono-code min-w-[180px] flex-1"
                          style={{ fontSize: "12.5px", lineHeight: "17px" }}
                        />
                        <button
                          type="button"
                          onClick={() => void handleAddModel()}
                          disabled={!newModelId.trim() || addingModel}
                          aria-label="Add model"
                          data-testid="add-model-btn"
                          className="kt-btn-secondary flex h-[32px] shrink-0 items-center gap-[5px] px-[10px] text-[12px] leading-[16px] font-medium disabled:opacity-50"
                          style={{ border: "1px solid var(--border-strong)" }}
                        >
                          <Plus className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
                          <span>{addingModel ? "Adding…" : "Add model"}</span>
                        </button>
                      </div>
                      )}
                      {modelError && (
                        <div role="alert" className="mb-[10px] rounded-[var(--radius-control)] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)" }}>
                          {modelError}
                        </div>
                      )}

                      {providerModels.length === 0 ? (
                        <EmptyPanel
                          icon={<Brain className="h-[14px] w-[14px]" strokeWidth={1.75} />}
                          title="No models for this provider yet"
                          hint="Run Sync to fetch its catalog."
                        />
                      ) : filteredModels.length === 0 ? (
                        <EmptyPanel
                          icon={<Search className="h-[14px] w-[14px]" strokeWidth={1.75} />}
                          title={`No models match “${filter}”`}
                          hint="Clear the filter to see the full catalog."
                        />
                      ) : (
                        <div
                          className="min-h-0 flex-1 overflow-y-auto"
                          style={{ borderTop: "1px solid var(--border)" }}
                        >
                          {filteredModels.map((m) => {
                            const isDefault = defaultModelId === m.id;
                            return (
                            <div
                              key={m.id}
                              className="kt-transition flex min-h-[40px] w-full items-center justify-between gap-[12px] px-[8px] py-[5px] hover:bg-[var(--surface-hover)]"
                              style={{ borderBottom: "1px solid var(--border)" }}
                            >
                            <button
                              type="button"
                              onClick={() => void toggleModel(m.id, !m.enabled)}
                              aria-pressed={m.enabled}
                              className="min-w-0 flex-1 text-left"
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex items-center gap-[7px]">
                                  <span
                                    className="truncate text-[12.5px] leading-[18px] font-medium"
                                    style={{ color: m.enabled ? "var(--ink)" : "var(--ink-secondary)" }}
                                  >
                                    {m.display_name}
                                  </span>
                                  {isDefault && (
                                    <span
                                      className="font-mono-code shrink-0 rounded-[3px] px-[4px] py-[1px] text-[9px] leading-[12px] tracking-[0.08em] uppercase"
                                      style={{
                                        backgroundColor: "var(--surface-2)",
                                        border: "1px solid var(--border)",
                                        color: "var(--muted)",
                                      }}
                                    >
                                      Default
                                    </span>
                                  )}
                                  {m.is_recommended && (
                                    <span
                                      className="font-mono-code shrink-0 rounded-[3px] px-[4px] py-[1px] text-[9px] leading-[12px] tracking-[0.1em] uppercase"
                                      style={{
                                        backgroundColor: "var(--accent-soft)",
                                        color: "var(--accent)",
                                      }}
                                    >
                                      rec
                                    </span>
                                  )}
                                </div>
                                <div
                                  className="font-mono-code truncate text-[10.5px] leading-[15px]"
                                  style={{ color: "var(--muted)" }}
                                >
                                  {m.model_id}
                                  {m.context_window
                                    ? ` · ${Math.round(m.context_window / 1000)}K ctx`
                                    : ""}
                                </div>
                              </div>
                            </button>
                            <div className="flex shrink-0 items-center gap-[4px]">
                              {m.enabled && (
                                <button
                                  type="button"
                                  aria-label={isDefault ? "Default model" : "Set as default"}
                                  title={isDefault ? "Default model" : "Set as default"}
                                  data-testid={`set-default-${m.id}`}
                                  aria-pressed={isDefault}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void setDefaultModel(m.id);
                                  }}
                                  className="kt-transition flex h-[26px] w-[26px] items-center justify-center rounded-[3px] hover:bg-[var(--surface-hover)]"
                                  style={{
                                    color: isDefault ? "var(--accent)" : "var(--muted)",
                                  }}
                                >
                                  <Star
                                    className="h-[14px] w-[14px]"
                                    strokeWidth={1.75}
                                    fill={isDefault ? "currentColor" : "none"}
                                    aria-hidden="true"
                                  />
                                </button>
                              )}
                              <button
                                type="button"
                                role="checkbox"
                                aria-checked={m.enabled}
                                aria-label={`${m.enabled ? "Disable" : "Enable"} ${m.display_name}`}
                                title={m.enabled ? "Disable model" : "Enable model"}
                                data-testid={`model-enable-${m.id}`}
                                onClick={() => void toggleModel(m.id, !m.enabled)}
                                className="kt-transition flex h-[20px] w-[20px] shrink-0 items-center justify-center rounded-[3px]"
                                style={{
                                  backgroundColor: m.enabled ? "var(--accent-btn)" : "transparent",
                                  color: m.enabled ? "var(--accent-btn-ink)" : "transparent",
                                  border: m.enabled
                                    ? "1px solid var(--accent-btn)"
                                    : "1px solid var(--border-strong)",
                                }}
                              >
                                {m.enabled && (
                                  <Check className="h-[11px] w-[11px]" strokeWidth={2.6} aria-hidden="true" />
                                )}
                              </button>
                            </div>
                            </div>
                            );
                          })}
                        </div>
                      )}
                    </>
                  )}
                </div>
              </div>
              )}
              {activeTab === "search" && (
                <div
                  id="settings-panel-search"
                  role="tabpanel"
                  aria-labelledby="settings-tab-search"
                  className="flex min-h-0 flex-1 flex-col"
                >
                  <WebSearchPanel />
                </div>
              )}
              {activeTab === "themes" && (
                <div
                  id="settings-panel-themes"
                  role="tabpanel"
                  aria-labelledby="settings-tab-themes"
                  className="flex min-h-0 flex-1 flex-col"
                >
                  <ThemesPanel />
                </div>
              )}
              {activeTab === "memory" && (
                <div
                  id="settings-panel-memory"
                  role="tabpanel"
                  aria-labelledby="settings-tab-memory"
                  className="flex min-h-0 flex-1 flex-col"
                >
                  <MemoryPanel />
                </div>
              )}
              {activeTab === "mcp" && (
                <div
                  id="settings-panel-mcp"
                  role="tabpanel"
                  aria-labelledby="settings-tab-mcp"
                  className="flex min-h-0 flex-1 flex-col"
                >
                  <McpPanel />
                </div>
              )}
              {activeTab === "scheduled" && (
                <div
                  id="settings-panel-scheduled"
                  role="tabpanel"
                  aria-labelledby="settings-tab-scheduled"
                  className="flex min-h-0 flex-1 flex-col"
                >
                  <ScheduledPanel />
                </div>
              )}
              {activeTab === "autonomy" && (
                <div
                  id="settings-panel-autonomy"
                  role="tabpanel"
                  aria-labelledby="settings-tab-autonomy"
                  className="flex min-h-0 flex-1 flex-col"
                >
                  <AutonomyPanel />
                </div>
              )}
                </div>
              </div>

              {/* Footer — calm minimal bar */}
              <div
                className="flex h-[48px] shrink-0 items-center justify-between gap-[12px] px-[20px]"
                style={{
                  borderTop: "1px solid var(--border)",
                  backgroundColor: "var(--bg-elevated)",
                }}
              >
                <span
                  className="truncate text-[12px] leading-[17px]"
                  style={{ color: "var(--muted)" }}
                >
                  {activeTab === "providers" ? (
                    <>{providers.length} provider{providers.length === 1 ? "" : "s"} · {enabledTotal} model{enabledTotal === 1 ? "" : "s"} enabled</>
                  ) : activeTab === "general" ? (
                    <>Changes save immediately</>
                  ) : activeTab === "themes" ? (
                    <>Changes save immediately</>
                  ) : activeTab === "memory" ? (
                    <>{memories.length} memor{memories.length === 1 ? "y" : "ies"}</>
                  ) : activeTab === "mcp" ? (
                    <>{mcpServers.filter((s) => s.enabled).length} of {mcpServers.length} MCP server{mcpServers.length === 1 ? "" : "s"} active</>
                  ) : activeTab === "scheduled" ? (
                    <>{scheduledTasks.filter((t) => t.enabled).length} of {scheduledTasks.length} scheduled task{scheduledTasks.length === 1 ? "" : "s"} active</>
                  ) : activeTab === "search" ? (
                    <>Web search</>
                  ) : (
                    <>Changes save immediately</>
                  )}
                </span>
                <span className="flex shrink-0 items-center gap-[10px]">
                  <span
                    className="font-mono-code hidden shrink-0 items-center gap-[4px] text-[9.5px] leading-[13px] tracking-[0.1em] whitespace-nowrap uppercase sm:flex"
                    style={{ color: "var(--muted)" }}
                  >
                    <span
                      className="font-mono-code rounded-[3px] px-[4px] py-[1px] text-[9px] leading-[12px] normal-case"
                      style={{
                        backgroundColor: "var(--surface-2)",
                        border: "1px solid var(--border)",
                        borderBottomWidth: 2,
                        color: "var(--ink-secondary)",
                      }}
                    >
                      esc
                    </span>
                    close
                  </span>
                  <button
                    type="button"
                    onClick={onClose}
                    aria-label="Done"
                    className="kt-btn-primary h-[30px] shrink-0 px-[16px] text-[12.5px] leading-[17px] font-semibold"
                  >
                    <span>Done</span>
                  </button>
                </span>
              </div>
            </div>
          </div>
  );
};

/**
 * Outer wrapper: returns null immediately when closed so no Zustand
 * selectors, filters, or heavy render work run while Settings is shut.
 */
export const ProviderSettingsModal: React.FC<ProviderSettingsModalProps> = (props) => {
  if (!props.open) return null;
  return <ProviderSettingsModalInner {...props} />;
};
