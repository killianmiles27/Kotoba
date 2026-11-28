import React, { useMemo, useState, useEffect, useRef } from "react";
import { X, Plus, RefreshCw, Check, Search, Orbit, Brain, Plug, CalendarClock, Sparkles, Trash2, Pencil, Play, Activity, Star } from "lucide-react";
import { useKotobaStore } from "../../lib/store";
import { getSettings, setSetting } from "../../lib/ipc";
import { KotobaLogo } from "../../theme/KotobaLogo";
import { resolveThemeManifest } from "../../theme/themeEngine";
import { strataWave } from "../../theme/strata";
import { ThemesPanel } from "./ThemesPanel";
import { WebSearchPanel } from "./WebSearchPanel";
import { useDialogFocus } from "../../lib/useDialogFocus";


interface ProviderSettingsModalProps {
  open: boolean;
  onClose: () => void;
  onAddProvider: () => void;
}

/** Crisp streaming strata indicator used while provider models sync. */
const SyncWave: React.FC = () => {
  const [step, setStep] = useState(0);
  useEffect(() => {
    const id = window.setInterval(() => setStep((s) => (s + 1) % 9), 110);
    return () => window.clearInterval(id);
  }, []);
  return (
    <span aria-hidden="true" className="font-mono-code text-[11px] leading-[14px] tracking-[0.12em]">
      {strataWave(step, 7)}
    </span>
  );
};

interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  title?: string;
}

interface SegmentedProps<T extends string> {
  label: string;
  layoutId: string;
  value: T;
  options: SegmentedOption<T>[];
  onChange: (value: T) => void;
  testId?: string;
}

function Segmented<T extends string>({
  label,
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
        {label}
      </span>
      <div
        role="group"
        aria-label={label}
        className="relative flex items-center gap-[1px] rounded-[5px] p-[2px]"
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
              className="kt-transition relative flex h-[22px] items-center rounded-[3px] px-[8px]"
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
                  style={{ backgroundColor: "var(--presence-cyan)" }}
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

type SettingsTab = "providers" | "search" | "themes" | "memory" | "mcp" | "scheduled" | "autonomy";

const SETTINGS_TABS: { id: SettingsTab; label: string; testId: string }[] = [
  { id: "providers", label: "Providers", testId: "settings-tab-providers" },
  { id: "search", label: "Web Search", testId: "settings-tab-search" },
  { id: "themes", label: "Themes", testId: "settings-tab-themes" },
  { id: "memory", label: "Memory", testId: "settings-tab-memory" },
  { id: "mcp", label: "MCP", testId: "settings-tab-mcp" },
  { id: "scheduled", label: "Scheduled", testId: "settings-tab-scheduled" },
  { id: "autonomy", label: "Autonomy", testId: "settings-tab-autonomy" },
];

function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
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
            <Brain className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--presence-cyan)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>Memory</div>
            <span className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {String(memories.length).padStart(2, "0")} NOTES
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Durable notes Apsis recalls across sessions.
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
        <div role="alert" className="mb-[10px] rounded-[5px] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", borderLeft: "2px solid var(--danger)" }}>
          {error}
        </div>
      )}

      {memories.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-[6px] px-[12px] text-center" style={{ borderTop: "1px solid var(--border)" }}>
          <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>No memories yet.</p>
          <p className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>Add one above and Apsis will carry it across sessions.</p>
        </div>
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
            <Plug className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--presence-cyan)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>MCP servers</div>
            <span className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {String(mcpServers.filter((s) => s.enabled).length).padStart(2, "0")} ACTIVE
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Model Context Protocol tools Apsis can call.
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
        <div role="alert" className="mb-[10px] rounded-[5px] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", borderLeft: "2px solid var(--danger)" }}>
          {error}
        </div>
      )}

      {mcpServers.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-[6px] px-[12px] text-center" style={{ borderTop: "1px solid var(--border)" }}>
          <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>No MCP servers connected.</p>
          <p className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>Add a server above, then Probe Health to verify it.</p>
        </div>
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
            <CalendarClock className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--presence-cyan)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>Scheduled tasks</div>
            <span className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {String(scheduledTasks.filter((t) => t.enabled).length).padStart(2, "0")} ACTIVE
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Recurring prompts Apsis runs on a cron schedule.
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
        <textarea id="task-prompt" value={prompt} onChange={(e) => setPrompt(e.target.value)} rows={2} placeholder="Prompt Apsis runs each time…" aria-label="Task prompt" data-testid="task-prompt" className="kt-field w-full" style={{ height: "auto", paddingTop: "7px", paddingBottom: "7px", fontSize: "12.5px", lineHeight: "18px" }} />
      </div>

      {error && (
        <div role="alert" className="mb-[10px] rounded-[5px] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", borderLeft: "2px solid var(--danger)" }}>
          {error}
        </div>
      )}

      {scheduledTasks.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-[6px] px-[12px] text-center" style={{ borderTop: "1px solid var(--border)" }}>
          <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>No scheduled tasks yet.</p>
          <p className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>Pick a preset or write a cron expression above.</p>
        </div>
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
    badge: "Default — Recommended",
    description: "Liberal autonomy — Apsis browses, edits, and creates freely; only pauses if you click Pause AI.",
  },
  {
    value: "confirm_destructive",
    title: "Confirm risky actions",
    badge: "Confirm mode",
    description: "Confirm risky actions — Ask before submitting external web forms, deleting files, or sending external messages.",
  },
  {
    value: "confirm_all",
    title: "Strict",
    badge: "Strict mode",
    description: "Strict — Confirm every browser click/type and file write.",
  },
];

