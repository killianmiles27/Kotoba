import React, { useState, useEffect, useRef } from "react";
import {
  X,
  ArrowLeft,
  ArrowRight,
  Check,
  KeyRound,
  Cpu,
  Globe,
  Layers,
  Server,
  Terminal,
  ShieldCheck,
  Search,
  Eye,
  EyeOff,
  ChevronRight,
} from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { useKotobaStore } from "../../lib/store";
import { startChatgptOauth, startMistralVibeLogin } from "../../lib/ipc";
import { KotobaLogo } from "../../theme/KotobaLogo";
import { useDialogFocus } from "../../lib/useDialogFocus";


interface ProviderTemplate {
  kind: string;
  name: string;
  tagline: string;
  defaultUrl?: string;
  needsKey: boolean;
  needsUrl?: boolean;
  isOAuth?: boolean;
  isLocal?: boolean;
  hasBrowserSignIn?: boolean;
  icon: React.ReactNode;
}

const PROVIDER_TEMPLATES: ProviderTemplate[] = [
  {
    kind: "openrouter",
    name: "OpenRouter",
    tagline: "One key for 200+ frontier models",
    defaultUrl: "https://openrouter.ai/api/v1",
    needsKey: true,
    icon: <Globe className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "anthropic",
    name: "Anthropic API",
    tagline: "Direct Claude models & thinking",
    defaultUrl: "https://api.anthropic.com/v1",
    needsKey: true,
    icon: <Layers className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "chatgpt_oauth",
    name: "ChatGPT Subscription",
    tagline: "Sign in with Plus / Pro / Team",
    needsKey: false,
    isOAuth: true,
    icon: <ShieldCheck className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "opencode_go",
    name: "OpenCode Go",
    tagline: "Flat-rate gateway for frontier models",
    defaultUrl: "https://opencode.ai/zen/go/v1",
    needsKey: true,
    needsUrl: true,
    icon: <Terminal className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "mistral",
    name: "Mistral",
    tagline: "Direct Mistral & Codestral models",
    defaultUrl: "https://api.mistral.ai/v1",
    needsKey: true,
    icon: <Cpu className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "mistral_vibe",
    name: "Mistral Vibe",
    tagline: "Student credit & Vibe catalog (DeepSeek v4.1 Flash, Mistral)",
    defaultUrl: "https://api.mistral.ai/v1",
    needsKey: true,
    hasBrowserSignIn: true,
    icon: <Cpu className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "command_code",
    name: "Command Code",
    tagline: "CommandCode inference catalog",
    defaultUrl: "https://api.commandcode.ai/v1",
    needsKey: true,
    icon: <KeyRound className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "ollama",
    name: "Ollama (Local)",
    tagline: "Private local models on this PC",
    defaultUrl: "http://127.0.0.1:11434",
    needsKey: false,
    needsUrl: true,
    isLocal: true,
    icon: <Server className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "strata",
    name: "Strata (Local)",
    tagline: "Local Strata inference runtime",
    defaultUrl: "http://127.0.0.1:8000/v1",
    needsKey: false,
    needsUrl: true,
    isLocal: true,
    icon: <Server className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "custom_openai",
    name: "OpenAI-Compatible",
    tagline: "vLLM, LM Studio, Groq, DeepSeek…",
    defaultUrl: "",
    needsKey: false,
    needsUrl: true,
    icon: <Globe className="h-4 w-4" strokeWidth={1.75} />,
  },
];

interface OnboardingModalProps {
  open: boolean;
  onClose: () => void;
  isFirstRun?: boolean;
}

type Step = "pick" | "configure" | "models";

const STEP_INDEX: Record<Step, number> = { pick: 0, configure: 1, models: 2 };

