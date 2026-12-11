import React, { useState, useEffect, useRef } from "react";
import {
  X,
  AlertTriangle,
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
  Sparkles,
  Eye,
  EyeOff,
  ChevronDown,
  FileText,
  Presentation,
  FolderOpen,
  Lock,
  Download,
  Power,
} from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { useKotobaStore } from "../../lib/store";
import {
  startChatgptOauth,
  startMistralVibeLogin,
  checkMuseCodeAuth,
  getLocalAiStatus,
  setupLocalAi,
  cancelLocalAiSetup,
  onLocalAiProgress,
  onLocalAiStatus,
} from "../../lib/ipc";
import type { MuseAuthStatus, LocalAiProgressEvent, LocalAiStatus } from "../../lib/types";
import { formatLocalAiGb, localAiSetupMessage, localAiTransferText } from "./localAiSetup";
import { KotobaLogo } from "../../theme/KotobaLogo";
import { useDialogFocus } from "../../lib/useDialogFocus";

interface ProviderTemplate {
  kind: string;
  /**
   * Stable card id when two cards share one provider kind (OpenAI and Gemini
   * are both OpenAI-compatible endpoints). Defaults to `kind`.
   */
  cardId?: string;
  name: string;
  tagline: string;
  /** One honest line about what this option costs or needs. */
  cost: string;
  defaultUrl?: string;
  needsKey: boolean;
  needsUrl?: boolean;
  isOAuth?: boolean;
  isLocal?: boolean;
  hasBrowserSignIn?: boolean;
  recommended?: boolean;
  icon: React.ReactNode;
}

/** Plain-English provider cards, in the order newcomers see them. */
const EASY_PROVIDERS: ProviderTemplate[] = [
  {
    kind: "chatgpt_oauth",
    name: "Sign in with ChatGPT",
    tagline: "Nothing to install or paste.",
    cost: "Uses your ChatGPT Plus, Pro, or Team plan",
    needsKey: false,
    isOAuth: true,
    recommended: true,
    icon: <ShieldCheck className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "anthropic",
    name: "Anthropic Claude",
    tagline: "Claude models straight from Anthropic.",
    cost: "Requires an Anthropic API key (pay-as-you-go)",
    defaultUrl: "https://api.anthropic.com/v1",
    needsKey: true,
    icon: <Layers className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "openrouter",
    name: "OpenRouter",
    tagline: "One key for every top model.",
    cost: "Requires an OpenRouter key (free & paid models)",
    defaultUrl: "https://openrouter.ai/api/v1",
    needsKey: true,
    icon: <Globe className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "custom_openai",
    cardId: "openai_api",
    name: "OpenAI API",
    tagline: "GPT models straight from OpenAI.",
    cost: "Requires an OpenAI API key (pay-as-you-go)",
    defaultUrl: "https://api.openai.com/v1",
    needsKey: true,
    icon: <Sparkles className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    // Google's OpenAI-compatible layer, so a plain Gemini key works with the
    // same adapter and the same model-list call as every other key provider.
    kind: "custom_openai",
    cardId: "gemini_api",
    name: "Google Gemini",
    tagline: "Gemini models on Google's OpenAI-compatible endpoint.",
    cost: "Requires a Google AI Studio key (free tier & paid)",
    defaultUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
    needsKey: true,
    icon: <Globe className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "local_ai",
    name: "Local AI (Private & Offline)",
    tagline: "Qwen 4 on your own RTX GPU — no account, no subscription.",
    // Replaced at render time with hardware-aware wording (see `localAiCostLine`).
    cost: "Runs right on your PC — no account, no subscription.",
    needsKey: false,
    isLocal: true,
    icon: <Lock className="h-4 w-4" strokeWidth={1.75} />,
  },
];

/** Everything else lives behind one quiet "More" toggle. */
const MORE_PROVIDERS: ProviderTemplate[] = [
  {
    kind: "ollama",
    name: "Ollama",
    tagline: "Already run Ollama? Point Kotoba at it.",
    cost: "Free & private — requires Ollama installed on your PC",
    defaultUrl: "http://127.0.0.1:11434",
    needsKey: false,
    needsUrl: true,
    isLocal: true,
    icon: <Server className="h-4 w-4" strokeWidth={1.75} />,
  },  {
    kind: "mistral",
    name: "Mistral",
    tagline: "Mistral & Codestral models.",
    cost: "Requires a Mistral API key (pay-as-you-go)",
    defaultUrl: "https://api.mistral.ai/v1",
    needsKey: true,
    icon: <Cpu className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "mistral_vibe",
    name: "Mistral Vibe",
    tagline: "Mistral student plans & catalog.",
    cost: "Uses your Mistral student plan, or paste a key",
    defaultUrl: "https://api.mistral.ai/v1",
    needsKey: true,
    hasBrowserSignIn: true,
    icon: <Cpu className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "muse_code",
    name: "Muse Code",
    tagline: "Uses the Muse Code app already signed in on this PC.",
    cost: "Free — uses the Muse Code app installed on this PC",
    needsKey: false,
    isLocal: true,
    icon: <Terminal className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "opencode_go",
    name: "OpenCode Go",
    tagline: "One flat-rate key for top models.",
    cost: "Requires an OpenCode Go key (flat-rate plan)",
    defaultUrl: "https://opencode.ai/zen/go/v1",
    needsKey: true,
    needsUrl: true,
    icon: <Terminal className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "command_code",
    name: "Command Code",
    tagline: "Command Code model catalog.",
    cost: "Requires a Command Code API key (pay-as-you-go)",
    defaultUrl: "https://api.commandcode.ai/v1",
    needsKey: true,
    icon: <KeyRound className="h-4 w-4" strokeWidth={1.75} />,
  },
  {
    kind: "custom_openai",
    name: "Custom OpenAI",
    tagline: "Any OpenAI-compatible address (LM Studio, Groq, DeepSeek…).",
    cost: "Any OpenAI-compatible server — free or paid",
    defaultUrl: "",
    needsKey: false,
    needsUrl: true,
    icon: <Globe className="h-4 w-4" strokeWidth={1.75} />,
  },
];

/** Token a starter leaves selected so the newcomer can type over it. */
const TOPIC_TOKEN = "[topic]";

/** Card identity: the provider kind, or a distinct id when a kind is reused. */
function templateId(tpl: Pick<ProviderTemplate, "kind" | "cardId">): string {
  return tpl.cardId ?? tpl.kind;
}