function isAutonomyMode(value: string | undefined): value is AutonomyMode {
  return value === "autonomous" || value === "confirm_destructive" || value === "confirm_all";
}

const AutonomyPanel: React.FC = () => {
  const [mode, setMode] = useState<AutonomyMode>("autonomous");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [savedNote, setSavedNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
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
            <Sparkles className="h-[14px] w-[14px] shrink-0" strokeWidth={1.75} style={{ color: "var(--presence-cyan)" }} aria-hidden="true" />
            <div className="text-[14px] leading-[20px] font-semibold" style={{ color: "var(--ink)" }}>Autonomy</div>
            <span className="font-mono-code text-[10px] leading-[14px] tracking-[0.12em] uppercase" style={{ color: "var(--muted)" }}>
              {loading ? "loading…" : saving ? "saving…" : savedNote ? savedNote : "changes save immediately"}
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            How freely Apsis acts before asking you.
          </div>
        </div>
      </div>

      {error && (
        <div role="alert" className="mb-[10px] rounded-[5px] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", borderLeft: "2px solid var(--danger)" }}>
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
              className="kt-transition flex w-full items-start gap-[10px] rounded-[8px] px-[12px] py-[10px] text-left"
              style={{
                backgroundColor: active ? "var(--surface-hover)" : "var(--bg-elevated)",
                border: active ? "1px solid var(--border-strong)" : "1px solid var(--border)",
              }}
            >
              <span className="mt-[2px] flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-full" style={{ border: active ? "2px solid var(--presence-cyan)" : "2px solid var(--border-strong)" }} aria-hidden="true">
                {active && <span className="h-[7px] w-[7px] rounded-full" style={{ backgroundColor: "var(--presence-cyan)" }} />}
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
 * Provider & model instrument — crisp opaque Settings shell (no glass blur,
 * no motion-library overhead). Skin-aware: Apsis-only chrome (rim tick,
 * Void/Daylight + Saturn field labels) only renders for Apsis themes.
 */
const ProviderSettingsModalInner: React.FC<ProviderSettingsModalProps> = ({
  open,
  onClose,
  onAddProvider,
}) => {
  const previewMode = useKotobaStore((s) => s.previewMode);
  const setPreviewMode = useKotobaStore((s) => s.setPreviewMode);
  const providers = useKotobaStore((s) => s.providers);
  const models = useKotobaStore((s) => s.models);
  const memories = useKotobaStore((s) => s.memories);
  const mcpServers = useKotobaStore((s) => s.mcpServers);
  const scheduledTasks = useKotobaStore((s) => s.scheduledTasks);
  const colorMode = useKotobaStore((s) => s.colorMode);
  const setColorMode = useKotobaStore((s) => s.setColorMode);
  const removeProvider = useKotobaStore((s) => s.removeProvider);
  const editProvider = useKotobaStore((s) => s.editProvider);
  const addCustomModel = useKotobaStore((s) => s.addCustomModel);
  const syncProviderModels = useKotobaStore((s) => s.syncProviderModels);
  const toggleModel = useKotobaStore((s) => s.toggleModel);
  const bulkToggleModels = useKotobaStore((s) => s.bulkToggleModels);
  const defaultModelId = useKotobaStore((s) => s.defaultModelId);
  const setDefaultModel = useKotobaStore((s) => s.setDefaultModel);
  const asciiMode = useKotobaStore((s) => s.asciiMode);
  const setAsciiMode = useKotobaStore((s) => s.setAsciiMode);
  const themeId = useKotobaStore((s) => s.theme);
  const customThemes = useKotobaStore((s) => s.customThemes);
  const activeTheme = useMemo(
    () => resolveThemeManifest(themeId, customThemes),
    [themeId, customThemes],
  );
  const isApsisTheme = activeTheme.id === "apsis";
  const backdropKind = activeTheme.slots?.backdrop;
  const showBackdropToggle = backdropKind !== "none";
  const backdropLabel = backdropKind === "saturn-ascii" ? "Saturn field" : "Backdrop";

  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<SettingsTab>("providers");
  // Tabs stay mounted (hidden) after their first visit, so switching back
  // never remounts a panel or re-runs its mount fetch / loses local state.
  const [visitedTabs, setVisitedTabs] = useState<ReadonlySet<SettingsTab>>(
    () => new Set<SettingsTab>(["providers"]),
  );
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
  const syncedTimer = useRef<number | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);

  // APG tabs keyboard grammar: arrows move focus + activate (automatic
  // activation), Home/End jump to the ends. Tabs use roving tabindex
  // (active tab 0, others -1), so without this the inactive tabs are
  // unreachable by keyboard.
  const handleTabListKeyDown = (e: React.KeyboardEvent) => {
    const currentIndex = SETTINGS_TABS.findIndex((t) => t.id === activeTab);
    let nextIndex: number | null = null;
    if (e.key === "ArrowRight") {
      nextIndex = (currentIndex + 1) % SETTINGS_TABS.length;
    } else if (e.key === "ArrowLeft") {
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
    setActiveTab("providers");
  }, [open]);

  useEffect(() => {
    setVisitedTabs((prev) =>
      prev.has(activeTab) ? prev : new Set(prev).add(activeTab),
    );
  }, [activeTab]);

  // Idle-prewarm Themes + Memory (mounted hidden, display:none) shortly
  // after the modal opens, so the first tab click only flips display and
  // paints — it never pays a panel mount / gallery render on the click.
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    const warm = () => {
      if (cancelled) return;
      setVisitedTabs((prev) => {
        if (prev.has("themes") && prev.has("memory")) return prev;
        const next = new Set(prev);
        next.add("themes");
        next.add("memory");
        return next;
      });
    };
    const idleWindow = window as typeof window & {
      requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
      cancelIdleCallback?: (handle: number) => void;
    };
    if (typeof idleWindow.requestIdleCallback === "function") {
      const handle = idleWindow.requestIdleCallback(warm, { timeout: 300 });
      return () => {
        cancelled = true;
        idleWindow.cancelIdleCallback?.(handle);
      };
    }
    const handle = window.setTimeout(warm, 50);
    return () => {
      cancelled = true;
      window.clearTimeout(handle);
    };
  }, [open]);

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
            aria-label="Providers and models"
            data-testid="provider-settings-modal"
            className="fixed inset-0 z-[60] flex items-center justify-center p-[24px]"
            style={{ backgroundColor: "var(--modal-scrim)" }}
            onMouseDown={(e) => {
              if (e.target === e.currentTarget) onClose();
            }}
          >
            <div
              ref={panelRef}
              tabIndex={-1}
              className="relative z-[61] flex h-[min(620px,calc(100vh-48px))] w-full max-w-[860px] flex-col overflow-hidden rounded-[14px]"
              style={{
                backgroundColor: "var(--surface-solid)",
                border: "1px solid var(--border-strong)",
                boxShadow: "var(--shadow-floating)",
                fontSize: "13px",
              }}
            >
              {/* Apsis-only rim tick (30px cyan bar) — omitted for every other skin */}
              {isApsisTheme && (
                <span
                  aria-hidden="true"
                  className="pointer-events-none absolute top-0 left-[20px] h-[2px] w-[30px]"
                  style={{ backgroundColor: "var(--presence-cyan)" }}
                />
              )}

              {/* Header */}
              <div
                className="flex min-h-[62px] shrink-0 items-center justify-between gap-[12px] pl-[20px] pr-[12px] py-[12px]"
                style={{ borderBottom: "1px solid var(--border)" }}
              >
                <div className="flex min-w-0 items-center gap-[10px]">
                  <KotobaLogo size={22} />
                  <div className="min-w-0">
                    <div className="flex items-baseline gap-[8px]">
                      <h2
                        className="truncate text-[16px] leading-[22px] font-semibold tracking-[-0.01em]"
                        style={{ color: "var(--ink)" }}
                      >
                        {activeTab === "themes" ? "Themes & appearance" : activeTab === "search" ? "Web Search" : "Providers & models"}
                      </h2>
                      {activeTab !== "themes" && activeTab !== "search" && (
                      <span
                        className="font-mono-code tabular-nums hidden shrink-0 text-[10px] leading-[14px] tracking-[0.14em] sm:inline"
                        style={{ color: "var(--muted)" }}
                      >
                        {String(providers.length).padStart(2, "0")} LINKED ·{" "}
                        {String(enabledTotal).padStart(2, "0")} ACTIVE
                      </span>
                      )}
                    </div>
                    <p className="mt-[1px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                      Keys stay in the Windows Credential Manager. Models chosen here appear in the composer.
                    </p>
                  </div>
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

              {/* Settings tab bar */}
              <div
                role="tablist"
                aria-label="Settings sections"
                data-testid="settings-tabs"
                onKeyDown={handleTabListKeyDown}
                className="flex shrink-0 flex-wrap items-center gap-x-[2px] px-[12px] sm:px-[20px]"
                style={{
                  backgroundColor: "var(--bg-elevated)",
                  borderBottom: "1px solid var(--border)",
                }}
              >
                {SETTINGS_TABS.map((tab, index) => {
                  const active = tab.id === activeTab;
                  const count =
                    tab.id === "memory" ? memories.length :
                    tab.id === "mcp" ? mcpServers.length :
                    tab.id === "scheduled" ? scheduledTasks.length :
                    null;
                  return (
                    <button
                      key={tab.id}
                      ref={(el) => {
                        tabRefs.current[index] = el;
                      }}
                      id={`settings-tab-${tab.id}`}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      aria-controls={`settings-panel-${tab.id}`}
                      tabIndex={active ? 0 : -1}
                      data-testid={tab.testId}
                      onClick={() => setActiveTab(tab.id)}
                      className="flex h-[36px] shrink-0 items-center gap-[6px] px-[7px] sm:px-[10px]"
                      style={{
                        color: active ? "var(--ink)" : "var(--muted)",
                        fontSize: "12px",
                        lineHeight: "16px",
                        fontWeight: active ? 600 : 500,
                        borderBottom: active ? "2px solid var(--presence-cyan)" : "2px solid transparent",
                        marginBottom: -1,
                      }}
                    >
                      <span>{tab.label}</span>
                      {count !== null && count > 0 && (
                        <span
                          className="font-mono-code tabular-nums rounded-[3px] px-[4px] py-[1px] text-[9.5px] leading-[12px]"
                          style={{
                            backgroundColor: active ? "var(--accent-soft)" : "var(--surface-2)",
                            color: active ? "var(--accent)" : "var(--muted)",
                          }}
                        >
                          {count}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>

              {/* Appearance band (skin-aware labels) */}
              <div
                className="flex min-h-[38px] shrink-0 flex-wrap items-center gap-x-[16px] gap-y-[6px] px-[20px] py-[7px]"
                style={{
                  backgroundColor: "var(--bg-elevated)",
                  borderBottom: "1px solid var(--border)",
                }}
              >
                <span
                  className="font-mono-code shrink-0 text-[10px] leading-[14px] tracking-[0.16em] uppercase"
                  style={{ color: "var(--ink-secondary)" }}
                >
                  Appearance
                </span>
                <Segmented
                  label="Mode"
                  layoutId="apsis-appearance-mode"
                  value={colorMode}
                  options={[
                    { value: "dark", label: isApsisTheme ? "Void" : "Dark" },
                    { value: "light", label: isApsisTheme ? "Daylight" : "Light" },
                  ]}
                  onChange={(mode) => void setColorMode(mode)}
                />
                <span
                  className="hidden h-[14px] w-px shrink-0 sm:block"
                  style={{ backgroundColor: "var(--border)" }}
                  aria-hidden="true"
                />
                {showBackdropToggle && (
                  <>
                    <Segmented
                      label={backdropLabel}
                      layoutId="apsis-appearance-saturn"
                      value={asciiMode}
                      options={[
                        { value: "on", label: "Vivid" },
                        { value: "subtle", label: "Subtle" },
                        { value: "off", label: "Off" },
                      ]}
                      onChange={(mode) => void setAsciiMode(mode)}
                    />
                    <span
                      className="hidden h-[14px] w-px shrink-0 sm:block"
                      style={{ backgroundColor: "var(--border)" }}
                      aria-hidden="true"
                    />
                  </>
                )}
                <Segmented
                  label="Studio Preview"
                  layoutId="apsis-appearance-preview"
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
                      label: activeTheme.id === "apsis" ? "Apsis themed" : "Theme matched",
                      title: "Theme studio canvases in Apsis Orbital Void dark mode",
                    },
                  ]}
                  onChange={(mode) => void setPreviewMode(mode)}
                />
                {activeTheme.slots?.backdrop === "saturn-ascii" && (
                  <span
                    aria-hidden="true"
                    className="ml-auto flex shrink-0 items-center gap-[5px]"
                  >
                    <Orbit
                      className="h-[12px] w-[12px]"
                      strokeWidth={1.65}
                      style={{ color: asciiMode === "off" ? "var(--muted)" : "var(--presence-cyan)" }}
                    />
                    <span
                      className="font-mono-code text-[10px] leading-[14px] tracking-[0.1em] uppercase"
                      style={{ color: "var(--muted)" }}
                    >
                      {asciiMode === "off" ? "field dormant" : "field live"}
                    </span>
                  </span>
                )}
              </div>

              {/* Narrow (<640px) provider selector bar */}
              <div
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
                  className="kt-btn-primary flex h-[34px] shrink-0 items-center gap-[6px] px-[12px] text-[13px] leading-[18px] font-medium"
                >
                  <Plus className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
                  <span>Add</span>
                </button>
              </div>

              {/* Providers stays mounted (hidden) like the other tabs, so
                  switching back never remounts the rail/model matrix. */}
              <div
                id="settings-panel-providers"
                role="tabpanel"
                aria-labelledby="settings-tab-providers"
                data-testid="settings-panel-providers"
                className="flex min-h-0 flex-1"
                style={{ display: activeTab === "providers" ? "flex" : "none" }}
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
                      <p
                        className="px-[6px] py-[10px] text-[12px] leading-[17px]"
                        style={{ color: "var(--muted)" }}
                      >
                        No providers in orbit yet. Add one to start.
                      </p>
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
                            }}
                            aria-current={active ? "true" : undefined}
                            className="relative flex min-h-[42px] w-full flex-col items-start justify-center rounded-[6px] px-[9px] py-[5px] text-left"
                            style={{
                              backgroundColor: active ? "var(--surface-hover)" : "transparent",
                            }}
                          >
                            {active && (
                              <span
                                className="absolute top-[7px] bottom-[7px] left-0 w-[2px] rounded-[1px]"
                                style={{ backgroundColor: "var(--presence-cyan)" }}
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
                                {p.kind}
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
                  {!activeProvider ? (
                    <div className="flex flex-1 flex-col items-center justify-center gap-[8px] text-center">
                      <KotobaLogo size={26} />
                      <p className="text-[13px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>
                        Select or add a provider to manage its models.
                      </p>
                      <p className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                        Apsis talks to OpenRouter, Anthropic, ChatGPT, Ollama, and any OpenAI-compatible endpoint.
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
                            title={activeProvider.base_url ?? activeProvider.kind}
                          >
                            {activeProvider.kind}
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
                                className="kt-transition flex h-[30px] items-center rounded-[5px] px-[9px] text-[12px] leading-[16px] font-semibold hover:bg-[var(--danger-bg)]"
                                style={{ color: "var(--danger)", fontSize: "12px" }}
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
                              className="kt-transition flex h-[30px] items-center rounded-[5px] px-[9px] text-[12px] leading-[16px] font-medium hover:bg-[var(--danger-bg)]"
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
                            className="mb-[10px] rounded-[5px] px-[10px] py-[8px] text-[12px] leading-[17px]"
                            style={{
                              backgroundColor: "var(--danger-bg)",
                              color: "var(--danger)",
                              borderLeft: "2px solid var(--danger)",
                            }}
                          >
                            {syncError}
                          </div>
                        </div>
                      )}

                      {editingProvider && (
                        <div
                          data-testid="provider-edit-panel"
                          className="mb-[10px] rounded-[8px] p-[12px]"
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
                          className="flex h-[32px] min-w-[160px] flex-1 items-center gap-[7px] rounded-[6px] px-[9px] focus-within:outline focus-within:outline-2 focus-within:outline-[var(--focus-ring)] focus-within:outline-offset-2"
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
                        </div>
                      </div>

                      {/* Inline manual model add */}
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
                      {modelError && (
                        <div role="alert" className="mb-[10px] rounded-[5px] px-[10px] py-[8px] text-[12px] leading-[17px]" style={{ backgroundColor: "var(--danger-bg)", color: "var(--danger)", borderLeft: "2px solid var(--danger)" }}>
                          {modelError}
                        </div>
                      )}

                      {providerModels.length === 0 ? (
                        <div
                          className="flex flex-1 flex-col items-center justify-center gap-[6px] px-[12px] text-center"
                          style={{ borderTop: "1px solid var(--border)" }}
                        >
                          <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>
                            No models in orbit for this provider.
                          </p>
                          <p className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                            Run Sync to fetch its catalog.
                          </p>
                        </div>
                      ) : filteredModels.length === 0 ? (
                        <div
                          className="flex flex-1 items-center justify-center px-[12px] text-center"
                          style={{ borderTop: "1px solid var(--border)" }}
                        >
                          <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--muted)" }}>
                            No models match “{filter}”.
                          </p>
                        </div>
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
                                  className="kt-transition flex h-[26px] w-[26px] items-center justify-center rounded-[4px] hover:bg-[var(--surface-hover)]"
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
                              <span
                                className="flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-[3px]"
                                style={{
                                  backgroundColor: m.enabled ? "var(--accent-btn)" : "transparent",
                                  color: m.enabled ? "var(--accent-btn-ink)" : "transparent",
                                  border: m.enabled
                                    ? "1px solid var(--accent-btn)"
                                    : "1px solid var(--border-strong)",
                                }}
                                aria-hidden="true"
                              >
                                {m.enabled && (
                                  <Check className="h-[11px] w-[11px]" strokeWidth={2.6} />
                                )}
                              </span>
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
              {visitedTabs.has("search") && (
                <div
                  id="settings-panel-search"
                  role="tabpanel"
                  aria-labelledby="settings-tab-search"
                  className="flex min-h-0 flex-1 flex-col"
                  style={{ display: activeTab === "search" ? "flex" : "none" }}
                >
                  <WebSearchPanel />
                </div>
              )}
              {visitedTabs.has("themes") && (
                <div
                  id="settings-panel-themes"
                  role="tabpanel"
                  aria-labelledby="settings-tab-themes"
                  className="flex min-h-0 flex-1 flex-col"
                  style={{ display: activeTab === "themes" ? "flex" : "none" }}
                >
                  <ThemesPanel />
                </div>
              )}
              {visitedTabs.has("memory") && (
                <div
                  id="settings-panel-memory"
                  role="tabpanel"
                  aria-labelledby="settings-tab-memory"
                  className="flex min-h-0 flex-1 flex-col"
                  style={{ display: activeTab === "memory" ? "flex" : "none" }}
                >
                  <MemoryPanel />
                </div>
              )}
              {visitedTabs.has("mcp") && (
                <div
                  id="settings-panel-mcp"
                  role="tabpanel"
                  aria-labelledby="settings-tab-mcp"
                  className="flex min-h-0 flex-1 flex-col"
                  style={{ display: activeTab === "mcp" ? "flex" : "none" }}
                >
                  <McpPanel />
                </div>
              )}
              {visitedTabs.has("scheduled") && (
                <div
                  id="settings-panel-scheduled"
                  role="tabpanel"
                  aria-labelledby="settings-tab-scheduled"
                  className="flex min-h-0 flex-1 flex-col"
                  style={{ display: activeTab === "scheduled" ? "flex" : "none" }}
                >
                  <ScheduledPanel />
                </div>
              )}
              {visitedTabs.has("autonomy") && (
                <div
                  id="settings-panel-autonomy"
                  role="tabpanel"
                  aria-labelledby="settings-tab-autonomy"
                  className="flex min-h-0 flex-1 flex-col"
                  style={{ display: activeTab === "autonomy" ? "flex" : "none" }}
                >
                  <AutonomyPanel />
                </div>
              )}

              {/* Footer instrument strip */}
              <div
                className="flex min-h-[40px] shrink-0 items-center justify-between gap-[8px] px-[18px] py-[6px]"
                style={{
                  borderTop: "1px solid var(--border)",
                  backgroundColor: "var(--bg-elevated)",
                }}
              >
                <span
                  className="font-mono-code tabular-nums truncate text-[10px] leading-[14px] tracking-[0.1em] uppercase"
                  style={{ color: "var(--muted)" }}
                >
                  {activeTab === "providers" ? (
                    <>
                      {providers.length} provider{providers.length === 1 ? "" : "s"} · {enabledTotal} model
                      {enabledTotal === 1 ? "" : "s"} enabled
                    </>
                  ) : activeTab === "themes" ? (
                    <>theme extensions · portable .apsis-theme.json skins</>
                  ) : activeTab === "memory" ? (
                    <>{memories.length} memor{memories.length === 1 ? "y" : "ies"}</>
                  ) : activeTab === "mcp" ? (
                    <>
                      {mcpServers.filter((s) => s.enabled).length} of {mcpServers.length} MCP server{mcpServers.length === 1 ? "" : "s"} active
                    </>
                  ) : activeTab === "scheduled" ? (
                    <>
                      {scheduledTasks.filter((t) => t.enabled).length} of {scheduledTasks.length} scheduled task{scheduledTasks.length === 1 ? "" : "s"} active
                    </>
                  ) : activeTab === "search" ? (
                    <>web search · built-in free or BYOK key</>
                  ) : (
                    <>autonomy · changes save immediately</>
                  )}
                </span>
                <button
                  type="button"
                  onClick={onClose}
                  className="kt-btn-secondary h-[28px] shrink-0 px-[10px] text-[12px] leading-[16px] font-medium"
                >
                  <span>Done</span>
                </button>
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