/** Hairline orbit progress rail: three nodes, one rule, zero decoration. */
const StepOrbit: React.FC<{ step: Step; labels: [string, string, string] }> = ({ step, labels }) => {
  const current = STEP_INDEX[step];
  return (
    <div className="flex items-center gap-[8px]" aria-label={`Step ${current + 1} of 3`}>
      {labels.map((label, i) => {
        const done = i < current;
        const active = i === current;
        return (
          <React.Fragment key={label}>
            {i > 0 && (
              <span
                aria-hidden="true"
                className="h-px w-[14px] shrink-0"
                style={{ backgroundColor: i <= current ? "var(--presence-cyan)" : "var(--border)" }}
              />
            )}
            <span className="flex shrink-0 items-center gap-[5px]">
              <span
                className="flex h-[5px] w-[5px] items-center justify-center rounded-full"
                style={{
                  backgroundColor: done
                    ? "var(--presence-mint)"
                    : active
                      ? "var(--presence-cyan)"
                      : "transparent",
                  border: done || active ? "none" : "1px solid var(--border-strong)",
                }}
                aria-hidden="true"
              />
              <span
                className="font-mono-code text-[9.5px] leading-[13px] tracking-[0.12em] uppercase"
                style={{
                  color: active
                    ? "var(--accent)"
                    : done
                      ? "var(--ink-secondary)"
                      : "var(--muted)",
                }}
              >
                {label}
              </span>
            </span>
          </React.Fragment>
        );
      })}
    </div>
  );
};

/**
 * Apsis provider onboarding: pick a gateway → connect credentials → choose
 * models. Two-tier provider layout, orbital step rail, smooth step transitions.
 */
