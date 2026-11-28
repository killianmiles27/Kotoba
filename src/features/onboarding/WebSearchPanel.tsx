import React, { useEffect, useState } from "react";
import { Search, Check, Trash2, Play } from "lucide-react";
import { getWebSearchConfig, setWebSearchProvider, testWebSearch } from "../../lib/ipc";

type SearchProviderId = "auto" | "tavily" | "brave" | "exa" | "serper";

const SEARCH_PROVIDERS: {
  id: SearchProviderId;
  name: string;
  tagline: string;
  badge: string;
}[] = [
  { id: "auto", name: "Built-in Free Search", tagline: "Zero setup, automatic fallback", badge: "Free" },
  { id: "tavily", name: "Tavily", tagline: "1,000 free agent searches/mo, best for research", badge: "BYOK" },
  { id: "brave", name: "Brave Search", tagline: "Independent web index, free monthly tier", badge: "BYOK" },
  { id: "exa", name: "Exa", tagline: "Neural semantic search & clean excerpts", badge: "BYOK" },
  { id: "serper", name: "Serper", tagline: "Fast Google SERP, 2,500 free queries", badge: "BYOK" },
];

function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

type WebSearchTestResult = {
  ok: boolean;
  via: string;
  count: number;
  sample?: string | null;
  error?: string | null;
};

/**
 * Web Search settings — crisp, CSS-only panel (no glass, no motion library).
 * Matches the visual grammar of ThemesPanel / MemoryPanel / AutonomyPanel:
 * mono uppercase badges, 8px radio cards, kt-field / kt-btn tokens.
 */