function localAiCostLine(status: LocalAiStatus | null): string {
  if (!status) return "Checks your PC in a moment";
  if (status.hardware.eligible) {
    return status.installed
      ? "Ready on this PC — instant one-click setup"
      : `Free & offline — one-click download (~${formatLocalAiGb(status.total_size_gb)} GB)`;
  }
  return status.hardware.reason ?? "Needs a compatible NVIDIA graphics card with 8+ GB memory";
}

interface OnboardingModalProps {
  open: boolean;
  onClose: () => void;
  isFirstRun?: boolean;
}

type Step = "connect" | "done";
type ConnectView = "pick" | "configure" | "local";

const STEP_INDEX: Record<Step, number> = { connect: 0, done: 1 };

/** Hairline progress rail: two nodes, one rule, zero decoration. */
const StepRail: React.FC<{ step: Step; labels: readonly string[] }> = ({ step, labels }) => {
  const current = STEP_INDEX[step];
  return (
    <div className="flex items-center gap-[8px]" aria-label={`Step ${current + 1} of ${labels.length}`}>
      {labels.map((label, i) => {
        const done = i < current;
        const active = i === current;
        return (
          <React.Fragment key={label}>
            {i > 0 && (
              <span
                aria-hidden="true"
                className="h-px w-[14px] shrink-0"
                style={{ backgroundColor: i <= current ? "var(--accent)" : "var(--border)" }}
              />
            )}
            <span className="flex shrink-0 items-center gap-[5px]">
              <span
                className="flex h-[5px] w-[5px] items-center justify-center rounded-full"
                style={{
                  backgroundColor: done
                    ? "var(--presence-mint)"
                    : active
                      ? "var(--accent)"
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

const STARTERS = [
  {
    id: "research",
    title: "Research a topic & draft a clean report",
    desc: "Kotoba finds sources and writes them up as a tidy report.",
    icon: <FileText className="h-4 w-4" strokeWidth={1.75} />,
    prompt: "Research [topic] and draft a clean report with sources.",
  },
  {
    id: "deck",
    title: "Turn notes into a presentation deck",
    desc: "Paste or describe your notes — Kotoba shapes them into slides.",
    icon: <Presentation className="h-4 w-4" strokeWidth={1.75} />,
    prompt: "Turn my notes into a presentation deck with a clear story and speaker notes.",
  },
  {
    id: "pdf",
    title: "Open & summarize a PDF",
    desc: "Pick any PDF on your computer and get a friendly summary.",
    icon: <FolderOpen className="h-4 w-4" strokeWidth={1.75} />,
    prompt: null,
  },
];

/**
 * Beginner-first onboarding in plain English: Connect an AI, then a one-click
 * starter. Two steps, no setup jargon, and "Skip setup" is always offered so
 * returning users are never slowed down. Appearance lives in Settings →
 * Appearance (Light / Dark), so there is no skin gallery here.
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
    editProvider,
    syncProviderModels,
    bulkToggleModels,
    setSelectedModel,
    setDefaultModel,
    refreshProviders,
    openPdfFile,
  } = useKotobaStore(
    useShallow((s) => ({
      localProbe: s.localProbe,
      probeLocalProviders: s.probeLocalProviders,
      addProvider: s.addProvider,
      editProvider: s.editProvider,
      syncProviderModels: s.syncProviderModels,
      bulkToggleModels: s.bulkToggleModels,
      setSelectedModel: s.setSelectedModel,
      setDefaultModel: s.setDefaultModel,
      refreshProviders: s.refreshProviders,
      openPdfFile: s.openPdfFile,
    })),
  );
  const colorMode = useKotobaStore((s) => s.colorMode);
  const setColorMode = useKotobaStore((s) => s.setColorMode);

  const [step, setStep] = useState<Step>("connect");
  const [connectView, setConnectView] = useState<ConnectView>("pick");
  const [selected, setSelected] = useState<ProviderTemplate | null>(null);
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [baseUrl, setBaseUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [warn, setWarn] = useState<string | null>(null);
  const [moreOpen, setMoreOpen] = useState(false);
  const [museStatus, setMuseStatus] = useState<MuseAuthStatus | null>(null);
  // Built-in Local AI: hardware check, live install progress, and the plain
  // setup panel newcomers see instead of a provider form.
  const [localAiStatus, setLocalAiStatus] = useState<LocalAiStatus | null>(null);
  const [localAiProgress, setLocalAiProgress] = useState<LocalAiProgressEvent | null>(null);
  const [localAiWorking, setLocalAiWorking] = useState(false);
  const [localAiError, setLocalAiError] = useState<string | null>(null);
  // Provider rows that already exist on disk, keyed by kind. If catalog sync
  // failed after one was created, retrying reuses its id instead of adding a
  // duplicate row (even after detouring through another provider card).
  const pendingProvidersRef = useRef<Record<string, string>>({});
  const panelRef = useRef<HTMLDivElement | null>(null);
  // Scrim dismiss only fires when the press and the click both land on the scrim.
  const scrimMouseDownTargetRef = useRef<EventTarget | null>(null);
  // Set when the user taps Cancel so the stopped setup stays calm, not an error.
  const localAiCancelledRef = useRef(false);

  useEffect(() => {
    if (!open) return;
    setStep("connect");
    setConnectView("pick");
    setSelected(null);
    setErr(null);
    setWarn(null);
    setMoreOpen(false);
    setLocalAiProgress(null);
    setLocalAiError(null);
    setLocalAiWorking(false);
    pendingProvidersRef.current = {};
    void probeLocalProviders();
    void checkMuseCodeAuth()
      .then((status) => setMuseStatus(status))
      .catch(() => setMuseStatus({ available: false, path: null, reason: null }));
    void getLocalAiStatus()
      .then((status) => setLocalAiStatus(status))
      .catch(() => setLocalAiStatus(null));
  }, [open, probeLocalProviders]);

  // Live progress + status while the Local AI setup panel is open.
  useEffect(() => {
    if (!open || connectView !== "local") return;
    let disposed = false;
    const offs: Array<() => void> = [];
    const keep = (off: () => void) => {
      if (disposed) off();
      else offs.push(off);
    };
    void onLocalAiProgress((ev) => {
      if (!disposed) setLocalAiProgress(ev);
    }).then(keep);
    void onLocalAiStatus((status) => {
      if (!disposed) setLocalAiStatus(status);
    }).then(keep);
    void getLocalAiStatus()
      .then((status) => {
        if (!disposed) setLocalAiStatus(status);
      })
      .catch(() => {});
    return () => {
      disposed = true;
      for (const off of offs) off();
    };
  }, [open, connectView]);

  // Topmost-only Escape + Tab trap + focus restore (shared dialog stack).
  useDialogFocus("onboarding", panelRef, { open, onEscape: onClose });

  useEffect(() => {
    if (!open) return;
    panelRef.current?.focus();
  }, [open]);

  const chooseTemplate = (tpl: ProviderTemplate) => {
    setSelected(tpl);
    setApiKey("");
    setShowKey(false);
    setErr(null);
    setWarn(null);
    setLocalAiError(null);
    if (tpl.kind === "local_ai") {
      // Dead-simple by design: no URL, no key, no model picker.
      setLocalAiProgress(null);
      setConnectView("local");
      void getLocalAiStatus()
        .then((status) => setLocalAiStatus(status))
        .catch(() => setLocalAiStatus(null));
      return;
    }
    if (tpl.kind === "ollama" && localProbe?.ollama_url) {
      setBaseUrl(localProbe.ollama_url);
    } else {
      setBaseUrl(tpl.defaultUrl ?? "");
    }
    setConnectView("configure");
  };

  /**
   * Fetch the catalog and quietly enable the recommended models.
   * Returns false (and stays on this step) when there is nothing to chat with.
   */
  const finishConnect = async (providerId: string): Promise<boolean> => {
    setErr(null);
    setWarn(null);
    try {
      await syncProviderModels(providerId);
    } catch (e) {
      if (selected) pendingProvidersRef.current[templateId(selected)] = providerId;
      setErr(
        `Connected, but the model list didn't load (${e instanceof Error ? e.message : String(e)}). Tap the button again — Kotoba will reuse this provider instead of adding another.`,
      );
      return false;
    }
    try {
      await bulkToggleModels(providerId, "recommended");
    } catch {
      // Recommended cutoff is best-effort; whatever synced still works.
    }
    const enabled = useKotobaStore
      .getState()
      .models.filter((m) => m.provider_id === providerId && m.enabled);
    if (enabled.length === 0) {
      if (selected) pendingProvidersRef.current[templateId(selected)] = providerId;
      setWarn(
        "Connected, but no models are enabled yet — check your key or plan and try again.",
      );
      return false;
    }
    setSelectedModel(enabled[0].id);
    if (selected) delete pendingProvidersRef.current[templateId(selected)];
    setStep("done");
    return true;
  };

  /** Reuse an existing provider row when retrying, otherwise create/login one. */
  const ensureProvider = async (): Promise<string> => {
    if (!selected) throw new Error("Pick a provider first.");
    const pendingId = pendingProvidersRef.current[templateId(selected)];
    if (pendingId) {
      // The row already exists — refresh the key or address if it was edited,
      // then retry the catalog sync against the same provider id.
      if (!selected.isOAuth) {
        try {
          await editProvider({
            id: pendingId,
            name: selected.name,
            base_url: baseUrl.trim() || null,
            api_key: selected.kind === "muse_code" ? "" : apiKey.trim() || null,
          });
        } catch {
          // Non-fatal: the sync below reports anything that still blocks us.
        }
      }
      return pendingId;
    }

    let providerId: string;
    if (selected.isOAuth) {
      const provider = await startChatgptOauth(selected.name);
      await refreshProviders();
      providerId = provider.id;
    } else {
      const provider = await addProvider({
        name: selected.name,
        kind: selected.kind,
        base_url: baseUrl.trim() || null,
        api_key: selected.kind === "muse_code" ? "" : apiKey.trim() || null,
      });
      providerId = provider.id;
    }
    pendingProvidersRef.current[templateId(selected)] = providerId;
    return providerId;
  };

  const handleMistralVibeSignIn = async () => {
    if (!selected || busy) return;
    setBusy(true);
    setErr(null);
    setWarn(null);
    try {
      if (!pendingProvidersRef.current[templateId(selected)]) {
        const provider = await startMistralVibeLogin(selected.name);
        await refreshProviders();
        pendingProvidersRef.current[templateId(selected)] = provider.id;
      }
      await finishConnect(pendingProvidersRef.current[templateId(selected)]);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleConnect = async () => {
    if (!selected || busy) return;
    if (selected.needsKey && !apiKey.trim()) {
      setErr("Paste your key to continue — it is stored in this computer's credential store.");
      return;
    }
    setBusy(true);
    setErr(null);
    setWarn(null);
    try {
      const providerId = await ensureProvider();
      await finishConnect(providerId);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  /**
   * Point Kotoba at the freshly installed Local AI: refresh providers, enable
   * its model, make it the default, then move straight on to Step 2.
   */
  const activateLocalAi = async (status: LocalAiStatus) => {
    const providerId = status.provider_id;
    if (providerId) {
      try {
        await refreshProviders();
      } catch {
        // The next bootstrap refreshes the list anyway.
      }
      try {
        await syncProviderModels(providerId);
      } catch {
        // The model row is already created by setup; fall through to lookup.
      }
      try {
        await bulkToggleModels(providerId, "all");
      } catch {
        // Best effort — a fresh install enables its model by default.
      }
    }
    const providerModels = providerId
      ? useKotobaStore.getState().models.filter((m) => m.provider_id === providerId)
      : useKotobaStore.getState().models.filter((m) => /local ai/i.test(m.display_name));
    const picked =
      (status.model_id
        ? providerModels.find(
            (m) => m.id === status.model_id || m.model_id === status.model_id,
          )
        : undefined) ??
      providerModels.find((m) => m.enabled) ??
      providerModels[0];
    if (picked) {
      try {
        await setDefaultModel(picked.id);
      } catch {
        setSelectedModel(picked.id);
      }
    }
    setLocalAiProgress(null);
    setConnectView("pick");
    setStep("done");
  };

  const handleLocalAiSetup = async () => {
    if (localAiWorking) return;
    localAiCancelledRef.current = false;
    setLocalAiWorking(true);
    setLocalAiError(null);
    setLocalAiProgress(null);
    try {
      const status = await setupLocalAi();
      setLocalAiStatus(status);
      if (status.installed) {
        await activateLocalAi(status);
      } else if (!localAiCancelledRef.current) {
        setLocalAiError("Setup stopped before it finished. You can try again whenever you're ready.");
      }
    } catch (e) {
      if (!localAiCancelledRef.current) setLocalAiError(localAiSetupMessage(e));
      const latest = await getLocalAiStatus().catch(() => null);
      if (latest) setLocalAiStatus(latest);
    } finally {
      setLocalAiWorking(false);
    }
  };

  const handleLocalAiCancel = async () => {
    localAiCancelledRef.current = true;
    try {
      await cancelLocalAiSetup();
    } catch (e) {
      console.warn("[local-ai] cancel failed", e);
    }
    setLocalAiProgress(null);
    setLocalAiWorking(false);
    const latest = await getLocalAiStatus().catch(() => null);
    if (latest) setLocalAiStatus(latest);
  };

  const handleStarter = (starter: (typeof STARTERS)[number]) => {
    const prompt = starter.prompt;
    if (!prompt) {
      onClose();
      void openPdfFile().catch(() => {});
      return;
    }
    // Prefill the composer instead of sending a literal "[topic]" message.
    const detail = {
      prompt,
      selectToken: TOPIC_TOKEN,
      starterId: starter.id,
    };
    // HomeView reads this fallback as plain text if the event never lands.
    try {
      window.sessionStorage.setItem("kotoba:pending-starter", prompt);
      // The workspace stays mounted under the modal, so the event below is
      // what actually fills the composer. Expire the fallback so a reload or
      // remount never re-prefills an old starter.
      window.setTimeout(() => {
        try {
          if (window.sessionStorage.getItem("kotoba:pending-starter") === prompt) {
            window.sessionStorage.removeItem("kotoba:pending-starter");
          }
        } catch {
          // Storage went away; nothing left to clean up.
        }
      }, 2500);
    } catch {
      // Private mode or a full store: the event below still carries the payload.
    }
    try {
      window.dispatchEvent(new CustomEvent("kotoba:prefill-composer", { detail }));
    } catch {
      // Very old webviews; the sessionStorage fallback above covers us.
    }
    onClose();
  };

  const heading =
    step === "connect"
      ? isFirstRun
        ? "Welcome — let's get you set up"
        : "Connect an AI"
      : "You're all set";

  const subheading =
    step === "connect"
      ? connectView === "pick"
        ? "Pick whichever is easiest. Nothing here can go wrong — you can change it later."
        : connectView === "local"
          ? "Free and private — it runs on your PC, not in the cloud."
          : `Almost there — just a moment to connect ${selected?.name.replace(/^Sign in with /, "") ?? "your AI"}.`
      : "Try one of these to see what Kotoba can do, or just dive in.";

  const museDetected = museStatus?.available ?? false;

  // Derived Local AI panel state: newcomers only ever see one decision.
  const localAiReady = Boolean(localAiStatus?.installed);
  const localAiDownloading =
    Boolean(localAiProgress && !localAiProgress.done) ||
    Boolean(localAiStatus?.downloading) ||
    (localAiWorking && !localAiReady);
  const localAiPercent = Math.max(
    0,
    Math.min(100, Math.round(localAiProgress?.percent ?? 0)),
  );
  const localAiSizeLabel = formatLocalAiGb(localAiStatus?.total_size_gb ?? 0);
  const localAiTransfer = localAiTransferText(localAiProgress);
  const localAiStageLabel =
    localAiProgress?.label ?? (localAiWorking ? "Getting started…" : "Downloading your AI model…");

  if (!open) return null;

  const renderProviderCard = (tpl: ProviderTemplate, featured = false) => {
    if (featured) {
      const ollamaReady = tpl.kind === "ollama" && localProbe?.ollama_detected;
      const isBuiltInLocal = tpl.kind === "local_ai";
      const localCardReady = isBuiltInLocal && localAiReady;
      const recommended = Boolean(tpl.recommended);
      const cardSubtitle = isBuiltInLocal
        ? localAiReady
          ? "Qwen 4 · ready on this PC, no account"
          : tpl.tagline
        : ollamaReady
          ? `Running on this PC · ${localProbe.ollama_models} models`
          : tpl.tagline;
      return (
        <button
          key={templateId(tpl)}
          type="button"
          onClick={() => chooseTemplate(tpl)}
          data-testid={`provider-card-${templateId(tpl)}`}
          data-recommended={recommended ? "true" : undefined}
          className="group flex min-h-[104px] flex-col justify-between gap-[10px] rounded-[var(--radius-card)] p-[13px] text-left transition-colors hover:border-[var(--accent)] active:scale-[0.99]"
          style={{
            backgroundColor: "var(--bg-elevated)",
            border: recommended ? "1.5px solid var(--accent)" : "1px solid var(--border)",
          }}
        >
          <div className="flex items-start justify-between gap-[6px]">
            <span
              className="flex h-[26px] w-[26px] items-center justify-center rounded-[6px]"
              style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
              aria-hidden="true"
            >
              {tpl.icon}
            </span>
            {recommended ? (
              <span
                data-testid="provider-recommended-badge"
                className="font-mono-code flex shrink-0 items-center gap-[3px] rounded-[3px] px-[5px] py-[1px] text-[9px] leading-[13px] font-semibold tracking-[0.1em] uppercase"
                style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
              >
                <Check className="h-[9px] w-[9px]" strokeWidth={2.5} aria-hidden="true" />
                Recommended
              </span>
            ) : localCardReady ? (
              <span
                data-testid="provider-local-ready-badge"
                className="font-mono-code flex items-center gap-[4px] rounded-[3px] px-[5px] py-[1px] text-[9px] leading-[13px] tracking-[0.1em] uppercase"
                style={{ backgroundColor: "var(--preview-sheet)", color: "var(--success)" }}
              >
                <span className="h-[4px] w-[4px] rounded-full" style={{ backgroundColor: "var(--presence-mint)" }} aria-hidden="true" />
                ready
              </span>
            ) : ollamaReady ? (
              <span
                className="font-mono-code flex items-center gap-[4px] rounded-[3px] px-[5px] py-[1px] text-[9px] leading-[13px] tracking-[0.1em] uppercase"
                style={{ backgroundColor: "var(--preview-sheet)", color: "var(--success)" }}
              >
                <span className="h-[4px] w-[4px] rounded-full" style={{ backgroundColor: "var(--presence-mint)" }} aria-hidden="true" />
                found
              </span>
            ) : (
              <ArrowRight className="h-[13px] w-[13px] shrink-0 opacity-0 transition-opacity group-hover:opacity-100" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
            )}
          </div>
          <div>
            <div className="text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
              {tpl.name}
            </div>
            <div className="mt-[3px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
              {cardSubtitle}
            </div>
            <div
              data-testid={`provider-cost-${templateId(tpl)}`}
              className="mt-[4px] text-[10.5px] leading-[14px]"
              style={{ color: "var(--ink-secondary)" }}
            >
              {isBuiltInLocal ? localAiCostLine(localAiStatus) : tpl.cost}
            </div>
          </div>
        </button>
      );
    }
    const isMuse = tpl.kind === "muse_code";
    return (
      <button
        key={templateId(tpl)}
        type="button"
        onClick={() => chooseTemplate(tpl)}
        data-testid={`provider-card-${templateId(tpl)}`}
        title={tpl.tagline}
        className="kt-transition flex min-h-[46px] w-full items-center justify-between gap-[8px] rounded-[var(--radius-control)] px-[8px] py-[5px] text-left hover:bg-[var(--surface-hover)] active:bg-[var(--surface-2)]"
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
              <span className="truncate text-[12.5px] leading-[17px] font-medium" style={{ color: "var(--ink)" }}>
                {tpl.name}
              </span>
              {isMuse && museDetected && (
                <span
                  className="font-mono-code shrink-0 rounded-[3px] px-[4px] py-[1px] text-[9px] leading-[12px] tracking-[0.08em] uppercase"
                  style={{ backgroundColor: "var(--preview-sheet)", color: "var(--success)" }}
                >
                  Detected on this PC
                </span>
              )}
              {isMuse && !museDetected && museStatus && (
                <span
                  className="font-mono-code shrink-0 text-[9px] leading-[13px] tracking-[0.08em] uppercase"
                  style={{ color: "var(--muted)" }}
                  title={museStatus.reason ?? "No local Muse Code sign-in found"}
                >
                  not signed in here
                </span>
              )}
            </div>
            <div
              data-testid={`provider-cost-${templateId(tpl)}`}
              className="truncate text-[10.5px] leading-[14px]"
              style={{ color: "var(--ink-secondary)" }}
            >
              {tpl.cost}
            </div>
          </div>
        </div>
        <ArrowRight className="h-[13px] w-[13px] shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
      </button>
    );
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Set up Kotoba"
      data-testid="onboarding-modal"
      className="fixed inset-0 z-[60] flex items-center justify-center p-[24px]"
      style={{ backgroundColor: "var(--modal-scrim)", animation: "kt-onboarding-in 140ms ease-out" }}
      onMouseDown={(e) => {
        // Record where the press started; dismissing on mousedown would kill
        // an unsaved key/URL form when a drag starts inside the panel.
        scrimMouseDownTargetRef.current = e.target;
      }}
      onClick={(e) => {
        const startedOnScrim = scrimMouseDownTargetRef.current === e.currentTarget;
        scrimMouseDownTargetRef.current = null;
        if (startedOnScrim && e.target === e.currentTarget) onClose();
      }}
    >
      <style>{`@keyframes kt-onboarding-in{from{opacity:0}to{opacity:1}}@keyframes kt-onboarding-panel-in{from{opacity:0;transform:translateY(8px) scale(.99)}to{opacity:1;transform:none}}`}</style>
      <div
        ref={panelRef}
        tabIndex={-1}
        className="relative z-[61] flex max-h-[min(680px,calc(100vh-48px))] w-full max-w-[680px] flex-col overflow-hidden rounded-[var(--radius-modal)]"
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
          style={{ backgroundColor: "var(--accent)" }}
        />

        {/* Header */}
        <div
          className="shrink-0 px-[22px] pt-[16px] pb-[12px]"
          style={{ borderBottom: "1px solid var(--border)" }}
        >
          <div className="flex items-start justify-between gap-[12px]">
            <div className="flex min-w-0 items-start gap-[11px]">
              {step !== "connect" || connectView !== "pick" ? (
                <button
                  type="button"
                  onClick={() => {
                    if (step === "done") setStep("connect");
                    setConnectView("pick");
                    setErr(null);
                    setLocalAiError(null);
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
                    className="text-[18px] leading-[24px] font-semibold tracking-[-0.015em]"
                    style={{ color: "var(--ink)" }}
                  >
                    {heading}
                  </h2>
                  <span
                    className="font-mono-code shrink-0 text-[10px] leading-[14px] tracking-[0.16em] uppercase"
                    style={{ color: "var(--muted)" }}
                  >
                    kotoba · setup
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
            <StepRail step={step} labels={["Connect", "Ready"]} />
          </div>
        </div>

        {/* Body */}
        <div className="relative min-h-0 flex-1 overflow-y-auto">
          <div key={`${step}-${connectView}`} className="min-h-0 p-[22px]">
            {step === "connect" && connectView === "pick" && (
              <div className="flex flex-col gap-[16px]">
                <div className="grid grid-cols-1 gap-[10px] sm:grid-cols-2">
                  {EASY_PROVIDERS.map((tpl) => renderProviderCard(tpl, true))}
                </div>

                <div>
                  <button
                    type="button"
                    onClick={() => setMoreOpen((v) => !v)}
                    aria-expanded={moreOpen}
                    data-testid="more-providers-toggle"
                    className="kt-transition flex h-[36px] w-full items-center justify-center gap-[6px] rounded-[var(--radius-control)] text-[12.5px] leading-[18px] font-medium hover:bg-[var(--surface-hover)]"
                    style={{ color: "var(--ink-secondary)", border: "1px solid var(--border)" }}
                  >
                    <span>More options</span>
                    <ChevronDown
                      className="h-[14px] w-[14px] transition-transform"
                      strokeWidth={1.75}
                      style={{ transform: moreOpen ? "rotate(180deg)" : undefined }}
                      aria-hidden="true"
                    />
                  </button>
                  {moreOpen && (
                    <div
                      className="mt-[8px] flex flex-col"
                      style={{ borderTop: "1px solid var(--border)", paddingTop: "4px" }}
                    >
                      {MORE_PROVIDERS.map((tpl) => renderProviderCard(tpl, false))}
                    </div>
                  )}
                </div>

                <p className="text-center text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                  Kotoba stores credentials in your system credential store and sends them to your selected provider to authenticate requests.
                </p>
              </div>
            )}

            {step === "connect" && connectView === "local" && selected && (
              <div
                className="mx-auto flex w-full max-w-[440px] flex-col gap-[14px]"
                data-testid="local-ai-panel"
              >
                <div
                  className="flex items-center gap-[9px] rounded-[var(--radius-control)] p-[10px]"
                  style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
                >
                  <span
                    className="flex h-[24px] w-[24px] shrink-0 items-center justify-center rounded-[5px]"
                    style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                    aria-hidden="true"
                  >
                    {selected.icon}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span
                      className="block truncate text-[12px] leading-[16px] font-medium"
                      style={{ color: "var(--ink)" }}
                    >
                      {selected.name}
                    </span>
                    <span
                      className="block truncate text-[11px] leading-[15px]"
                      style={{ color: "var(--muted)" }}
                    >
                      {localAiReady
                        ? "Qwen 4 · ready on this PC — free & private"
                        : "Qwen 4 · free & offline — no account needed"}
                    </span>
                  </span>
                  {localAiReady && (
                    <Check
                      className="h-[14px] w-[14px] shrink-0"
                      strokeWidth={2.2}
                      style={{ color: "var(--presence-mint)" }}
                      aria-hidden="true"
                    />
                  )}
                </div>

                {!localAiStatus ? (
                  <div
                    role="status"
                    data-testid="local-ai-checking"
                    className="flex items-center gap-[8px] px-[2px] py-[6px]"
                  >
                    <span
                      aria-hidden="true"
                      className="h-[12px] w-[12px] animate-spin rounded-full"
                      style={{ border: "1.5px solid var(--border-strong)", borderTopColor: "var(--accent)" }}
                    />
                    <span className="text-[12px] leading-[17px]" style={{ color: "var(--muted)" }}>
                      Checking this PC…
                    </span>
                  </div>
                ) : !localAiStatus.hardware.eligible ? (
                  <div className="flex flex-col gap-[12px]">
                    <div
                      role="status"
                      data-testid="local-ai-not-eligible"
                      className="rounded-[var(--radius-control)] px-[12px] py-[11px]"
                      style={{
                        backgroundColor: "color-mix(in srgb, var(--warning) 12%, var(--surface-2))",
                        border: "1px solid color-mix(in srgb, var(--warning) 42%, transparent)",
                      }}
                    >
                      <p className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>
                        {localAiStatus.hardware.reason ?? "Local AI needs a compatible NVIDIA graphics card with 8+ GB of memory."}
                      </p>
                      <p className="mt-[6px] text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                        {localAiStatus.hardware.gpu_name
                          ? `Found: ${localAiStatus.hardware.gpu_name}.`
                          : "No supported graphics card was found."}{" "}
                        Everything else here still works — most people pick ChatGPT or a key instead.
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={() => {
                        const chatgpt = EASY_PROVIDERS.find((p) => p.isOAuth);
                        if (chatgpt) chooseTemplate(chatgpt);
                      }}
                      data-testid="local-ai-use-chatgpt"
                      className="kt-btn-primary flex h-[34px] w-full items-center justify-center px-[12px] text-[12.5px] leading-[18px] font-semibold"
                    >
                      Use ChatGPT instead
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setConnectView("pick");
                        setMoreOpen(true);
                      }}
                      data-testid="local-ai-see-options"
                      className="kt-btn-secondary flex h-[34px] w-full items-center justify-center px-[12px] text-[12.5px] leading-[18px] font-medium"
                      style={{ border: "1px solid var(--border-strong)" }}
                    >
                      See other options
                    </button>
                  </div>
                ) : localAiDownloading ? (
                  <div className="flex flex-col gap-[10px]" data-testid="local-ai-progress">
                    <div className="flex items-baseline justify-between gap-[10px]">
                      <span
                        className="text-[12.5px] leading-[18px] font-medium"
                        style={{ color: "var(--ink)" }}
                      >
                        {localAiStageLabel}
                      </span>
                      <span
                        className="font-mono-code tabular-nums text-[11px] leading-[15px]"
                        style={{ color: "var(--ink-secondary)" }}
                      >
                        {localAiPercent}%
                      </span>
                    </div>
                    <div
                      role="progressbar"
                      aria-label="Local AI setup progress"
                      aria-valuenow={localAiPercent}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      className="h-[6px] w-full overflow-hidden rounded-full"
                      style={{ backgroundColor: "var(--rail-border)" }}
                    >
                      <div
                        className="h-full rounded-full"
                        style={{
                          width: `${localAiPercent}%`,
                          backgroundColor: "var(--accent)",
                          transition: "width 180ms ease",
                        }}
                      />
                    </div>
                    <div className="flex items-center justify-between gap-[10px]">
                      <span
                        className="font-mono-code tabular-nums text-[10.5px] leading-[15px]"
                        style={{ color: "var(--muted)" }}
                      >
                        {localAiTransfer}
                      </span>
                      <button
                        type="button"
                        onClick={() => void handleLocalAiCancel()}
                        data-testid="local-ai-cancel"
                        className="kt-btn-secondary h-[26px] px-[9px] text-[11px] leading-[15px] font-medium"
                      >
                        Cancel
                      </button>
                    </div>
                    <p className="text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
                      One download and it's yours — no account, no subscription. You can keep using Kotoba meanwhile.
                    </p>
                  </div>
                ) : (
                  <div className="flex flex-col gap-[12px]">
                    <ul className="flex flex-col gap-[8px]">
                      {[
                        "Qwen 4 runs privately on your PC — nothing leaves this computer.",
                        "Free & offline, forever. No account, no key, no subscription.",
                        "Starts automatically when you chat and sleeps when idle.",
                      ].map((line) => (
                        <li key={line} className="flex items-start gap-[8px]">
                          <Check
                            className="mt-[2px] h-[13px] w-[13px] shrink-0"
                            strokeWidth={2.2}
                            style={{ color: "var(--presence-mint)" }}
                            aria-hidden="true"
                          />
                          <span className="text-[12.5px] leading-[18px]" style={{ color: "var(--ink-secondary)" }}>
                            {line}
                          </span>
                        </li>
                      ))}
                    </ul>
                    {!localAiReady && (
                      <p className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                        About {localAiSizeLabel} GB to download. Kotoba stays usable during setup.
                      </p>
                    )}
                    <button
                      type="button"
                      disabled={localAiWorking}
                      onClick={() => void handleLocalAiSetup()}
                      data-testid="local-ai-setup-btn"
                      className="kt-btn-primary flex h-[36px] w-full items-center justify-center gap-[6px] px-[12px] text-[12.5px] leading-[18px] font-semibold disabled:opacity-70"
                    >
                      {localAiWorking ? (
                        <>
                          <span
                            aria-hidden="true"
                            className="h-[10px] w-[10px] animate-spin rounded-full"
                            style={{ border: "1.5px solid var(--accent-btn-ink)", borderTopColor: "transparent" }}
                          />
                          {localAiReady ? "Enabling…" : "Setting up…"}
                        </>
                      ) : (
                        <>
                          {localAiReady ? (
                            <Power className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
                          ) : (
                            <Download className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
                          )}
                          {localAiReady ? "Enable Local AI" : "Download & Set Up Local AI"}
                        </>
                      )}
                    </button>
                  </div>
                )}

                {localAiError && (
                  <p
                    role="alert"
                    data-testid="local-ai-error"
                    className="flex items-start gap-[7px] overflow-hidden rounded-[var(--radius-control)] px-[11px] py-[8px] text-[11.5px] leading-[17px]"
                    style={{
                      backgroundColor: "var(--danger-bg)",
                      border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)",
                      color: "var(--danger)",
                    }}
                  >
                    <AlertTriangle className="mt-[2px] h-[12px] w-[12px] shrink-0" strokeWidth={2} aria-hidden="true" />
                    <span className="min-w-0 flex-1">{localAiError}</span>
                  </p>
                )}
              </div>
            )}

            {step === "connect" && connectView === "configure" && selected && (
              <div className="mx-auto flex max-w-[440px] flex-col gap-[14px]">
                <div className="flex items-center gap-[9px] rounded-[var(--radius-control)] p-[10px]" style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}>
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
                      {selected.cost}
                    </span>
                  </span>
                </div>

                {selected.kind === "muse_code" && (
                  <div
                    role="status"
                    data-testid="muse-auth-status"
                    className="flex items-center gap-[8px] rounded-[var(--radius-control)] p-[10px]"
                    style={{
                      backgroundColor: museStatus?.available ? "var(--preview-sheet)" : "var(--surface-2)",
                      border: `1px solid ${museStatus?.available ? "var(--presence-mint)" : "var(--border)"}`,
                    }}
                  >
                    <span
                      className="h-[8px] w-[8px] shrink-0 rounded-full"
                      style={{ backgroundColor: museStatus?.available ? "var(--presence-mint)" : "var(--presence)" }}
                      aria-hidden="true"
                    />
                    <span className="min-w-0 flex-1 text-[12px] leading-[17px]" style={{ color: "var(--ink-secondary)" }}>
                      {museStatus?.available
                        ? "Muse Code is signed in on this PC — one tap and you're connected."
                        : "For this one, first sign in with the Muse Code app on this PC, then come back and tap Connect."}
                    </span>
                  </div>
                )}

                {selected.kind === "ollama" && localProbe?.ollama_detected && (
                  <div
                    role="status"
                    className="flex items-center gap-[8px] rounded-[var(--radius-control)] p-[10px]"
                    style={{ backgroundColor: "var(--preview-sheet)", border: "1px solid var(--presence-mint)" }}
                  >
                    <Check className="h-[14px] w-[14px] shrink-0" strokeWidth={2.2} style={{ color: "var(--presence-mint)" }} aria-hidden="true" />
                    <span className="min-w-0 flex-1 text-[12px] leading-[17px]" style={{ color: "var(--ink-secondary)" }}>
                      Found Ollama on this PC with {localProbe.ollama_models} model{localProbe.ollama_models === 1 ? "" : "s"} ready.
                    </span>
                  </div>
                )}

                {selected.needsUrl && selected.kind !== "ollama" && (
                  <div>
                    <label
                      htmlFor="provider-url-input"
                      className="font-mono-code mb-[5px] block text-[10px] leading-[14px] tracking-[0.14em] uppercase"
                      style={{ color: "var(--ink-secondary)" }}
                    >
                      Server address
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
                    <p className="mt-[4px] text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
                      Pre-filled for the common options — only change it for a custom server.
                    </p>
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
                        <span>Sign in with Mistral in your browser</span>
                      )}
                    </button>
                    <p
                      className="rounded-[var(--radius-control)] px-[12px] py-[10px] text-[11.5px] leading-[17px]"
                      style={{
                        backgroundColor: "var(--surface-2)",
                        color: "var(--ink-secondary)",
                        border: "1px solid var(--border)",
                      }}
                    >
                      This opens your browser for a quick Mistral sign-in. Kotoba keeps your login on this computer.
                    </p>
                    <div className="flex items-center gap-[10px]">
                      <span className="h-px flex-1" style={{ backgroundColor: "var(--border)" }} aria-hidden="true" />
                      <span className="font-mono-code text-[10px] leading-[14px] tracking-[0.14em] uppercase" style={{ color: "var(--muted)" }}>
                        or use a key instead
                      </span>
                      <span className="h-px flex-1" style={{ backgroundColor: "var(--border)" }} aria-hidden="true" />
                    </div>
                  </div>
                )}

                {!selected.isOAuth && !(selected.isLocal && !selected.needsKey) && (
                  <div>
                    <label
                      htmlFor="provider-key-input"
                      className="font-mono-code mb-[5px] block text-[10px] leading-[14px] tracking-[0.14em] uppercase"
                      style={{ color: "var(--ink-secondary)" }}
                    >
                      Your key {selected.needsKey ? "" : "· optional"}
                    </label>
                    <div
                      className="flex h-[36px] items-center rounded-[var(--radius-control)] pr-[4px] pl-[10px] focus-within:outline focus-within:outline-2 focus-within:outline-[var(--focus-ring)] focus-within:outline-offset-2"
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
                        placeholder="Paste your key here"
                        className="font-mono-code h-full min-w-0 flex-1 bg-transparent focus:outline-none"
                        style={{ color: "var(--ink)", fontSize: "13px", lineHeight: "18px" }}
                      />
                      <button
                        type="button"
                        onClick={() => setShowKey((s) => !s)}
                        aria-label={showKey ? "Hide key" : "Show key"}
                        title={showKey ? "Hide key" : "Show key"}
                        className="kt-btn-icon flex h-[28px] w-[28px] shrink-0 items-center justify-center"
                      >
                        {showKey ? (
                          <EyeOff className="h-[14px] w-[14px]" strokeWidth={1.75} />
                        ) : (
                          <Eye className="h-[14px] w-[14px]" strokeWidth={1.75} />
                        )}
                      </button>
                    </div>
                    <p className="mt-[4px] text-[11px] leading-[15px]" style={{ color: "var(--muted)" }}>
                      Find it on your provider’s account page. Kotoba stores it in your system credential store and uses it to authenticate requests to the configured endpoint.
                    </p>
                  </div>
                )}

                {selected.isOAuth && (
                  <p
                    className="rounded-[var(--radius-control)] px-[12px] py-[10px] text-[11.5px] leading-[17px]"
                    style={{
                      backgroundColor: "var(--surface-2)",
                      color: "var(--ink-secondary)",
                      border: "1px solid var(--border)",
                    }}
                  >
                    Tapping Sign in opens your browser for a ChatGPT sign-in. No key needed — Kotoba keeps your login on this computer.
                  </p>
                )}

                {err && (
                  <p
                    role="alert"
                    className="flex items-start gap-[7px] overflow-hidden rounded-[var(--radius-control)] px-[11px] py-[8px] text-[11.5px] leading-[17px]"
                    style={{
                      backgroundColor: "var(--danger-bg)",
                      border: "1px solid color-mix(in srgb, var(--danger) 42%, transparent)",
                      color: "var(--danger)",
                    }}
                  >
                    <AlertTriangle className="mt-[2px] h-[12px] w-[12px] shrink-0" strokeWidth={2} aria-hidden="true" />
                    <span className="min-w-0 flex-1">{err}</span>
                  </p>
                )}

                {warn && (
                  <p
                    role="alert"
                    data-testid="connect-model-warning"
                    className="flex items-start gap-[7px] overflow-hidden rounded-[var(--radius-control)] px-[11px] py-[8px] text-[11.5px] leading-[17px]"
                    style={{
                      backgroundColor: "color-mix(in srgb, var(--warning) 10%, var(--surface-2))",
                      border: "1px solid color-mix(in srgb, var(--warning) 40%, transparent)",
                      color: "var(--warning)",
                    }}
                  >
                    <AlertTriangle className="mt-[2px] h-[12px] w-[12px] shrink-0" strokeWidth={2} aria-hidden="true" />
                    <span className="min-w-0 flex-1">{warn}</span>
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
                      {selected.isOAuth
                        ? "Sign in with ChatGPT"
                        : pendingProvidersRef.current[templateId(selected)]
                          ? "Try again"
                          : "Connect & continue"}
                    </span>
                  )}
                </button>
              </div>
            )}

            {step === "done" && (
              <div className="flex flex-col gap-[12px]">
                <div
                  className="flex flex-wrap items-center justify-between gap-[10px] rounded-[var(--radius-card)] px-[12px] py-[10px]"
                  style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
                >
                  <div className="min-w-0">
                    <div className="text-[12.5px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
                      Appearance
                    </div>
                    <div className="text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                      Daylight Milk-Acetate by day, Night Slate Binder at night. Change it any time in Settings → Themes.
                    </div>
                  </div>
                  <div
                    role="group"
                    aria-label="Appearance mode"
                    data-testid="onboarding-appearance-toggle"
                    className="flex shrink-0 items-center gap-[1px] rounded-[5px] p-[2px]"
                    style={{ backgroundColor: "var(--surface-2)", border: "1px solid var(--border)" }}
                  >
                    {(["light", "dark"] as const).map((mode) => {
                      const active = colorMode === mode;
                      return (
                        <button
                          key={mode}
                          type="button"
                          aria-pressed={active}
                          onClick={() => void setColorMode(mode)}
                          className="kt-transition h-[24px] rounded-[3px] px-[10px] text-[11.5px] leading-[16px] font-medium"
                          style={{
                            backgroundColor: active ? "var(--bg-elevated)" : "transparent",
                            border: active ? "1px solid var(--border-strong)" : "1px solid transparent",
                            color: active ? "var(--ink)" : "var(--ink-secondary)",
                          }}
                        >
                          {mode === "light" ? "Light" : "Dark"}
                        </button>
                      );
                    })}
                  </div>
                </div>
                <div className="grid grid-cols-1 gap-[10px]">
                  {STARTERS.map((starter) => (
                    <button
                      key={starter.id}
                      type="button"
                      onClick={() => handleStarter(starter)}
                      data-testid={`starter-card-${starter.id}`}
                      className="kt-transition group flex min-h-[64px] w-full items-center gap-[12px] rounded-[var(--radius-card)] p-[14px] text-left hover:border-[var(--accent)] active:scale-[0.99] disabled:opacity-60"
                      style={{ backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border)" }}
                    >
                      <span
                        className="flex h-[30px] w-[30px] shrink-0 items-center justify-center rounded-[7px]"
                        style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                        aria-hidden="true"
                      >
                        {starter.icon}
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="block text-[13px] leading-[18px] font-semibold" style={{ color: "var(--ink)" }}>
                          {starter.title}
                        </span>
                        <span className="mt-[2px] block text-[11.5px] leading-[16px]" style={{ color: "var(--muted)" }}>
                          {starter.desc}
                        </span>
                      </span>
                      <ArrowRight className="h-[14px] w-[14px] shrink-0 opacity-0 transition-opacity group-hover:opacity-100" strokeWidth={1.75} style={{ color: "var(--accent)" }} aria-hidden="true" />
                    </button>
                  ))}
                </div>
                <button
                  type="button"
                  onClick={onClose}
                  className="kt-btn-primary mt-[4px] flex h-[38px] w-full items-center justify-center gap-[6px] px-[12px] text-[13px] leading-[18px] font-semibold"
                >
                  Go to workspace
                  <ArrowRight className="h-[14px] w-[14px]" strokeWidth={2} aria-hidden="true" />
                </button>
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
            className="kt-btn-secondary h-[30px] shrink-0 px-[10px] text-[12px] leading-[16px] font-medium whitespace-nowrap"
          >
            <span>Skip setup</span>
          </button>

          <span className="flex min-w-0 flex-1 items-center justify-end gap-[10px]">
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
            {step === "connect" && connectView !== "pick" && (
              <span className="font-mono-code tabular-nums shrink-0 text-[10px] leading-[14px] tracking-[0.16em] whitespace-nowrap uppercase" style={{ color: "var(--muted)" }}>
                step 1 / 2
              </span>
            )}
            {step === "connect" && connectView === "pick" && (
              <span className="font-mono-code tabular-nums shrink-0 text-[10px] leading-[14px] tracking-[0.16em] whitespace-nowrap uppercase" style={{ color: "var(--muted)" }}>
                step 1 / 2<span className="hidden md:inline"> · pick one to continue</span>
              </span>
            )}
            {step === "done" && (
              <span className="font-mono-code tabular-nums shrink-0 text-[10px] leading-[14px] tracking-[0.16em] uppercase" style={{ color: "var(--muted)" }}>
                step 2 / 2
              </span>
            )}
          </span>
        </div>
      </div>
    </div>
  );
};

/**
 * Outer gate: returns null immediately when closed, so no store selectors
 * or provider-template work runs while onboarding is shut.
 */
export const OnboardingModal: React.FC<OnboardingModalProps> = (props) => {
  if (!props.open) return null;
  return <OnboardingModalInner {...props} />;
};