const OnboardingModalInner: React.FC<OnboardingModalProps> = ({
  open,
  onClose,
  isFirstRun = false,
}) => {
  const {
    localProbe,
    probeLocalProviders,
    addProvider,
    syncProviderModels,
    models,
    toggleModel,
    bulkToggleModels,
    setSelectedModel,
    refreshProviders,
  } = useKotobaStore(
    useShallow((s) => ({
      localProbe: s.localProbe,
      probeLocalProviders: s.probeLocalProviders,
      addProvider: s.addProvider,
      syncProviderModels: s.syncProviderModels,
      models: s.models,
      toggleModel: s.toggleModel,
      bulkToggleModels: s.bulkToggleModels,
      setSelectedModel: s.setSelectedModel,
      refreshProviders: s.refreshProviders,
    })),
  );

  const [step, setStep] = useState<Step>("pick");
  const [selected, setSelected] = useState<ProviderTemplate | null>(null);
  const [displayName, setDisplayName] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [baseUrl, setBaseUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [createdProviderId, setCreatedProviderId] = useState<string | null>(null);
  const [modelFilter, setModelFilter] = useState("");
  const panelRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setStep("pick");
    setSelected(null);
    setErr(null);
    setCreatedProviderId(null);
    setModelFilter("");
    void probeLocalProviders();
  }, [open, probeLocalProviders]);

  // Topmost-only Escape + Tab trap + focus restore (shared dialog stack).
  // Must run before the panel-focus effect below so the invoker is saved first.
  useDialogFocus("onboarding", panelRef, { open, onEscape: onClose });

  useEffect(() => {
    if (!open) return;
    panelRef.current?.focus();
  }, [open]);

  const chooseTemplate = (tpl: ProviderTemplate) => {
    setSelected(tpl);
    setDisplayName(tpl.name);
    setApiKey("");
    setShowKey(false);
    setErr(null);
    if (tpl.kind === "ollama" && localProbe?.ollama_url) {
      setBaseUrl(localProbe.ollama_url);
    } else if (tpl.kind === "strata" && localProbe?.strata_url) {
      setBaseUrl(localProbe.strata_url);
    } else {
      setBaseUrl(tpl.defaultUrl ?? "");
    }
    setStep("configure");
  };

  const handleMistralVibeSignIn = async () => {
    if (!selected) return;
    setBusy(true);
    setErr(null);
    try {
      const provider = await startMistralVibeLogin(displayName.trim() || selected.name);
      await refreshProviders();
      const providerId = provider.id;
      await syncProviderModels(providerId);
      setCreatedProviderId(providerId);
      setStep("models");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleConnect = async () => {
    if (!selected) return;
    setBusy(true);
    setErr(null);
    try {
      let providerId: string;
      if (selected.isOAuth) {
        const provider = await startChatgptOauth(displayName.trim() || selected.name);
        await refreshProviders();
        providerId = provider.id;
      } else {
        if (selected.needsKey && !apiKey.trim()) {
          setErr("Please paste your API key to continue.");
          setBusy(false);
          return;
        }
        const provider = await addProvider({
          name: displayName.trim() || selected.name,
          kind: selected.kind,
          base_url: baseUrl.trim() || null,
          api_key: apiKey.trim() || null,
        });
        providerId = provider.id;
      }
      await syncProviderModels(providerId);
      setCreatedProviderId(providerId);
      setStep("models");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const providerModels = models.filter((m) => m.provider_id === createdProviderId);
  const enabledCount = providerModels.filter((m) => m.enabled).length;
  const filteredModels = providerModels.filter(
    (m) =>
      m.display_name.toLowerCase().includes(modelFilter.trim().toLowerCase()) ||
      m.model_id.toLowerCase().includes(modelFilter.trim().toLowerCase()),
  );

  const handleFinish = () => {
    const firstEnabled = providerModels.find((m) => m.enabled);
    if (firstEnabled) setSelectedModel(firstEnabled.id);
    onClose();
  };

  const featuredKinds = new Set(["openrouter", "chatgpt_oauth", "ollama"]);
  const featuredProviders = PROVIDER_TEMPLATES.filter((t) => featuredKinds.has(t.kind));
  const otherProviders = PROVIDER_TEMPLATES.filter((t) => !featuredKinds.has(t.kind));

  const heading =
    step === "pick"
      ? isFirstRun
        ? "Connect a model provider"
        : "Add a provider"
      : step === "configure"
        ? `Connect ${selected?.name ?? "provider"}`
        : "Choose your models";

  const subheading =
    step === "pick"
      ? "Bring your own API key, ChatGPT subscription, or local Ollama runtime. Apsis keeps the orbit around your work."
      : step === "configure"
        ? "Credentials are stored in the Windows Credential Manager, never in the workspace."
        : "Choose which models appear in the composer switcher.";

  if (!open) return null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Connect an AI provider"
      data-testid="onboarding-modal"
      className="fixed inset-0 z-[60] flex items-center justify-center p-[24px]"
      style={{ backgroundColor: "var(--modal-scrim)", animation: "kt-onboarding-in 140ms ease-out" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <style>{`@keyframes kt-onboarding-in{from{opacity:0}to{opacity:1}}@keyframes kt-onboarding-panel-in{from{opacity:0;transform:translateY(8px) scale(.99)}to{opacity:1;transform:none}}`}</style>
      <div
        ref={panelRef}
        tabIndex={-1}
        className="relative z-[61] flex max-h-[min(680px,calc(100vh-48px))] w-full max-w-[680px] flex-col overflow-hidden rounded-[14px]"
        style={{
          backgroundColor: "var(--surface-solid)",
          border: "1px solid var(--border-strong)",
          boxShadow: "var(--shadow-floating)",
          fontSize: "13px",
          animation: "kt-onboarding-panel-in 160ms ease-out",
        }}
      >
              <span
                aria-hidden="true"
                className="pointer-events-none absolute top-0 left-[22px] h-[2px] w-[30px]"
                style={{ backgroundColor: "var(--presence-cyan)" }}
              />

              {/* Header */}
              <div
                className="shrink-0 px-[22px] pt-[16px] pb-[12px]"
                style={{ borderBottom: "1px solid var(--border)" }}
              >
                <div className="flex items-start justify-between gap-[12px]">
                  <div className="flex min-w-0 items-start gap-[11px]">
                    {step !== "pick" ? (
                      <button
                        type="button"
                        onClick={() => {
                          setStep(step === "models" ? "configure" : "pick");
                          setErr(null);
                        }}
                        aria-label="Go back"
                        title="Back"
                        className="kt-btn-icon mt-[1px] flex h-[26px] w-[26px] shrink-0 items-center justify-center"
                      >
                        <ArrowLeft className="h-[15px] w-[15px]" strokeWidth={1.75} />
                      </button>
                    ) : (
                      <KotobaLogo size={24} className="mt-[2px]" />
                    )}
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-baseline gap-x-[8px] gap-y-[2px]">
                        <h2
                          className="truncate text-[18px] leading-[24px] font-semibold tracking-[-0.015em]"
                          style={{ color: "var(--ink)" }}
                        >
                          {heading}
                        </h2>
                        <span
                          className="font-mono-code shrink-0 text-[10px] leading-[14px] tracking-[0.16em] uppercase"
                          style={{ color: "var(--muted)" }}
                        >
                          apsis · orbital desk
                        </span>
                      </div>
                      <p
                        className="mt-[3px] text-[12.5px] leading-[18px]"
                        style={{ color: "var(--muted)" }}
                      >
                        {subheading}
                      </p>
                    </div>
                  </div>

                  <button
                    type="button"
                    onClick={onClose}
                    aria-label="Close setup"
                    title="Close (Esc)"
                    className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
                  >
                    <X className="h-[15px] w-[15px]" strokeWidth={1.75} />
                  </button>
                </div>

                <div className="mt-[12px]">
                  <StepOrbit step={step} labels={["pick", "connect", "models"]} />
                </div>
              </div>

              {/* Body: step content (keyed by step, no motion library) */}
              <div className="relative min-h-0 flex-1 overflow-hidden">
                  <div
                    key={step}
                    className="h-full min-h-0 overflow-y-auto p-[22px]"
                  >
                    {step === "pick" && (
                      <div className="flex flex-col gap-[20px]">
                        {/* Tier 1 — featured gateways */}
                        <section>
                          <div className="mb-[10px] flex items-center gap-[8px]">
                            <h3
                              className="font-mono-code shrink-0 text-[10px] leading-[14px] tracking-[0.16em] uppercase"
                              style={{ color: "var(--ink-secondary)" }}
                            >
                              Fastest ways to start
                            </h3>
                            <span
                              className="h-px flex-1"
                              style={{ backgroundColor: "var(--border)" }}
                              aria-hidden="true"
                            />
                          </div>
                          <div className="grid grid-cols-1 gap-[10px] sm:grid-cols-3">
                            {featuredProviders.map((tpl) => {
                              const ollamaReady =
                                tpl.kind === "ollama" && localProbe?.ollama_detected;
                              return (
                                <button
                                  key={tpl.kind}
                                  type="button"
                                  onClick={() => chooseTemplate(tpl)}
                                  data-testid={`provider-card-${tpl.kind}`}
                                  className="group flex min-h-[104px] flex-col justify-between gap-[10px] rounded-[10px] p-[13px] text-left transition-colors hover:border-[var(--presence-cyan)] active:scale-[0.99]"
                                  style={{
                                    backgroundColor: "var(--bg-elevated)",
                                    border: "1px solid var(--border)",
                                  }}
                                >
                                  <div className="flex items-start justify-between gap-[6px]">
                                    <span
                                      className="flex h-[26px] w-[26px] items-center justify-center rounded-[6px]"
                                      style={{
                                        backgroundColor: "var(--accent-soft)",
                                        color: "var(--accent)",
                                      }}
                                      aria-hidden="true"
                                    >
                                      {tpl.icon}
                                    </span>
                                    {ollamaReady ? (
                                      <span
                                        className="font-mono-code flex items-center gap-[4px] rounded-[3px] px-[5px] py-[1px] text-[9px] leading-[13px] tracking-[0.1em] uppercase"
                                        style={{
                                          backgroundColor: "var(--preview-sheet)",
                                          color: "var(--success)",
                                        }}
                                      >
                                        <span
                                          className="h-[4px] w-[4px] rounded-full"
                                          style={{ backgroundColor: "var(--presence-mint)" }}
                                          aria-hidden="true"
                                        />
                                        live
                                      </span>
                                    ) : (
                                      <ArrowRight
                                        className="h-[13px] w-[13px] shrink-0 opacity-0 transition-opacity group-hover:opacity-100"
                                        strokeWidth={1.75}
                                        style={{ color: "var(--presence-cyan)" }}
                                        aria-hidden="true"
                                      />
                                    )}
                                  </div>
                                  <div>
                                    <div
                                      className="text-[13px] leading-[18px] font-semibold"
                                      style={{ color: "var(--ink)" }}
                                    >
                                      {tpl.name}
                                    </div>
                                    <div
                                      className="mt-[3px] text-[11.5px] leading-[16px]"
                                      style={{ color: "var(--muted)" }}
                                    >
                                      {ollamaReady
                                        ? `Running locally · ${localProbe.ollama_models} models`
                                        : tpl.tagline}
                                    </div>
                                  </div>
                                </button>
                              );
                            })}
                          </div>
                        </section>

                        {/* Tier 2 — direct APIs & local runtimes */}
                        <section>
                          <div className="mb-[8px] flex items-center gap-[8px]">
                            <h3
                              className="font-mono-code shrink-0 text-[10px] leading-[14px] tracking-[0.16em] uppercase"
                              style={{ color: "var(--ink-secondary)" }}
                            >
                              More gateways &amp; local runtimes
                            </h3>
                            <span
                              className="h-px flex-1"
                              style={{ backgroundColor: "var(--border)" }}
                              aria-hidden="true"
                            />
                          </div>
                          <div
                            className="grid grid-cols-1 gap-x-[10px] gap-y-[2px] sm:grid-cols-2"
                            style={{ borderTop: "1px solid var(--border)", paddingTop: "6px" }}
                          >
                            {otherProviders.map((tpl) => {
                              const strataReady =
                                tpl.kind === "strata" && localProbe?.strata_detected;
                              return (
                                <button
                                  key={tpl.kind}
                                  type="button"
                                  onClick={() => chooseTemplate(tpl)}
                                  data-testid={`provider-card-${tpl.kind}`}
                                  className="kt-transition flex min-h-[46px] w-full items-center justify-between gap-[8px] rounded-[6px] px-[8px] py-[5px] text-left hover:bg-[var(--surface-hover)] active:bg-[var(--surface-2)]"
                                >
                                  <div className="flex min-w-0 items-center gap-[9px]">
                                    <span
                                      className="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[5px]"
                                      style={{ backgroundColor: "var(--surface-2)", color: "var(--ink-secondary)" }}
                                      aria-hidden="true"
                                    >
                                      {tpl.icon}
                                    </span>
                                    <div className="min-w-0">
                                      <div className="flex items-center gap-[6px]">
                                        <span
                                          className="truncate text-[12.5px] leading-[17px] font-medium"
                                          style={{ color: "var(--ink)" }}
                                        >
                                          {tpl.name}
                                        </span>
                                        {strataReady && (
                                          <span
                                            className="font-mono-code shrink-0 text-[9px] leading-[13px] tracking-[0.1em] uppercase"
                                            style={{ color: "var(--presence-mint)" }}
                                          >
                                            detected
                                          </span>
                                        )}
                                      </div>
                                      <div
                                        className="truncate text-[11px] leading-[15px]"
                                        style={{ color: "var(--muted)" }}
                                      >
                                        {tpl.tagline}
                                      </div>
                                    </div>
                                  </div>
                                  <ChevronRight
                                    className="h-[13px] w-[13px] shrink-0"
                                    strokeWidth={1.75}
                                    style={{ color: "var(--muted)" }}
                                    aria-hidden="true"
                                  />
                                </button>
                              );
                            })}
                          </div>
                        </section>
                      </div>
                    )}

                    {step === "configure" && selected && (
                      <div className="mx-auto flex max-w-[440px] flex-col gap-[14px]">
                        <div className="flex items-center gap-[9px] rounded-[8px] p-[10px]" style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}>
                          <span
                            className="flex h-[24px] w-[24px] shrink-0 items-center justify-center rounded-[5px]"
                            style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                            aria-hidden="true"
                          >
                            {selected.icon}
                          </span>
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-[12px] leading-[16px] font-medium" style={{ color: "var(--ink)" }}>
                              {selected.name}
                            </span>
                            <span className="block truncate text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
                              {selected.tagline}
                            </span>
                          </span>
                        </div>

                        <div>
                          <label
                            htmlFor="provider-name-input"
                            className="font-mono-code mb-[5px] block text-[10px] leading-[14px] tracking-[0.14em] uppercase"
                            style={{ color: "var(--ink-secondary)" }}
                          >
                            Display name
                          </label>
                          <input
                            id="provider-name-input"
                            type="text"
                            value={displayName}
                            onChange={(e) => setDisplayName(e.target.value)}
                            className="kt-field w-full"
                            style={{ fontSize: "13px", lineHeight: "18px" }}
                          />
                        </div>

                        {selected.needsUrl && (
                          <div>
                            <label
                              htmlFor="provider-url-input"
                              className="font-mono-code mb-[5px] block text-[10px] leading-[14px] tracking-[0.14em] uppercase"
                              style={{ color: "var(--ink-secondary)" }}
                            >
                              Base URL
                            </label>
                            <input
                              id="provider-url-input"
                              type="url"
                              value={baseUrl}
                              onChange={(e) => setBaseUrl(e.target.value)}
                              placeholder="https://api.example.com/v1"
                              className="kt-field font-mono-code w-full"
                              style={{ fontSize: "13px", lineHeight: "18px" }}
                            />
                          </div>
                        )}

                        {selected.hasBrowserSignIn && (
                          <div className="flex flex-col gap-[10px]">
                            <button
                              type="button"
                              disabled={busy}
                              onClick={() => void handleMistralVibeSignIn()}
                              className="kt-btn-primary flex h-[34px] w-full items-center justify-center gap-[6px] px-[12px] text-[12.5px] leading-[18px] font-semibold"
                            >
                              {busy ? (
                                <>
                                  <span
                                    aria-hidden="true"
                                    className="h-[10px] w-[10px] animate-spin rounded-full"
                                    style={{ border: "1.5px solid var(--accent-btn-ink)", borderTopColor: "transparent" }}
                                  />
                                  Connecting…
                                </>
                              ) : (
                                <span>Sign in with Mistral in Browser</span>
                              )}
                            </button>
                            <p
                              className="rounded-[6px] px-[12px] py-[10px] text-[11.5px] leading-[17px]"
                              style={{
                                backgroundColor: "var(--surface-2)",
                                color: "var(--ink-secondary)",
                                borderLeft: "2px solid var(--presence-cyan)",
                              }}
                            >
                              Signing in opens your default browser for Mistral Console PKCE. The
                              token is stored locally in the Windows Credential Manager.
                            </p>
                            <div className="flex items-center gap-[10px]">
                              <span className="h-px flex-1" style={{ backgroundColor: "var(--border)" }} aria-hidden="true" />
                              <span className="font-mono-code text-[10px] leading-[14px] tracking-[0.14em] uppercase" style={{ color: "var(--muted)" }}>
                                Or enter API key directly
                              </span>
                              <span className="h-px flex-1" style={{ backgroundColor: "var(--border)" }} aria-hidden="true" />
                            </div>
                          </div>
                        )}

                        {!selected.isOAuth && (
                          <div>
                            <label
                              htmlFor="provider-key-input"
                              className="font-mono-code mb-[5px] block text-[10px] leading-[14px] tracking-[0.14em] uppercase"
                              style={{ color: "var(--ink-secondary)" }}
                            >
                              API key {selected.needsKey ? "" : "· optional"}
                            </label>
                            <div
                              className="flex h-[36px] items-center rounded-[6px] pr-[4px] pl-[10px] focus-within:outline focus-within:outline-2 focus-within:outline-[var(--focus-ring)] focus-within:outline-offset-2"
                              style={{
                                backgroundColor: "var(--surface-solid)",
                                border: `1px solid ${err && selected.needsKey && !apiKey.trim() ? "var(--danger)" : "var(--border-strong)"}`,
                              }}
                            >
                              <input
                                id="provider-key-input"
                                type={showKey ? "text" : "password"}
                                value={apiKey}
                                onChange={(e) => setApiKey(e.target.value)}
                                placeholder="sk-…"
                                className="font-mono-code h-full min-w-0 flex-1 bg-transparent focus:outline-none"
                                style={{ color: "var(--ink)", fontSize: "13px", lineHeight: "18px" }}
                              />
                              <button
                                type="button"
                                onClick={() => setShowKey((s) => !s)}
                                aria-label={showKey ? "Hide API key" : "Show API key"}
                                title={showKey ? "Hide API key" : "Show API key"}
                                className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
                              >
                                {showKey ? (
                                  <EyeOff className="h-[14px] w-[14px]" strokeWidth={1.75} />
                                ) : (
                                  <Eye className="h-[14px] w-[14px]" strokeWidth={1.75} />
                                )}
                              </button>
                            </div>
                          </div>
                        )}

                        {selected.isOAuth && (
                          <p
                            className="rounded-[6px] px-[12px] py-[10px] text-[11.5px] leading-[17px]"
                            style={{
                              backgroundColor: "var(--surface-2)",
                              color: "var(--ink-secondary)",
                              borderLeft: "2px solid var(--presence-cyan)",
                            }}
                          >
                            Signing in opens your default browser for OpenAI OAuth PKCE. The
                            token is stored locally in the Windows Credential Manager.
                          </p>
                        )}

                        {err && (
                          <p
                            role="alert"
                            className="overflow-hidden rounded-[6px] px-[11px] py-[8px] text-[11.5px] leading-[17px]"
                            style={{
                              backgroundColor: "var(--danger-bg)",
                              color: "var(--danger)",
                              borderLeft: "2px solid var(--danger)",
                            }}
                          >
                            {err}
                          </p>
                        )}

                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void handleConnect()}
                          className="kt-btn-primary mt-[2px] flex h-[34px] w-full items-center justify-center gap-[6px] px-[12px] text-[12.5px] leading-[18px] font-semibold"
                        >
                          {busy ? (
                            <>
                              <span
                                aria-hidden="true"
                                className="h-[10px] w-[10px] animate-spin rounded-full"
                                style={{ border: "1.5px solid var(--accent-btn-ink)", borderTopColor: "transparent" }}
                              />
                              Connecting…
                            </>
                          ) : (
                            <span>
                              {selected.isOAuth ? "Sign in with ChatGPT" : "Connect & fetch models"}
                            </span>
                          )}
                        </button>
                      </div>
                    )}

                    {step === "models" && createdProviderId && (
                      <div className="flex flex-col gap-[8px]">
                        <div className="flex flex-wrap items-center justify-between gap-[8px]">
                          <div
                            className="flex h-[32px] min-w-[180px] flex-1 items-center gap-[7px] rounded-[6px] px-[9px] focus-within:outline focus-within:outline-2 focus-within:outline-[var(--focus-ring)] focus-within:outline-offset-2"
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
                              value={modelFilter}
                              onChange={(e) => setModelFilter(e.target.value)}
                              placeholder="Search models…"
                              aria-label="Search provider models"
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
                              onClick={() => void bulkToggleModels(createdProviderId, "recommended")}
                              className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[16px] font-medium"
                            >
                              <span>Recommended</span>
                            </button>
                            <button
                              type="button"
                              onClick={() => void bulkToggleModels(createdProviderId, "all")}
                              className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[16px] font-medium"
                            >
                              <span>All</span>
                            </button>
                            <button
                              type="button"
                              onClick={() => void bulkToggleModels(createdProviderId, "none")}
                              className="kt-btn-secondary h-[28px] px-[9px] text-[11.5px] leading-[16px] font-medium"
                            >
                              <span>None</span>
                            </button>
                          </div>
                        </div>

                        <div
                          className="max-h-[340px] overflow-y-auto"
                          style={{ borderTop: "1px solid var(--border)" }}
                        >
                          {providerModels.length === 0 ? (
                            <p
                              className="py-[24px] text-center text-[12.5px] leading-[18px]"
                              style={{ color: "var(--muted)" }}
                            >
                              No models were returned by this provider.
                            </p>
                          ) : filteredModels.length === 0 ? (
                            <p
                              className="py-[24px] text-center text-[12.5px] leading-[18px]"
                              style={{ color: "var(--muted)" }}
                            >
                              No models match “{modelFilter}”.
                            </p>
                          ) : (
                            filteredModels.map((m) => (
                              <button
                                key={m.id}
                                type="button"
                                onClick={() => void toggleModel(m.id, !m.enabled)}
                                aria-pressed={m.enabled}
                                className="kt-transition flex min-h-[38px] w-full items-center justify-between gap-[12px] px-[8px] py-[5px] text-left hover:bg-[var(--surface-hover)]"
                                style={{ borderBottom: "1px solid var(--border)" }}
                              >
                                <div className="min-w-0 flex-1">
                                  <div className="flex items-center gap-[7px]">
                                    <span
                                      className="truncate text-[12.5px] leading-[18px] font-medium"
                                      style={{
                                        color: m.enabled ? "var(--ink)" : "var(--ink-secondary)",
                                      }}
                                    >
                                      {m.display_name}
                                    </span>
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
                              </button>
                            ))
                          )}
                        </div>
                      </div>
                    )}
                  </div>
              </div>

              {/* Footer instrument strip */}
              <div
                className="flex min-h-[48px] shrink-0 items-center justify-between gap-[8px] px-[18px] py-[8px]"
                style={{
                  borderTop: "1px solid var(--border)",
                  backgroundColor: "var(--bg-elevated)",
                }}
              >
                <button
                  type="button"
                  onClick={onClose}
                  className="kt-btn-secondary h-[30px] px-[10px] text-[12px] leading-[16px] font-medium"
                >
                  <span>{isFirstRun ? "Skip for now" : "Close"}</span>
                </button>

                {step === "models" ? (
                  <div className="flex items-center gap-[12px]">
                    <span
                      className="font-mono-code tabular-nums text-[10.5px] leading-[14px] tracking-[0.1em] uppercase"
                      style={{ color: "var(--muted)" }}
                    >
                      {String(enabledCount).padStart(2, "0")} selected
                    </span>
                    <button
                      type="button"
                      onClick={handleFinish}
                      className="kt-btn-primary flex h-[30px] items-center gap-[6px] px-[12px] text-[12.5px] leading-[16px] font-semibold"
                    >
                      Start chatting
                      <ArrowRight className="h-[13px] w-[13px]" strokeWidth={2} aria-hidden="true" />
                    </button>
                  </div>
                ) : (
                  <span
                    className="font-mono-code tabular-nums text-[10px] leading-[14px] tracking-[0.16em] uppercase"
                    style={{ color: "var(--muted)" }}
                  >
                    step {STEP_INDEX[step] + 1} / 3
                  </span>
                )}
              </div>
      </div>
    </div>
  );
};

/**
 * Outer gate: returns null immediately when closed, so no store selectors
 * or provider-template work runs while onboarding is shut. (App also only
 * mounts this chunk while open.)
 */
export const OnboardingModal: React.FC<OnboardingModalProps> = (props) => {
  if (!props.open) return null;
  return <OnboardingModalInner {...props} />;
};