export const WebSearchPanel: React.FC = () => {
  const [provider, setProvider] = useState<string>("auto");
  const [configured, setConfigured] = useState<Record<string, boolean>>({});
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [apiKey, setApiKey] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [testResult, setTestResult] = useState<WebSearchTestResult | null>(null);
  const [testing, setTesting] = useState(false);

  useEffect(() => {
    void getWebSearchConfig()
      .then((cfg) => {
        setProvider(cfg.provider || "auto");
        setConfigured(cfg.configured ?? {});
      })
      .catch((e: unknown) => setError(errMsg(e)))
      .finally(() => setLoading(false));
  }, []);

  const selectedOption =
    SEARCH_PROVIDERS.find((o) => o.id === provider) ?? SEARCH_PROVIDERS[0];
  const isByok = provider !== "auto";
  const isConfigured = isByok && !!configured[provider];

  const handleSelect = async (id: string) => {
    if (loading || saving || id === provider) return;
    setSaving(true);
    setError(null);
    setApiKey("");
    setTestResult(null);
    try {
      const cfg = await setWebSearchProvider(id);
      setProvider(cfg.provider || id);
      setConfigured(cfg.configured ?? {});
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setSaving(false);
    }
  };

  const handleSaveKey = async () => {
    const trimmed = apiKey.trim();
    if (!trimmed || saving || !isByok) return;
    setSaving(true);
    setError(null);
    try {
      const cfg = await setWebSearchProvider(provider, trimmed);
      setProvider(cfg.provider || provider);
      setConfigured(cfg.configured ?? {});
      setApiKey("");
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setSaving(false);
    }
  };

  const handleClearKey = async () => {
    if (saving || !isByok) return;
    setSaving(true);
    setError(null);
    try {
      const cfg = await setWebSearchProvider(provider, "");
      setProvider(cfg.provider || provider);
      setConfigured(cfg.configured ?? {});
      setApiKey("");
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async () => {
    if (testing || loading) return;
    setTesting(true);
    setError(null);
    try {
      const result = await testWebSearch("Rust Tauri v2");
      setTestResult(result);
    } catch (e) {
      setTestResult({ ok: false, via: provider, count: 0, sample: null, error: errMsg(e) });
    } finally {
      setTesting(false);
    }
  };

  return (
    <div
      data-testid="settings-panel-search"
      className="flex min-h-0 flex-1 flex-col p-[18px]"
    >
      <div className="mb-[12px] flex flex-wrap items-start justify-between gap-[8px]">
        <div className="min-w-0">
          <div className="flex items-center gap-[7px]">
            <Search
              className="h-[14px] w-[14px] shrink-0"
              strokeWidth={1.75}
              style={{ color: "var(--presence-cyan)" }}
              aria-hidden="true"
            />
            <div
              className="text-[14px] leading-[20px] font-semibold"
              style={{ color: "var(--ink)" }}
            >
              Web Search
            </div>
            <span
              className="font-mono-code text-[10px] leading-[14px] tracking-[0.12em] uppercase"
              style={{ color: "var(--muted)" }}
            >
              {loading ? "loading…" : provider.toUpperCase()}
            </span>
          </div>
          <div className="pl-[21px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Free built-in search out of the box, or plug in a free-tier key.
          </div>
        </div>
      </div>

      {error && (
        <div
          role="alert"
          className="mb-[10px] rounded-[5px] px-[10px] py-[8px] text-[12px] leading-[17px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            color: "var(--danger)",
            borderLeft: "2px solid var(--danger)",
          }}
        >
          {error}
        </div>
      )}

      <div
        role="radiogroup"
        aria-label="Web search provider"
        data-testid="web-search-providers"
        className="flex flex-col gap-[8px]"
      >
        {SEARCH_PROVIDERS.map((option) => {
          const active = option.id === provider;
          const keySaved = option.id !== "auto" && !!configured[option.id];
          return (
            <button
              key={option.id}
              type="button"
              role="radio"
              aria-checked={active}
              data-testid={`web-search-option-${option.id}`}
              data-provider={option.id}
              onClick={() => void handleSelect(option.id)}
              disabled={loading || saving}
              className="kt-transition flex w-full items-start gap-[10px] rounded-[8px] px-[12px] py-[10px] text-left"
              style={{
                backgroundColor: active ? "var(--surface-hover)" : "var(--bg-elevated)",
                border: active ? "1px solid var(--border-strong)" : "1px solid var(--border)",
              }}
            >
              <span
                className="mt-[2px] flex h-[16px] w-[16px] shrink-0 items-center justify-center rounded-full"
                style={{ border: active ? "2px solid var(--presence-cyan)" : "2px solid var(--border-strong)" }}
                aria-hidden="true"
              >
                {active && (
                  <span className="h-[7px] w-[7px] rounded-full" style={{ backgroundColor: "var(--presence-cyan)" }} />
                )}
              </span>
              <span className="min-w-0 flex-1">
                <span className="flex flex-wrap items-center gap-[7px]">
                  <span
                    className="text-[13px] leading-[18px] font-semibold"
                    style={{ color: "var(--ink)" }}
                  >
                    {option.name}
                    <span
                      className="font-normal"
                      style={{ color: "var(--ink-secondary)" }}
                    >
                      {` — ${option.tagline}`}
                    </span>
                  </span>
                  <span
                    className="font-mono-code rounded-[3px] px-[5px] py-[1px] text-[9.5px] leading-[13px] tracking-[0.08em] uppercase"
                    style={{
                      backgroundColor: active ? "var(--accent-soft)" : "var(--surface-2)",
                      color: active ? "var(--accent)" : "var(--muted)",
                    }}
                  >
                    {option.badge}
                  </span>
                  {keySaved && (
                    <span
                      className="font-mono-code inline-flex items-center gap-[3px] rounded-[3px] px-[5px] py-[1px] text-[9.5px] leading-[13px] tracking-[0.08em] uppercase"
                      style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                    >
                      <Check className="h-[10px] w-[10px]" strokeWidth={2.5} aria-hidden="true" />
                      Key saved
                    </span>
                  )}
                  {active && (
                    <span
                      className="font-mono-code rounded-[3px] px-[5px] py-[1px] text-[9.5px] leading-[13px] tracking-[0.08em] uppercase"
                      style={{ backgroundColor: "var(--surface-2)", color: "var(--muted)" }}
                    >
                      Active
                    </span>
                  )}
                </span>
              </span>
            </button>
          );
        })}
      </div>

      {isByok && (
        <div
          data-testid="web-search-key-section"
          className="mt-[10px] rounded-[8px] px-[12px] py-[10px]"
          style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
        >
          <label
            htmlFor="web-search-api-key"
            className="mb-[4px] block text-[11px] leading-[15px] font-medium"
            style={{ color: "var(--ink-secondary)" }}
          >
            {selectedOption.name} API key
          </label>
          <div className="flex flex-wrap items-end gap-[8px]">
            <div className="min-w-[200px] flex-1">
              <input
                id="web-search-api-key"
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void handleSaveKey();
                }}
                placeholder="Paste your key…"
                aria-label={`${selectedOption.name} API key`}
                autoComplete="off"
                data-testid="web-search-api-key"
                className="kt-field w-full"
                style={{ fontSize: "12.5px", lineHeight: "17px" }}
              />
            </div>
            <button
              type="button"
              onClick={() => void handleSaveKey()}
              disabled={!apiKey.trim() || saving}
              aria-label="Save key"
              data-testid="web-search-save-key-btn"
              className="kt-btn-primary flex h-[36px] shrink-0 items-center gap-[6px] px-[12px] text-[12px] leading-[16px] font-semibold"
            >
              <Check className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
              <span>Save key</span>
            </button>
            {isConfigured && (
              <>
                <span
                  data-testid="web-search-saved-badge"
                  className="font-mono-code inline-flex h-[36px] shrink-0 items-center gap-[5px] rounded-[5px] px-[8px] text-[10px] leading-[14px] tracking-[0.08em] uppercase"
                  style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                >
                  <Check className="h-[12px] w-[12px]" strokeWidth={2.4} aria-hidden="true" />
                  Saved in Credential Manager
                </span>
                <button
                  type="button"
                  onClick={() => void handleClearKey()}
                  disabled={saving}
                  aria-label="Clear key"
                  data-testid="web-search-clear-key-btn"
                  className="kt-btn-secondary flex h-[36px] shrink-0 items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium"
                >
                  <Trash2 className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
                  <span>Clear key</span>
                </button>
              </>
            )}
          </div>
          <p className="mt-[6px] text-[11px] leading-[16px]" style={{ color: "var(--muted)" }}>
            Keys stay in the Windows Credential Manager and are never shown again.
          </p>
        </div>
      )}

      <div className="mt-[10px] flex flex-wrap items-center gap-[8px]">
        <button
          type="button"
          onClick={() => void handleTest()}
          disabled={loading || testing || saving}
          aria-label="Test search"
          data-testid="web-search-test-btn"
          className="kt-btn-secondary flex h-[32px] shrink-0 items-center gap-[6px] px-[10px] text-[12px] leading-[16px] font-medium"
        >
          <Play className="h-[13px] w-[13px]" strokeWidth={1.75} aria-hidden="true" />
          <span>{testing ? "Testing…" : "Test search"}</span>
        </button>
        {testResult && (
          <div
            role="status"
            data-testid="web-search-test-result"
            className="min-w-0 flex-1 text-[12px] leading-[17px]"
            style={{ color: testResult.ok ? "var(--ink-secondary)" : "var(--danger)" }}
          >
            {testResult.ok ? (
              <>
                <span
                  className="font-mono-code uppercase"
                  style={{ color: "var(--presence-mint)" }}
                >
                  via {testResult.via}
                </span>
                <span> · {testResult.count} results</span>
                {testResult.sample ? <span> · “{testResult.sample}”</span> : null}
              </>
            ) : (
              <>
                <span>via {testResult.via}</span>
                <span> · {testResult.error ?? "Test failed"}</span>
              </>
            )}
          </div>
        )}
      </div>

      <p
        data-testid="web-search-note"
        className="mt-[10px] text-[11px] leading-[16px]"
        style={{ borderTop: "1px solid var(--border)", paddingTop: "10px", color: "var(--muted)" }}
      >
        Apsis reads pages via fast cached Markdown extraction + BM25 passages, escalating to the
        Live Browser only for interactive pages.
      </p>
    </div>
  );
};
